//! `reeve <level> activity <KEY>`: an item's activity, one line per entry, in the words the server gives each entry.
use crate::terminal::line;
use reeve_protocol::{ActivityEntryDto, Via};

/// One entry as a line: when (UTC), who, and what, with an override's reason and a write that was not a person's at a
/// keyboard marked.
fn entry_line(e: &ActivityEntryDto) -> String {
    let reason = e
        .payload
        .get("reason")
        .and_then(|r| r.as_str())
        .filter(|_| e.action == "override")
        .map_or(String::new(), |r| format!(": \"{}\"", line(r)));
    let origin = match e.via {
        Via::Interactive => "",
        Via::Automation => " [automation]",
        Via::System => " [system]",
    };
    format!(
        "{}  {}  {}{reason}{origin}",
        e.at.format("%Y-%m-%d %H:%M"),
        line(&e.actor),
        line(&e.text)
    )
}

/// What `reeve <level> activity` prints: the entries newest first, as the server sent them, one line each.
pub fn log(entries: &[ActivityEntryDto]) -> String {
    if entries.is_empty() {
        return "no activity".into();
    }
    entries
        .iter()
        .map(entry_line)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostile::{Paths, assert_one_line, assert_shown};
    use serde_json::json;

    fn entry(action: &str, payload: serde_json::Value, text: &str) -> ActivityEntryDto {
        serde_json::from_value(json!({
            "id": 1, "at": "2026-12-26T10:03:00Z", "actor": "dan@example.com", "via": "interactive",
            "entity_type": "story", "entity_key": "ABC-1", "action": action, "payload": payload, "text": text,
        }))
        .unwrap()
    }

    #[test]
    fn a_log_line_gives_when_who_and_what() {
        let e = entry("blocked_by", json!({}), "added blocker ABC-8 via claude.ai");
        assert_eq!(
            entry_line(&e),
            "2026-12-26 10:03  dan@example.com  added blocker ABC-8 via claude.ai"
        );
        assert_eq!(log(&[]), "no activity");
        let mut o = entry("override", json!({"reason": "ship it"}), "override");
        o.via = Via::Automation;
        assert_eq!(
            entry_line(&o),
            "2026-12-26 10:03  dan@example.com  override: \"ship it\" [automation]"
        );
    }

    /// Catches the server's words, an actor or an override's reason printed raw: stored text must not drive the
    /// terminal or start a line of its own (GRA-882). The helper's hostile action is put back so the reason prints.
    #[test]
    fn hostile_text_in_an_entry_stays_on_its_line() {
        let fixture = vec![entry("override", json!({"reason": "x"}), "x")];
        let seen = assert_one_line(&fixture, &Paths::none(), |es| {
            let mut es = es.to_vec();
            es[0].action = "override".into();
            log(&es)
        });
        assert_shown(&seen, &["/0/actor", "/0/payload/reason", "/0/text"]);
    }
}
