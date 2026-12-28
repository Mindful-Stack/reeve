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
/// without a target or into itself, and a target or a move without a merge, are validation errors. Catches a refusal sent as a bare error, which a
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
    for body in [
        json!({"resolution": "merged"}),
        json!({"resolution": "dropped", "merged_into": other}),
        json!({"resolution": "completed", "move_stories": true}),
        json!({"resolution": "merged", "merged_into": e, "move_stories": true}),
    ] {
        let (st, b) = post(&h, &format!("/api/v1/epics/{e}/close"), body.clone()).await;
        assert_eq!((st, &b["code"]), (400, &json!("validation")), "{body} {b}");
    }
}

/// kb/ADR-0036 R7: a closed epic refuses a new brief with the refusal a closed epic gives a story;
/// reopened, its brief is editable again. Catches a brief rewritten on a closed epic, and one still refused after a
/// reopen.
#[tokio::test]
async fn a_closed_epic_refuses_a_new_brief_until_it_is_reopened() {
    let h = harness().await;
    let e = epic(&h, "Shut").await;
    let (st, b) = post(
        &h,
        &format!("/api/v1/epics/{e}/close"),
        json!({"resolution": "completed"}),
    )
    .await;
    assert_eq!(st, 200, "{b}");
    let path = format!("/api/v1/epics/{e}");
    let patch = |version: i64| {
        call(
            &h.app,
            Some(&h.admin_token),
            "PATCH",
            &path,
            Some(json!({"version": version, "brief": "rewritten"})),
        )
    };
    let (st, b) = patch(2).await;
    assert_eq!(st, 422, "{b}");
    assert_eq!(
        b,
        json!({"outcome": "refused", "overridable": false,
               "reasons": [{"reason": "epic_closed", "epic": e}]})
    );
    assert_eq!(
        get(&h, &format!("/api/v1/epics/{e}")).await["value"]["brief"],
        ""
    );

    let (st, b) = post(&h, &format!("/api/v1/epics/{e}/reopen"), json!({})).await;
    assert_eq!(st, 200, "{b}");
    let (st, b) = patch(3).await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["value"]["brief"], "rewritten");
}

/// The production activity writer, paused once after it records the first entry whose action is `pause_on`: the
/// activity log's advisory lock and every row lock its transaction took are then held.
struct GateOverStore {
    inner: std::sync::Arc<dyn reeve_planning::ActivitySink>,
    pause_on: std::sync::Mutex<Option<&'static str>>,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
#[async_trait::async_trait]
impl reeve_planning::ActivitySink for GateOverStore {
    async fn record(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        rec: reeve_planning::ActivityRecord,
    ) -> Result<(), reeve_planning::RepoError> {
        let hit = {
            let mut p = self.pause_on.lock().unwrap();
            let hit = *p == Some(rec.action);
            if hit {
                *p = None;
            }
            hit
        };
        self.inner.record(tx, rec).await?;
        if hit {
            self.entered.notify_one();
            self.release.notified().await;
        }
        Ok(())
    }
}

/// Waits until a session of this database waits on a lock.
async fn a_write_waits_on_a_lock(pool: &sqlx::PgPool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no write ever waited on a lock"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A merge and an edit of one of the stories it moves, with the production activity writer (Codex round 3): the merge
/// is paused at its first entry, the edit is started and waits on a lock the merge holds, then the merge goes on.
/// Catches a merge that records a moved story's entry (taking the activity log's lock) before it locks the next
/// story: the edit then holds that story and waits for the log, the merge waits for the story, and PostgreSQL
/// aborts one with a deadlock (40P01), an HTTP 500.
#[tokio::test]
async fn a_merge_and_an_edit_of_a_story_it_moves_never_deadlock() {
    let h = harness().await;
    let from = epic(&h, "Deadlock from").await;
    let into = epic(&h, "Deadlock into").await;
    let a = story(&h, "Deadlock a", &from).await;
    let b = story(&h, "Deadlock b", &from).await;
    let gate = std::sync::Arc::new(GateOverStore {
        inner: h.state.handlers.activity.clone(),
        pause_on: std::sync::Mutex::new(Some("edited")),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let handlers = reeve_planning::Handlers {
        activity: gate.clone(),
        ..h.state.handlers.clone()
    };
    let ctx = reeve_planning::Ctx {
        client: None,
        actor: "dan@example.com".into(),
        via: reeve_protocol::Via::Interactive,
        now: chrono::Utc::now(),
    };
    let key = |k: &str| -> reeve_protocol::Key { k.parse().unwrap() };
    let (from_k, into_k, b_k) = (key(&from), key(&into), key(&b));
    let close = handlers.close_epic(
        &ctx,
        &from_k,
        reeve_planning::Closing::Merged {
            into: into_k,
            move_stories: true,
        },
    );
    let edit = async {
        tokio::time::timeout(std::time::Duration::from_secs(10), gate.entered.notified())
            .await
            .expect("the merge never reached its entry");
        let (r, ()) = tokio::join!(
            handlers.edit_story(
                &ctx,
                &b_k,
                1,
                Some("Retitled".into()),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None
            ),
            async {
                a_write_waits_on_a_lock(&h.state.handlers.pool).await;
                gate.release.notify_one();
            }
        );
        r
    };
    let (closed, edited) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::join!(close, edit)
    })
    .await
    .expect("neither finished");
    let (_, moved) = closed.expect("the merge succeeds");
    assert_eq!(moved.len(), 2, "{moved:?}, a = {a}");
    // Both stories were moved before the edit began, so its version 1 is stale: a conflict naming version 2, never a
    // database error and never a write over the move.
    match edited {
        Err(reeve_planning::HandlerError::Conflict { current: 2 }) => {}
        other => panic!("the edit answered {other:?}"),
    }
    let stored = handlers.get_story(&b_k).await.unwrap();
    assert_eq!(stored.epic().map(ToString::to_string), Some(into.clone()));
    assert_eq!(stored.title(), "Deadlock b");
}
