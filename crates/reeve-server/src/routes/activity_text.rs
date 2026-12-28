//! An activity entry in words (`ActivityEntryDto::text`), worded once here for the web client, the CLI and the TUI
//! ticker. The server composes every context's entries, so it alone knows each payload's shape; the activity context
//! stores the payload and never reads it. An entry written before a payload field existed reads as its plain action
//! ("goal linked"). The words are stored text put together: each client escapes them as it escapes any server text.
use chrono::NaiveDate;
use reeve_protocol::{ItemLinkDirection, ItemLinkType};
use serde_json::Value;

/// What the entry says changed, and " via claude.ai" for a write made through an MCP client (kb/ADR-0029 R9).
pub(crate) fn text(action: &str, payload: &Value) -> String {
    let words = words(action, payload).unwrap_or_else(|| action.replace('_', " "));
    match field(payload, "client") {
        Some(client) => format!("{words} via {client}"),
        None => words,
    }
}

/// A payload field as a non-empty string.
fn field<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    v.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// " <field>" when the payload has it, else "".
fn named(payload: &Value, name: &str) -> String {
    field(payload, name).map_or(String::new(), |t| format!(" {t}"))
}

fn words(action: &str, payload: &Value) -> Option<String> {
    Some(match action {
        "attachment_added" => format!("added attachment{}", named(payload, "filename")),
        "attachment_removed" => format!("deleted attachment{}", named(payload, "filename")),
        "promised" => promised(payload),
        "promise_cleared" => "cleared the promise".into(),
        "item_link_added" => item_link("added", payload),
        "item_link_removed" => item_link("removed", payload),
        "web_link_added" => format!("added web link{}", named(payload, "title")),
        // A removed web link is listed nowhere any more, so its entry also says where it pointed.
        "web_link_removed" => format!(
            "removed web link{}{}",
            named(payload, "title"),
            field(payload, "url").map_or(String::new(), |u| format!(" ({u})"))
        ),
        a if a.starts_with("brief_template_") => brief_template(a, payload)?,
        "edited" => edit_move(payload)?,
        "moved" => moved(payload)?,
        "blocked_by" => format!("added blocker {}", field(payload, "blocker")?),
        "unblocked" => format!("removed blocker {}", field(payload, "blocker")?),
        "urgent_marked" => "marked urgent".into(),
        "urgent_cleared" => "cleared the urgent mark".into(),
        "urgent_renewed" => "renewed the urgent mark".into(),
        "closed" => epic_closed(payload)?,
        _ => return None,
    })
}

/// "20 Nov 2026" for an ISO date, anything else as it is.
fn date(iso: &str) -> String {
    iso.parse::<NaiveDate>()
        .map_or_else(|_| iso.to_string(), |d| d.format("%-d %b %Y").to_string())
}

/// A `promised` entry, chosen by comparing `on` and `to` with `previous` (null for a new promise).
fn promised(payload: &Value) -> String {
    let Some(on) = field(payload, "on") else {
        return "promised".into();
    };
    let to = field(payload, "to");
    let fresh = format!(
        "promised by {}{}",
        date(on),
        to.map_or(String::new(), |t| format!(" to {t}"))
    );
    let Some(prev) = payload.get("previous").filter(|p| p.is_object()) else {
        return fresh;
    };
    let prev_to = field(prev, "to");
    if Some(on) != field(prev, "on") {
        let change = format!("changed the promise to {}", date(on));
        return match to {
            _ if to == prev_to => change,
            None => format!("{change} and removed its recipient"),
            Some(t) => format!("{change} and its recipient to {t}"),
        };
    }
    match to {
        _ if to == prev_to => fresh,
        None => "removed the promise's recipient".into(),
        Some(t) => format!("changed the promise's recipient to {t}"),
    }
}

/// An item link entry: both items and the link's name between them, as relations word it. The same entry is logged on
/// both items (kb/ADR-0031 R7), so it names both. Without the link when a field is missing or the name is unknown.
fn item_link(verb: &str, payload: &Value) -> String {
    let link = field(payload, "type").and_then(ItemLinkType::from_wire);
    match (link, field(payload, "from"), field(payload, "to")) {
        (Some(link), Some(from), Some(to)) => format!(
            "{verb} item link: {from} {} {to}",
            link.label(ItemLinkDirection::Out)
        ),
        _ => format!("{verb} item link"),
    }
}

