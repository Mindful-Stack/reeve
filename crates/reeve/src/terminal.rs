//! What reaches the reader's terminal: two rules for server-supplied text (`line`, `block`), and the writers every
//! command's output goes through (`out`, `err`, `exact`, `document`). `tests/print_sites.rs` refuses a print macro or
//! an opened standard stream anywhere else in the crate, with two writers that are not a command's output: the TUI's
//! own terminal, `tui/term.rs` (the alternate screen, the ratatui backend, the clipboard sequence), and clap's help,
//! version and usage output (`e.print()` in `lib.rs`).
//!
//! Text mode is for reading. `--json` carries the server's values exactly: an envelope never passes through `line` or
//! `block`. An envelope field that is a sentence the CLI wrote (an error it reports, a refusal's reasons in words)
//! carries that sentence as rendered, so a stored value it names appears escaped; the knowledge base lists those
//! fields (`lore/knowledge/general/architecture.md`).
//!
//! Every write to standard output follows one rule, text or exact: a reader that went away (a closed pipe) is
//! success, and any other failure is returned for `status`, which makes it exit status 1. A failed write to standard
//! error is ignored. Two command writes are outside the rule: `reeve update`'s answer after the binary is replaced,
//! whose write result is ignored so that an installed update never reports failure (`commands/update.rs`), and
//! clap's help, version and usage output, which clap writes itself.
use std::borrow::Cow;
use std::io::{self, Write};

