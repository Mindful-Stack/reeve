//! A write answers the item as its own write left it (GRA-969, the rule GRA-913 set for the edits): another caller's
//! write that lands between the commit and the answer never shows in the answer's version or title.
//!
//! The seam: the router is rebuilt on a pool whose connection hooks land another caller's write on the first
//! connection taken after the write under test has committed (its activity entry, recorded in the write's own
//! transaction, is then visible). Any read of the item after the commit runs after that other write, so an answer
//! built from such a read carries its title and version; an answer built from the write does not. Where a write
//! writes a field on the item's row that no aggregate carries (the urgent mark, the promise, a move's `done_at`), the
//! other write also undoes that field, so an answer that reads it after the commit shows the other write's.
mod common;
use common::*;
use reeve_server::*;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// Another caller's write, armed for the next write under test: retitle the row that write's activity entry names
/// to "Theirs", raise its version, and apply `also` (more `SET` assignments, or empty). `table` is the item's table,
/// `action` the entry the write under test records. `fired` says whether it has landed since last asked.
#[derive(Clone, Default)]
struct Between {
    armed: Arc<Mutex<Option<Armed>>>,
    fired: Arc<AtomicBool>,
}

struct Armed {
    after: i64,
    action: &'static str,
    table: &'static str,
    also: &'static str,
    /// For a write that records no entry (a decision check whose result is unchanged): land once this decision's
    /// stored `checked_at` (as text) is no longer the one given, instead of on an entry.
    checked: Option<(i64, Option<String>)>,
}

/// `also` for a write that sets the urgent mark: the other write clears it.
const CLEARS_MARK: &str = ", urgent_at = NULL, urgent_by = NULL, urgent_reason = NULL";
/// `also` for a write that clears the urgent mark: the other write sets one.
const SETS_MARK: &str =
    ", urgent_at = now(), urgent_by = 'them@example.com', urgent_reason = 'theirs'";
/// `also` for a write that sets a promise: the other write clears it.
const CLEARS_PROMISE: &str =
    ", promised_on = NULL, promised_by = NULL, promised_at = NULL, promised_to = NULL";
/// `also` for a write that clears a promise: the other write sets one.
const SETS_PROMISE: &str = ", promised_on = (now() + interval '200 days')::date, \
    promised_by = 'them@example.com', promised_at = now(), promised_to = NULL";

impl Between {
    async fn arm(&self, h: &Harness, table: &'static str, action: &'static str) {
        self.arm_with(h, table, action, "").await
    }

    async fn arm_with(
        &self,
        h: &Harness,
        table: &'static str,
        action: &'static str,
        also: &'static str,
    ) {
        let after: i64 = sqlx::query_scalar("SELECT COALESCE(max(id), 0) FROM activity")
            .fetch_one(&h.state.pool)
            .await
            .unwrap();
        self.fired.store(false, Ordering::SeqCst);
        *self.armed.lock().unwrap() = Some(Armed {
            after,
            action,
            table,
            also,
            checked: None,
        });
    }

    /// Armed for a decision check that records no entry: the other write lands once the check's new `checked_at`
    /// has committed, and applies `also`.
    async fn arm_on_checked(&self, h: &Harness, id: i64, also: &'static str) {
        let before: Option<String> =
            sqlx::query_scalar("SELECT checked_at::text FROM required_decisions WHERE id = $1")
                .bind(id)
                .fetch_one(&h.state.pool)
                .await
                .unwrap();
        self.fired.store(false, Ordering::SeqCst);
        *self.armed.lock().unwrap() = Some(Armed {
            after: 0,
            action: "",
            table: "required_decisions",
            also,
            checked: Some((id, before)),
        });
    }

    /// Asserts that the other write landed while the write under test was answered: the answer read something after
    /// the commit (the joined data), so the seam was exercised and not skipped.
    fn assert_fired(&self, what: &str) {
        assert!(
            self.fired.swap(false, Ordering::SeqCst),
            "{what}: the other write did not land while the answer was built"
        );
    }

