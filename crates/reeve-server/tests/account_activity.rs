//! kb/ADR-0019 R6: activity about an account (entity type `user`: sign-ins, tokens, connections, access, disabling)
//! is listed and streamed only to admins and to the account it is about, judged by the entry's subject, not its actor.
//! The harness has an admin (dan) and a member (bob); these tests add a second member, carol.
mod common;
use common::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
        state.clock.now(),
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
    let mut bob_stream = open_events(&h.app, &h.victim_token, Some(0)).await;
    let mut carol_stream = open_events(&h.app, &carol, Some(0)).await;
    let mut dan_stream = open_events(&h.app, &h.admin_token, Some(0)).await;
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
    let mut bob_stream = open_events(&h.app, &h.victim_token, Some(0)).await;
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

/// An access store that, armed, reads the policy on its next load and then, before handing that now stale policy
/// back, revokes bob's admin grant and writes an account entry about carol and a sentinel: the race a demotion has
/// with one read.
struct DemoteDuringLoad {
    inner: std::sync::Arc<dyn reeve_identity::AccessStore>,
    armed: Arc<AtomicBool>,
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
        if self.armed.swap(false, Ordering::SeqCst) {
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
/// `demoted` while the armed policy load is in flight, then hands back the policy that still makes bob admin.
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
    let mut body = open_events(&racing_app, &h.victim_token, None).await;
    // Armed after the request was authenticated: the stream's first poll is the load that races.
    armed.store(true, Ordering::SeqCst);
    let got = account_keys(&frames_until(&mut body, "demoted").await);
    assert!(!armed.load(Ordering::SeqCst), "the race ran");
    assert!(
        got.iter().all(|(key, _)| key == "bob@example.com"),
        "{got:?}"
    );
}

/// An activity store that, armed, first moves the fixed clock `by` and issues carol a token (an account entry
/// committed after that instant) on the next newest-id read, then reads the newest id, which includes her entry.
struct ExpireDuringCeiling {
    inner: Arc<dyn reeve_activity::ActivityStore>,
    armed: Arc<AtomicBool>,
    state: reeve_server::AppState,
    by: chrono::Duration,
}

impl reeve_activity::ActivityStore for ExpireDuringCeiling {}

#[async_trait::async_trait]
impl reeve_activity::ActivityWriter for ExpireDuringCeiling {
    async fn append(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        entry: reeve_activity::ActivityEntry,
    ) -> Result<i64, reeve_activity::ActivityError> {
        self.inner.append(tx, entry).await
    }
}

#[async_trait::async_trait]
impl reeve_activity::ActivityReader for ExpireDuringCeiling {
    async fn list(
        &self,
        filter: reeve_activity::ActivityFilter,
    ) -> Result<Vec<reeve_activity::ActivityEntry>, reeve_activity::ActivityError> {
        self.inner.list(filter).await
    }
    async fn max_id(&self) -> Result<i64, reeve_activity::ActivityError> {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.state.clock.advance(self.by);
            carol_token_on(&self.state).await;
        }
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
impl reeve_identity::IdentityActivity for ExpireDuringCeiling {
    async fn record(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        e: reeve_identity::IdentityEvent,
    ) -> Result<(), sqlx::Error> {
        reeve_identity::IdentityActivity::record(&*self.inner, tx, e).await
    }
}

#[async_trait::async_trait]
impl reeve_planning::ActivitySink for ExpireDuringCeiling {
    async fn record(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        rec: reeve_planning::ActivityRecord,
    ) -> Result<(), reeve_planning::RepoError> {
        reeve_planning::ActivitySink::record(&*self.inner, tx, rec).await
    }
}

/// An admin token that ends an hour after the harness started, and an app whose activity store lets it expire (and
/// carol get a token) while the next armed newest-id read is waiting.
async fn expiring_app(h: &Harness) -> (axum::Router, String, Arc<AtomicBool>) {
    let policy = h.state.access.load(&h.state.identity).await.unwrap();
    let log: Arc<dyn reeve_identity::IdentityActivity> = h.state.activity.clone();
    let token = reeve_identity::issue_token(
        &h.state.pool,
        &*h.state.tokens,
        &*log,
        &policy,
        "test",
        reeve_protocol::Via::Interactive,
        "dan@example.com",
        reeve_protocol::TokenKind::Interactive,
        "short",
        Some(h.started + chrono::Duration::hours(1)),
        h.started,
    )
    .await
    .unwrap()
    .secret;
    let armed = Arc::new(AtomicBool::new(false));
    let mut expiring = h.state.clone();
    expiring.activity = Arc::new(ExpireDuringCeiling {
        inner: h.state.activity.clone(),
        armed: armed.clone(),
        state: h.state.clone(),
        by: chrono::Duration::hours(2),
    });
    (reeve_server::app(expiring), token, armed)
}

/// Catches a stream poll that takes its time before the newest id and the policy are read: dan's token expires while
/// that read waits and carol's entry is committed after it, so the poll must find the token expired and end the
/// stream, not send her entry.
#[tokio::test]
async fn a_token_that_expires_during_a_poll_receives_nothing_committed_after() {
    let h = harness_patched(|c| c.events.poll_ms = 50)
        .await
        .with_fixed_clock();
    let (app, token, armed) = expiring_app(&h).await;
    let mut body = open_events(&app, &token, None).await;
    // Armed after the stream's start point was read: the first poll's newest-id read is the one that waits.
    armed.store(true, Ordering::SeqCst);
    let mut got = Vec::new();
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(10), body.next())
        .await
        .expect("the stream ends")
    {
        got.push(frame);
    }
    assert!(!armed.load(Ordering::SeqCst), "the expiry ran");
    assert!(
        got.iter().all(|f| !f.contains("event: activity")),
        "{got:?}"
    );
}
