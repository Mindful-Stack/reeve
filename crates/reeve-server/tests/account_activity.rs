//! kb/ADR-0019 R6: activity about an account (entity type `user`: sign-ins, tokens, connections, access, disabling)
//! is listed and streamed only to admins and to the account it is about, judged by the entry's subject, not its actor.
//! The harness has an admin (dan) and a member (bob); these tests add a second member, carol.
mod common;
use axum::body::{Body, BodyDataStream};
use axum::http::Request;
use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CAROL: &str = "carol@example.com";

/// Issues carol an interactive token, which writes a `token_issued` entry about her.
async fn carol_token(h: &Harness) -> String {
    carol_token_on(&h.state).await
}

async fn carol_token_on(state: &reeve_server::AppState) -> String {
    let policy = state.access.load(&state.identity).await.unwrap();
    let log: std::sync::Arc<dyn reeve_identity::IdentityActivity> = state.activity.clone();
    reeve_identity::issue_token(
        &state.pool,
        &*state.tokens,
        &*log,
        &policy,
        "test",
        reeve_protocol::Via::Interactive,
        CAROL,
        reeve_protocol::TokenKind::Interactive,
        "c",
        None,
        chrono::Utc::now(),
    )
    .await
    .unwrap()
    .secret
}

/// The admin writes entries about carol (disable, enable: actor dan, subject carol) and about access entries
/// (an outside email and a domain); carol then gets a fresh token (her own tokens died with the disable).
async fn admin_acts_on_carol(h: &Harness) -> String {
    carol_token(h).await;
    for path in [
        format!("/api/v1/users/{CAROL}/disable"),
        format!("/api/v1/users/{CAROL}/enable"),
    ] {
        let (st, body) = call(&h.app, Some(&h.admin_token), "POST", &path, None).await;
        assert_eq!(st, 200, "{body}");
    }
    for value in [
        json!({"kind":"email","value":"erin@other.org"}),
        json!({"kind":"domain","value":"other.net"}),
    ] {
        let (st, body) = call(
            &h.app,
            Some(&h.admin_token),
            "POST",
            "/api/v1/access/entries",
            Some(value),
        )
        .await;
        assert_eq!(st, 200, "{body}");
    }
    carol_token(h).await
}

