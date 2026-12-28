//! Every renderer has a hostile test. A function in `render.rs`, `relations.rs`, `promise.rs`, `urgency.rs` or
//! `activity.rs` that is `pub` or `pub(crate)` and returns text (`String`, `Option<String>` or `Vec<String>`) must be
//! called, handed over as the last argument, or mapped over (`.map(row)`) inside a call to `assert_one_line` or `assert_no_stored_text` (which
//! make every string of the input hostile), or be on `EXEMPT` with the reason it needs none.
//!
//! Its reach is those five files. A command's human output reaches the terminal only through `terminal::out` / `err`,
//! which escape the characters that drive a terminal (clippy refuses any other writer, `clippy.toml`; the TUI draws
//! through its own backend). A forged line break in a one-line value elsewhere is caught only by the hostile tests
//! someone wrote. The match is by name, not Rust's resolution: a call to another function of the same name counts.
#[path = "rust_source/mod.rs"]
mod rust_source;
use rust_source::{Tok, rust_files, tokens};
use std::collections::BTreeSet;
use std::path::Path;

/// The files whose renderers are checked.
const RENDERERS: [&str; 5] = [
    "render.rs",
    "relations.rs",
    "promise.rs",
    "urgency.rs",
    "activity.rs",
];

/// The hostile helper's two checks.
const HOSTILE: [&str; 2] = ["assert_one_line", "assert_no_stored_text"];

/// Text-returning functions that need no hostile test, each with the reason.
const EXEMPT: &[(&str, &str)] = &[
    ("day_label", "formats a date only"),
    ("date_label", "formats a date only"),
    ("state_words", "formats an enum and a number only"),
    ("promises_heading", "formats dates only"),
    ("marks", "formats a number only"),
    ("age", "formats the server's day count only"),
    (
        "stale_hint",
        "formats a key (parsed, letters, a dash and digits) and fixed words only",
    ),
    ("warnings", "formats enums only"),
    (
        "not_a_blocker",
        "formats enums and keys only (a key is grammar the client checked); it is given no stored text",
    ),
    (
        "with_urgency",
        "joins text its callers already rendered; their hostile tests cover what it prints",
    ),
    (
        "continued",
        "lays out one long text given as a string, not a DTO; `continued_lays_long_text_out_under_its_header` \
         pins it, and its renderers' hostile tests and `a_servers_error_message_continues_indented` cover its callers",
    ),
    (
        "import_report",
        "its Report is the CLI's own type, not a DTO the hostile helper can deserialise; \
         its test `a_jira_value_cannot_start_a_row_of_its_own` in commands/import.rs is hand-rolled",
    ),
];

fn ident(t: Option<&Tok>, w: &str) -> bool {
    matches!(t, Some(Tok::Ident(x)) if x == w)
}

fn punct(t: Option<&Tok>, c: char) -> bool {
    t == Some(&Tok::Punct(c))
}

/// The index just past the group that opens at `i` (`(`, `[`, `{` or `<`), counting only its own kind of bracket.
/// For `<`, a `->` inside is not a closing `>`.
fn past_group(t: &[Tok], i: usize) -> usize {
    let (open, close) = match &t[i] {
        Tok::Punct('(') => ('(', ')'),
        Tok::Punct('[') => ('[', ']'),
        Tok::Punct('{') => ('{', '}'),
        _ => ('<', '>'),
    };
    let mut depth = 0;
    let mut j = i;
    while j < t.len() {
        if t[j] == Tok::Punct(open) {
            depth += 1;
        } else if t[j] == Tok::Punct(close) && !(close == '>' && j > 0 && punct(t.get(j - 1), '-'))
        {
            depth -= 1;
            if depth == 0 {
                return j + 1;
            }
        }
        j += 1;
    }
    j
}

