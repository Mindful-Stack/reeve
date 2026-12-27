mod common;
use common::*;
use serde_json::json;

/// An interactive token for `email` (allowed by domain), issued as tests/api.rs does for its extra accounts.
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
    // The admin's own add responses carry bob's comment too: still redacted.
    for (i, path) in [
        format!("/api/v1/stories/{s}/comments"),
        format!("/api/v1/items/{s}/comments"),
    ]
    .into_iter()
    .enumerate()
    {
        let after = post(&h, &path, json!({"body": format!("admin {i}")})).await;
        assert_eq!(after[0]["agent"], true, "{path}");
        assert!(after[0]["local_agent_session"].is_null(), "{path}: {after}");
    }
    // A required decision's comments are redacted on the list and on the add response.
    let d = post(
        &h,
        "/api/v1/decisions",
        json!({"idempotency_key": "d1", "on": s, "title": "Pricing", "decider": "dan@example.com"}),
    )
    .await;
    let id = d["id"].as_i64().unwrap();
    let (st, _) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/decisions/{id}/comments"),
        Some(json!({"body": "bob on a decision", "local_agent_session": "sess-2"})),
    )
    .await;
    assert_eq!(st, 200);
    let list = api(
        &h,
        &h.admin_token,
        &format!("/api/v1/decisions/{id}/comments"),
    )
    .await;
    assert_eq!(list[0]["agent"], true);
    assert!(list[0]["local_agent_session"].is_null(), "{list}");
    let after = post(
        &h,
        &format!("/api/v1/decisions/{id}/comments"),
        json!({"body": "admin reply"}),
    )
    .await;
    assert!(after[0]["local_agent_session"].is_null(), "{after}");
}

/// Catches: the export (the readable record) carrying a session its author alone may read (kb/ADR-0034 R5).
#[tokio::test]
async fn the_export_keeps_that_a_session_was_declared_but_not_the_session() {
    let h = harness().await;
    let s = new_story(&h, "s3").await;
    let (st, _) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "from my agent", "local_agent_session": "sess-3"})),
    )
    .await;
    assert_eq!(st, 200);
    let exp = api(&h, &h.admin_token, "/api/v1/export").await;
    let c = &exp["comments"][0];
    assert_eq!(c["agent"], true, "{c}");
    assert!(c["local_agent_session"].is_null(), "{c}");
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

/// Catches: an ask of someone not on the allowlist (kb/ADR-0034 R2: the owner check).
#[tokio::test]
async fn an_ask_names_allowed_people_only() {
    let h = harness().await;
    let s = new_story(&h, "a1").await;
    let (st, body) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "q", "ask": ["stranger@elsewhere.org"]})),
    )
    .await;
    assert_eq!(st, 400, "{body}");
    assert_eq!(rows(&h, "asks").await, 0);
    let (st, body) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "q", "mention": ["stranger@elsewhere.org"]})),
    )
    .await;
    assert_eq!(st, 400, "{body}");
    assert_eq!(rows(&h, "comment_mentions").await, 0);
}

/// Catches: a withdraw that lets the person asked close someone else's ask, that refuses an admin who is not the
/// asker, or that refuses the asker.
#[tokio::test]
async fn withdraw_is_the_askers_or_an_admins() {
    let h = harness().await;
    let eva = token(&h, "eva@example.com").await;
    let s = new_story(&h, "a2").await;
    let (_, cs) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "q", "ask": ["eva@example.com"]})),
    )
    .await;
    let ask = cs["value"][0]["id"].as_i64().unwrap();
    let path = format!("/api/v1/asks/{ask}/withdraw");
    assert_eq!(
        call(&h.app, Some(&eva), "POST", &path, Some(json!({})))
            .await
            .0,
        403
    );
    assert_eq!(
        call(&h.app, Some(&h.admin_token), "POST", &path, Some(json!({})))
            .await
            .0,
        200
    );
    // The asker withdraws their own ask, without being an admin.
    let (_, cs) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "q again", "ask": ["eva@example.com"]})),
    )
    .await;
    let last = cs["value"].as_array().unwrap().last().unwrap();
    assert_eq!(last["body"], "q again");
    let again = last["id"].as_i64().unwrap();
    assert_eq!(
        call(
            &h.app,
            Some(&h.victim_token),
            "POST",
            &format!("/api/v1/asks/{again}/withdraw"),
            Some(json!({}))
        )
        .await
        .0,
        200
    );
}