async fn list(h: &Harness, token: &str, query: &str) -> Vec<Value> {
    let (st, body) = call(
        &h.app,
        Some(token),
        "GET",
        &format!("/api/v1/activity?{query}"),
        None,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    body["value"].as_array().unwrap().clone()
}

fn account_keys(entries: &[Value]) -> Vec<(String, String)> {
    entries
        .iter()
        .filter(|e| e["entity_type"] == "user")
        .map(|e| {
            (
                e["entity_key"].as_str().unwrap().to_string(),
                e["action"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_member_lists_only_account_entries_about_itself() {
    let h = harness().await;
    let carol = admin_acts_on_carol(&h).await;
    // Catches the leak itself: bob would see dan's tokens, carol's disable and the access entries.
    let bob = account_keys(&list(&h, &h.victim_token, "limit=500").await);
    assert!(
        bob.iter().all(|(key, _)| key == "bob@example.com"),
        "{bob:?}"
    );
    assert!(bob.contains(&("bob@example.com".into(), "token_issued".into())));
    // Catches a filter keyed on the actor: dan wrote these, they are about carol, and carol sees them.
    let carol_sees = account_keys(&list(&h, &carol, "limit=500").await);
    assert!(
        carol_sees.iter().all(|(key, _)| key == CAROL),
        "{carol_sees:?}"
    );
    for action in ["user_disabled", "user_enabled", "token_issued"] {
        assert!(
            carol_sees.contains(&(CAROL.into(), action.into())),
            "{action}: {carol_sees:?}"
        );
    }
    // Asking for another account by name gets nothing either.
    assert!(
        list(
            &h,
            &h.victim_token,
            &format!("entity_type=user&entity_key={CAROL}")
        )
        .await
        .is_empty()
    );
}

#[tokio::test]
async fn an_admin_lists_every_account_entry() {
    let h = harness().await;
    admin_acts_on_carol(&h).await;
    let dan = account_keys(&list(&h, &h.admin_token, "limit=500").await);
    for want in [
        ("bob@example.com", "token_issued"),
        ("dan@example.com", "token_issued"),
        (CAROL, "user_disabled"),
        (CAROL, "user_enabled"),
        ("erin@other.org", "access_allowed"),
        ("other.net", "access_allowed"),
    ] {
        assert!(
            dan.contains(&(want.0.into(), want.1.into())),
            "{want:?}: {dan:?}"
        );
    }
}

/// Catches a filter applied after the LIMIT: the newest rows are about carol, so a page cut first and filtered
/// after would come back empty for bob although older entries he may see exist.
#[tokio::test]
async fn a_members_page_is_filled_from_entries_it_may_see() {
    let h = harness().await;
    let (st, _) = call(
        &h.app,
        Some(&h.victim_token),
        "POST",
        "/api/v1/initiatives",
        Some(json!({"idempotency_key":"i1","title":"Bob's","horizon":"Now"})),
    )
    .await;
    assert_eq!(st, 200);
    admin_acts_on_carol(&h).await;
    let page = list(&h, &h.victim_token, "limit=1").await;
    assert_eq!(page.len(), 1, "{page:?}");
    assert_eq!(page[0]["entity_type"], "initiative", "{page:?}");
}

/// An event stream's body and the bytes read past the last frame, kept so a chunk holding two frames loses neither.
struct Frames {
    body: BodyDataStream,
    buf: String,
}

impl Frames {
    /// Reads chunks until a blank line ends a frame, skipping keep-alive comments; `None` when the body ends.
    async fn next(&mut self) -> Option<String> {
        loop {
            while let Some(end) = self.buf.find("\n\n") {
                let raw: String = self.buf.drain(..end + 2).collect();
                let frame = raw
                    .lines()
                    .filter(|l| !l.is_empty() && !l.starts_with(':'))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !frame.is_empty() {
                    return Some(frame);
                }
            }
            let chunk = self.body.next().await?.ok()?;
            self.buf
                .push_str(&String::from_utf8_lossy(&chunk).replace("\r\n", "\n"));
        }
    }
}

async fn open_stream(h: &Harness, token: &str) -> Frames {
    open_stream_on(&h.app, token).await
}

async fn open_stream_on(app: &axum::Router, token: &str) -> Frames {
    let res = call_raw(
        app,
        Request::get("/api/v1/events")
            .header("authorization", format!("Bearer {token}"))
            .header("last-event-id", "0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), 200);
    Frames {
        body: res.into_body().into_data_stream(),
        buf: String::new(),
    }
}

/// Every activity frame's data up to and including the entry about initiative `title`, the sentinel written last.
async fn frames_until(body: &mut Frames, title: &str) -> Vec<Value> {
    let mut got = Vec::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), body.next())
            .await
            .expect("a frame before the sentinel")
            .expect("the stream stays open");
        let Some(data) = frame.lines().find_map(|l| l.strip_prefix("data: ")) else {
            continue;
        };
        if !frame.contains("event: activity") {
            continue;
        }
        let entry: Value = serde_json::from_str(data).unwrap();
        let done = entry["entity_type"] == "initiative" && entry["payload"]["title"] == title;
        got.push(entry);
        if done {
            return got;
        }
    }
}

async fn sentinel(h: &Harness, title: &str) {
    let (st, body) = call(
        &h.app,
        Some(&h.admin_token),
        "POST",
        "/api/v1/initiatives",
        Some(json!({"idempotency_key": title,"title": title,"horizon":"Now"})),
    )
    .await;
    assert_eq!(st, 200, "{body}");
}

#[tokio::test]
async fn the_stream_sends_account_entries_only_to_admins_and_the_account_itself() {
    let h = harness_patched(|c| c.events.poll_ms = 50).await;
    let carol = admin_acts_on_carol(&h).await;
    sentinel(&h, "end").await;
    let mut bob_stream = open_stream(&h, &h.victim_token).await;
    let mut carol_stream = open_stream(&h, &carol).await;
    let mut dan_stream = open_stream(&h, &h.admin_token).await;
    let bob = account_keys(&frames_until(&mut bob_stream, "end").await);
    let carol_sees = account_keys(&frames_until(&mut carol_stream, "end").await);
    let dan = account_keys(&frames_until(&mut dan_stream, "end").await);
    assert!(
        bob.iter().all(|(key, _)| key == "bob@example.com"),
        "{bob:?}"
    );
    assert!(bob.contains(&("bob@example.com".into(), "token_issued".into())));
    assert!(
        carol_sees.iter().all(|(key, _)| key == CAROL),
        "{carol_sees:?}"
    );
    assert!(carol_sees.contains(&(CAROL.into(), "user_disabled".into())));
    for want in [
        ("bob@example.com", "token_issued"),
        (CAROL, "user_disabled"),
        ("other.net", "access_allowed"),
    ] {
        assert!(
            dan.contains(&(want.0.into(), want.1.into())),
            "{want:?}: {dan:?}"
        );
    }
}

/// The role is read again on every poll, with the policy: a member made admin while its stream is open receives
/// account entries written after the grant, and loses them again when the grant is revoked.
#[tokio::test]
async fn the_stream_follows_a_role_change_while_it_is_open() {
    let h = harness_patched(|c| c.events.poll_ms = 50).await;
    let mut bob_stream = open_stream(&h, &h.victim_token).await;
    let (st, body) = call(
        &h.app,
        Some(&h.admin_token),
        "POST",
        "/api/v1/access/admins",
        Some(json!({"email":"bob@example.com"})),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    carol_token(&h).await;
    sentinel(&h, "granted").await;
    let while_admin = account_keys(&frames_until(&mut bob_stream, "granted").await);
    assert!(
        while_admin.contains(&(CAROL.into(), "token_issued".into())),
        "{while_admin:?}"
    );
    let (st, body) = call(
        &h.app,
        Some(&h.admin_token),
        "DELETE",
        "/api/v1/access/admins/bob@example.com",
        None,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    carol_token(&h).await;
    sentinel(&h, "revoked").await;
    let after = account_keys(&frames_until(&mut bob_stream, "revoked").await);
    assert!(
        after.iter().all(|(key, _)| key == "bob@example.com"),
        "{after:?}"
    );
}

/// An access store that, once armed, reads the policy and then, before handing that now stale policy back, revokes
/// bob's admin grant and writes an account entry about carol and a sentinel: the race a demotion has with one poll.
struct DemoteDuringLoad {
    inner: std::sync::Arc<dyn reeve_identity::AccessStore>,
    armed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    state: reeve_server::AppState,
    admin_app: axum::Router,
    admin_token: String,
}

#[async_trait::async_trait]
impl reeve_identity::AccessStore for DemoteDuringLoad {
    async fn load(
        &self,
        floor: &reeve_identity::IdentityConfig,
    ) -> Result<reeve_identity::AccessPolicy, sqlx::Error> {
        let policy = self.inner.load(floor).await?;
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            let (st, body) = call(
                &self.admin_app,
                Some(&self.admin_token),
                "DELETE",
                "/api/v1/access/admins/bob@example.com",
                None,
            )
            .await;
            assert_eq!(st, 200, "{body}");
            carol_token_on(&self.state).await;
            let (st, body) = call(
                &self.admin_app,
                Some(&self.admin_token),
                "POST",
                "/api/v1/initiatives",
                Some(json!({"idempotency_key":"demoted","title":"demoted","horizon":"Now"})),
            )
            .await;
            assert_eq!(st, 200, "{body}");
        }
        Ok(policy)
    }
    async fn load_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        floor: &reeve_identity::IdentityConfig,
    ) -> Result<reeve_identity::AccessPolicy, sqlx::Error> {
        self.inner.load_in(tx, floor).await
    }
    async fn lock(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> Result<(), sqlx::Error> {
        self.inner.lock(tx).await
    }
    async fn insert_entry(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        kind: reeve_identity::AccessKind,
        value: &str,
        added_by: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), sqlx::Error> {
        self.inner
            .insert_entry(tx, kind, value, added_by, now)
            .await
    }
    async fn delete_entry(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        kind: reeve_identity::AccessKind,
        value: &str,
    ) -> Result<bool, sqlx::Error> {
        self.inner.delete_entry(tx, kind, value).await
    }
    async fn insert_admin(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        email: &str,
        added_by: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), sqlx::Error> {
        self.inner.insert_admin(tx, email, added_by, now).await
    }
    async fn delete_admin(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        email: &str,
    ) -> Result<bool, sqlx::Error> {
        self.inner.delete_admin(tx, email).await
    }
}

/// Bob made admin, and an app whose access store revokes that grant, writes carol's `token_issued` and a sentinel
/// `demoted` while the next armed policy load is in flight, then hands back the policy that still makes bob admin.
async fn demoting_app(h: &Harness) -> (axum::Router, Arc<AtomicBool>) {
    let (st, body) = call(
        &h.app,
        Some(&h.admin_token),
        "POST",
        "/api/v1/access/admins",
        Some(json!({"email":"bob@example.com"})),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let armed = Arc::new(AtomicBool::new(false));
    let mut racing = h.state.clone();
    racing.access = Arc::new(DemoteDuringLoad {
        inner: h.state.access.clone(),
        armed: armed.clone(),
        state: h.state.clone(),
        admin_app: h.app.clone(),
        admin_token: h.admin_token.clone(),
    });
    (reeve_server::app(racing), armed)
}

/// Catches a batch that is not bounded by the newest id read before the policy: bob's poll reads a policy that still
/// makes him admin, and carol's `token_issued` is committed after he was demoted, so it must never reach him.
#[tokio::test]
async fn an_entry_written_after_a_demotion_never_reaches_the_demoted_stream() {
    let h = harness_patched(|c| c.events.poll_ms = 50).await;
    let (racing_app, armed) = demoting_app(&h).await;
    let res = call_raw(
        &racing_app,
        Request::get("/api/v1/events")
            .header("authorization", format!("Bearer {}", h.victim_token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), 200);
    // Armed after the request was authenticated: the stream's first poll is the load that races.
    armed.store(true, Ordering::SeqCst);
    let mut body = Frames {
        body: res.into_body().into_data_stream(),
        buf: String::new(),
    };
    let got = account_keys(&frames_until(&mut body, "demoted").await);
    assert!(!armed.load(Ordering::SeqCst), "the race ran");
    assert!(
        got.iter().all(|(key, _)| key == "bob@example.com"),
        "{got:?}"
    );
}

/// Catches a list whose role was read before the entries it returns: the request authenticates bob while he is still
/// admin, he is demoted and carol gets a token before the query runs, and her entry must not be in his page.
#[tokio::test]
async fn an_entry_written_after_a_demotion_is_not_listed_to_the_demoted_reader() {
    let h = harness().await;
    let (racing_app, armed) = demoting_app(&h).await;
    armed.store(true, Ordering::SeqCst);
    let (st, body) = call(
        &racing_app,
        Some(&h.victim_token),
        "GET",
        "/api/v1/activity?limit=500",
        None,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    assert!(!armed.load(Ordering::SeqCst), "the race ran");
    let got = account_keys(body["value"].as_array().unwrap());
    assert!(
        got.iter().all(|(key, _)| key == "bob@example.com"),
        "{got:?}"
    );
}

/// An activity store that records the lower bound (`after_id`) of every stream read, so a test sees where a poll
/// starts its scan; everything else goes to the real store.
struct RecordScans {
    inner: Arc<dyn reeve_activity::ActivityStore>,
    lower_bounds: Arc<Mutex<Vec<i64>>>,
}

impl reeve_activity::ActivityStore for RecordScans {}

#[async_trait::async_trait]
impl reeve_activity::ActivityWriter for RecordScans {
    async fn append(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        entry: reeve_activity::ActivityEntry,
    ) -> Result<i64, reeve_activity::ActivityError> {
        self.inner.append(tx, entry).await
    }
}

#[async_trait::async_trait]
impl reeve_activity::ActivityReader for RecordScans {
    async fn list(
        &self,
        filter: reeve_activity::ActivityFilter,
    ) -> Result<Vec<reeve_activity::ActivityEntry>, reeve_activity::ActivityError> {
        if let Some(after) = filter.after_id {
            self.lower_bounds.lock().unwrap().push(after);
        }
        self.inner.list(filter).await
    }
    async fn max_id(&self) -> Result<i64, reeve_activity::ActivityError> {
        self.inner.max_id().await
    }
    async fn list_all_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        after_id: i64,
        limit: i64,
    ) -> Result<Vec<reeve_activity::ActivityEntry>, reeve_activity::ActivityError> {
        self.inner.list_all_in(tx, after_id, limit).await
    }
}

#[async_trait::async_trait]
impl reeve_identity::IdentityActivity for RecordScans {
    async fn record(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        e: reeve_identity::IdentityEvent,
    ) -> Result<(), sqlx::Error> {
        reeve_identity::IdentityActivity::record(&*self.inner, tx, e).await
    }
}

#[async_trait::async_trait]
impl reeve_planning::ActivitySink for RecordScans {
    async fn record(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        rec: reeve_planning::ActivityRecord,
    ) -> Result<(), reeve_planning::RepoError> {
        reeve_planning::ActivitySink::record(&*self.inner, tx, rec).await
    }
}

/// Catches a stream whose scan starts at the last entry it sent: after a burst of carol's sign-ins an idle member's
/// every poll would read the whole hidden tail again. Then catches a scan position kept when the reader gains access:
/// made admin, bob must still get carol's entries above the last one he was sent.
#[tokio::test]
async fn an_idle_members_stream_scans_past_hidden_entries_once() {
    let h = harness_patched(|c| c.events.poll_ms = 50).await;
    let lower_bounds = Arc::new(Mutex::new(Vec::new()));
    let mut recording = h.state.clone();
    recording.activity = Arc::new(RecordScans {
        inner: h.state.activity.clone(),
        lower_bounds: lower_bounds.clone(),
    });
    let app = reeve_server::app(recording);
    let mut bob = open_stream_on(&app, &h.victim_token).await;
    sentinel(&h, "start").await;
    frames_until(&mut bob, "start").await;
    for _ in 0..3 {
        carol_token(&h).await;
    }
    let hidden_tail = h.state.activity.max_id().await.unwrap();
    // The stream polls only while its body is read: wait on it, so several polls (every 50 ms) run, and none sends.
    let idle = tokio::time::timeout(Duration::from_millis(500), bob.next()).await;
    assert!(idle.is_err(), "nothing bob may see was written: {idle:?}");
    let latest = *lower_bounds.lock().unwrap().last().unwrap();
    assert_eq!(
        latest, hidden_tail,
        "the scan restarts below the hidden tail"
    );
    let (st, body) = call(
        &h.app,
        Some(&h.admin_token),
        "POST",
        "/api/v1/access/admins",
        Some(json!({"email":"bob@example.com"})),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    sentinel(&h, "granted").await;
    let after_grant = account_keys(&frames_until(&mut bob, "granted").await);
    assert!(
        after_grant.contains(&(CAROL.into(), "token_issued".into())),
        "{after_grant:?}"
    );
}
