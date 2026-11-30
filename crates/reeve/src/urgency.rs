//! Urgency in words, for the CLI and the TUI (kb/ADR-0024): a port of `web/src/lib/urgency.ts` (`age`, `ownMarkText`,
//! `urgentLine`, `via`) and of the done line in `StoryDrawer.svelte`, with the same words, lowercase as the CLI is. The
//! server decides what is urgent (`urgent_sources`), whether a mark is stale and how old it is; this only words its
//! answer and never reads a clock. `urgent_lines` feeds `show`, `context` and the TUI drawer, the views that offer a
//! stale mark's actions, so its own-mark part is `ownMarkText` with '· stale' (the web's `UrgentLine` span), not the
//! chip tooltip's `markedText`.
use crate::glyphs::Level;
use crate::terminal::line;
use reeve_protocol::{ItemRefDto, ItemType, Key, UrgentMarkDto};

/// An item is urgent exactly when the server names a source for it (kb/ADR-0024 R5); never decided from the mark.
pub fn is_urgent(sources: &[ItemRefDto]) -> bool {
    !sources.is_empty()
}

/// The marker after a key in one-line renderings: `" !"` for an urgent item, `""` otherwise.
pub fn urgent_marker(sources: &[ItemRefDto]) -> &'static str {
    if is_urgent(sources) { " !" } else { "" }
}

/// "1 mark", "2 marks".
pub fn marks(n: usize) -> String {
    format!("{n} {}", if n == 1 { "mark" } else { "marks" })
}

/// "dana" from "dana@example.com".
pub fn local_part(email: &str) -> &str {
    email.split('@').next().unwrap_or(email)
}

/// "today" or "N d ago", from the server's `age_days`.
pub fn age(days: u32) -> String {
    if days == 0 {
        "today".into()
    } else {
        format!("{days} d ago")
    }
}

/// "marked by dana, 2 d ago · 'reason'", then " · stale" for a stale mark that is not a done story's (kb/ADR-0024 R4).
pub fn own_mark_text(m: &UrgentMarkDto) -> String {
    let mut parts = vec![format!(
        "marked by {}, {}",
        line(local_part(&m.by)),
        age(m.age_days)
    )];
    if let Some(r) = &m.reason {
        parts.push(format!("'{}'", line(r)));
    }
    if m.stale && !m.done {
        parts.push("stale".into());
    }
    parts.join(" · ")
}

/// For an item's own stale mark (not a done story's): the line naming the commands that answer it, renew, clear and,
/// for a story or an epic, the promise (kb/ADR-0024 R4). `show` and `context` print it under the urgent line; the TUI
/// offers the same actions on its own keys, so its drawer does not.
pub fn stale_hint(item: ItemType, own: Option<&UrgentMarkDto>, key: &Key) -> Option<String> {
    let m = own?;
    if !m.stale || m.done {
        return None;
    }
    let mut h = format!(
        "still urgent? renew: reeve war-room renew {key} --yes · clear: reeve {} urgent {key} --clear",
        Level::of_item(item).name()
    );
    if item != ItemType::Initiative {
        h.push_str(&format!(
            " · promise: reeve war-room promise {key} --on DATE (DATE: this-sprint, next-sprint or YYYY-MM-DD)"
        ));
    }
    Some(h)
}