/// Catches: /waiting that lists asks waiting on someone else, or that defaults to anyone but the caller.
#[tokio::test]
async fn waiting_defaults_to_the_caller() {
    let h = harness().await;
    let eva = token(&h, "eva@example.com").await;
    let s = new_story(&h, "a3").await;
    let (st, _) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "q", "ask": [" Eva@Example.COM "]})),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        api(&h, &eva, "/api/v1/waiting")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        api(&h, &h.victim_token, "/api/v1/waiting")
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        api(&h, &h.victim_token, "/api/v1/waiting?on=eva@example.com")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // A blank `on` is the caller's own.
    assert_eq!(
        api(&h, &eva, "/api/v1/waiting?on=")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Catches: an MCP call that tries to answer an ask and is not refused (kb/ADR-0034 R3). The ask stays open.
/// Today MCP's input refuses `reply_to` and `answers` as unknown fields; the R3 rule itself is pinned by the planning handler test.
#[tokio::test]
async fn an_mcp_reply_never_answers() {
    let h = mcp_harness().await;
    let eva_mcp = issue_mcp_token(&h, "eva@example.com").await.secret;
    let s = new_story(&h, "a4").await;
    let (st, cs) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "q", "ask": ["eva@example.com"]})),
    )
    .await;
    assert_eq!(st, 200);
    let ask = cs["value"][0]["id"].as_i64().unwrap();
    refusal(
        &h,
        &eva_mcp,
        "add_comment",
        json!({"idempotency_key": "m1", "item": s, "body": "yes", "reply_to": ask, "answers": ask}),
    )
    .await;
    let eva = token(&h, "eva@example.com").await;
    assert_eq!(
        api(&h, &eva, "/api/v1/waiting")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Catches (GRA-1054): edit and removal routes that let anyone but the author change a comment, an admin included,
/// that answer something other than the item's comments, or that lose the redaction of sessions on the way back.
#[tokio::test]
async fn only_the_author_edits_or_removes_through_the_api() {
    let h = harness().await;
    let s = new_story(&h, "s-edit").await;
    let (st, posted) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &format!("/api/v1/items/{s}/comments"),
        Some(json!({"body": "teh plan", "local_agent_session": "sess-9"})),
    )
    .await;
    assert_eq!(st, 200, "{posted}");
    let id = posted["value"][0]["id"].as_i64().unwrap();
    let path = format!("/api/v1/comments/{id}");
    // The admin is not the author: refused like anyone else, and nothing changes.
    let (st, body) = call(
        &h.app,
        Some(&h.admin_token),
        "PATCH",
        &path,
        Some(json!({"body": "admin's"})),
    )
    .await;
    // The refusal says why, so the caller is not told to sign in again.
    let why = Some("only the comment's author can change it");
    assert_eq!(
        (st, body["code"].as_str(), body["message"].as_str()),
        (403, Some("forbidden"), why),
        "{body}"
    );
    let (st, body) = call(&h.app, Some(&h.admin_token), "DELETE", &path, None).await;
    assert_eq!(
        (st, body["code"].as_str(), body["message"].as_str()),
        (403, Some("forbidden"), why),
        "{body}"
    );
    let cs = api(&h, &h.admin_token, &format!("/api/v1/items/{s}/comments")).await;
    assert_eq!(cs[0]["body"], "teh plan");
    // The author edits: the answer is the item's comments, marked edited, the session still theirs alone.
    let (st, edited) = call(
        &h.app,
        Some(&h.victim_token),
        "PATCH",
        &path,
        Some(json!({"body": "the plan"})),
    )
    .await;
    assert_eq!(st, 200, "{edited}");
    let c = &edited["value"][0];
    assert_eq!(
        (c["id"].as_i64(), c["body"].as_str()),
        (Some(id), Some("the plan"))
    );
    assert!(
        c["edited_at"].is_string() && c["removed_at"].is_null(),
        "{c}"
    );
    assert_eq!(c["local_agent_session"], "sess-9");
    // A blank edit is a validation error.
    let (st, body) = call(
        &h.app,
        Some(&h.victim_token),
        "PATCH",
        &path,
        Some(json!({"body": " "})),
    )
    .await;
    assert_eq!(
        (st, body["code"].as_str()),
        (400, Some("validation")),
        "{body}"
    );
    // The author removes it: a marker without text; a retry answers the same.
    for _ in 0..2 {
        let (st, removed) = call(&h.app, Some(&h.victim_token), "DELETE", &path, None).await;
        assert_eq!(st, 200, "{removed}");
        let c = &removed["value"][0];
        assert_eq!(
            (c["body"].as_str(), c["author"].as_str()),
            (Some(""), Some("bob@example.com"))
        );
        assert!(c["removed_at"].is_string(), "{c}");
    }
    let (st, body) = call(
        &h.app,
        Some(&h.victim_token),
        "PATCH",
        &path,
        Some(json!({"body": "back"})),
    )
    .await;
    assert_eq!(
        (st, body["code"].as_str()),
        (400, Some("validation")),
        "{body}"
    );
    assert!(
        body["message"].as_str().unwrap().contains("removed"),
        "{body}"
    );
    // An admin reading the item still does not see the session.
    let cs = api(&h, &h.admin_token, &format!("/api/v1/items/{s}/comments")).await;
    assert!(cs[0]["local_agent_session"].is_null(), "{cs}");
    // The activity log holds the edit and the removal, neither with any text.
    let acts = api(
        &h,
        &h.admin_token,
        &format!("/api/v1/activity?entity_type=story&entity_key={s}"),
    )
    .await;
    let all = acts.to_string();
    let edit = acts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["action"] == "comment_edited")
        .expect(&all);
    let removal = acts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["action"] == "comment_removed")
        .expect(&all);
    for entry in [edit, removal] {
        assert!(!entry["payload"].to_string().contains("plan"), "{entry}");
    }
    // A comment that does not exist is not found.
    let (st, _) = call(
        &h.app,
        Some(&h.victim_token),
        "DELETE",
        "/api/v1/comments/999999",
        None,
    )
    .await;
    assert_eq!(st, 404);
}

