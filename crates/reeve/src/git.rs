//! Reads a decision record's front matter from a repository's default branch, never from the working tree.
use reeve_protocol::Reversibility;
use std::{
    path::Path,
    process::{Output, Stdio},
    time::Duration,
};
use tokio::process::Command;

const GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordStatus {
    /// The front matter's `id`, compared by the checker with the id the decision links.
    pub id: Option<String>,
    pub status: String,
    pub superseded_by: Option<String>,
    /// The record's own `reversibility` (kb/ADR-0013 R2); absent when missing or unrecognised.
    pub reversibility: Option<Reversibility>,
    /// Whether the status came from front matter. Only front matter carries an `id`, so a record without it (a Nygard
    /// `## Status` file) is identified by its path alone and the checker does not compare ids for it.
    pub has_front_matter: bool,
    /// For a record without front matter: the numbers its file name and H1 carry, without leading zeros.
    pub file_numbers: Vec<String>,
    pub commit: String,
}

/// What the check reads from a record's front matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontMatter {
    pub id: Option<String>,
    pub status: String,
    pub superseded_by: Option<String>,
    /// The record's own `reversibility` (kb/ADR-0013 R2); absent when missing or unrecognised.
    pub reversibility: Option<Reversibility>,
    /// See [`RecordStatus::has_front_matter`].
    pub has_front_matter: bool,
    /// See [`RecordStatus::file_numbers`].
    pub file_numbers: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordReadError {
    #[error("file not found on the default branch")]
    NotFound,
    #[error("git failed: {0}")]
    Git(String),
    #[error("no front matter or no status in {0}")]
    FrontMatter(String),
    /// The file exists at `commit` but its front matter cannot be parsed: a fact about the record, so the checker
    /// records it as not accepted instead of leaving the decision's last result in place.
    #[error("unparsable front matter in {path} at {commit}")]
    Unparsable { path: String, commit: String },
    /// A file with no front matter and no `## Status` section: a fact about the record, posted as not accepted.
    #[error("no front matter and no `## Status` section in {0}")]
    NoStatus(String),
    /// As `NoStatus`, once the file is known to exist at `commit`.
    #[error("no front matter and no `## Status` section in {path} at {commit}")]
    NoStatusAt { path: String, commit: String },
}

/// The git command `run` starts: never prompting, with a stable locale and literal pathspecs, killed when dropped.
fn command(repo: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        // A record's path is a file name: pathspec magic (`:(glob)`, `:!`, `:/`) and wildcards in it are never read.
        .env("GIT_LITERAL_PATHSPECS", "1")
        // The token is the planner's: not git's, nor that of the ssh, credential helper or lazy fetch git starts.
        .env_remove("REEVE_TOKEN")
        .kill_on_drop(true);
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    cmd
}

/// Runs git (`command`) with a hard timeout (the child is killed on expiry).
async fn run(repo: &Path, args: &[&str]) -> Result<Output, RecordReadError> {
    let mut cmd = command(repo, args);
    match tokio::time::timeout(GIT_TIMEOUT, cmd.output()).await {
        Err(_) => Err(RecordReadError::Git(format!(
            "git {} timed out after {}s",
            args.join(" "),
            GIT_TIMEOUT.as_secs()
        ))),
        Ok(Err(e)) => Err(RecordReadError::Git(e.to_string())),
        Ok(Ok(out)) => Ok(out),
    }
}

async fn git(repo: &Path, args: &[&str]) -> Result<String, RecordReadError> {
    let out = run(repo, args).await?;
    if !out.status.success() {
        return Err(RecordReadError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Update `origin`. Call once per repository per run, before `read_record`. The directory must exist and be the top of
/// its own clone; a plain directory inside some other repository would otherwise answer for that repository.
pub async fn fetch(repo: &Path) -> Result<(), RecordReadError> {
    if !repo.is_dir() {
        return Err(RecordReadError::Git(format!(
            "{} does not exist; clone the repository into the household",
            repo.display()
        )));
    }
    let top = git(repo, &["rev-parse", "--show-toplevel"]).await?;
    let same = match (Path::new(top.trim()).canonicalize(), repo.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same {
        return Err(RecordReadError::Git(format!(
            "{} is not the top of a git clone",
            repo.display()
        )));
    }
    git(repo, &["fetch", "-q", "origin"]).await?;
    // `fetch` never moves `refs/remotes/origin/HEAD`; follow the remote's advertised default branch so a renamed
    // default branch is read (kb/ADR-0004.R4). A failure here (for example a single-branch clone that never fetched
    // the new default branch) would leave a resolvable but stale ref, so it is an error: the decision is reported
    // unreadable rather than checked against the wrong branch.
    git(repo, &["remote", "set-head", "origin", "-a"])
        .await
        .map_err(|e| {
            RecordReadError::Git(format!("could not follow the remote default branch: {e}"))
        })?;
    Ok(())
}

/// Reads the record at `origin/HEAD` (the remote's default branch) as of the last fetch: one commit is resolved, the
/// path's existence is read from that commit's tree, and the file is read from that same commit.
pub async fn read_record(repo: &Path, path: &str) -> Result<RecordStatus, RecordReadError> {
    let commit = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "-q",
            "refs/remotes/origin/HEAD^{commit}",
        ],
    )
    .await
    .map_err(|_| {
        RecordReadError::Git(format!(
            "origin/HEAD is not set; run `git -C {} remote set-head origin -a`",
            repo.display()
        ))
    })?
    .trim()
    .to_string();
    // `ls-tree` names its entry in normal form, so the comparison below, and both reads, use the normal form too.
    let path = &normal_path(path);
    if path.is_empty() {
        // The tree's root is not a file.
        return Err(RecordReadError::NotFound);
    }
    let spec = format!("{commit}:{path}");
    // Existence comes from the commit's tree: `ls-tree` lists the entry at the path without reading the blob. In a
    // partial clone the blob may still be on origin; `cat-file -e` would fetch it and, with origin unreachable, fail
    // exactly like an absent file, which is posted as "not found". Here only `git show` needs the blob, and its failure
    // is a git error: unreadable, nothing posted.
    // Only an empty listing is "no such entry". Any failure (a tree on the path that cannot be read, in a damaged or a
    // treeless clone, or a path outside the tree) is a git error, because only an absent file may be reported not found
    // (kb/ADR-0004.R4). The commit is hex, so it cannot be read as an option, and `--` ends the options before the path.
    let listing = git(repo, &["ls-tree", "-z", &commit, "--", path]).await?;
    if !is_blob_entry(&listing, path) {
        return Err(RecordReadError::NotFound);
    }
    let content = git(repo, &["show", &spec]).await?;
    let fm = parse_record(&content, path).map_err(|e| match e {
        RecordReadError::NoStatus(_) => RecordReadError::NoStatusAt {
            path: path.to_string(),
            commit: commit.clone(),
        },
        _ => RecordReadError::Unparsable {
            path: path.to_string(),
            commit: commit.clone(),
        },
    })?;
    Ok(RecordStatus {
        id: fm.id,
        status: fm.status,
        superseded_by: fm.superseded_by,
        reversibility: fm.reversibility,
        has_front_matter: fm.has_front_matter,
        file_numbers: fm.file_numbers,
        commit,
    })
}

/// `path` without empty and `.` components: `./a//b/./c` is `a/b/c`. Nothing else changes: the name is still matched
/// literally, and a `..` component stays (git refuses a path outside the tree, which is reported unreadable).
fn normal_path(path: &str) -> String {
    path.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether `ls-tree -z` output lists `path` itself as a file. The path is matched exactly, so a pattern-like path (or
/// a directory, whose entry is a tree) does not count as the record being there.
fn is_blob_entry(listing: &str, path: &str) -> bool {
    listing.split('\0').any(|entry| {
        entry
            .split_once('\t')
            .is_some_and(|(meta, name)| name == path && meta.split(' ').nth(1) == Some("blob"))
    })
}

pub fn parse_front_matter(content: &str, path: &str) -> Result<FrontMatter, RecordReadError> {
    let bad = || RecordReadError::FrontMatter(path.into());
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Err(bad());
    }
    let mut fm = String::new();
    let mut closed = false;
    for l in lines {
        if l.trim() == "---" {
            closed = true;
            break;
        }
        fm.push_str(l);
        fm.push('\n');
    }
    if !closed {
        return Err(bad());
    }
    let yaml: serde_yaml::Value = serde_yaml::from_str(&fm).map_err(|_| bad())?;
    let status = yaml
        .get("status")
        .and_then(|v| v.as_str())
        .ok_or_else(bad)?
        .to_string();
    let text = |k: &str| {
        yaml.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let reversibility = match text("reversibility").as_deref() {
        Some("one-way") => Some(Reversibility::OneWay),
        Some("two-way") => Some(Reversibility::TwoWay),
        _ => None,
    };
    Ok(FrontMatter {
        id: text("id"),
        status,
        superseded_by: text("superseded_by"),
        reversibility,
        has_front_matter: true,
        file_numbers: Vec::new(),
    })
}

/// The number in a linked record id (`kb/ADR-0004`, `ADR 4`): its last run of ASCII digits, without leading zeros.
pub fn id_number(id: &str) -> Option<String> {
    let head = id.trim_end_matches(|c: char| !c.is_ascii_digit());
    // Counted in bytes: ASCII digits are one byte each, so the run starts on a character boundary.
    let len = head.bytes().rev().take_while(u8::is_ascii_digit).count();
    let run = &head[head.len() - len..];
    (!run.is_empty()).then(|| strip_zeros(run))
}

/// JavaScript's `String.prototype.trim()`: WhiteSpace (tab, VT, FF, U+FEFF and the Unicode Zs category) and
/// LineTerminator (LF, CR, U+2028, U+2029). Rust's `trim()` differs: it keeps U+FEFF and strips U+0085.
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '\t' | '\u{b}' | '\u{c}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
                    | '\n'
                    | '\r'
                    | '\u{2028}'
                    | '\u{2029}'
        )
    })
}