/// Each `pub` or `pub(crate)` function in `src` with its return type, spelled from its tokens (`String`,
/// `Option<String>`, `&str`: a lifetime leaves no token).
fn public_fns(src: &str) -> Vec<(String, String)> {
    let t = tokens(src);
    let mut found = vec![];
    for i in 0..t.len() {
        if !ident(t.get(i), "pub") {
            continue;
        }
        let mut j = i + 1;
        if punct(t.get(j), '(') {
            j = past_group(&t, j);
        }
        if !ident(t.get(j), "fn") {
            continue;
        }
        let Some(Tok::Ident(name)) = t.get(j + 1) else {
            continue;
        };
        let mut k = j + 2;
        if punct(t.get(k), '<') {
            k = past_group(&t, k);
        }
        if !punct(t.get(k), '(') {
            continue;
        }
        k = past_group(&t, k);
        let mut ret = String::new();
        if punct(t.get(k), '-') && punct(t.get(k + 1), '>') {
            k += 2;
            while k < t.len() && !punct(t.get(k), '{') && !ident(t.get(k), "where") {
                match &t[k] {
                    Tok::Ident(w) => ret.push_str(w),
                    Tok::Punct(c) => ret.push(*c),
                }
                k += 1;
            }
        }
        found.push((name.clone(), ret));
    }
    found
}

/// The last name of `t` when it is a bare path (`story_row`, `crate::render::story_row`), else none.
fn bare_path(t: &[Tok]) -> Option<&String> {
    let names = t
        .iter()
        .all(|x| matches!(x, Tok::Ident(_)) || *x == Tok::Punct(':'));
    match t.last() {
        Some(Tok::Ident(w)) if names => Some(w),
        _ => None,
    }
}

/// Every renderer a call to one of `HOSTILE` calls (`|s| story_row(s)`), hands over as its last argument
/// (`assert_one_line(&s, &p, story_row)`) or maps over (`.map(row)`). A name the test only mentions earns nothing.
fn named_in_hostile_tests(src: &str) -> BTreeSet<String> {
    let t = tokens(src);
    let mut named = BTreeSet::new();
    for i in 0..t.len() {
        let called = matches!(&t[i], Tok::Ident(w) if HOSTILE.contains(&w.as_str()))
            && punct(t.get(i + 1), '(')
            && !(i > 0 && ident(t.get(i - 1), "fn"));
        if !called {
            continue;
        }
        let args = &t[i + 2..past_group(&t, i + 1) - 1];
        let (mut depth, mut last) = (0, 0);
        for (j, x) in args.iter().enumerate() {
            match x {
                Tok::Punct('(' | '[' | '{') => depth += 1,
                Tok::Punct(')' | ']' | '}') => depth -= 1,
                Tok::Punct(',') if depth == 0 && j + 1 < args.len() => last = j + 1,
                Tok::Ident(w) if punct(args.get(j + 1), '(') => {
                    named.insert(w.clone());
                    if w == "map" && j > 0 && punct(args.get(j - 1), '.') {
                        let inner = &args[j + 2..past_group(args, j + 1) - 1];
                        named.extend(bare_path(inner).cloned());
                    }
                }
                _ => {}
            }
        }
        let tail = &args[last..];
        named.extend(bare_path(tail.strip_suffix(&[Tok::Punct(',')]).unwrap_or(tail)).cloned());
    }
    named
}

const TEXT: [&str; 3] = ["String", "Option<String>", "Vec<String>"];

/// The renderers in `renderers` that no hostile test names and `EXEMPT` does not list, given every source file's text.
fn untested(renderers: &[(String, String)], all: &[String]) -> Vec<String> {
    let mut named = BTreeSet::new();
    for src in all {
        named.extend(named_in_hostile_tests(src));
    }
    let mut missing: Vec<String> = renderers
        .iter()
        .filter(|(_, ret)| TEXT.contains(&ret.as_str()))
        .filter(|(name, _)| !named.contains(name) && !EXEMPT.iter().any(|(e, _)| e == name))
        .map(|(name, _)| name.clone())
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

fn crate_src() -> (Vec<(String, String)>, Vec<String>) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    rust_files(&src, &mut files);
    let mut renderers = vec![];
    let mut all = vec![];
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let rel = file.strip_prefix(&src).unwrap();
        if RENDERERS.iter().any(|r| rel == Path::new(r)) {
            renderers.extend(public_fns(&text));
        }
        all.push(text);
    }
    (renderers, all)
}