/// A brief template entry: what happened to which template, from its level and name (never the body).
fn brief_template(action: &str, payload: &Value) -> Option<String> {
    let level = field(payload, "level").map_or(String::new(), |l| format!("{l} "));
    let which = format!("the {level}brief template{}", named(payload, "name"));
    Some(match action {
        "brief_template_created" => format!("created {which}"),
        "brief_template_edited" => format!(
            "edited {which}{}",
            field(payload, "from").map_or(String::new(), |f| format!(" (was {f})"))
        ),
        "brief_template_removed" => format!("removed {which}"),
        "brief_template_default_set" => format!("made {which} the default"),
        "brief_template_default_cleared" => format!("stopped using {which} as the default"),
        _ => return None,
    })
}

/// An `edited` entry that moved an epic between initiatives or a story between epics: `fields` names the parent,
/// `from.<level>` and `to.<level>` the keys it left and joined (null for none). `None` for any other edit.
fn edit_move(payload: &Value) -> Option<String> {
    let fields = payload.get("fields")?.as_array()?;
    let level = ["initiative", "epic"]
        .into_iter()
        .find(|l| fields.iter().any(|f| f.as_str() == Some(l)))?;
    let side = |s: &str| payload.get(s).and_then(|o| field(o, level));
    match (side("from"), side("to")) {
        (Some(from), Some(to)) => Some(format!("edited and moved from {level} {from} to {to}")),
        (None, Some(to)) => Some(format!("edited and moved to {level} {to}")),
        (Some(from), None) => Some(format!("edited and taken out of {level} {from}")),
        (None, None) => None,
    }
}

/// A `closed` entry that closed an epic (kb/ADR-0036): how it ended, and for a merge the epic it went into. None for
/// a sprint's or a decision's `closed`, whose payloads carry no resolution, so they read as the plain action.
fn epic_closed(payload: &Value) -> Option<String> {
    match field(payload, "resolution")? {
        r @ ("completed" | "dropped") => Some(format!("closed as {r}")),
        "merged" => Some(field(payload, "merged_into").map_or_else(
            || "merged into another epic".into(),
            |into| format!("merged into epic {into}"),
        )),
        _ => None,
    }
}

/// A `moved` entry: the state moved to (with the resolution for done) and the owner when the move made its mover the
/// owner (kb/ADR-0027 R6).
fn moved(payload: &Value) -> Option<String> {
    let to = field(payload, "to")?;
    let resolution = field(payload, "resolution")
        .filter(|_| to == "done")
        .map_or(String::new(), |r| format!(" ({})", r.replace('_', " ")));
    let owner = field(payload, "owner").map_or(String::new(), |o| format!(", now owned by {o}"));
    Some(format!(
        "moved to {}{resolution}{owner}",
        to.replace('_', " ")
    ))
}

#[cfg(test)]
mod tests {
    use super::text;
    use serde_json::{Value, json};