fn strip_zeros(digits: &str) -> String {
    let t = digits.trim_start_matches('0');
    if t.is_empty() { "0".into() } else { t.into() }
}

/// Reads a record's status: from its front matter when the file's first non-blank line opens one (`---`, or `+++`,
/// which is then unsupported), and then it wins even when broken: the body is never read instead. Any other file is a
/// legacy record, read as Lorekeeper reads one: the last line of its `## Status` section that opens with a status word.
pub fn parse_record(content: &str, path: &str) -> Result<FrontMatter, RecordReadError> {
    let body = content.strip_prefix('\u{feff}').unwrap_or(content);
    if matches!(first_content_line(body), Some("---" | "+++")) {
        return parse_front_matter(body.trim_start(), path);
    }
    let legacy = read_legacy(body);
    if !legacy.found {
        return Err(RecordReadError::NoStatus(path.into()));
    }
    // Accepted needs three readings to agree: the careful one, the same with nothing hidden by raw HTML, and
    // Lorekeeper's plain one, which skips nothing. A later status line that any of them sees and the careful one hides
    // cannot leave an earlier "Accepted" standing.
    let (status, superseded_by) = match legacy.status.as_deref() {
        Some("accepted") => match legacy.unhidden {
            Some(unhidden) if unhidden.0 != "accepted" => unhidden,
            Some(_) => match plain_status(body) {
                Some(plain) => plain,
                None => ("unknown".into(), None),
            },
            // The reading with nothing hidden has no status line: nothing confirms the accepted one.
            None => ("unknown".into(), None),
        },
        Some(other) => (other.into(), legacy.superseded_by),
        None => ("unknown".into(), None),
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    let name_digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    let file_numbers = (!name_digits.is_empty())
        .then(|| strip_zeros(&name_digits))
        .into_iter()
        .chain(legacy.h1_number)
        .collect();
    Ok(FrontMatter {
        id: None,
        status,
        superseded_by,
        reversibility: None,
        has_front_matter: false,
        file_numbers,
    })
}

/// The first line with text once HTML comments are taken out (a comment-only line is not content).
fn first_content_line(body: &str) -> Option<&str> {
    let mut in_comment = false;
    body.lines().find_map(|l| {
        let t = strip_comments(l, &mut in_comment);
        let t = t.trim();
        (!t.is_empty()).then_some(l.trim())
    })
}

/// Lorekeeper's reading of a legacy record (`baseStatus`), nothing skipped: the last line of the first `## Status`
/// section (a heading at the start of the line, outside ``` or ~~~ lines) whose trimmed text opens with a status word,
/// in any case. With the record it names for a superseded line.
fn plain_status(content: &str) -> Option<(String, Option<String>)> {
    let mut fenced = false;
    let mut in_section = false;
    let mut last = None;
    for line in content.lines() {
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
        }
        if !fenced
            && let Some(h) = line
                .strip_prefix("## ")
                .map(str::trim_end)
                .filter(|h| !h.is_empty())
        {
            if in_section {
                break;
            }
            in_section = h == "Status";
            continue;
        }
        if in_section {
            let t = js_trim(line);
            let end = t
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(t.len());
            let word = t[..end].to_ascii_lowercase();
            if [
                "proposed",
                "accepted",
                "rejected",
                "superseded",
                "deprecated",
            ]
            .contains(&word.as_str())
            {
                let by = (word == "superseded")
                    .then(|| superseded_target(&t[end..]))
                    .flatten();
                last = Some((word, by));
            }
        }
    }
    last
}

#[derive(Default)]
struct Legacy {
    /// Whether a level-2 `Status` heading was found.
    found: bool,
    /// The status of the last status line; none when the section has no such line.
    status: Option<String>,
    superseded_by: Option<String>,
    /// The same reading with nothing hidden by raw HTML: the last status line and the record it names.
    unhidden: Option<(String, Option<String>)>,
    h1_number: Option<String>,
}

/// Elements whose content a reader does not see as the record's text: a block (`<details>`, `<pre>`, `<div>`,
/// `<table>`) until its end tag, and a raw-text element (`<script>`, `<style>`, `<textarea>`) up to its own end tag,
/// with no comment or tag inside it.
const BLOCK_TAGS: [&str; 4] = ["details", "pre", "div", "table"];
const RAW_TEXT_TAGS: [&str; 3] = ["script", "style", "textarea"];

/// Where the raw HTML read so far leaves a browser: inside a comment, a tag still being written (its attributes, and a
/// quoted value with the quote), a raw-text element or open block elements. Markdown text there is hidden. Only raw HTML
/// moves it: escaped text such as a paragraph's `-->` never closes a comment.
#[derive(Default)]
struct HtmlState {
    comment: bool,
    /// Inside a tag: `Some(None)` between attributes, `Some(Some(q))` inside a value quoted with `q`.
    tag: Option<Option<u8>>,
    /// The raw-text element the tag being written opens, entered at its `>`.
    pending_raw: Option<&'static str>,
    raw: Option<&'static str>,
    depth: usize,
}

impl HtmlState {
    fn hidden(&self) -> bool {
        self.comment || self.tag.is_some() || self.raw.is_some() || self.depth > 0
    }

    /// Moves the state through one piece of raw HTML (a block's line or an inline tag), in order, any case. It scans
    /// bytes, never slicing the text, so multi-byte characters anywhere cannot split: every pattern is ASCII.
    fn feed(&mut self, html: &str) {
        let lower = html.to_ascii_lowercase();
        let b = lower.as_bytes();
        let find = |from: usize, pat: &[u8]| {
            b[from..]
                .windows(pat.len())
                .position(|w| w == pat)
                .map(|j| from + j)
        };
        let mut i = 0;
        while i < b.len() {
            if self.comment {
                let Some(j) = find(i, b"-->") else { return };
                i = j + 3;
                self.comment = false;
            } else if let Some(quote) = self.tag {
                match (quote, b[i]) {
                    (Some(q), c) if c == q => self.tag = Some(None),
                    (None, c @ (b'"' | b'\'')) => self.tag = Some(Some(c)),
                    (None, b'>') => {
                        self.tag = None;
                        self.raw = self.pending_raw.take();
                    }
                    _ => {}
                }
                i += 1;
            } else if let Some(tag) = self.raw {
                let end = format!("</{tag}");
                let Some(j) = find(i, end.as_bytes()) else {
                    return;
                };
                i = j + end.len();
                self.raw = None;
                self.tag = Some(None);
            } else {
                let Some(j) = find(i, b"<") else { return };
                if b[j..].starts_with(b"<!--") {
                    self.comment = true;
                    i = j + 4;
                    continue;
                }
                let close = b.get(j + 1) == Some(&b'/');
                let start = j + 1 + usize::from(close);
                let len = b[start..]
                    .iter()
                    .position(|c| !c.is_ascii_alphanumeric() && *c != b'-')
                    .unwrap_or(b.len() - start);
                if len == 0 || !b[start].is_ascii_alphabetic() {
                    i = j + 1;
                    continue;
                }
                let tag = &b[start..start + len];
                if BLOCK_TAGS.iter().any(|t| t.as_bytes() == tag) {
                    self.depth = if close {
                        self.depth.saturating_sub(1)
                    } else {
                        self.depth + 1
                    };
                } else if let Some(t) = RAW_TEXT_TAGS.iter().find(|t| t.as_bytes() == tag) {
                    self.pending_raw = (!close).then_some(*t);
                }
                self.tag = Some(None);
                i = start + len;
            }
        }
    }
}