    /// Run on every connection the server takes from its pool: once the armed write's entry is visible (it has
    /// committed), land the other write on this connection, before whatever the server takes it for.
    async fn land(&self, conn: &mut sqlx::PgConnection) -> Result<(), sqlx::Error> {
        let Some((after, action, table, also, checked)) = self
            .armed
            .lock()
            .unwrap()
            .as_ref()
            .map(|a| (a.after, a.action, a.table, a.also, a.checked.clone()))
        else {
            return Ok(());
        };
        let entity: Option<String> = if let Some((id, before)) = checked {
            sqlx::query_scalar(
                "SELECT id::text FROM required_decisions WHERE id = $1 AND checked_at::text IS DISTINCT FROM $2",
            )
            .bind(id)
            .bind(before)
            .fetch_optional(&mut *conn)
            .await?
        } else {
            sqlx::query_scalar(
                "SELECT entity_key FROM activity WHERE id > $1 AND action = $2 ORDER BY id DESC LIMIT 1",
            )
            .bind(after)
            .bind(action)
            .fetch_optional(&mut *conn)
            .await?
        };
        let Some(entity) = entity else {
            return Ok(());
        };
        if self.armed.lock().unwrap().take().is_none() {
            return Ok(());
        }
        let key = if table == "required_decisions" {
            "id::text"
        } else {
            "key"
        };
        sqlx::query(&format!(
            "UPDATE {table} SET title = 'Theirs', version = version + 1{also} WHERE {key} = $1"
        ))
        .bind(entity)
        .execute(&mut *conn)
        .await?;
        self.fired.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// The harness's router rebuilt on a pool that lands `Between`'s write. Every planning read and write goes through
/// that pool; sign-in and tokens keep the harness's own.
async fn interleaved(h: &mut Harness) -> Between {
    let between = Between::default();
    let (b1, b2) = (between.clone(), between.clone());
    let pool = sqlx::postgres::PgPoolOptions::new()
        .test_before_acquire(false)
        .before_acquire(move |conn, _| {
            let b = b1.clone();
            Box::pin(async move { b.land(conn).await.map(|()| true) })
        })
        .after_connect(move |conn, _| {
            let b = b2.clone();
            Box::pin(async move { b.land(conn).await })
        })
        .connect(&h.url)
        .await
        .unwrap();
    let mut state = h.state.clone();
    state.handlers = reeve_planning::Handlers {
        ports: reeve_planning::make_planning_ports(pool.clone()),
        activity: state.handlers.activity.clone(),
        pool: pool.clone(),
        settings: state.handlers.settings.clone(),
    };
    state.pool = pool;
    h.app = app(state);
    between
}

/// A call as the admin that must succeed: its `value`.
async fn ok(h: &Harness, method: &str, path: &str, body: Option<Value>) -> Value {
    let (st, v) = call(&h.app, Some(&h.admin_token), method, path, body).await;
    assert_eq!(st, 200, "{method} {path}: {v}");
    v["value"].clone()
}

/// The control: the other write did land, after the write under test (`version` is the one that write answered).
async fn landed(h: &Harness, path: &str, version: i64) {
    let now = ok(h, "GET", path, None).await;
    assert_eq!(
        (now["title"].as_str(), now["version"].as_i64()),
        (Some("Theirs"), Some(version + 1)),
        "the other write landed after {path}'s write: {now}"
    );
}

/// `(title, version)` of an answer.
fn tv(v: &Value) -> (Option<&str>, Option<i64>) {
    (v["title"].as_str(), v["version"].as_i64())
}

async fn story(h: &Harness, idem: &str, epic: Option<&str>) -> String {
    let v = ok(
        h,
        "POST",
        "/api/v1/stories",
        Some(
            json!({"idempotency_key": idem, "title": "Mine", "kind": "story", "epic": epic,
                    "criteria": ["works"], "labels": []}),
        ),
    )
    .await;
    key(&v)
}

async fn epic(h: &Harness, idem: &str) -> String {
    key(&ok(
        h,
        "POST",
        "/api/v1/epics",
        Some(json!({"idempotency_key": idem, "title": "Mine"})),
    )
    .await)
}

async fn initiative(h: &Harness, idem: &str) -> String {
    key(&ok(
        h,
        "POST",
        "/api/v1/initiatives",
        Some(json!({"idempotency_key": idem, "title": "Mine", "horizon": "Now"})),
    )
    .await)
}

/// Moving a story, over the chat tool and over the route, answers the version its move wrote, and a move to done
/// answers the `done_at` it stamped (through the promise it keeps). Catches a move that answers a read after the
/// commit: it would carry "Theirs", the version after the other write, and the other write's `done_at`, which makes
/// the promise late.
#[tokio::test]
async fn a_move_answers_the_story_its_move_left() {
    let mut h = mcp_harness().await;
    let e = ready_epic(&h, "mv-e").await;
    let s = story(&h, "mv-s", Some(&e)).await;
    let on = (chrono::Utc::now().date_naive() + chrono::Days::new(60)).to_string();
    ok(
        &h,
        "POST",
        &format!("/api/v1/stories/{s}/promise"),
        Some(json!({"on": on})),
    )
    .await;
    let between = interleaved(&mut h).await;

    // The chat tool: its receipt is the story as its move left it.
    let token = issue_mcp_token(&h, "dan@example.com").await.secret;
    between.arm(&h, "stories", "moved").await;
    let receipt = answer(
        &h,
        &token,
        "move_story",
        json!({"key": s, "to": "in_progress", "version": 1}),
    )
    .await;
    between.assert_fired("move_story");
    assert_eq!(
        (
            receipt["title"].as_str(),
            receipt["version"].as_i64(),
            receipt["delivery"].as_str()
        ),
        (Some("Mine"), Some(2), Some("in_progress")),
        "this move's title and version: {receipt}"
    );
    landed(&h, &format!("/api/v1/stories/{s}"), 2).await;

    // The route, to done: the other write moves `done_at` past the promised day.
    between
        .arm_with(
            &h,
            "stories",
            "moved",
            ", done_at = now() + interval '90 days'",
        )
        .await;
    let moved = ok(
        &h,
        "POST",
        &format!("/api/v1/stories/{s}/move"),
        Some(json!({"version": 3, "to": "done", "resolution": "completed"})),
    )
    .await;
    between.assert_fired("move");
    assert_eq!(tv(&moved), (Some("Theirs"), Some(4)), "{moved}");
    assert_eq!(moved["delivery"], "done");
    assert_eq!(
        moved["promise"]["state"], "kept",
        "the promise as this move's done_at keeps it: {moved}"
    );
    landed_title(&h, &format!("/api/v1/stories/{s}"), 5).await;
}

/// A move to done of a marked, promised story under a marked epic answers its own mark and promise as the move left
/// the row, and its urgency from the delivery the move wrote (kb/ADR-0024 R5: a mark on a done story makes nothing
/// urgent, and an epic's mark skips its done stories). The other write reopens the story, clears its promise and
/// replaces its mark. Catches a move whose answer reads the mark, the promise or the story's delivery after the
/// commit: it would say `delivery: done` beside `urgent_mark.done: false`, list the story or its epic as an urgent
/// source, and carry the other write's mark and no promise.
#[tokio::test]
async fn a_move_answers_the_mark_and_promise_its_move_left() {
    let mut h = harness().await;
    let e = epic(&h, "mvu-e").await;
    ok(
        &h,
        "POST",
        &format!("/api/v1/epics/{e}/urgent"),
        Some(json!({"reason": "the epic's"})),
    )
    .await;
    let s = story(&h, "mvu-s", Some(&e)).await;
    let on = (chrono::Utc::now().date_naive() + chrono::Days::new(60)).to_string();
    ok(
        &h,
        "POST",
        &format!("/api/v1/stories/{s}/promise"),
        Some(json!({"on": on})),
    )
    .await;
    ok(
        &h,
        "POST",
        &format!("/api/v1/stories/{s}/urgent"),
        Some(json!({"reason": "mine"})),
    )
    .await;
    let between = interleaved(&mut h).await;
    between
        .arm_with(
            &h,
            "stories",
            "moved",
            ", delivery = 'in_progress', resolution = NULL, done_at = NULL, \
             urgent_at = now(), urgent_by = 'them@example.com', urgent_reason = 'theirs', \
             promised_on = NULL, promised_by = NULL, promised_at = NULL, promised_to = NULL",
        )
        .await;
    let moved = ok(
        &h,
        "POST",
        &format!("/api/v1/stories/{s}/move"),
        Some(json!({"version": 1, "to": "done", "resolution": "dropped",
                    "override_reason": "not needed"})),
    )
    .await;
    between.assert_fired("move");
    assert_eq!(tv(&moved), (Some("Mine"), Some(2)), "{moved}");
    assert_eq!(moved["delivery"], "done", "{moved}");
    assert_eq!(
        (
            moved["urgent_mark"]["reason"].as_str(),
            moved["urgent_mark"]["done"].as_bool()
        ),
        (Some("mine"), Some(true)),
        "the mark as the move left it, on a done story: {moved}"
    );
    assert_eq!(
        moved["urgent_sources"],
        json!([]),
        "neither its own mark nor its epic's makes a done story urgent: {moved}"
    );
    assert_eq!(
        moved.pointer("/promise/on").and_then(Value::as_str),
        Some(on.as_str()),
        "the promise as the move left it: {moved}"
    );
    landed(&h, &format!("/api/v1/stories/{s}"), 2).await;
}

/// After a second retitle to "Theirs", the version only tells the writes apart.
async fn landed_title(h: &Harness, path: &str, version: i64) {
    let now = ok(h, "GET", path, None).await;
    assert_eq!(now["version"].as_i64(), Some(version), "{now}");
}

/// Ranking a story answers the version and the rank its rerank wrote. Catches a rank that answers a read after the
/// commit (the other write's title and version), and one that answers the story as it was before the rank (rank 0).
#[tokio::test]
async fn a_rank_answers_the_story_its_rank_left() {
    let mut h = harness().await;
    let first = story(&h, "rk-1", None).await;
    let _second = story(&h, "rk-2", None).await;
    let between = interleaved(&mut h).await;
    between.arm(&h, "stories", "reranked").await;
    // The first story to the end: its rank goes from 0 to 1, so a stale rank (the story before the rank) shows.
    let ranked = ok(
        &h,
        "POST",
        &format!("/api/v1/stories/{first}/rank"),
        Some(json!({"version": 1})),
    )
    .await;
    between.assert_fired("rank");
    assert_eq!(tv(&ranked), (Some("Mine"), Some(2)), "{ranked}");
    assert_eq!(
        ranked["rank"].as_i64(),
        Some(1),
        "the rank this rerank wrote: {ranked}"
    );
    landed(&h, &format!("/api/v1/stories/{first}"), 2).await;
}

/// The discovery mark on an epic and on an initiative answers the version the mark wrote. Catches a mark that
/// answers a read after the commit.
#[tokio::test]
async fn a_discovery_mark_answers_the_item_its_mark_left() {
    let mut h = harness().await;
    let e = epic(&h, "dm-e").await;
    let i = initiative(&h, "dm-i").await;
    let between = interleaved(&mut h).await;
    for (table, path) in [
        ("epics", format!("/api/v1/epics/{e}")),
        ("initiatives", format!("/api/v1/initiatives/{i}")),
    ] {
        between.arm(&h, table, "discovery_marked").await;
        let marked = ok(
            &h,
            "POST",
            &format!("{path}/discovery"),
            Some(json!({"version": 1, "complete": true})),
        )
        .await;
        between.assert_fired(&path);
        assert_eq!(tv(&marked), (Some("Mine"), Some(2)), "{path}: {marked}");
        assert!(!marked["discovery_complete"].is_null(), "{marked}");
        landed(&h, &path, 2).await;
    }
}

/// Setting and clearing a promise on a story and on an epic answers the item as it was when the promise was
/// written: a promise raises no version, so the version is the one the row had then. Catches a promise write that
/// answers a read after the commit.
#[tokio::test]
async fn a_promise_answers_the_item_as_its_write_left_it() {
    let mut h = harness().await;
    let s = story(&h, "pr-s", None).await;
    let e = epic(&h, "pr-e").await;
    let between = interleaved(&mut h).await;
    let on = (chrono::Utc::now().date_naive() + chrono::Days::new(60)).to_string();
    // Where each level's DTO shows its own promise's date.
    for (table, path, field, own_on) in [
        (
            "stories",
            format!("/api/v1/stories/{s}"),
            "story",
            "/promise/on",
        ),
        (
            "epics",
            format!("/api/v1/epics/{e}"),
            "epic",
            "/promise/fact/on",
        ),
    ] {
        between
            .arm_with(&h, table, "promised", CLEARS_PROMISE)
            .await;
        let set = ok(
            &h,
            "POST",
            &format!("{path}/promise"),
            Some(json!({"on": on})),
        )
        .await;
        between.assert_fired(&path);
        assert_eq!(tv(&set), (Some("Mine"), Some(1)), "{path}: {set}");
        assert_eq!(
            set.pointer(own_on).and_then(Value::as_str),
            Some(on.as_str()),
            "{path}: the promise this write set: {set}"
        );
        landed(&h, &path, 1).await;

        // The other write cleared it: promise again, unarmed, so the clear has one to clear.
        ok(
            &h,
            "POST",
            &format!("{path}/promise"),
            Some(json!({"on": on})),
        )
        .await;
        between
            .arm_with(&h, table, "promise_cleared", SETS_PROMISE)
            .await;
        let cleared = ok(&h, "DELETE", &format!("{path}/promise"), None).await;
        between.assert_fired(&path);
        assert_eq!(cleared["cleared"], true, "{cleared}");
        assert_eq!(
            tv(&cleared[field]),
            (Some("Theirs"), Some(2)),
            "{path}: the row as the clear found it, not after the next write: {cleared}"
        );
        assert!(
            cleared[field]["promise"].is_null(),
            "{path}: no promise, as this clear left it: {cleared}"
        );
        landed_title(&h, &path, 3).await;
    }
}

/// Marking and clearing urgent at all three levels answers the item as it was when the mark was written (a mark
/// raises no version). Catches an urgent write that answers a read after the commit.
#[tokio::test]
async fn an_urgent_mark_answers_the_item_as_its_write_left_it() {
    let mut h = harness().await;
    let s = story(&h, "ur-s", None).await;
    let e = epic(&h, "ur-e").await;
    let i = initiative(&h, "ur-i").await;
    let between = interleaved(&mut h).await;
    for (table, path) in [
        ("stories", format!("/api/v1/stories/{s}")),
        ("epics", format!("/api/v1/epics/{e}")),
        ("initiatives", format!("/api/v1/initiatives/{i}")),
    ] {
        between
            .arm_with(&h, table, "urgent_marked", CLEARS_MARK)
            .await;
        let marked = ok(
            &h,
            "POST",
            &format!("{path}/urgent"),
            Some(json!({"reason": "mine"})),
        )
        .await;
        between.assert_fired(&path);
        assert_eq!(tv(&marked), (Some("Mine"), Some(1)), "{path}: {marked}");
        assert_eq!(
            marked["urgent_mark"]["reason"], "mine",
            "{path}: the mark this write set: {marked}"
        );
        assert!(
            !marked["urgent_sources"].as_array().unwrap().is_empty(),
            "{path}: urgent through its own mark: {marked}"
        );
        landed(&h, &path, 1).await;

        // The other write cleared it: mark again, unarmed, so the clear has one to clear.
        ok(&h, "POST", &format!("{path}/urgent"), Some(json!({}))).await;
        between
            .arm_with(&h, table, "urgent_cleared", SETS_MARK)
            .await;
        let cleared = ok(&h, "DELETE", &format!("{path}/urgent"), None).await;
        between.assert_fired(&path);
        assert_eq!(
            tv(&cleared),
            (Some("Theirs"), Some(2)),
            "{path}: the row as the clear found it: {cleared}"
        );
        assert!(
            cleared["urgent_mark"].is_null(),
            "{path}: no mark, as this clear left it: {cleared}"
        );
        landed_title(&h, &path, 3).await;
    }
}

/// The required-decision writes (edit, link, check with a changed result and with the same one, close) answer the
/// decision as their write left it, read nothing after the commit. Catches a handler that reads the decision again after its commit: its answer would
/// carry "Theirs" and the version after the other write, which `reeve decision edit --json` hands an agent for its
/// next write.
#[tokio::test]
async fn a_decision_write_answers_the_decision_its_write_left() {
    let mut h = harness().await;
    let s = story(&h, "dc-s", None).await;
    let d = ok(
        &h,
        "POST",
        "/api/v1/decisions",
        Some(json!({"idempotency_key": "dc-d", "on": s, "title": "Pick", "decider": "dan@example.com"})),
    )
    .await;
    let id = d["id"].as_i64().unwrap();
    let path = format!("/api/v1/decisions/{id}");
    let between = interleaved(&mut h).await;

    between.arm(&h, "required_decisions", "edited").await;
    let edited = ok(
        &h,
        "PATCH",
        &path,
        Some(json!({"version": 1, "title": "Mine"})),
    )
    .await;
    assert_eq!(tv(&edited), (Some("Mine"), Some(2)), "edit: {edited}");
    landed(&h, &path, 2).await;

    between.arm(&h, "required_decisions", "linked").await;
    let linked = ok(
        &h,
        "POST",
        &format!("{path}/link"),
        Some(json!({"repo": "orion", "path": "docs/adr/0001.md", "record_id": "ADR-0001"})),
    )
    .await;
    assert_eq!(tv(&linked), (Some("Theirs"), Some(4)), "link: {linked}");
    landed_title(&h, &path, 5).await;

    between.arm(&h, "required_decisions", "checked").await;
    let checked = ok(
        &h,
        "POST",
        &format!("{path}/check"),
        Some(json!({"record_id": "ADR-0001", "version": 5, "check": {"kind": "proposed_pr_open"}})),
    )
    .await;
    assert_eq!(tv(&checked), (Some("Theirs"), Some(6)), "check: {checked}");
    landed_title(&h, &path, 7).await;

    // The same result again: the unchanged path records no entry and keeps the version, so the other write lands
    // once this check's `checked_at` has committed, and moves `checked_at` far into the past.
    between
        .arm_on_checked(&h, id, ", checked_at = '2001-01-01T00:00:00Z'")
        .await;
    let asked = chrono::Utc::now();
    let again = ok(
        &h,
        "POST",
        &format!("{path}/check"),
        Some(json!({"record_id": "ADR-0001", "version": 7, "check": {"kind": "proposed_pr_open"}})),
    )
    .await;
    assert_eq!(
        again["version"].as_i64(),
        Some(7),
        "the version this unchanged check kept: {again}"
    );
    let at: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(again["checked_at"].clone()).expect("a checked_at");
    assert!(
        at >= asked - chrono::Duration::seconds(5),
        "this check's own checked_at, not the other write's: {again}"
    );
    landed_title(&h, &path, 8).await;

    between.arm(&h, "required_decisions", "closed").await;
    let closed = ok(
        &h,
        "POST",
        &format!("{path}/close"),
        Some(json!({"kind": "withdrawn", "reason": "not needed"})),
    )
    .await;
    assert_eq!(tv(&closed), (Some("Theirs"), Some(9)), "close: {closed}");
    landed_title(&h, &path, 10).await;
}

/// A fresh create answers the item its insert wrote, at every level and over the chat tool. Catches a create that
/// answers a read after the commit.
#[tokio::test]
async fn a_create_answers_the_item_its_insert_wrote() {
    let mut h = mcp_harness().await;
    let between = interleaved(&mut h).await;
    for (table, path, body) in [
        (
            "stories",
            "/api/v1/stories",
            json!({"idempotency_key": "cr-s", "title": "Mine", "kind": "story", "criteria": [], "labels": []}),
        ),
        (
            "epics",
            "/api/v1/epics",
            json!({"idempotency_key": "cr-e", "title": "Mine"}),
        ),
        (
            "initiatives",
            "/api/v1/initiatives",
            json!({"idempotency_key": "cr-i", "title": "Mine", "horizon": "Now"}),
        ),
    ] {
        between.arm(&h, table, "created").await;
        let made = ok(&h, "POST", path, Some(body)).await;
        between.assert_fired(path);
        assert_eq!(tv(&made), (Some("Mine"), Some(1)), "{path}: {made}");
        landed(&h, &format!("{path}/{}", key(&made)), 1).await;
    }

    let token = issue_mcp_token(&h, "dan@example.com").await.secret;
    between.arm(&h, "stories", "created").await;
    let receipt = answer(
        &h,
        &token,
        "create_story",
        json!({"idempotency_key": "cr-mcp", "title": "Mine", "kind": "story"}),
    )
    .await;
    between.assert_fired("create_story");
    assert_eq!(tv(&receipt), (Some("Mine"), Some(1)), "{receipt}");
    landed(
        &h,
        &format!("/api/v1/stories/{}", receipt["key"].as_str().unwrap()),
        1,
    )
    .await;
}