/// The item's urgency lines: the urgent line when sources exist, then one line for a done story's own mark, which the
/// sources leave out; empty when there is nothing to say.
pub fn urgent_lines(own: Option<&UrgentMarkDto>, sources: &[ItemRefDto], key: &Key) -> Vec<String> {
    let mut out = Vec::new();
    let own_counts = sources.iter().any(|s| &s.key == key);
    if is_urgent(sources) {
        let mut parts = vec!["urgent".to_string()];
        if let (true, Some(m)) = (own_counts, own) {
            parts.push(own_mark_text(m));
        }
        let others: Vec<_> = sources.iter().filter(|s| &s.key != key).collect();
        if let Some(first) = others.first() {
            let more = if others.len() > 1 {
                format!(" and {} more", others.len() - 1)
            } else {
                String::new()
            };
            parts.push(format!(
                "via {} {}{more}",
                Level::of_item(first.item).name(),
                first.key
            ));
        }
        out.push(parts.join(" · "));
    }
    // A done story's own mark is not among its sources (it makes nothing urgent), so it gets a line of its own. Every
    // other own mark spreads to its item, fresh or stale, and is on the urgent line.
    if let (false, Some(m)) = (own_counts, own)
        && m.done
    {
        out.push("urgent mark · done: makes nothing urgent".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> Key {
        s.parse().unwrap()
    }
    fn r(s: &str, item: ItemType) -> ItemRefDto {
        ItemRefDto { key: k(s), item }
    }
    fn mark(age_days: u32, stale: bool, done: bool, reason: Option<&str>) -> UrgentMarkDto {
        UrgentMarkDto {
            at: "2026-11-01T12:00:00Z".parse().unwrap(),
            by: "dana@example.com".into(),
            reason: reason.map(Into::into),
            stale_since: "2026-11-15T12:00:00Z".parse().unwrap(),
            stale,
            age_days,
            done,
        }
    }

    #[test]
    fn a_stale_own_mark_names_the_commands_that_answer_it() {
        let key = k("ABC-1");
        assert_eq!(
            stale_hint(ItemType::Story, Some(&mark(16, true, false, None)), &key).as_deref(),
            Some(
                "still urgent? renew: reeve war-room renew ABC-1 --yes · clear: reeve story urgent ABC-1 --clear \
                 · promise: reeve war-room promise ABC-1 --on DATE (DATE: this-sprint, next-sprint or YYYY-MM-DD)"
            )
        );
        assert_eq!(
            stale_hint(ItemType::Epic, Some(&mark(16, true, false, None)), &key).as_deref(),
            Some(
                "still urgent? renew: reeve war-room renew ABC-1 --yes · clear: reeve epic urgent ABC-1 --clear \
                 · promise: reeve war-room promise ABC-1 --on DATE (DATE: this-sprint, next-sprint or YYYY-MM-DD)"
            )
        );
        assert_eq!(
            stale_hint(
                ItemType::Initiative,
                Some(&mark(16, true, false, None)),
                &key
            )
            .as_deref(),
            Some(
                "still urgent? renew: reeve war-room renew ABC-1 --yes · clear: reeve initiative urgent ABC-1 --clear"
            ),
            "an initiative is never promised (kb/ADR-0025 R1)"
        );
        for (own, why) in [
            (None, "no mark"),
            (Some(mark(2, false, false, None)), "a fresh mark"),
            (Some(mark(16, true, true, None)), "a done story's mark"),
        ] {
            assert_eq!(
                stale_hint(ItemType::Story, own.as_ref(), &key),
                None,
                "{why}"
            );
        }
    }

    #[test]
    fn age_says_today_or_whole_days() {
        assert_eq!([age(0), age(1), age(16)], ["today", "1 d ago", "16 d ago"]);
    }

    #[test]
    fn own_mark_text_matches_the_web() {
        assert_eq!(
            own_mark_text(&mark(2, false, false, Some("Customer X blocked"))),
            "marked by dana, 2 d ago · 'Customer X blocked'"
        );
        assert_eq!(
            own_mark_text(&mark(0, false, false, None)),
            "marked by dana, today"
        );
        assert_eq!(
            own_mark_text(&mark(16, true, false, None)),
            "marked by dana, 16 d ago · stale"
        );
        assert_eq!(
            own_mark_text(&mark(16, true, true, None)),
            "marked by dana, 16 d ago",
            "a done story's mark is never called stale"
        );
    }

    #[test]
    fn an_own_active_mark_is_not_also_named_as_via() {
        let m = mark(2, false, false, None);
        assert_eq!(
            urgent_lines(Some(&m), &[r("ABC-1", ItemType::Story)], &k("ABC-1")),
            vec!["urgent · marked by dana, 2 d ago"]
        );
    }

    #[test]
    fn sources_elsewhere_read_via_the_first_and_count_the_rest() {
        assert_eq!(
            urgent_lines(None, &[r("ABC-40", ItemType::Epic)], &k("ABC-1")),
            vec!["urgent · via epic ABC-40"]
        );
        assert_eq!(
            urgent_lines(
                None,
                &[
                    r("ABC-40", ItemType::Epic),
                    r("ABC-2", ItemType::Initiative),
                    r("ABC-7", ItemType::Story)
                ],
                &k("ABC-1"),
            ),
            vec!["urgent · via epic ABC-40 and 2 more"]
        );
        let m = mark(2, false, false, None);
        assert_eq!(
            urgent_lines(
                Some(&m),
                &[r("ABC-1", ItemType::Story), r("ABC-40", ItemType::Epic)],
                &k("ABC-1"),
            ),
            vec!["urgent · marked by dana, 2 d ago · via epic ABC-40"]
        );
    }

    #[test]
    fn a_stale_own_mark_is_on_the_urgent_line() {
        let m = mark(16, true, false, None);
        assert_eq!(
            urgent_lines(Some(&m), &[r("ABC-1", ItemType::Story)], &k("ABC-1")),
            vec!["urgent · marked by dana, 16 d ago · stale"]
        );
    }

    #[test]
    fn a_done_storys_mark_makes_nothing_urgent() {
        for m in [mark(2, false, true, None), mark(16, true, true, None)] {
            assert_eq!(
                urgent_lines(Some(&m), &[], &k("ABC-1")),
                vec!["urgent mark · done: makes nothing urgent"]
            );
        }
    }

    #[test]
    fn no_mark_and_no_sources_is_no_line_and_marks_pluralises() {
        assert!(urgent_lines(None, &[], &k("ABC-1")).is_empty());
        assert!(!is_urgent(&[]));
        assert_eq!(urgent_marker(&[]), "");
        assert_eq!(urgent_marker(&[r("ABC-1", ItemType::Story)]), " !");
        assert_eq!(
            (marks(1), marks(2), marks(0)),
            ("1 mark".into(), "2 marks".into(), "0 marks".into())
        );
    }
}
