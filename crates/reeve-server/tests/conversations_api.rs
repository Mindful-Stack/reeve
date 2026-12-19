mod common;
use common::*;
use serde_json::json;

/// An interactive token for `email` (allowed by domain), issued as tests/api.rs does for its extra accounts.
#[allow(dead_code)]
async fn token(h: &Harness, email: &str) -> String {
    let log = reeve_activity::make_activity_store(h.state.pool.clone());
    reeve_identity::issue_token(
        &h.state.pool,
        &*h.state.tokens,
        &*log,
        &reeve_identity::AccessPolicy::floor_only(&h.state.identity),
        "test",
        reeve_protocol::Via::Interactive,
        email,
        reeve_identity::TokenKind::Interactive,
        "t",
        None,
        chrono::Utc::now(),
    )
    .await
    .unwrap()
    .secret
}

/// A story under a ready epic, created by the admin; its key.
async fn new_story(h: &Harness, idem: &str) -> String {
    let epic = ready_epic(h, &format!("{idem}-epic")).await;
    key(&post(
        h,
        "/api/v1/stories",
        json!({"idempotency_key": idem, "title": "S", "kind": "chore", "epic": epic, "criteria": [], "labels": []}),
    )
    .await)
}

/// Catches: a local agent session sent to anyone but its author, in any view of the comments: both comment
/// routes and the story context (which also serves MCP `get_story`). kb/ADR-0034 R5. The reader is the admin:
/// being an admin does not make you the author.
#[tokio::test]
async fn only_the_author_reads_a_local_agent_session_in_every_view() {
    let h = harness().await;
    let s = new_story(&h, "s1").await;
    let (st, posted) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "from my agent", "local_agent_session": "  sess-1  "})),
    )
    .await;
    assert_eq!(st, 200, "{posted}");
    assert_eq!(
        posted["value"][0]["local_agent_session"], "sess-1",
        "the author reads it back, trimmed"
    );
    for path in [
        format!("/api/v1/items/{s}/comments"),
        format!("/api/v1/stories/{s}/comments"),
    ] {
        let cs = api(&h, &h.admin_token, &path).await;
        assert_eq!(cs[0]["agent"], true, "{path}");
        assert!(cs[0]["local_agent_session"].is_null(), "{path}: {cs}");
    }
    let ctx = api(&h, &h.admin_token, &format!("/api/v1/stories/{s}/context")).await;
    assert!(ctx["comments"][0]["local_agent_session"].is_null(), "{ctx}");
}

/// Catches: the story route keeping its own path that skips the conversation (it must go through the action).
#[tokio::test]
async fn the_story_route_accepts_a_reply() {
    let h = harness().await;
    let s = new_story(&h, "s2").await;
    let first = post(
        &h,
        &format!("/api/v1/stories/{s}/comments"),
        json!({"body": "purpose"}),
    )
    .await;
    let root = first[0]["id"].as_i64().unwrap();
    let after = post(
        &h,
        &format!("/api/v1/stories/{s}/comments"),
        json!({"body": "reply", "reply_to": root}),
    )
    .await;
    assert_eq!(after.as_array().unwrap().last().unwrap()["thread_id"], root);
}