#[test]
fn every_renderer_has_a_hostile_test() {
    let (renderers, all) = crate_src();
    // The walk found the renderers at all (a moved file would make this pass vacuously).
    assert!(
        renderers
            .iter()
            .any(|(n, r)| n == "story_row" && r == "String"),
        "{renderers:?}"
    );
    let missing = untested(&renderers, &all);
    assert!(
        missing.is_empty(),
        "name each in a test that calls hostile::assert_one_line or assert_no_stored_text, or add it to EXEMPT with \
         the reason it needs none:\n{}",
        missing.join("\n")
    );
}

/// Every exemption still names a text-returning renderer, so the list cannot outlive what it excuses.
#[test]
fn every_exemption_names_a_renderer() {
    let (renderers, _) = crate_src();
    for (name, _) in EXEMPT {
        assert!(
            renderers
                .iter()
                .any(|(n, r)| n == name && TEXT.contains(&r.as_str())),
            "{name} is exempt but is no text-returning renderer"
        );
    }
}

/// The check itself: it reads a signature however it is spread, and counts a renderer tested only when a call to the
/// hostile helper calls it, hands it over as its last argument, or maps over it.
#[test]
fn the_check_reads_signatures_and_hostile_tests() {
    let src = "
        pub fn plain(s: &StoryDto) -> String { x }
        pub(crate) fn lines<'a>(
            xs: impl Iterator<Item = &'a WarRoomEntryDto>,
            now: DateTime<Utc>,
        ) -> Vec<String> { y }
        pub fn maybe(l: &[WebLinkDto]) -> Option<String> where T: X { z }
        pub fn word(s: DeliveryState) -> String { w }
        fn private(s: &StoryDto) -> String { v }
        pub fn tested(s: &StoryDto) -> String { u }
        pub fn rows(s: &StoryDto) -> String { r }
        pub fn handed(s: &StoryDto) -> String { h }
        pub fn mapped(s: &StoryDto) -> String { m }
    ";
    assert_eq!(
        public_fns(src),
        [
            ("plain".to_string(), "String".to_string()),
            ("lines".into(), "Vec<String>".into()),
            ("maybe".into(), "Option<String>".into()),
            ("word".into(), "String".into()),
            ("tested".into(), "String".into()),
            ("rows".into(), "String".into()),
            ("handed".into(), "String".into()),
            ("mapped".into(), "String".into()),
        ]
    );
    let tests = "
        #[test]
        fn a() { hostile::assert_one_line(&s, Paths::none(), |s| tested(s)); }
        #[test]
        fn b() { let s = plain(&x); assert!(s.len() > 0); }
        fn helper() { fn inner() { assert_no_stored_text(&v, |v| lines(v)) } }
        #[test]
        fn c() { let _named = maybe; assert_one_line(&s, Paths::none(), |s| { let _ = word; tested(s) }); }
        #[test]
        fn d() { assert_one_line(&s, Paths::none(), |rows| { let _ = (maybe,); war_room_rows(rows) }); }
        #[test]
        fn e() { assert_one_line(&s, Paths::none(), crate::render::handed); }
        #[test]
        fn f() { assert_one_line(&s, Paths::none(), |s| s.iter().map(super::mapped).collect()); }
    "
    .to_string();
    // Only named, never called, handed over or mapped: outside the hostile call (`maybe`, `plain`), as a value inside
    // it (`word`, `(maybe,)`), or as an argument of another call (`rows`).
    assert_eq!(
        untested(&public_fns(src), &[tests]),
        ["maybe", "plain", "rows", "word"]
    );
}