/// Reads the `## Status` section of a record without front matter with a CommonMark parser, so a status line is a line
/// of a top-level paragraph as it renders: never inside code, a list, a quote or an HTML block, and never where raw HTML
/// before it (a comment, `<details>`, `<textarea>`, an unfinished tag, ...) hides it. The section is the first ATX
/// level-2 heading named Status (any case); the next level 1 or 2 heading ends it. A line keeps emphasis as `*`, a link
/// as `[`..`]`, code in backticks and an inline tag as `<`, so none of those reads as a plain status word; an image's
/// text and a comment add nothing, and a line that starts inside a link or image starts with `[`. The same lines read
/// with nothing hidden give `unhidden`, so the caller can refuse an `Accepted` that only the HTML reading leaves standing.
fn read_legacy(content: &str) -> Legacy {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = Legacy::default();
    let mut html = HtmlState::default();
    let mut nest = 0usize;
    let mut in_section = false;
    // The lines of the paragraph or heading being read, as shown and with nothing hidden; reading is off outside one and
    // inside a container. `links` counts open links and images, `images` open images.
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut reading = false;
    let mut heading_hidden = false;
    let (mut links, mut images) = (0usize, 0usize);
    for (event, range) in Parser::new(content).into_offset_iter() {
        let hidden = html.hidden();
        // Text is shown only outside hidden HTML; a marker (emphasis, link, code, tag) always is, so a construct opened
        // in hidden HTML still keeps its text from reading as a status line once the HTML closes.
        let mut push = |s: &str, marker: bool| {
            if let Some((shown, all)) = lines.last_mut() {
                if marker || !hidden {
                    shown.push_str(s);
                }
                all.push_str(s);
            }
        };
        match event {
            Event::Start(Tag::List(_) | Tag::BlockQuote(_) | Tag::FootnoteDefinition(_)) => {
                nest += 1
            }
            Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_) | TagEnd::FootnoteDefinition) => {
                nest = nest.saturating_sub(1);
            }
            Event::Start(Tag::Paragraph | Tag::Heading { .. }) => {
                lines = vec![Default::default()];
                reading = nest == 0;
                heading_hidden = hidden;
                (links, images) = (0, 0);
            }
            Event::End(TagEnd::Paragraph) => {
                if reading && in_section {
                    for (shown, all) in &lines {
                        if let Some((status, by)) = status_line(shown) {
                            out.status = Some(status);
                            out.superseded_by = by;
                        }
                        if let Some(read) = status_line(all) {
                            out.unhidden = Some(read);
                        }
                    }
                }
                reading = false;
            }
            Event::End(TagEnd::Heading(level)) => {
                if reading && !heading_hidden {
                    let level = level as usize;
                    if level <= 2 && in_section {
                        break;
                    }
                    let atx = content
                        .get(range)
                        .is_some_and(|h| h.trim_start_matches(' ').starts_with('#'));
                    let title = lines
                        .iter()
                        .map(|(shown, _)| shown.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let title = title.trim();
                    if atx && level == 1 && out.h1_number.is_none() {
                        out.h1_number = title_number(title);
                    }
                    if atx && level == 2 && !out.found && title.eq_ignore_ascii_case("status") {
                        in_section = true;
                        out.found = true;
                    }
                }
                reading = false;
            }
            _ if !reading => {
                if let Event::Html(h) | Event::InlineHtml(h) = event {
                    html.feed(&h);
                }
            }
            Event::Text(t) if images == 0 => push(&t, false),
            Event::Code(c) if images == 0 => {
                push("`", true);
                push(&c, false);
                push("`", true);
            }
            Event::SoftBreak | Event::HardBreak => {
                lines.push(Default::default());
                if links > 0 {
                    let (shown, all) = lines.last_mut().expect("just pushed");
                    shown.push('[');
                    all.push('[');
                }
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
            | Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => {
                push("*", true)
            }
            Event::Start(Tag::Link { .. }) => {
                links += 1;
                push("[", true);
            }
            Event::Start(Tag::Image { .. }) => {
                links += 1;
                images += 1;
                push("[", true);
            }
            Event::End(TagEnd::Link) => {
                links = links.saturating_sub(1);
                push("]", true);
            }
            Event::End(TagEnd::Image) => {
                links = links.saturating_sub(1);
                images = images.saturating_sub(1);
                push("]", true);
            }
            Event::InlineHtml(h) => {
                // A comment, or a piece of one, adds no text; any other inline tag reads as `<`.
                if !html.comment && !h.trim_start().starts_with("<!--") {
                    push("<", true);
                }
                html.feed(&h);
            }
            Event::Html(h) => html.feed(&h),
            _ => {}
        }
    }
    out
}

/// `line` without its HTML comments; `in_comment` carries a comment that is still open across lines.
fn strip_comments(line: &str, in_comment: &mut bool) -> String {
    let mut out = String::new();
    let mut rest = line;
    loop {
        if *in_comment {
            match rest.find("-->") {
                Some(i) => {
                    rest = &rest[i + 3..];
                    *in_comment = false;
                }
                None => return out,
            }
        } else {
            match rest.find("<!--") {
                Some(i) => {
                    out.push_str(&rest[..i]);
                    rest = &rest[i + 4..];
                    *in_comment = true;
                }
                None => {
                    out.push_str(rest);
                    return out;
                }
            }
        }
    }
}

/// The number a title opens with: `ADR-0004: x`, `ADR 4 - x` or `4. x`. A bare number counts only before `.` or `:`.
fn title_number(title: &str) -> Option<String> {
    let t = title.trim_start();
    let (rest, adr) = match t.get(..3) {
        Some(p) if p.eq_ignore_ascii_case("adr") => (&t[3..], true),
        _ => (t, false),
    };
    let rest = rest.trim_start_matches(['-', ' ']);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = rest[digits.len()..].chars().next();
    let ok = match after {
        None => adr,
        Some(c) => !c.is_alphanumeric() && (adr || matches!(c, '.' | ':')),
    };
    (!digits.is_empty() && ok).then(|| strip_zeros(&digits))
}

/// A status line: opens with one of the five words (after optional emphasis), which ends at whitespace, one of `.,;:!`
/// or closing emphasis. Returns the lower-case status and, for a superseded line, the record it names.
fn status_line(text: &str) -> Option<(String, Option<String>)> {
    let t = text.trim().trim_start_matches(['*', '_']);
    // A capital first letter: a hard-wrapped line of prose ("... has not yet\naccepted ...") is not a status line.
    if !t.starts_with(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    let end = t
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(t.len());
    let word = t[..end].to_ascii_lowercase();
    if ![
        "proposed",
        "accepted",
        "superseded",
        "deprecated",
        "rejected",
    ]
    .contains(&word.as_str())
    {
        return None;
    }
    let rest = &t[end..];
    if !rest
        .chars()
        .next()
        .is_none_or(|c| c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '*' | '_'))
    {
        return None;
    }
    let by = (word == "superseded")
        .then(|| superseded_target(rest))
        .flatten();
    Some((word, by))
}