/// Catches (r124): an edit or removal answer that sends another author's local agent session (kb/ADR-0034 R5), or a
/// stale edit not refused as a conflict. The thread holds two authors' sessions; the caller's own comes back, the
/// other's is redacted while its agent flag stays.
#[tokio::test]
async fn edit_and_remove_answers_redact_other_authors_sessions_and_refuse_a_stale_edit() {
    let h = harness().await;
    let s = new_story(&h, "s-redact").await;
    let path = format!("/api/v1/items/{s}/comments");
    post(
        &h,
        &path,
        json!({"body": "admin's", "local_agent_session": "admin-sess"}),
    )
    .await;
    let (st, posted) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        &path,
        Some(json!({"body": "bob's", "local_agent_session": "bob-sess"})),
    )
    .await;
    assert_eq!(st, 200, "{posted}");
    let id = posted["value"][1]["id"].as_i64().unwrap();
    assert_eq!(posted["value"][1]["revision"], 1);
    let check = |answer: &serde_json::Value| {
        let cs = answer["value"].as_array().unwrap();
        assert_eq!(cs.len(), 2, "{answer}");
        assert_eq!(
            (
                cs[0]["agent"].as_bool(),
                cs[0]["local_agent_session"].is_null()
            ),
            (Some(true), true),
            "{answer}"
        );
        assert_eq!(cs[1]["local_agent_session"], "bob-sess", "{answer}");
    };
    let one = format!("/api/v1/comments/{id}");
    let (st, edited) = call(
        &h.app,
        Some(&h.victim_token),
        "PATCH",
        &one,
        Some(json!({"body": "bob's, fixed", "revision": 1})),
    )
    .await;
    assert_eq!(st, 200, "{edited}");
    check(&edited);
    assert_eq!(edited["value"][1]["revision"], 2);
    let (st, stale) = call(
        &h.app,
        Some(&h.victim_token),
        "PATCH",
        &one,
        Some(json!({"body": "an old draft", "revision": 1})),
    )
    .await;
    assert_eq!(
        (st, stale["code"].as_str(), stale["current"].as_i64()),
        (409, Some("conflict"), Some(2)),
        "{stale}"
    );
    let (st, removed) = call(&h.app, Some(&h.victim_token), "DELETE", &one, None).await;
    assert_eq!(st, 200, "{removed}");
    check(&removed);
}