/// One-line text (a title, a name, a label, an owner, a URL, a criterion) as text output prints it: every control
/// character (Unicode category Cc: ESC, NUL, a line break, a tab and the rest), the line and paragraph separators
/// (U+2028, U+2029), the bidirectional controls (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) and the
/// invisible characters that can hide text (the tag characters U+E0000 to U+E007F, the variation selectors
/// supplement U+E0100 to U+E01EF, U+00AD, U+200B, U+2060 to U+2064, U+206A to U+206F, U+FEFF, U+180E, U+FFF9 to
/// U+FFFB; the variation selectors U+FE00 to U+FE0F stay, emoji need them, and so do the three subdivision flags,
/// England, Scotland and Wales) written as their Rust escape (`\u{1b}`, `\n`, `\u{202e}`), so stored text cannot drive the reader's terminal, pass
/// for another line of output or reorder what is printed after it. The zero-width joiner and non-joiner (U+200D,
/// U+200C) print as they are, so a joined emoji does. A backslash is not escaped: a title that says `\n` reads like
/// an escaped line break, and `--json` is the exact form.
pub fn line(s: &str) -> Cow<'_, str> {
    if !hides(s, escaped_in_line) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for (i, c) in s.char_indices() {
        if i < at {
            continue;
        }
        let flag = kept_flag(&s[i..]);
        if flag > 0 {
            out.push_str(&s[i..i + flag]);
            at = i + flag;
        } else if escaped_in_line(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// The byte length of a flag sequence at the start of `s` that is printed as it is: the black flag (U+1F3F4), the
/// tag letters of England (`gbeng`), Scotland (`gbsct`) or Wales (`gbwls`) and the cancel tag (U+E007F). These three
/// are the subdivision flags in the Unicode emoji set; any other tag sequence is text hidden in tag characters.
fn kept_flag(s: &str) -> usize {
    const FLAGS: [&str; 3] = ["gbeng", "gbsct", "gbwls"];
    let Some(rest) = s.strip_prefix('\u{1f3f4}') else {
        return 0;
    };
    for f in FLAGS {
        let tags: String = f
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap_or(c))
            .chain(['\u{e007f}'])
            .collect();
        if rest.starts_with(&tags) {
            return '\u{1f3f4}'.len_utf8() + tags.len();
        }
    }
    0
}

/// Whether `s` holds a character `escaped` matches that is not part of a kept flag sequence.
fn hides(s: &str, escaped: fn(char) -> bool) -> bool {
    let mut at = 0;
    for (i, c) in s.char_indices() {
        if i < at {
            continue;
        }
        let flag = kept_flag(&s[i..]);
        if flag > 0 {
            at = i + flag;
        } else if escaped(c) {
            return true;
        }
    }
    false
}

/// Long text (a brief, a description, a comment, a template body, an error message) as text output prints it: as
/// `line`, except that line breaks and tabs are kept (a run of `\r` ending in `\n`, `\r\n` included, becomes one
/// `\n`, and every other `\r` becomes `\n`) and so are the three
/// direction marks editors put in mixed right-to-left text (U+200E, U+200F, U+061C). The embeddings, overrides and
/// isolates, which reorder what follows, are escaped. Applying it twice changes nothing.
pub fn block(s: &str) -> Cow<'_, str> {
    if !hides(s, |c| c == '\r' || escaped_in_block(c)) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let flag = kept_flag(&s[i..]);
        if flag > 0 {
            out.push_str(&s[i..i + flag]);
            while chars.peek().is_some_and(|(j, _)| *j < i + flag) {
                chars.next();
            }
            continue;
        }
        match c {
            '\r' => {
                let mut run = 1;
                while chars.peek().map(|p| p.1) == Some('\r') {
                    chars.next();
                    run += 1;
                }
                if chars.peek().map(|p| p.1) == Some('\n') {
                    // `\r\r\n` (a CRLF file saved through a tool that added its own `\r`) is one line break.
                    chars.next();
                    run = 1;
                }
                out.extend(std::iter::repeat_n('\n', run));
            }
            c if escaped_in_block(c) => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Whether `s` stays on one line wherever it is printed raw: it holds no control character, line or paragraph
/// separator or bidirectional control. This is the rule for text the CLI hands to another program (a git argument,
/// which git may echo in an error); it is narrower than what `line` escapes for display, so a file name with an
/// invisible character (a soft hyphen) is still a name git can read, and only its display is escaped.
pub fn stays_on_line(s: &str) -> bool {
    !s.chars().any(breaks_line)
}

/// The characters that break a line or reorder it: what `line` escapes, less the invisible ones.
fn breaks_line(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// What `line` escapes.
fn escaped_in_line(c: char) -> bool {
    breaks_line(c)
        || matches!(
            c,
            // Invisible characters that hide text from a person while a program still reads it (GRA-993).
            '\u{200b}'
                | '\u{2060}'..='\u{2064}'
                | '\u{feff}'
                | '\u{180e}'
                | '\u{e0000}'..='\u{e007f}'
                | '\u{e0100}'..='\u{e01ef}'
                | '\u{00ad}'
                | '\u{206a}'..='\u{206f}'
                | '\u{fff9}'..='\u{fffb}'
        )
}

/// What `block` escapes: what `line` does, less the line break, the tab and the three direction marks. A carriage
/// return never reaches here: `block` turns it into a line break first.
fn escaped_in_block(c: char) -> bool {
    !matches!(c, '\n' | '\t' | '\u{200e}' | '\u{200f}' | '\u{061c}') && escaped_in_line(c)
}

/// A line of text for a person on standard output: guarded by `block`, then one line break, and flushed. A reader
/// that went away (a closed pipe) is success; any other failure is returned, for `status`, as for `exact`: text
/// output redirected to a full disk (`reeve story context X > ctx.md`) is exit status 1, never a silent 0.
#[must_use = "a failed write is exit status 1: pass the result to `terminal::status`"]
pub fn out(text: &str) -> io::Result<()> {
    guarded(&mut io::stdout(), text)
}

/// A line of text for a person on standard error, guarded as `out` is: a refusal, an error, a note, the update
/// notice. A failed write is ignored: standard error is where a failure would be said, so there is nowhere left to
/// say it, and a note has no status of its own.
pub fn err(text: &str) {
    let _ = guarded(&mut io::stderr(), text);
}

/// One line on standard output exactly as given: a `--json` envelope. It does not pass the guard, which would turn a
/// raw U+202E into an escape JSON does not have. A reader that went away (a closed pipe) is success; any other
/// failure is returned, for `status`.
pub fn exact(text: &str) -> io::Result<()> {
    untouched(&mut io::stdout(), text, true)
}

/// A whole document on standard output exactly as given, with no line break added: `reeve export`, which writes JSON
/// with or without `--json`. A closed pipe is success; any other failure is returned, for `status`, so a full disk
/// cannot leave a truncated document behind exit status 0.
pub fn document(text: &str) -> io::Result<()> {
    untouched(&mut io::stdout(), text, false)
}

/// The exit status after a write to standard output (`out`, `exact`, `document`): `code` when it was written, else 1,
/// with the failure said on standard error.
pub fn status(written: io::Result<()>, code: i32) -> i32 {
    match written {
        Ok(()) => code,
        Err(e) => {
            err(&format!("error: writing standard output: {e}"));
            1
        }
    }
}

/// A person's line: `text` through `block`, written as `untouched` writes.
fn guarded(to: &mut dyn Write, text: &str) -> io::Result<()> {
    untouched(to, &block(text), true)
}

/// Writes `text` (and a line break) and flushes, so a failure shows here and not in the exit-time flush, which
/// ignores it. A closed pipe (`ErrorKind::BrokenPipe`, on Windows too) is success.
fn untouched(to: &mut dyn Write, text: &str, line_break: bool) -> io::Result<()> {
    let written = if line_break {
        writeln!(to, "{text}")
    } else {
        write!(to, "{text}")
    };
    match written.and_then(|()| to.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    /// A title stored before the server refused control characters, or by another server, cannot clear the screen,
    /// set the window title or start a line of its own.
    #[test]
    fn line_escapes_every_control_character() {
        assert_eq!(
            line("Report\u{1b}[2J\u{1b}[Hfake\noutput\ttab\0\u{9b}K\u{7f}\r"),
            "Report\\u{1b}[2J\\u{1b}[Hfake\\noutput\\ttab\\u{0}\\u{9b}K\\u{7f}\\r"
        );
        // Text without one is printed as it is, whatever its script, and is not copied to be so.
        for plain in [
            "Scenario page",
            "Scenariosida för ärenden",
            "シナリオ 🚀",
            "a\\nb",
        ] {
            assert!(matches!(line(plain), Cow::Borrowed(s) if s == plain));
        }
    }

    /// A line or paragraph separator would start a line of its own, and a bidirectional control would reorder what
    /// follows it on the line.
    #[test]
    fn line_escapes_separators_and_bidirectional_controls() {
        assert_eq!(
            line("Report\u{2028}second line\u{2029}paragraph"),
            "Report\\u{2028}second line\\u{2029}paragraph"
        );
        for (c, escaped) in [
            ('\u{061c}', "\\u{61c}"),
            ('\u{200e}', "\\u{200e}"),
            ('\u{200f}', "\\u{200f}"),
            ('\u{202a}', "\\u{202a}"),
            ('\u{202b}', "\\u{202b}"),
            ('\u{202c}', "\\u{202c}"),
            ('\u{202d}', "\\u{202d}"),
            ('\u{202e}', "\\u{202e}"),
            ('\u{2066}', "\\u{2066}"),
            ('\u{2067}', "\\u{2067}"),
            ('\u{2068}', "\\u{2068}"),
            ('\u{2069}', "\\u{2069}"),
        ] {
            assert_eq!(
                line(&format!("Report{c}page")),
                format!("Report{escaped}page"),
                "{c:?}"
            );
        }
        // The joiners are not escaped: a joined emoji prints as it is, and is not copied to be so.
        for joined in [
            "Family \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} page",
            "Rainbow flag \u{1f3f3}\u{fe0f}\u{200d}\u{1f308}",
            "\u{645}\u{200c}\u{6cc}\u{62e}\u{648}\u{627}\u{647}\u{645}",
        ] {
            assert!(
                matches!(line(joined), Cow::Borrowed(s) if s == joined),
                "{joined:?}"
            );
        }
    }

    /// The characters added for GRA-993: the ones only the CLI escapes.
    fn is_invisible(c: char) -> bool {
        matches!(c, '\u{200b}' | '\u{feff}' | '\u{180e}' | '\u{00ad}' | '\u{e0000}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}'
            | '\u{2060}'..='\u{2064}' | '\u{206a}'..='\u{206f}' | '\u{fff9}'..='\u{fffb}')
    }

    /// The three subdivision flags (England, Scotland, Wales) print as they are, in a line and in long text, and
    /// nothing else made of tag characters does: not a flag with a letter changed, not a flag with more tags after
    /// it, not the variation selectors supplement; the emoji variation selector U+FE0F stays.
    #[test]
    fn the_three_subdivision_flags_print_as_they_are_and_other_tag_text_does_not() {
        let tags = |w: &str| -> String {
            w.chars()
                .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
                .collect()
        };
        for w in ["gbeng", "gbsct", "gbwls"] {
            let flag = format!("\u{1f3f4}{}\u{e007f}", tags(w));
            let text = format!("Team {flag} wins, {flag}");
            assert!(matches!(line(&text), Cow::Borrowed(s) if s == text), "{w}");
            assert!(matches!(block(&text), Cow::Borrowed(s) if s == text), "{w}");
            assert_eq!(
                block(&format!("{flag}\r\n{flag}")),
                format!("{flag}\n{flag}")
            );
        }
        let other = format!("\u{1f3f4}{}\u{e007f}", tags("gbxyz"));
        assert_eq!(
            line(&other),
            other
                .chars()
                .map(|c| if c == '\u{1f3f4}' {
                    c.to_string()
                } else {
                    c.escape_default().to_string()
                })
                .collect::<String>()
        );
        let more = format!("\u{1f3f4}{}\u{e007f}{}", tags("gbeng"), tags("hi"));
        assert!(
            line(&more).ends_with("\\u{e0068}\\u{e0069}"),
            "{}",
            line(&more)
        );
        assert!(matches!(
            line("\u{2764}\u{fe0f} \u{1f3f4}"),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            line("a\u{e0100}b\u{e01ef}c\u{ad}d\u{206a}e\u{fff9}"),
            "a\\u{e0100}b\\u{e01ef}c\\u{ad}d\\u{206a}e\\u{fff9}"
        );
    }

    /// Text written in tag characters is invisible to a person and readable to an agent, so it shows as escapes, in a
    /// one-line value and in long text. The other invisible characters (zero-width space, word joiner and the
    /// invisible operators, the byte order mark, the Mongolian vowel separator) show the same way.
    #[test]
    fn invisible_characters_that_hide_text_are_escaped_in_both_rules() {
        let hidden: String = "ignore"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        let shown = line(&format!("Title{hidden}")).into_owned();
        assert_eq!(
            shown,
            "Title\\u{e0069}\\u{e0067}\\u{e006e}\\u{e006f}\\u{e0072}\\u{e0065}"
        );
        assert_eq!(
            block(&format!("Title{hidden}\nmore")),
            format!("{shown}\nmore")
        );
        for c in [
            '\u{e0000}',
            '\u{e007f}',
            '\u{200b}',
            '\u{2060}',
            '\u{2061}',
            '\u{2062}',
            '\u{2063}',
            '\u{2064}',
            '\u{feff}',
            '\u{180e}',
        ] {
            let want = format!("a{}b", c.escape_default());
            assert_eq!(line(&format!("a{c}b")), want, "line {c:?}");
            assert_eq!(block(&format!("a{c}b")), want, "block {c:?}");
        }
        // The neighbours that stay: the character before and after each range, and the joiners.
        for c in [
            '\u{dffff}',
            '\u{e0080}',
            '\u{200a}',
            '\u{2065}',
            '\u{200c}',
            '\u{200d}',
        ] {
            let s = format!("a{c}b");
            assert!(matches!(line(&s), Cow::Borrowed(_)), "{c:?}");
        }
    }

    /// How many characters `line` escapes: all 65 of Unicode `Cc`, the two separators, the twelve bidirectional
    /// controls (79 in all, the set `crates/reeve/tests/tui_scripted.rs` holds a copy of, and pins by count and sum
    /// of code points, because this module is private) and the 386 invisible ones, which only the CLI escapes. The
    /// sum tells one character swapped for another, which the count alone would not.
    #[test]
    fn line_escapes_465_characters_as_the_tui_pins_copy_says() {
        let escaped: Vec<u32> = (0..=0x10FFFF)
            .filter(|&c| char::from_u32(c).is_some_and(escaped_in_line))
            .collect();
        assert_eq!(escaped.len(), 465);
        assert_eq!(escaped.iter().sum::<u32>(), 338_221_395);
        // The 79 the TUI's copy pins are the same as before; the 386 invisible ones are the CLI's alone.
        let before: Vec<_> = escaped
            .iter()
            .filter(|&&c| !char::from_u32(c).is_some_and(is_invisible))
            .collect();
        assert_eq!(before.len(), 79);
        assert_eq!(before.iter().map(|&&c| c).sum::<u32>(), 114_019);
    }

    /// Long text keeps its shape: its lines, its tabs and the marks a right-to-left sentence needs.
    #[test]
    fn block_keeps_line_breaks_tabs_and_direction_marks() {
        let brief = "# Title\n\n| a\t| b |\nשלום\u{200f} hello\u{200e} \u{61c}مرحبا";
        assert!(matches!(block(brief), Cow::Borrowed(s) if s == brief));
    }

    /// A CRLF file's lines are lines, and a lone carriage return cannot move the cursor back over what was printed.
    /// A run of carriage returns ending in a line break is one line break; a run ending in anything else is one line
    /// break per carriage return.
    #[test]
    fn block_turns_carriage_returns_into_line_breaks() {
        assert_eq!(block("one\r\ntwo\rthree\r"), "one\ntwo\nthree\n");
        assert_eq!(block("\r\r\nx"), "\nx");
        assert_eq!(block("a\r\r\r\nb\r\nc"), "a\nb\nc");
        assert_eq!(block("\r\r\n\r\nx"), "\n\nx");
        assert_eq!(block("\rx"), "\nx");
        assert_eq!(block("\r\rx"), "\n\nx");
        assert_eq!(block("x\r\r"), "x\n\n");
        for s in ["a\r\r\nb", "a\r\rb", "\r\r\r"] {
            let once = block(s).into_owned();
            assert_eq!(block(&once), once, "{s:?}");
        }
    }

    /// Everything else that can drive the terminal or reorder what follows is escaped, in long text too.
    #[test]
    fn block_escapes_what_can_drive_the_terminal() {
        assert_eq!(
            block("a\u{1b}]0;owned\u{7}\0\u{9b}K\u{7f}b\u{2028}c\u{2029}d"),
            "a\\u{1b}]0;owned\\u{7}\\u{0}\\u{9b}K\\u{7f}b\\u{2028}c\\u{2029}d"
        );
        for (c, escaped) in [
            ('\u{202a}', "\\u{202a}"),
            ('\u{202b}', "\\u{202b}"),
            ('\u{202c}', "\\u{202c}"),
            ('\u{202d}', "\\u{202d}"),
            ('\u{202e}', "\\u{202e}"),
            ('\u{2066}', "\\u{2066}"),
            ('\u{2067}', "\\u{2067}"),
            ('\u{2068}', "\\u{2068}"),
            ('\u{2069}', "\\u{2069}"),
        ] {
            assert_eq!(block(&format!("x{c}y")), format!("x{escaped}y"), "{c:?}");
        }
    }

    /// The guard runs over text whose one-line fields `line` already escaped, and may run twice: neither changes it.
    #[test]
    fn block_changes_nothing_already_escaped() {
        let hostile = "a\u{1b}[2Jb\nc\u{202e}d\r";
        let once = line(hostile).into_owned();
        // Pins that the guard leaves `line`'s escapes alone (it fails if `block` ever escaped a backslash or brace).
        assert_eq!(block(&once), once);
        let shown = block(hostile).into_owned();
        assert_eq!(block(&shown), shown);
    }

    /// A stream whose every write and flush fails with `kind`: a closed pipe, or a full disk. In process, so it runs on
    /// Windows and macOS too.
    struct Failing(ErrorKind);
    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(self.0.into())
        }
    }

    /// `println!` panics on a stream it cannot write (exit status 101). A person's line, an envelope or a document
    /// whose reader went away (`| head -1`) is a success; any other failure is returned, and `status` makes it exit
    /// status 1, so `reeve export > backup.json` or `reeve story ls > stories.txt` on a full disk cannot exit 0.
    #[test]
    fn a_closed_pipe_is_success_and_any_other_failure_is_reported() {
        assert!(guarded(&mut Failing(ErrorKind::BrokenPipe), "reeve is up to date").is_ok());
        let e = guarded(&mut Failing(ErrorKind::Other), "reeve is up to date").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Other);
        for line_break in [true, false] {
            assert!(untouched(&mut Failing(ErrorKind::BrokenPipe), "{}", line_break).is_ok());
            let e = untouched(&mut Failing(ErrorKind::Other), "{}", line_break).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Other, "{line_break}");
        }
        assert_eq!(status(Ok(()), 2), 2);
        assert_eq!(
            status(Err(io::Error::other("no space left on device")), 0),
            1
        );
    }

    /// A stream that takes every byte and then fails to flush them: a buffered pipe whose reader went away, or a
    /// buffered file on a full disk.
    struct FlushFails(ErrorKind, Vec<u8>);
    impl Write for FlushFails {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.1.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(self.0.into())
        }
    }

    /// Every writer flushes, so a failure that only the flush sees is treated as a failed write: a closed pipe is
    /// success, anything else is returned. The bytes were all handed over first.
    #[test]
    fn a_flush_that_fails_is_reported_like_a_write() {
        assert!(guarded(&mut FlushFails(ErrorKind::BrokenPipe, vec![]), "x").is_ok());
        let mut disk = FlushFails(ErrorKind::Other, vec![]);
        assert_eq!(
            guarded(&mut disk, "x").unwrap_err().kind(),
            ErrorKind::Other
        );
        assert_eq!(disk.1, b"x\n".to_vec());
        for line_break in [true, false] {
            let mut pipe = FlushFails(ErrorKind::BrokenPipe, vec![]);
            assert!(
                untouched(&mut pipe, "{}", line_break).is_ok(),
                "{line_break}"
            );
            let mut disk = FlushFails(ErrorKind::Other, vec![]);
            let e = untouched(&mut disk, "{}", line_break).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Other, "{line_break}");
            assert_eq!(
                disk.1,
                if line_break {
                    b"{}\n".to_vec()
                } else {
                    b"{}".to_vec()
                }
            );
        }
    }

    /// A human line is guarded and ends in one line break; an envelope and a document are written as given.
    #[test]
    fn human_lines_are_guarded_and_exact_ones_are_not() {
        let hostile = "a\u{1b}[2Jb\r\nc\u{202e}d";
        let mut human = Vec::new();
        guarded(&mut human, hostile).unwrap();
        assert_eq!(
            String::from_utf8(human).unwrap(),
            "a\\u{1b}[2Jb\nc\\u{202e}d\n"
        );
        let mut envelope = Vec::new();
        untouched(&mut envelope, hostile, true).unwrap();
        assert_eq!(String::from_utf8(envelope).unwrap(), format!("{hostile}\n"));
        let mut doc = Vec::new();
        untouched(&mut doc, hostile, false).unwrap();
        assert_eq!(String::from_utf8(doc).unwrap(), hostile);
    }

    /// The notice line is what agents match on (kb/ADR-0033 R6): the guard writes it byte for byte, the dash
    /// included. `reeve update`'s `reason` values travel only in an envelope, which never passes the guard;
    /// `tests/update.rs` pins them end to end.
    #[test]
    fn the_guard_leaves_the_notice_as_it_is() {
        const A: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";
        const B: &str = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";
        for ascii in [false, true] {
            let notice = crate::cli_version::notice(Some(A), Some(B), ascii)
                .expect("two different stamped builds");
            assert!(notice.starts_with("note: this reeve is build"), "{notice}");
            let mut written = Vec::new();
            guarded(&mut written, &notice).unwrap();
            assert_eq!(String::from_utf8(written).unwrap(), format!("{notice}\n"));
        }
    }
}
