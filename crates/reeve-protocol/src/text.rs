//! The one rule for what a one-line value may not hold, stated once for every crate: the server's writes (item
//! titles and criteria, web link titles, template names, a required decision's record repository and path) and the
//! CLI's terminal output follow it alike.

/// Whether `c` cannot stand in a one-line value: a control character (Unicode category Cc: NUL, ESC, a line break, a
/// tab and the rest), a line or paragraph separator (U+2028, U+2029) or a bidirectional control (U+061C, U+200E,
/// U+200F, U+202A to U+202E, U+2066 to U+2069). Such text can drive a terminal, start a line of its own, or reorder
/// what a reader sees. The CLI escapes exactly these characters on output (`terminal::line`).
pub fn is_off_the_line(c: char) -> bool {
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

/// Whether `text` holds nothing `is_off_the_line` names.
pub fn is_one_clean_line(text: &str) -> bool {
    !text.chars().any(is_off_the_line)
}

/// The refusal for a record repository name, or `None` when it is fine. A repository name is one plain directory
/// name a checker can use under a household: not empty, no slash or backslash, not starting with `-` (an option to
/// git) or `.` (hidden, `.` and `..`), no whitespace and nothing `is_off_the_line` names. The server refuses to link
/// a record that breaks this and the CLI refuses to check one: this one function says both.
pub fn record_repo_problem(repo: &str) -> Option<&'static str> {
    if repo.is_empty()
        || repo.contains(['/', '\\'])
        || repo.starts_with(['-', '.'])
        || repo.chars().any(char::is_whitespace)
        || !is_one_clean_line(repo)
    {
        return Some(
            "a record's repository must be one plain directory name: no slash, no leading dot or dash, no whitespace, and no tab or other control character, line or paragraph separator or direction character",
        );
    }
    None
}

/// The refusal for a record path, or `None`. The path is handed to git, which may name it in an error: it is not
/// empty and is one clean line, so every message that names it stays on its line.
pub fn record_path_problem(path: &str) -> Option<&'static str> {
    if path.is_empty() || !is_one_clean_line(path) {
        return Some(
            "a record's path must be one line, with no tab or other control character, line or paragraph separator or direction character",
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Catches: the rule missing a class (a tab, a line separator, a bidi override) or refusing text the CLI prints
    /// unescaped (accents, emoji, the zero-width joiner).
    #[test]
    fn names_controls_separators_and_direction_marks() {
        for bad in [
            '\0', '\t', '\n', '\r', '\u{1b}', '\u{7f}', '\u{2028}', '\u{2029}', '\u{202e}',
            '\u{2066}', '\u{200e}', '\u{061c}',
        ] {
            assert!(is_off_the_line(bad), "{bad:?}");
        }
        for ok in ['a', 'å', ' ', '\u{a0}', '\u{200d}', '\u{200c}', '😀'] {
            assert!(!is_off_the_line(ok), "{ok:?}");
        }
    }

    /// Catches: a record location the CLI would refuse passing the shared rule.
    #[test]
    fn record_parts() {
        assert!(record_repo_problem("knowledge-base").is_none());
        assert!(record_path_problem("adrs/a b.md").is_none());
        for bad in ["", ".x", "-x", "a/b", "a b", "k\u{202e}"] {
            assert!(record_repo_problem(bad).is_some(), "{bad:?}");
        }
        for bad in ["", "a\nb", "a\u{2028}b", "a\u{202e}"] {
            assert!(record_path_problem(bad).is_some(), "{bad:?}");
        }
    }
}
