//! Closing and reopening an epic over the API (GRA-570): the routes, the refusal's envelope, the list's default and
//! `include_closed`, and the activity entry.
mod common;
use common::*;
use serde_json::{Value, json};

async fn post(h: &Harness, path: &str, body: Value) -> (u16, Value) {
    call(&h.app, Some(&h.admin_token), "POST", path, Some(body)).await
}
async fn get(h: &Harness, path: &str) -> Value {
    let (st, b) = call(&h.app, Some(&h.admin_token), "GET", path, None).await;
    assert_eq!(st, 200, "{path}: {b}");
    b
}
async fn epic(h: &Harness, title: &str) -> String {
    let (st, b) = post(
        h,
        "/api/v1/epics",
        json!({"idempotency_key": format!("e-{title}"), "title": title, "brief": ""}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}
async fn story(h: &Harness, title: &str, epic: &str) -> String {
    let (st, b) = post(
        h,
        "/api/v1/stories",
        json!({"idempotency_key": format!("s-{title}"), "title": title, "kind": "story", "epic": epic, "criteria": [], "labels": []}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}
fn keys(list: &Value) -> Vec<String> {
    list["value"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["key"].as_str().unwrap().to_string())
        .collect()
}

/// Catches a close route that answers without the closing or the moved stories, a list that still shows a closed
/// epic by default or drops it under `include_closed`, a read by key that loses it, and a reopen route that leaves
/// the closing behind.
#[tokio::test]
async fn an_epic_is_closed_left_out_of_the_list_read_by_key_and_reopened() {
    let h = harness().await;
    let from = epic(&h, "Old").await;
    let into = epic(&h, "New").await;
    let s = story(&h, "Moved", &from).await;

    let (st, b) = post(
        &h,
        &format!("/api/v1/epics/{from}/close"),
        json!({"resolution": "merged", "merged_into": into, "move_stories": true}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let closed = &b["value"]["epic"]["closed"];
    assert_eq!(closed["resolution"], "merged");
    assert_eq!(closed["merged_into"], into.as_str());
    assert!(closed["by"].is_string(), "{closed}");
    assert_eq!(b["value"]["moved"], json!([s]));
    assert_eq!(b["value"]["epic"]["version"], 2);

    assert_eq!(keys(&get(&h, "/api/v1/epics").await), vec![into.clone()]);
    assert_eq!(
        keys(&get(&h, "/api/v1/epics?include_closed=true").await),
        vec![from.clone(), into.clone()]
    );
    let one = get(&h, &format!("/api/v1/epics/{from}")).await;
    assert_eq!(one["value"]["closed"]["resolution"], "merged");
    assert_eq!(
        get(&h, &format!("/api/v1/stories/{s}")).await["value"]["epic"],
        into.as_str()
    );
    let entries = get(
        &h,
        &format!("/api/v1/activity?entity_key={from}&action=closed"),
    )
    .await;
    assert_eq!(entries["value"].as_array().unwrap().len(), 1, "{entries}");

    let (st, b) = post(&h, &format!("/api/v1/epics/{from}/reopen"), json!({})).await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["value"]["closed"], Value::Null);
    assert_eq!(b["value"]["version"], 3);
    assert_eq!(keys(&get(&h, "/api/v1/epics").await), vec![from, into]);
}

/// Criterion 3 on the wire: a refusal (HTTP 422, the CLI's exit 2) naming the open stories, not overridable. A merge
/// target given with another resolution is a validation error. Catches a refusal sent as a bare error, which a
/// client could not list the stories from.
#[tokio::test]
async fn closing_with_open_stories_is_refused_naming_them() {
    let h = harness().await;
    let e = epic(&h, "Busy").await;
    let s = story(&h, "Open", &e).await;
    let (st, b) = post(
        &h,
        &format!("/api/v1/epics/{e}/close"),
        json!({"resolution": "completed"}),
    )
    .await;
    assert_eq!(st, 422, "{b}");
    assert_eq!(
        b,
        json!({"outcome": "refused", "overridable": false,
               "reasons": [{"reason": "epic_has_open_stories", "stories": [s]}]})
    );
    let other = epic(&h, "Other").await;
    let (st, b) = post(
        &h,
        &format!("/api/v1/epics/{e}/close"),
        json!({"resolution": "dropped", "merged_into": other}),
    )
    .await;
    assert_eq!(st, 400, "{b}");
    assert_eq!(b["code"], "validation");
}
