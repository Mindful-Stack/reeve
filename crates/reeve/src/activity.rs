//! An item's activity in words: the entry wording the web client's `actionLabel` (`web/src/lib/format.ts`) gives, for
//! the TUI ticker and `reeve <level> activity <KEY>`. Payloads are append-only history, so every field read here may be
//! missing from an older entry and then reads as the plain action. All of it is server text, printed as one line.
use crate::terminal::line;
use reeve_protocol::{ActivityEntryDto, Via};
use serde_json::Value;

/// A payload field as a non-empty string.
fn text<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    v.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// An `edited` entry's words when the edit moved an epic between initiatives or a story between epics: `fields`
/// names every changed field, and `from.<level>` / `to.<level>` the key left and joined (null for none).
fn edit_move(payload: &Value) -> Option<String> {
    let fields = payload.get("fields")?.as_array()?;
    for level in ["initiative", "epic"] {
        if !fields.iter().any(|f| f.as_str() == Some(level)) {
            continue;
        }
        let side = |s: &str| payload.get(s).and_then(|o| text(o, level)).map(line);
        match (side("from"), side("to")) {
            (Some(from), Some(to)) => {
                return Some(format!("edited and moved from {level} {from} to {to}"));
            }
            (None, Some(to)) => return Some(format!("edited and moved to {level} {to}")),
            (Some(from), None) => return Some(format!("edited and taken out of {level} {from}")),
            (None, None) => {}
        }
    }
    None
}

/// A `moved` entry's words: the state moved to (with the resolution for done) and the new owner, when the entry has
/// them. `None` for a payload with neither, which reads as "moved".
fn moved(payload: &Value) -> Option<String> {
    let to = text(payload, "to");
    let owner = text(payload, "owner");
    if to.is_none() && owner.is_none() {
        return None;
    }
    let state = to.map_or(String::new(), |t| {
        let resolution = text(payload, "resolution")
            .filter(|_| t == "done")
            .map_or(String::new(), |r| {
                format!(" ({})", line(&r.replace('_', " ")))
            });
        format!(" to {}{resolution}", line(&t.replace('_', " ")))
    });
    let owner = owner.map_or(String::new(), |o| format!(", now owned by {}", line(o)));
    Some(format!("moved{state}{owner}"))
}

/// An entry's words, as the web's `actionLabel` gives them: a promise's, an edit that moved an item, a move that made
/// its mover the owner, a blocker added or removed. `key` names the item where a promise's words are not already
/// about it. `None` for every other action, which reads as the action with spaces.
pub fn words(action: &str, payload: &Value, key: Option<&str>) -> Option<String> {
    if let Some(w) = crate::promise::activity_words(action, payload, key) {
        return Some(w);
    }
    match action {
        "edited" => edit_move(payload),
        "moved" => moved(payload),
        "blocked_by" | "unblocked" => text(payload, "blocker").map(|b| {
            let verb = if action == "blocked_by" {
                "added"
            } else {
                "removed"
            };
            format!("{verb} blocker {}", line(b))
        }),
        _ => None,
    }
}

/// " via claude.ai" for a write made through an MCP client (kb/ADR-0029 R9), else "".
fn via(payload: &Value) -> String {
    text(payload, "client").map_or(String::new(), |c| format!(" via {}", line(c)))
}