/// The record after `by` in `Superseded 2026-12-01 by ADR-0009` (a link's text, or `ADR 9`); none without a number.
fn superseded_target(rest: &str) -> Option<String> {
    let lower = rest.to_ascii_lowercase();
    let after = rest.get(lower.find(" by ")? + 4..)?.trim_start();
    let after = after.strip_prefix('[').unwrap_or(after);
    let is_id = |c: &char| c.is_alphanumeric() || matches!(c, '-' | '/' | '_');
    let mut target: String = after.chars().take_while(is_id).collect();
    if target.eq_ignore_ascii_case("adr") {
        let tail = after
            .get(target.len()..)
            .unwrap_or("")
            .trim_start_matches(' ');
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        target = format!("{target} {digits}");
    }
    target.chars().any(|c| c.is_ascii_digit()).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// R2: hyphenated values map to the planner's; missing or unknown is absent and the parse still succeeds (status is
    /// read as before). Catches a strict parse that turns an odd reversibility into "unparsable front matter".
    #[test]
    fn front_matter_reversibility_is_read_leniently() {
        let doc = |rv: &str| format!("---\nid: kb/ADR-0001\nstatus: accepted\n{rv}\n---\n# x\n");
        let rv = |s: &str| parse_front_matter(&doc(s), "a.md").unwrap().reversibility;
        assert_eq!(
            rv("reversibility: one-way      # one-way | two-way"),
            Some(Reversibility::OneWay)
        );
        assert_eq!(rv("reversibility: two-way"), Some(Reversibility::TwoWay));
        assert_eq!(rv("reversibility: sideways"), None);
        assert_eq!(rv("reversibility: [one-way]"), None);
        assert_eq!(rv("confidence: high"), None);
        assert_eq!(
            parse_front_matter(&doc("reversibility: sideways"), "a.md")
                .unwrap()
                .status,
            "accepted"
        );
    }

    fn sh(dir: &Path, args: &[&str]) {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(st.success(), "git {:?}", args);
    }

    /// A working repository whose `origin` is a bare repository nested in the same temp dir.
    struct Fixture {
        root: tempfile::TempDir,
        work: PathBuf,
        bare: PathBuf,
    }

    fn repo_with(path: &str, content: &str) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        let bare = root.path().join("origin.git");
        std::fs::create_dir_all(&work).unwrap();
        sh(&work, &["init", "-q", "-b", "main"]);
        sh(&work, &["config", "user.email", "t@example.com"]);
        sh(&work, &["config", "user.name", "t"]);
        std::fs::create_dir_all(work.join(Path::new(path).parent().unwrap())).unwrap();
        std::fs::write(work.join(path), content).unwrap();
        sh(&work, &["add", "."]);
        sh(&work, &["commit", "-q", "-m", "add record"]);
        sh(
            &work,
            &[
                "clone",
                "-q",
                "--bare",
                work.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        sh(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        sh(&work, &["fetch", "-q", "origin"]);
        sh(&work, &["remote", "set-head", "origin", "-a"]);
        Fixture { root, work, bare }
    }

    async fn read(f: &Fixture, path: &str) -> Result<RecordStatus, RecordReadError> {
        fetch(&f.work).await.unwrap();
        read_record(&f.work, path).await
    }

    const P: &str = "knowledge/adrs/0031-queue.md";

    #[tokio::test]
    async fn reads_status_and_superseded_by_from_the_default_branch() {
        let f = repo_with(
            P,
            "---\nid: kb/ADR-0031\nstatus: accepted\nsuperseded_by:\n---\n# x\n",
        );
        let r = read(&f, P).await.unwrap();
        assert_eq!(r.id.as_deref(), Some("kb/ADR-0031"));
        assert_eq!(r.status, "accepted");
        assert_eq!(r.superseded_by, None);
        assert_eq!(r.commit.len(), 40);
        // A working-tree change that is not on origin's default branch must not be seen.
        std::fs::write(f.work.join(P), "---\nstatus: rejected\n---\n").unwrap();
        assert_eq!(read(&f, P).await.unwrap().status, "accepted");
        // Nor a committed but unpushed change.
        sh(&f.work, &["commit", "-q", "-am", "reject locally"]);
        assert_eq!(read(&f, P).await.unwrap().status, "accepted");
    }

    #[tokio::test]
    async fn a_push_to_origin_is_seen_after_fetch() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        let other = f.root.path().join("other");
        sh(
            f.root.path(),
            &[
                "clone",
                "-q",
                f.bare.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        sh(&other, &["config", "user.email", "t@example.com"]);
        sh(&other, &["config", "user.name", "t"]);
        std::fs::write(
            other.join(P),
            "---\nstatus: superseded\nsuperseded_by: kb/ADR-0040\n---\n",
        )
        .unwrap();
        sh(&other, &["commit", "-q", "-am", "supersede"]);
        sh(&other, &["push", "-q", "origin", "HEAD"]);
        // Without a fetch the old state is still what origin/HEAD points at.
        assert_eq!(read_record(&f.work, P).await.unwrap().status, "accepted");
        let r = read(&f, P).await.unwrap();
        assert_eq!(r.status, "superseded");
        assert_eq!(r.superseded_by.as_deref(), Some("kb/ADR-0040"));
    }

    #[tokio::test]
    async fn missing_file_is_not_found_and_superseded_carries_target() {
        let f = repo_with(
            "knowledge/adrs/0002-old.md",
            "---\nstatus: superseded\nsuperseded_by: kb/ADR-0016\n---\n",
        );
        assert!(matches!(
            read(&f, "knowledge/adrs/none.md").await,
            Err(RecordReadError::NotFound)
        ));
        assert_eq!(
            read(&f, "knowledge/adrs/0002-old.md")
                .await
                .unwrap()
                .superseded_by
                .as_deref(),
            Some("kb/ADR-0016")
        );
    }

    /// The scheduled check clones with `--filter=blob:none --no-checkout`, so a record's blob arrives only when it is read.
    /// If origin is unreachable then, existence must still come from the commit's tree: the file is there, so the read
    /// is a git error (reported unreadable, nothing posted), never NotFound (posted as "not found", which would unsatisfy
    /// an accepted decision because of a network blip).
    #[tokio::test]
    async fn a_partial_clone_that_cannot_reach_origin_is_a_git_error_not_not_found() {
        let f = repo_with(P, "---\nid: kb/ADR-0031\nstatus: proposed\n---\n");
        sh(&f.bare, &["config", "uploadpack.allowFilter", "true"]);
        let clone = f.root.path().join("household").join("kb");
        let url = format!("file://{}", f.bare.display());
        sh(
            f.root.path(),
            &[
                "clone",
                "-q",
                "--filter=blob:none",
                "--no-checkout",
                &url,
                clone.to_str().unwrap(),
            ],
        );
        // The clone really is partial: a server that ignored the filter would make this test pass vacuously.
        let promisor = std::process::Command::new("git")
            .arg("-C")
            .arg(&clone)
            .args(["config", "--get", "remote.origin.promisor"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&promisor.stdout).trim(), "true");
        // A record reaches origin after the clone; the fetch brings its commit and tree, not its blob.
        const Q: &str = "knowledge/adrs/0032-cache.md";
        std::fs::write(
            f.work.join(Q),
            "---\nid: kb/ADR-0032\nstatus: accepted\n---\n",
        )
        .unwrap();
        sh(&f.work, &["add", "."]);
        sh(&f.work, &["commit", "-q", "-m", "cache"]);
        sh(&f.work, &["push", "-q", "origin", "main"]);
        fetch(&clone).await.unwrap();
        let away = f.root.path().join("origin-away.git");
        std::fs::rename(&f.bare, &away).unwrap();
        let offline = read_record(&clone, Q).await;
        assert!(
            matches!(&offline, Err(RecordReadError::Git(m)) if m.contains("promisor remote")),
            "{offline:?}"
        );
        // A path absent from the tree is still NotFound offline: existence needs no blob.
        let absent = read_record(&clone, "knowledge/adrs/9999-none.md").await;
        assert!(
            matches!(absent, Err(RecordReadError::NotFound)),
            "{absent:?}"
        );
        std::fs::rename(&away, &f.bare).unwrap();
        let online = read_record(&clone, Q).await.unwrap();
        assert_eq!(
            (online.id.as_deref(), online.status.as_str()),
            (Some("kb/ADR-0032"), "accepted")
        );
    }

    /// A tree on the path that cannot be read (a damaged clone, or a treeless clone whose origin is unreachable) is a
    /// git error: only an absent file may be reported not found (kb/ADR-0004 R4). `rev-parse --verify -q` answered
    /// exit 1 for both, so a lost tree object posted "not found" and unsatisfied an accepted decision.
    #[tokio::test]
    async fn a_missing_tree_object_is_a_git_error_not_not_found() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        fetch(&f.work).await.unwrap();
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&f.work)
            .args(["rev-parse", "refs/remotes/origin/HEAD:knowledge/adrs"])
            .output()
            .unwrap();
        let tree = String::from_utf8(out.stdout).unwrap().trim().to_string();
        assert_eq!(tree.len(), 40, "{tree}");
        let loose = f
            .work
            .join(".git/objects")
            .join(&tree[..2])
            .join(&tree[2..]);
        assert!(loose.exists(), "the fixture's objects are loose");
        std::fs::remove_file(&loose).unwrap();
        let r = read_record(&f.work, P).await;
        assert!(matches!(r, Err(RecordReadError::Git(_))), "{r:?}");
        // An absent file next to it still needs that tree, so it cannot be told apart: a git error too.
        let r = read_record(&f.work, "knowledge/adrs/none.md").await;
        assert!(matches!(r, Err(RecordReadError::Git(_))), "{r:?}");
        // One outside the damaged tree is still read as not found.
        let r = read_record(&f.work, "none.md").await;
        assert!(matches!(r, Err(RecordReadError::NotFound)), "{r:?}");
    }

    /// A directory at the path is not the record: not found, not a tree listing parsed as front matter.
    #[tokio::test]
    async fn a_directory_at_the_path_is_not_found() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        let r = read(&f, "knowledge/adrs").await;
        assert!(matches!(r, Err(RecordReadError::NotFound)), "{r:?}");
    }

    /// Existence is an exact path, not a pattern: a path that only matches as a pathspec is not found.
    #[tokio::test]
    async fn the_existence_probe_takes_the_path_literally() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        for p in ["knowledge/adrs/0031-*.md", "knowledge/adrs/0031-queue.m?"] {
            let r = read(&f, p).await;
            assert!(matches!(r, Err(RecordReadError::NotFound)), "{p}: {r:?}");
        }
    }

    /// Git runs with literal pathspecs: a path spelling pathspec magic names a file of that name, so one that would
    /// match the record as a glob, or from the top, is not found (without it, `ls-tree` refused the magic and echoed
    /// the path in its error), and a file whose name really starts with `:(glob)` is read.
    #[tokio::test]
    async fn pathspec_magic_is_a_file_name() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        for p in [
            ":(glob)*.md",
            ":(glob)knowledge/adrs/*.md",
            ":(icase)KNOWLEDGE/adrs/0031-queue.md",
            ":/knowledge/adrs/0031-queue.md",
        ] {
            let r = read(&f, p).await;
            assert!(matches!(r, Err(RecordReadError::NotFound)), "{p}: {r:?}");
        }
        if cfg!(unix) {
            const Q: &str = ":(glob)q.md";
            std::fs::write(f.work.join(Q), "---\nstatus: proposed\n---\n").unwrap();
            sh(&f.work, &["add", "."]);
            sh(&f.work, &["commit", "-q", "-m", "q"]);
            sh(&f.work, &["push", "-q", "origin", "main"]);
            let r = read(&f, Q).await;
            assert!(matches!(&r, Ok(s) if s.status == "proposed"), "{r:?}");
        }
    }

    /// `ls-tree` prints the entry's name in normal form, so a path linked with `./`, `//` or `/./` (which the server
    /// accepted before it normalised paths) is the same record, not an absent one.
    #[tokio::test]
    async fn a_path_with_dot_or_empty_components_is_the_same_record() {
        let f = repo_with(P, "---\nid: kb/ADR-0031\nstatus: accepted\n---\n");
        for p in [
            "./knowledge/adrs/0031-queue.md",
            "knowledge//adrs/0031-queue.md",
            "knowledge/./adrs/0031-queue.md",
            ".//knowledge/adrs/./0031-queue.md",
        ] {
            let r = read(&f, p).await;
            assert!(
                matches!(&r, Ok(s) if s.status == "accepted" && s.id.as_deref() == Some("kb/ADR-0031")),
                "{p}: {r:?}"
            );
        }
        // Normalising does not make a directory, or the tree's root, a file.
        for p in ["./knowledge/adrs/", ".", "./"] {
            let r = read(&f, p).await;
            assert!(matches!(r, Err(RecordReadError::NotFound)), "{p}: {r:?}");
        }
    }

    #[tokio::test]
    async fn a_path_outside_the_tree_is_a_git_error_not_not_found() {
        let f = repo_with(P, "---\nstatus: proposed\n---\n");
        fetch(&f.work).await.unwrap();
        let r = read_record(&f.work, "../x").await;
        assert!(matches!(r, Err(RecordReadError::Git(_))), "{r:?}");
    }

    #[tokio::test]
    async fn fetch_refuses_a_missing_directory_and_a_directory_inside_a_clone() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        let missing = fetch(&f.root.path().join("absent")).await.unwrap_err();
        assert!(missing.to_string().contains("does not exist"), "{missing}");
        let inner = fetch(&f.work.join("knowledge")).await.unwrap_err();
        assert!(inner.to_string().contains("not the top"), "{inner}");
    }

    #[tokio::test]
    async fn fetch_follows_a_changed_default_branch() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        assert_eq!(read(&f, P).await.unwrap().status, "accepted");
        let other = f.root.path().join("other");
        sh(
            f.root.path(),
            &[
                "clone",
                "-q",
                f.bare.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        sh(&other, &["config", "user.email", "t@example.com"]);
        sh(&other, &["config", "user.name", "t"]);
        sh(&other, &["checkout", "-q", "-b", "trunk"]);
        std::fs::write(
            other.join(P),
            "---\nstatus: superseded\nsuperseded_by: kb/ADR-0040\n---\n",
        )
        .unwrap();
        sh(&other, &["commit", "-q", "-am", "supersede on trunk"]);
        sh(&other, &["push", "-q", "origin", "trunk"]);
        sh(&f.bare, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
        let r = read(&f, P).await.unwrap();
        assert_eq!(r.status, "superseded");
    }

    #[tokio::test]
    async fn unset_origin_head_gives_the_actionable_hint() {
        let f = repo_with(P, "---\nstatus: accepted\n---\n");
        sh(&f.work, &["remote", "set-head", "origin", "-d"]);
        let e = read_record(&f.work, P).await.unwrap_err().to_string();
        assert!(e.contains("remote set-head origin -a"), "{e}");
    }

    /// The CLI's token is for the planner only: git, and the ssh, credential helpers and lazy fetches it starts, never
    /// get it in their environment.
    #[test]
    fn git_never_inherits_the_token() {
        let cmd = command(Path::new("."), &["status"]);
        let token = cmd
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == "REEVE_TOKEN")
            .map(|(_, v)| v);
        assert_eq!(
            token,
            Some(None),
            "REEVE_TOKEN must be removed, not inherited"
        );
    }

    /// End to end through git: a Nygard file on the default branch reads as its status section says.
    #[tokio::test]
    async fn reads_a_nygard_record_from_the_default_branch() {
        let f = repo_with(
            P,
            "# 31. Queue\n\n## Status\n\nAccepted.\n\n## Context\n\nProposed nothing.\n",
        );
        let r = read(&f, P).await.unwrap();
        assert_eq!(
            (r.status.as_str(), r.id, r.has_front_matter),
            ("accepted", None, false)
        );
        assert_eq!(r.file_numbers, vec!["31", "31"]);
    }

    #[test]
    fn front_matter_edge_cases() {
        let ok = parse_front_matter("\u{feff}---\nstatus: accepted\n---\nbody", "p").unwrap();
        assert_eq!(ok.status, "accepted");
        assert_eq!(ok.id, None);
        let crlf = parse_front_matter(
            "---\r\nstatus: superseded\r\nsuperseded_by: kb/ADR-9\r\n---\r\n",
            "p",
        )
        .unwrap();
        assert_eq!(
            crlf,
            FrontMatter {
                id: None,
                status: "superseded".into(),
                superseded_by: Some("kb/ADR-9".into()),
                reversibility: None,
                has_front_matter: true,
                file_numbers: Vec::new()
            }
        );
        assert!(matches!(
            parse_front_matter("---\nstatus: accepted\n# no closing fence\n", "p"),
            Err(RecordReadError::FrontMatter(_))
        ));
        assert!(parse_front_matter("# no front matter\n", "p").is_err());
    }

    /// The status `content` (no front matter) reads as, or None when the file has no readable `## Status` section.
    fn nygard(content: &str) -> Option<String> {
        parse_record(content, "p").ok().map(|f| f.status)
    }

    /// GRA-578 criterion 1 and 2: the first word of the first paragraph under `## Status` is the status,
    /// case-insensitively, ignoring trailing punctuation. Catches a reader that still demands front matter.
    #[test]
    fn nygard_status_is_the_first_word_of_the_status_paragraph() {
        let doc = |p: &str| {
            format!("# ADR 1: Queue\n\n## Status\n\n{p}\n\n## Context\n\nAccepted nonsense.\n")
        };
        for (para, want) in [
            (
                "Proposed. To be decided by the scraper owner (Emil Aronsson).",
                "proposed",
            ),
            ("Accepted.", "accepted"),
            ("ACCEPTED!", "accepted"),
            ("Accepted, on 2026-12-01", "accepted"),
            ("Superseded by ADR 7", "superseded"),
            ("Deprecated", "deprecated"),
            ("Rejected;", "rejected"),
        ] {
            assert_eq!(nygard(&doc(para)).as_deref(), Some(want), "{para}");
        }
        let f = parse_record(&doc("Accepted."), "p").unwrap();
        assert!(!f.has_front_matter);
        assert_eq!(f.id, None);
    }

    /// Criterion 2: anything else is `unknown`, never `accepted`. Catches a lenient match (substring, prefix, a later
    /// word, a link) that would satisfy a required decision wrongly.
    #[test]
    fn nygard_status_that_is_not_one_of_the_five_is_unknown() {
        let doc = |p: &str| format!("## Status\n\n{p}\n");
        for para in [
            "Not accepted",
            "Maybe accepted",
            "Accepted-ish",
            "Acceptedly",
            "Approved",
            "Accepted?",
            "Accepted(?)",
            "[Accepted](https://example.com)",
            "`Accepted`",
            "<!-- Accepted -->",
            "TBD",
        ] {
            assert_eq!(nygard(&doc(para)).as_deref(), Some("unknown"), "{para}");
        }
    }

    /// An empty section (end of file, a blank line only, or straight into the next heading) has no paragraph: unknown.
    #[test]
    fn an_empty_status_section_is_unknown() {
        for d in [
            "## Status\n",
            "## Status\n\n\n",
            "## Status\n## Context\nAccepted\n",
            "## Status\n\n## Context\n\nAccepted\n",
        ] {
            assert_eq!(nygard(d).as_deref(), Some("unknown"), "{d:?}");
        }
    }

    /// B1: the last line of the section that opens with a status word wins (Lorekeeper's `baseStatus`), because the
    /// team appends a line for each change. Catches a first-word reader that keeps a superseded record accepted.
    #[test]
    fn the_last_status_line_counts() {
        let d = "## Status\n\nAccepted 2024-03-01\nSuperseded 2026-12-01 by ADR-0009\n";
        assert_eq!(nygard(d).as_deref(), Some("superseded"));
        assert_eq!(
            nygard("## Status\n\nProposed.\n\nAccepted.\n").as_deref(),
            Some("accepted")
        );
        assert_eq!(
            nygard("## Status\nProposed\nAccepted\n").as_deref(),
            Some("accepted")
        );
        assert_eq!(
            nygard("## Status\n\nAccepted\n\nNotes: nothing\n").as_deref(),
            Some("accepted")
        );
        // Prose lines between are not status lines; a sub-heading stays in the section, as in Lorekeeper.
        let h = "## Status\n\nAccepted.\n\n### History\n\nSuperseded.\n\n## Context\n\nRejected.\n";
        assert_eq!(nygard(h).as_deref(), Some("superseded"));
    }

    /// F1: the record reads accepted only when the plain reading (Lorekeeper's: the last line of the section that opens
    /// with a status word, nothing skipped) agrees. Each row hides a later status line from the careful reading by a
    /// markdown construct; the plain reading still sees it, so the record is never accepted on an earlier line.
    #[test]
    fn a_hidden_later_status_line_never_leaves_an_earlier_accepted() {
        let mut bad = Vec::new();
        for (d, want) in [
            // A setext underline makes the whole paragraph a heading, so the section has no status line at all.
            (
                "## Status\n\nAccepted\nSuperseded 2026-12-01 by ADR-0009\n---\n",
                "unknown",
            ),
            (
                "## Status\n\nAccepted\n\nSuperseded 2026-12-01 by ADR-0009\n---\n",
                "superseded",
            ),
            (
                "## Status\n\nAccepted\n\nSee <table>x\nSuperseded 2026-12-01 by ADR-0009\n",
                "superseded",
            ),
            (
                "## Status\n\nAccepted\n\nUses `<!--` here\nSuperseded 2026-12-01 by ADR-0009\n",
                "superseded",
            ),
            (
                "## Status\n\nAccepted\n\ntext\n    Superseded 2026-12-01 by ADR-0009\n",
                "superseded",
            ),
            (
                "## Status\n\nAccepted\n\n<details>\n\nSuperseded 2026-12-01 by ADR-0009\n\n</details>\n",
                "superseded",
            ),
            ("## Status\n\nProposed\n**Accepted**\n", "proposed"),
        ] {
            let got = parse_record(d, "p").unwrap().status;
            if got != want {
                bad.push(format!("{d:?}: {got}, want {want}"));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
        let f = parse_record(
            "## Status\n\nAccepted\n\nSuperseded by ADR-0009\n---\n",
            "p",
        )
        .unwrap();
        assert_eq!(f.superseded_by.as_deref(), Some("ADR-0009"));
        // Both readings agree on a plain accepted record.
        assert_eq!(
            nygard("## Status\n\nAccepted.\n").as_deref(),
            Some("accepted")
        );
    }

    /// F2: a status line starts with a capital, so hard-wrapped prose ("... who has not yet\naccepted the design.")
    /// does not count. Reeve is stricter than Lorekeeper here.
    #[test]
    fn a_lower_case_line_is_not_a_status_line() {
        let d =
            "## Status\n\nProposed. Waiting for the owner, who has not yet\naccepted the design.\n";
        assert_eq!(nygard(d).as_deref(), Some("proposed"));
        assert_eq!(
            nygard("## Status\n\naccepted\n").as_deref(),
            Some("unknown")
        );
        assert_eq!(
            nygard("## Status\n\nACCEPTED\n").as_deref(),
            Some("accepted")
        );
    }

    /// N1: a comment before the front matter does not make the file a legacy record.
    #[test]
    fn a_comment_before_front_matter_does_not_hide_it() {
        let d = "<!-- generated -->\n---\nstatus: proposed\n---\n## Status\n\nAccepted.\n";
        assert!(matches!(
            parse_record(d, "p"),
            Err(RecordReadError::FrontMatter(_))
        ));
    }

    /// N4: "Superseded ... by <id>" names the successor.
    #[test]
    fn a_superseded_line_names_its_successor() {
        let by = |d: &str| parse_record(d, "p").unwrap().superseded_by;
        assert_eq!(
            by("## Status\n\nAccepted\nSuperseded 2026-12-01 by ADR-0009\n").as_deref(),
            Some("ADR-0009")
        );
        assert_eq!(
            by("## Status\n\nSuperseded by [ADR-0009](0009.md).\n").as_deref(),
            Some("ADR-0009")
        );
        assert_eq!(
            by("## Status\n\nSuperseded by ADR 9\n").as_deref(),
            Some("ADR 9")
        );
        assert_eq!(by("## Status\n\nSuperseded by the new design\n"), None);
        assert_eq!(by("## Status\n\nSuperseded\n"), None);
        assert_eq!(by("## Status\n\nSuperseded by ADR-0009\nAccepted\n"), None);
    }

    /// S1: comments and raw HTML blocks are not read, for headings or for status lines.
    #[test]
    fn comments_and_html_blocks_are_not_read() {
        for d in [
            "## Status\n\nProposed.\n\n<!--\nAccepted.\n-->\n",
            "## Status\n\nProposed.\n<!-- Accepted. -->\n",
            "## Status\n\nProposed. <!-- Accepted --> more\n",
            "## Status\n\nProposed.\n\n<details>\n<summary>old</summary>\n\nAccepted.\n\n</details>\n",
            "## Status\n\nProposed.\n\n<pre>\nAccepted.\n</pre>\n",
            "## Status\n\nProposed.\n\n<DETAILS><div>\nAccepted.\n</div></DETAILS>\n",
        ] {
            assert_eq!(nygard(d).as_deref(), Some("proposed"), "{d:?}");
        }
        for d in [
            "<!--\n## Status\n\nAccepted.\n-->\n",
            "<details>\n\n## Status\n\nAccepted.\n\n</details>\n",
        ] {
            assert_eq!(nygard(d), None, "{d:?}");
        }
        // Text after a closed comment and after a closed block is read again.
        assert_eq!(
            nygard("## Status\n\n<!-- x -->\nAccepted.\n").as_deref(),
            Some("accepted")
        );
        assert_eq!(
            nygard("## Status\n\n<details>\nx\n</details>\n\nAccepted.\n").as_deref(),
            Some("accepted")
        );
    }

    /// S2: indented code (four spaces or a tab) is not a status line.
    #[test]
    fn indented_code_is_not_read() {
        assert_eq!(
            nygard("## Status\n\nProposed.\n\n    Accepted.\n").as_deref(),
            Some("proposed")
        );
        assert_eq!(
            nygard("## Status\n\nProposed.\n\n\tAccepted.\n").as_deref(),
            Some("proposed")
        );
        assert_eq!(
            nygard("## Status\n\nProposed.\n\n   Accepted.\n").as_deref(),
            Some("accepted")
        );
    }

    /// S3: a file whose first non-blank line opens front matter (`---`, or `+++` for TOML) is never read as a legacy
    /// record, even when that front matter is broken or unsupported.
    #[test]
    fn a_file_that_opens_with_front_matter_never_falls_back_to_the_body() {
        let ok = parse_record(
            "\n\n---\nstatus: proposed\n---\n## Status\n\nAccepted.\n",
            "p",
        )
        .unwrap();
        assert_eq!(ok.status, "proposed");
        for d in [
            "+++\nstatus = \"proposed\"\n+++\n## Status\n\nAccepted.\n",
            "\n+++\n+++\n## Status\n\nAccepted.\n",
            "\n---\nstatus: [\n---\n## Status\n\nAccepted.\n",
            "\u{feff}\n---\nid: a\n---\n## Status\n\nAccepted.\n",
        ] {
            assert!(
                matches!(parse_record(d, "p"), Err(RecordReadError::FrontMatter(_))),
                "{d:?}"
            );
        }
    }

    /// S4: a legacy record carries the numbers of its file name and its H1, for the id comparison.
    #[test]
    fn a_legacy_record_carries_the_numbers_of_its_name_and_title() {
        let nums = |d: &str, p: &str| parse_record(d, p).unwrap().file_numbers;
        let d = "# ADR-0004: Queue\n\n## Status\n\nAccepted\n";
        assert_eq!(nums(d, "docs/adr/0004-queue.md"), vec!["4", "4"]);
        assert_eq!(
            nums("# 7. Queue\n## Status\nAccepted\n", "docs/7-q.md"),
            vec!["7", "7"]
        );
        assert_eq!(
            nums("# ADR 12 - Queue\n## Status\nAccepted\n", "queue.md"),
            vec!["12"]
        );
        assert_eq!(
            nums("# 2026 plan\n## Status\nAccepted\n", "queue.md"),
            Vec::<String>::new()
        );
        assert_eq!(
            nums("# Queue\n## Status\nAccepted\n", "0000-q.md"),
            vec!["0"]
        );
        assert!(
            parse_record("---\nstatus: accepted\n---\n", "0004-q.md")
                .unwrap()
                .file_numbers
                .is_empty()
        );
        assert_eq!(id_number("kb/ADR-0004").as_deref(), Some("4"));
        assert_eq!(id_number("ADR 4").as_deref(), Some("4"));
        assert_eq!(id_number("gss"), None);
    }

    /// Codex r119 #1: a multi-byte character right before the number (`ADR–12`, an en dash) is read, not sliced
    /// inside. Catches a scan that steps one byte past a non-digit and panics, aborting the whole scheduled run.
    #[test]
    fn an_id_with_a_multibyte_character_before_its_number_is_read() {
        assert_eq!(id_number("ADR\u{2013}12").as_deref(), Some("12"));
        assert_eq!(id_number("ADR\u{2013}0012\u{2013}x").as_deref(), Some("12"));
        assert_eq!(id_number("\u{e9}7").as_deref(), Some("7"));
        assert_eq!(id_number("ADR\u{2013}"), None);
        assert_eq!(id_number("\u{663}"), None);
    }

    /// Codex r119 #2: the plain reading trims as JavaScript's `String.prototype.trim()` does (Lorekeeper's
    /// `baseStatus`): WhiteSpace (tab, VT, FF, U+FEFF and the Zs category) and LineTerminator (LF, CR, U+2028,
    /// U+2029). Catches Rust's `trim()`, which keeps U+FEFF (so a BOM-led `Superseded` line is missed and an earlier
    /// `Accepted` stands) and strips U+0085, which JavaScript keeps.
    #[test]
    fn the_plain_reading_trims_as_javascript_does() {
        let doc = |ws: &str| format!("## Status\n\nAccepted\n{ws}Superseded by ADR-0009{ws}\n");
        let trimmed = [
            "\t", "\u{b}", "\u{c}", " ", "\u{a0}", "\u{1680}", "\u{2000}", "\u{2005}", "\u{200a}",
            "\u{202f}", "\u{205f}", "\u{3000}", "\u{feff}", "\u{2028}", "\u{2029}", "\r",
        ];
        for ws in trimmed {
            assert_eq!(
                plain_status(&doc(ws)),
                Some(("superseded".into(), Some("ADR-0009".into()))),
                "{ws:?} is trimmed by JavaScript"
            );
        }
        for ws in ["\u{85}", "\u{180e}", "\u{200b}"] {
            assert_eq!(
                plain_status(&doc(ws)),
                Some(("accepted".into(), None)),
                "{ws:?} is not trimmed by JavaScript"
            );
        }
        // The parity fixture through the whole reading: the careful reading skips the BOM-led line, the plain one sees
        // it, so the record is superseded, as Lorekeeper reads it.
        let f = parse_record(
            "## Status\n\nAccepted\n\u{feff}Superseded by ADR-0009\n",
            "p",
        )
        .unwrap();
        assert_eq!(
            (f.status.as_str(), f.superseded_by.as_deref()),
            ("superseded", Some("ADR-0009"))
        );
    }

    /// Codex r119 #3: a CommonMark type-1 HTML block (`<script>`, `<pre>`, `<style>`, `<textarea>`, any case, with or
    /// without attributes) runs to the line holding any of their end tags, and nothing in it is a status line. Catches
    /// a reader that knows only some block tags and reads `Accepted` inside a `<textarea>`.
    #[test]
    fn a_type_one_html_block_is_not_read() {
        for d in [
            "## Status\n\nProposed\n\n<textarea>\nAccepted\n</textarea>\n",
            "## Status\n\nProposed\n<TEXTAREA rows=3>\nAccepted\n</TextArea>\n",
            "## Status\n\nProposed\n\n<textarea\nAccepted\n</textarea>\n",
            "## Status\n\nProposed\n\n<script type=\"x\">\nAccepted\n\nAccepted\n</script>\n",
            "## Status\n\nProposed\n\n<style>\n<!--\nAccepted\n</style>\n",
            "## Status\n\nProposed\n\n<pre>\n\nAccepted\n</pre>\n",
            "## Status\n\nProposed\n\n  <textarea>\nAccepted\n</style> ends it too\n",
        ] {
            assert_eq!(nygard(d).as_deref(), Some("proposed"), "{d:?}");
        }
        // The block ends on the line with the end tag, so the next line is read again; `<textareas>` opens nothing.
        assert_eq!(
            nygard("## Status\n\n<textarea>x</textarea>\nAccepted\n").as_deref(),
            Some("accepted")
        );
        assert_eq!(
            nygard("## Status\n\n<textarea>\nx\n</textarea>\n\nAccepted\n").as_deref(),
            Some("accepted")
        );
        assert_eq!(
            nygard("## Status\n\n<textareas>\n\nAccepted\n").as_deref(),
            Some("accepted")
        );
    }

    /// Codex r119 round 2: HTML state carries on past a raw block's closing tag (a comment or `<details>` opened on that
    /// line hides what follows), and a raw block inside a list item or quote hides its lines too. Catches a line scanner
    /// that drops the rest of the closing line and sees no raw block behind a container marker.
    #[test]
    fn html_after_a_raw_block_and_raw_blocks_in_containers_hide_status_lines() {
        let mut bad = Vec::new();
        for s in [
            "<pre>example</pre> <!-- previous status\nAccepted\n-->",
            "<pre>example</pre><details>\nAccepted\n</details>",
            "<pre>example</pre><details>\n\nAccepted\n",
            "- <textarea>\n  Accepted\n  </textarea>",
            "> <textarea>\n> Accepted\n> </textarea>",
            "1. <pre>\n   Accepted\n   </pre>",
            "<pre>\n<textarea>\n</textarea>\nAccepted\n</pre>",
            "- Superseded by ADR-0009",
            "Proposed <!-- old\nAccepted\n-->",
        ] {
            let d = format!("## Status\n\nProposed\n\n{s}\n");
            let got = nygard(&d);
            if got.as_deref() != Some("proposed") {
                bad.push(format!("{s:?}: {got:?}"));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
        // `<!--` inside `<script>` is script text, not a comment: the line after the script is read.
        assert_eq!(
            nygard("## Status\n\nProposed\n\n<script>\n<!--\n</script>\n\nAccepted\n").as_deref(),
            Some("accepted")
        );
    }

    /// Codex r119 round 3: three ways the parser-based reading accepted a record that is not accepted. A line break
    /// inside an image or link does not start a status line; tag-shaped text in a quoted attribute is not a tag; an
    /// inline comment adds no text, so it neither breaks a status word nor a title number. And a later status line that
    /// only the HTML tracker hides still keeps an earlier `Accepted` from standing.
    #[test]
    fn inline_constructs_and_html_attributes_never_produce_a_false_accepted() {
        let read = |d: &str| {
            let f = parse_record(d, "0031-q.md").unwrap();
            (f.status, f.superseded_by)
        };
        let sup = ("superseded".to_string(), Some("ADR-0009".to_string()));
        let mut bad = Vec::new();
        for (d, want) in [
            (
                "## Status\n\nProposed\n\n![old diagram\n    Accepted\n](old.png)\n",
                ("proposed".to_string(), None),
            ),
            (
                "## Status\n\nProposed\n\n[see\nAccepted\n](x.md)\n",
                ("proposed".to_string(), None),
            ),
            (
                "## Status\n\nAccepted\n\n<pre title=\"<div>\">x</pre>\n\n**Superseded** by ADR-0009\n",
                sup.clone(),
            ),
            (
                "## Status\n\nAccepted\n\n**Superseded<!-- date -->** by ADR-0009\n",
                sup.clone(),
            ),
            (
                "## Status\n\nAccepted\n\n<div>\n\n**Superseded** by ADR-0009\n",
                sup.clone(),
            ),
            (
                "## Status\n\nAccepted\n\n<div title=\"x\n\n**Superseded** by ADR-0009\n",
                sup.clone(),
            ),
        ] {
            let got = read(d);
            if got != want {
                bad.push(format!("{d:?}: {got:?}, want {want:?}"));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
        let nums = parse_record(
            "# <!-- generated --> 32. Queue\n\n## Status\n\nAccepted\n",
            "0031-q.md",
        )
        .unwrap()
        .file_numbers;
        assert_eq!(nums, vec!["31", "32"]);
    }

    /// Codex r119 round 4 #1: raw HTML with multi-byte text (in an attribute, a comment, a tag name, after `<`) is read,
    /// never sliced inside a character. Catches a byte scan that steps into the middle of `é` and panics, which would
    /// abort the scheduled check before it posts anything.
    #[test]
    fn multibyte_html_never_panics() {
        let d = "## Status\n\nAccepted\n\n<pre title=\"caf\u{e9}\">x</pre>\n\n**Superseded** by ADR-0009\n";
        let f = parse_record(d, "p").unwrap();
        assert_eq!(
            (f.status.as_str(), f.superseded_by.as_deref()),
            ("superseded", Some("ADR-0009"))
        );
        let fragments = [
            "<pre title=\"\u{e9}<div>\">x</pre>",
            "<div title='\u{2013}\u{1f600}'>",
            "<\u{e9}>",
            "</\u{e9}",
            "<!-- \u{e9}\u{2013} -->",
            "<script>\u{e9}</scr\u{e9}ipt>",
            "<textarea>\u{1f600}\n</textarea>",
            "<details \u{e9}=\u{e9}>",
            "\u{e9}<",
            "<p\u{e9}",
        ];
        let wides = ["\u{e9}", "\u{2013}", "\u{1f600}", "\u{feff}", "a\u{300}"];
        for frag in fragments {
            for w in wides {
                for d in [
                    format!("## Status\n\nProposed\n\n{frag}{w}\n\nAccepted\n"),
                    format!("## Status\n\nProposed {w}{frag}{w} x\n"),
                    format!("# {w}{frag} 3. T\n\n## Status\n\n{w}{frag}\n"),
                    format!("## Status\n\n- {frag}\n  {w}\n\n[{w}{frag}\n{w}](x)\n"),
                    format!(
                        "# ADR{w}3{w}: T\n\n## Status\n\nAccepted{w}\nSuperseded{w} by {w}ADR{w}9 by [{w}\n{w}Rejected by ADR {w}\n"
                    ),
                    format!("{w}## Status\n\n{w}Proposed\n\u{feff}{w}Superseded by\n"),
                ] {
                    let _ = parse_record(&d, "0003-t.md");
                }
            }
        }
    }

    /// Codex r119 round 4 #2: an `Accepted` stands only when the reading with nothing hidden also ends on accepted; when
    /// that reading has no status line at all, the record is unknown. And a link opened in hidden HTML still keeps its
    /// text from reading as a status line once the HTML closes.
    #[test]
    fn an_unconfirmed_accepted_is_unknown() {
        let d =
            "## Status\n\n<details>\nAccepted\n\n[old</details>Accepted only in draft](old.md)\n";
        assert_eq!(nygard(d).as_deref(), Some("unknown"));
        let d =
            "## Status\n\n<details>\n\nAccepted\n\n[old</details>Accepted only in draft](old.md)\n";
        assert_eq!(nygard(d).as_deref(), Some("unknown"));
    }

    /// N3: neither front matter nor a Status section is its own reading, not "unparsable front matter".
    #[test]
    fn a_file_with_neither_front_matter_nor_a_status_section_says_so() {
        for d in ["", "# T\n\nbody\n", "# T\n\n### Status\n\nAccepted.\n"] {
            assert!(
                matches!(parse_record(d, "p"), Err(RecordReadError::NoStatus(_))),
                "{d:?}"
            );
        }
    }

    /// N1 and N2: a setext underline ends the section (and the paragraph it underlines is the heading, not status lines); a
    /// backtick fence's info string cannot hold a backtick, so such a line is text; a thematic break is not setext.
    #[test]
    fn setext_headings_and_odd_fences() {
        assert_eq!(
            nygard("## Status\n\nProposed.\n\nAccepted\n---\n").as_deref(),
            Some("proposed")
        );
        assert_eq!(
            nygard("## Status\n\nProposed.\n\nContext\n=======\nAccepted\n").as_deref(),
            Some("proposed")
        );
        assert_eq!(
            nygard("## Status\n\nAccepted.\n\n---\n\nSuperseded\n").as_deref(),
            Some("superseded")
        );
        assert_eq!(
            nygard("``` `x`\n## Status\n\nProposed.\n").as_deref(),
            Some("proposed")
        );
        // Lorekeeper's plain reading takes that line for a fence, so the record is not accepted.
        assert_eq!(
            nygard("``` `x`\n## Status\n\nAccepted.\n").as_deref(),
            Some("unknown")
        );
        assert_eq!(nygard("~~~ `x`\n## Status\n\nAccepted.\n"), None);
    }

    /// Hostile headings: a `## Status` inside a fence is example text; `### Status` is another level; `## Status: x`
    /// and `## Status of x` are other headings; an indented four spaces is code. A file with none of them has no
    /// status section at all, which stays an unreadable record (as before), not an unknown status.
    #[test]
    fn only_a_real_level_two_status_heading_counts() {
        for d in [
            "# T\n\n```\n## Status\n\nAccepted.\n```\n",
            "# T\n\n~~~md\n## Status\n\nAccepted.\n~~~\n",
            "# T\n\n### Status\n\nAccepted.\n",
            "# T\n\n# Status\n\nAccepted.\n",
            "# T\n\n## Status: accepted\n\nAccepted.\n",
            "# T\n\n## Statuses\n\nAccepted.\n",
            "# T\n\n    ## Status\n\nAccepted.\n",
        ] {
            assert_eq!(nygard(d), None, "{d:?}");
        }
    }

    /// A fence that opens before the real heading and closes after it must not hide it, and a real heading after a
    /// closed fence must still be found.
    #[test]
    fn a_status_heading_after_a_closed_fence_is_found() {
        let d = "```\n## Status\n\nAccepted.\n```\n\n## Status\n\nProposed.\n";
        assert_eq!(nygard(d).as_deref(), Some("proposed"));
        // An unclosed fence swallows the rest of the file, as markdown renders it.
        assert_eq!(nygard("```\n## Status\n\nAccepted.\n"), None);
        // A longer closing fence closes; a shorter or different one does not.
        assert_eq!(nygard("````\n```\n## Status\n\nAccepted.\n````\n"), None);
    }

    /// Heading forms the careful reading accepts (lower case, up to three leading spaces, closing hashes) read a
    /// non-accepted status as written, but never `accepted`: Lorekeeper's plain reading wants `## Status` exactly, so
    /// the two disagree and the record reads unknown. CRLF, a byte-order mark and a three-space status line agree.
    #[test]
    fn heading_and_line_ending_variants_are_read() {
        for d in [
            "## Status\r\n\r\nAccepted.\r\n\r\n## Context\r\n",
            "\u{feff}# T\n\n## Status\n\nAccepted.\n",
            "## Status\n\n   Accepted.\n",
        ] {
            assert_eq!(nygard(d).as_deref(), Some("accepted"), "{d:?}");
        }
        for h in ["## status", "   ## Status  ", "## Status ##"] {
            assert_eq!(
                nygard(&format!("{h}\n\nProposed.\n")).as_deref(),
                Some("proposed"),
                "{h:?}"
            );
            assert_eq!(
                nygard(&format!("{h}\n\nAccepted.\n")).as_deref(),
                Some("unknown"),
                "{h:?}"
            );
        }
    }

    /// Emphasis around the word is formatting for a non-accepted status, and `**Not accepted**` is not a status line.
    /// An emphasised `Accepted` is not seen by Lorekeeper's plain reading, so it never reads accepted.
    #[test]
    fn emphasis_around_the_status_word_is_ignored() {
        assert_eq!(
            nygard("## Status\n\n**Proposed**\n").as_deref(),
            Some("proposed")
        );
        assert_eq!(
            nygard("## Status\n\n_Rejected_.\n").as_deref(),
            Some("rejected")
        );
        assert_eq!(
            nygard("## Status\n\n**Accepted**\n").as_deref(),
            Some("unknown")
        );
        assert_eq!(
            nygard("## Status\n\n_Accepted_.\n").as_deref(),
            Some("unknown")
        );
        assert_eq!(
            nygard("## Status\n\n**Not accepted**\n").as_deref(),
            Some("unknown")
        );
    }

    /// Criterion 3: front matter, when present, wins, including when it is broken or the body has a status section.
    /// Catches a fallback that reads the body when front matter has no status.
    #[test]
    fn front_matter_wins_over_a_status_section() {
        let f = parse_record(
            "---\nid: a\nstatus: proposed\n---\n## Status\n\nAccepted.\n",
            "p",
        )
        .unwrap();
        assert_eq!(f.status, "proposed");
        assert!(f.has_front_matter);
        // With a byte-order mark the file still opens with front matter. Catches a BOM that hides it.
        let bom = parse_record(
            "\u{feff}---\nid: a\nstatus: proposed\n---\n## Status\n\nAccepted.\n",
            "p",
        )
        .unwrap();
        assert_eq!(
            (bom.status.as_str(), bom.has_front_matter),
            ("proposed", true)
        );
        for broken in [
            "---\nid: a\n---\n## Status\n\nAccepted.\n",
            "---\nstatus: accepted\n## Status\n\nAccepted.\n",
        ] {
            assert!(
                matches!(
                    parse_record(broken, "p"),
                    Err(RecordReadError::FrontMatter(_))
                ),
                "{broken:?}"
            );
        }
    }

    /// A very long file (a megabyte of text before and after, thousands of fences) is read in one linear pass.
    #[test]
    fn a_very_long_file_is_read() {
        let filler = "lorem ipsum dolor sit amet\n".repeat(40_000);
        let d = format!("# T\n{filler}\n## Status\n\nAccepted.\n\n{filler}");
        assert_eq!(nygard(&d).as_deref(), Some("accepted"));
        let fences = "```\n".repeat(50_000);
        assert_eq!(nygard(&fences), None);
        let long_line = format!("## Status\n\n{}\n", "x".repeat(2_000_000));
        assert_eq!(nygard(&long_line).as_deref(), Some("unknown"));
    }
}