    /// Each action's words for the payloads its writers record, and an older or unreadable payload read as the plain
    /// action. Catches a payload field the words ignore or a wording that differs from what people were shown.
    #[test]
    fn every_entry_says_what_changed() {
        let promise = |on: &str, to: Value, previous: Value| json!({"item_type": "story", "on": on, "to": to, "previous": previous});
        let was = json!({"on": "2026-11-20", "to": "Acme"});
        let cases = [
            (
                "attachment_added",
                json!({"filename": "shot.png"}),
                "added attachment shot.png",
            ),
            ("attachment_removed", Value::Null, "deleted attachment"),
            (
                "promised",
                promise("2026-11-20", json!("Acme"), Value::Null),
                "promised by 20 Nov 2026 to Acme",
            ),
            (
                "promised",
                promise("2026-11-27", json!("Acme"), was.clone()),
                "changed the promise to 27 Nov 2026",
            ),
            (
                "promised",
                promise("2026-11-27", json!("Beta"), was.clone()),
                "changed the promise to 27 Nov 2026 and its recipient to Beta",
            ),
            (
                "promised",
                promise("2026-11-27", Value::Null, was.clone()),
                "changed the promise to 27 Nov 2026 and removed its recipient",
            ),
            (
                "promised",
                promise("2026-11-20", json!("Beta"), was.clone()),
                "changed the promise's recipient to Beta",
            ),
            (
                "promised",
                promise("2026-11-20", Value::Null, was.clone()),
                "removed the promise's recipient",
            ),
            (
                "promised",
                promise("2026-11-20", json!("Acme"), was.clone()),
                "promised by 20 Nov 2026 to Acme",
            ),
            ("promised", Value::Null, "promised"),
            (
                "promise_cleared",
                json!({"previous": was}),
                "cleared the promise",
            ),
            (
                "item_link_added",
                json!({"type": "relates_to", "from": "ABC-3", "to": "ABC-9"}),
                "added item link: ABC-3 relates to ABC-9",
            ),
            (
                "item_link_removed",
                json!({"type": "blocks", "from": "ABC-12", "to": "ABC-7"}),
                "removed item link",
            ),
            (
                "web_link_removed",
                json!({"title": "Scenario page", "url": "https://example.com/s"}),
                "removed web link Scenario page (https://example.com/s)",
            ),
            ("web_link_added", json!({"title": ""}), "added web link"),
            (
                "brief_template_edited",
                json!({"level": "initiative", "name": "Scenario", "from": "Old name"}),
                "edited the initiative brief template Scenario (was Old name)",
            ),
            (
                "brief_template_default_set",
                json!({"level": "epic", "name": "Tech debt"}),
                "made the epic brief template Tech debt the default",
            ),
            (
                "brief_template_renamed",
                json!({}),
                "brief template renamed",
            ),
            (
                "edited",
                json!({"fields": ["epic"], "from": {"epic": "ABC-3"}, "to": {"epic": "ABC-9"}}),
                "edited and moved from epic ABC-3 to ABC-9",
            ),
            (
                "edited",
                json!({"fields": ["initiative"], "from": {"initiative": null}, "to": {"initiative": "ABC-9"}}),
                "edited and moved to initiative ABC-9",
            ),
            (
                "edited",
                json!({"fields": ["epic"], "from": {"epic": "ABC-3"}, "to": {"epic": null}}),
                "edited and taken out of epic ABC-3",
            ),
            ("edited", json!({"fields": ["title"]}), "edited"),
            (
                "closed",
                json!({"resolution": "completed"}),
                "closed as completed",
            ),
            (
                "closed",
                json!({"resolution": "dropped"}),
                "closed as dropped",
            ),
            (
                "closed",
                json!({"resolution": "merged", "merged_into": "ABC-9", "moved": ["ABC-7"]}),
                "merged into epic ABC-9",
            ),
            (
                "closed",
                json!({"reason": "x", "kind": "withdrawn"}),
                "closed",
            ),
            (
                "reopened",
                json!({"was": {"resolution": "completed"}}),
                "reopened",
            ),
            (
                "moved",
                json!({"from": "todo", "to": "in_progress", "owner": "ann@example.com"}),
                "moved to in progress, now owned by ann@example.com",
            ),
            (
                "moved",
                json!({"from": "testing", "to": "done", "resolution": "completed"}),
                "moved to done (completed)",
            ),
            ("moved", Value::Null, "moved"),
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
            ("unblocked", json!({}), "unblocked"),
            ("urgent_cleared", json!({}), "cleared the urgent mark"),
            (
                "goal_linked",
                json!({"client": "chatgpt.com"}),
                "goal linked via chatgpt.com",
            ),
            (
                "moved",
                json!({"to": "in_review", "client": "claude.ai"}),
                "moved to in review via claude.ai",
            ),
        ];
        for (action, payload, want) in cases {
            assert_eq!(text(action, &payload), want, "{action} {payload}");
        }
    }
}