/// One entry as a line of `reeve <level> activity`: when (UTC), who, and what, in the web's words.
fn entry_line(e: &ActivityEntryDto) -> String {
    let mut what =
        words(&e.action, &e.payload, None).unwrap_or_else(|| line(&e.action).replace('_', " "));
    // An override is shown with the reason it was logged with, as the web's activity list shows it.
    if e.action == "override"
        && let Some(reason) = text(&e.payload, "reason")
    {
        what = format!("{what}: \"{}\"", line(reason));
    }
    // A write that did not come from a person at a keyboard says so (`via` is the enum, never stored text).
    let origin = match e.via {
        Via::Interactive => "",
        Via::Automation => " [automation]",
        Via::System => " [system]",
    };
    format!(
        "{}  {}  {what}{}{origin}",
        e.at.format("%Y-%m-%d %H:%M"),
        line(&e.actor),
        via(&e.payload)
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

    fn entry(action: &str, payload: Value) -> ActivityEntryDto {
        serde_json::from_value(json!({
            "id": 1, "at": "2026-12-26T10:03:00Z", "actor": "dan@example.com", "via": "interactive",
            "entity_type": "story", "entity_key": "ABC-1", "action": action, "payload": payload,
        }))
        .unwrap()
    }

    /// The wording the web's `actionLabel` test pins (`web/src/lib/format.test.ts`): a drift between the two clients
    /// fails one of them.
    #[test]
    fn the_words_are_the_web_clients() {
        let moved = |from: Value, to: Value, level: &str| json!({"fields": [level], "from": {level: from}, "to": {level: to}});
        let cases = [
            (
                "edited",
                moved(json!("ABC-3"), json!("ABC-9"), "epic"),
                "edited and moved from epic ABC-3 to ABC-9",
            ),
            (
                "edited",
                moved(json!(null), json!("ABC-9"), "epic"),
                "edited and moved to epic ABC-9",
            ),
            (
                "edited",
                moved(json!("ABC-3"), json!(null), "epic"),
                "edited and taken out of epic ABC-3",
            ),
            (
                "edited",
                moved(json!("ABC-3"), json!("ABC-9"), "initiative"),
                "edited and moved from initiative ABC-3 to ABC-9",
            ),
            (
                "moved",
                json!({"to": "in_progress", "owner": "ann@example.com"}),
                "moved to in progress, now owned by ann@example.com",
            ),
            (
                "moved",
                json!({"to": "in_progress", "resolution": null}),
                "moved to in progress",
            ),
            (
                "moved",
                json!({"to": "done", "resolution": "completed"}),
                "moved to done (completed)",
            ),
            (
                "moved",
                json!({"owner": "ann@example.com"}),
                "moved, now owned by ann@example.com",
            ),
            (
                "blocked_by",
                json!({"blocker": "ABC-8"}),
                "added blocker ABC-8",
            ),
            (
                "unblocked",
                json!({"blocker": "ABC-8"}),
                "removed blocker ABC-8",
            ),
        ];
        for (action, payload, want) in cases {
            assert_eq!(words(action, &payload, None).as_deref(), Some(want));
        }
        // Entries written before these fields existed, and edits that moved nothing, read as the plain action.
        for (action, payload) in [
            ("edited", json!({})),
            ("edited", json!({"fields": ["title"]})),
            ("edited", moved(json!(null), json!(null), "epic")),
            ("moved", json!({"owner": ""})),
            ("moved", json!({})),
            ("blocked_by", json!({})),
            ("unblocked", json!({"blocker": 7})),
        ] {
            assert_eq!(words(action, &payload, None), None, "{action} {payload}");
        }
    }

    #[test]
    fn a_log_line_gives_when_who_and_what() {
        let e = entry(
            "blocked_by",
            json!({"blocker": "ABC-8", "client": "claude.ai"}),
        );
        assert_eq!(
            entry_line(&e),
            "2026-12-26 10:03  dan@example.com  added blocker ABC-8 via claude.ai"
        );
        assert_eq!(
            entry_line(&entry("goal_linked", json!({}))),
            "2026-12-26 10:03  dan@example.com  goal linked"
        );
        assert_eq!(log(&[]), "no activity");
        let mut o = entry(
            "override",
            json!({"to": "in_progress", "reason": "ship it"}),
        );
        o.via = Via::Automation;
        assert_eq!(
            entry_line(&o),
            "2026-12-26 10:03  dan@example.com  override: \"ship it\" [automation]"
        );
    }

    /// Catches a payload key, an actor or an action printed raw: stored text must not drive the terminal or start a line
    /// of its own (GRA-882). The helper makes every leaf hostile at once, the action included, so the words of each
    /// action are checked on their own payload, and the log line on the fields that do not choose the words.
    #[test]
    fn hostile_text_in_an_entry_stays_on_its_line() {
        for (action, payload, shown) in [
            ("blocked_by", json!({"blocker": "x"}), vec!["/1/blocker"]),
            ("moved", json!({"owner": "x"}), vec!["/1/owner"]),
            (
                "edited",
                json!({"fields": ["epic"], "from": {"epic": "x"}, "to": {"epic": "y"}}),
                vec!["/1/from/epic", "/1/to/epic"],
            ),
        ] {
            let one = ("ABC-1".to_string(), payload);
            let seen = assert_one_line(&one, &Paths::none(), |(_, p)| {
                // `fields` chooses the words, so the helper's hostile copy of it is put back.
                let mut p = p.clone();
                if p.get("fields").is_some() {
                    p["fields"] = json!(["epic"]);
                }
                words(action, &p, None).expect("these entries have words")
            });
            assert_shown(&seen, &shown);
        }
        // An override's reason is stored text too; the helper's hostile action is put back so the line prints it.
        let fixture = vec![entry("override", json!({"reason": "x", "client": "x"}))];
        let seen = assert_one_line(&fixture, &Paths::none(), |es| {
            let mut es = es.to_vec();
            es[0].action = "override".into();
            log(&es)
        });
        assert_shown(
            &seen,
            &["/0/actor", "/0/payload/reason", "/0/payload/client"],
        );
        let fixture = vec![entry("goal_linked", json!({"client": "x"}))];
        let seen = assert_one_line(&fixture, &Paths::none(), |es| log(es));
        assert_shown(&seen, &["/0/action", "/0/actor", "/0/payload/client"]);
    }
}
