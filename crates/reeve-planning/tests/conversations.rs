mod common;

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use reeve_planning::*;
use reeve_protocol::{DoneFilter, ItemType, Key, Kind, Via};
use std::sync::{Arc, Mutex};

struct MemSink(Mutex<Vec<ActivityRecord>>);
#[async_trait]
impl ActivitySink for MemSink {
    async fn record(
        &self,
        _tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        rec: ActivityRecord,
    ) -> Result<(), RepoError> {
        self.0.lock().unwrap().push(rec);
        Ok(())
    }
}

fn settings() -> Settings {
    Settings {
        key_prefix: "ABC".into(),
        horizon_buckets: vec!["Now".into(), "Later".into()],
        repos: vec!["kb".into()],
        done_window_days: 14,
        sprint_length_days: 14,
        upkeep_line: 20,
    }
}

fn mk(pool: sqlx::PgPool) -> (Handlers, Arc<MemSink>) {
    let sink = Arc::new(MemSink(Mutex::new(vec![])));
    let h = Handlers {
        ports: make_planning_ports(pool.clone()),
        activity: sink.clone(),
        pool,
        settings: settings(),
    };
    (h, sink)
}

fn ctx(actor: &str) -> Ctx {
    ctx_via(actor, Via::Interactive, None)
}

fn ctx_via(actor: &str, via: Via, client: Option<&str>) -> Ctx {
    Ctx {
        client: client.map(str::to_string),
        actor: actor.into(),
        via,
        now: Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap(),
    }
}

async fn story(h: &Handlers, c: &Ctx) -> Key {
    // A fresh idempotency key each call, so two stories in one test are two stories.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let idem = format!("s{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.create_story(
        c,
        &idem,
        "S",
        Kind::Chore,
        None,
        "",
        vec![],
        vec![],
        None,
        None,
    )
    .await
    .unwrap()
    .key()
    .clone()
}

fn sqlstate(e: &sqlx::Error) -> (String, Option<String>) {
    let d = e.as_database_error().expect("a database error");
    (
        d.code().unwrap().to_string(),
        d.constraint().map(str::to_string),
    )
}

/// Catches: a migration that allows a split on a reply, or a comment without a thread.
#[tokio::test]
async fn only_a_first_comment_splits_and_every_comment_has_a_thread() {
    let (_db, pool) = common::pg().await;
    sqlx::query("INSERT INTO initiatives (key, title, horizon, created_at, updated_at) VALUES ('ABC-1','I','Now',now(),now())")
        .execute(&pool).await.unwrap();
    let id: i64 = sqlx::query_scalar("INSERT INTO comments (initiative_key, author, body, at, thread_id) VALUES ('ABC-1','dan@example.com','x',now(), currval(pg_get_serial_sequence('comments','id'))) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    let reply: i64 = sqlx::query_scalar("INSERT INTO comments (initiative_key, author, body, at, thread_id) VALUES ('ABC-1','eva@example.com','y',now(),$1) RETURNING id")
        .bind(id).fetch_one(&pool).await.unwrap();
    let e = sqlx::query("UPDATE comments SET split_from = $1 WHERE id = $2")
        .bind(id)
        .bind(reply)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(
        sqlstate(&e),
        (
            "23514".to_string(),
            Some("comments_split_only_on_a_first_comment".to_string())
        ),
        "a reply must not carry split_from"
    );
    sqlx::query("UPDATE comments SET split_from = $1 WHERE id = $2")
        .bind(reply)
        .bind(id)
        .execute(&pool)
        .await
        .expect("a first comment may carry split_from");
    let e = sqlx::query("INSERT INTO comments (initiative_key, author, body, at) VALUES ('ABC-1','dan@example.com','z',now())")
        .execute(&pool).await.unwrap_err();
    assert_eq!(sqlstate(&e).0, "23502", "thread_id must be NOT NULL");
}

/// Catches: a backfill that misses rows written before 1016. A database is migrated to 1015, given a comment,
/// then migrated to the end.
#[tokio::test]
async fn the_backfill_gives_every_older_comment_its_own_thread() {
    let (_db, pool) = common::pg_unmigrated().await;
    // The partial-migrator pattern `tests/repo.rs` already uses for 1005.
    let mut upto = reeve_planning::migrator();
    upto.migrations = std::borrow::Cow::Owned(
        upto.migrations
            .iter()
            .filter(|m| m.version < 1016)
            .cloned()
            .collect(),
    );
    upto.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO initiatives (key, title, horizon, created_at, updated_at) VALUES ('ABC-1','I','Now',now(),now())")
        .execute(&pool).await.unwrap();
    let old: i64 = sqlx::query_scalar("INSERT INTO comments (initiative_key, author, body, at) VALUES ('ABC-1','dan@example.com','x',now()) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    reeve_planning::migrator().run(&pool).await.unwrap();
    let thread: i64 = sqlx::query_scalar("SELECT thread_id FROM comments WHERE id = $1")
        .bind(old)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(thread, old);
}

fn new<'a>(author: &'a str, thread: Option<i64>) -> NewComment<'a> {
    NewComment {
        author,
        body: "x",
        at: Utc::now(),
        thread,
        split_from: None,
        local_agent_session: None,
        external_ref: None,
        idempotency_key: None,
    }
}

/// Catches: a first comment whose thread_id is not its own id (the two must come from one sequence value).
#[tokio::test]
async fn a_first_comment_is_its_own_thread() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let s = story(&h, &ctx("dan@example.com")).await;
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    let (id, inserted) = ports
        .comments
        .insert_comment(
            &mut tx,
            &CommentTarget::Item(ItemType::Story, s),
            &new("dan@example.com", None),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(inserted);
    let thread: i64 = sqlx::query_scalar("SELECT thread_id FROM comments WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(thread, id);
}

/// Catches: a reply that can take its id before the earlier reply in the same thread commits. That is the gap
/// that would let a delivery cursor skip a comment (kb/ADR-0034 R1, F7). The second transaction must block on
/// the thread lock that `insert_comment` itself takes until the first commits, so its id is larger *and* it becomes
/// visible later. Neither transaction calls `lock_thread` here: `insert_comment` alone must do the blocking.
#[tokio::test]
async fn a_second_reply_waits_for_the_first_to_commit() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let s = story(&h, &ctx("dan@example.com")).await;
    let ports = Arc::new(make_planning_ports(pool.clone()));
    let on = CommentTarget::Item(ItemType::Story, s.clone());
    let mut tx = pool.begin().await.unwrap();
    let (root, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("dan@example.com", None))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut t1 = pool.begin().await.unwrap();
    let (first, _) = ports
        .comments
        .insert_comment(&mut t1, &on, &new("eva@example.com", Some(root)))
        .await
        .unwrap();

    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *t1)
        .await
        .unwrap();
    let (p2, pool2, on2) = (ports.clone(), pool.clone(), on.clone());
    let second = tokio::spawn(async move {
        let mut t2 = pool2.begin().await.unwrap();
        let (id, _) = p2
            .comments
            .insert_comment(&mut t2, &on2, &new("ana@example.com", Some(root)))
            .await
            .unwrap();
        t2.commit().await.unwrap();
        id
    });
    // Poll until t2 is blocked on t1 in the thread lock. Without `FOR UPDATE` a reply's foreign-key check takes only
    // KEY SHARE on the root, which does not conflict with another reply's, so t2 never waits and this fails.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        assert!(
            !second.is_finished(),
            "the second reply must wait for the thread lock"
        );
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) AND query LIKE '%FOR UPDATE%')",
        )
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
        if waiting {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the second reply never blocked on the thread lock"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    t1.commit().await.unwrap();
    let second = second.await.unwrap();
    assert!(second > first, "{second} must be after {first}");
}

/// Catches: `lock_thread` answering a thread's target wrongly, which a reply's same-target check relies on.
#[tokio::test]
async fn lock_thread_answers_the_threads_target() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let s = story(&h, &ctx("dan@example.com")).await;
    let ports = make_planning_ports(pool.clone());
    let on = CommentTarget::Item(ItemType::Story, s.clone());
    let mut tx = pool.begin().await.unwrap();
    let (root, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("dan@example.com", None))
        .await
        .unwrap();
    assert_eq!(
        ports.comments.lock_thread(&mut tx, root).await.unwrap(),
        Some(on)
    );
    tx.commit().await.unwrap();
}

/// Catches: a lock that accepts a reply's id as a thread (R1: no reply to a reply).
#[tokio::test]
async fn only_a_first_comment_can_be_locked_as_a_thread() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let s = story(&h, &ctx("dan@example.com")).await;
    let ports = make_planning_ports(pool.clone());
    let on = CommentTarget::Item(ItemType::Story, s);
    let mut tx = pool.begin().await.unwrap();
    let (root, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("dan@example.com", None))
        .await
        .unwrap();
    let (reply, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("eva@example.com", Some(root)))
        .await
        .unwrap();
    assert_eq!(
        ports.comments.lock_thread(&mut tx, reply).await.unwrap(),
        None
    );
    assert_eq!(
        ports.comments.lock_thread(&mut tx, 999_999).await.unwrap(),
        None
    );
}

/// Catches: a target the repository cannot write or read back (all four columns, in both queries).
#[tokio::test]
async fn every_kind_of_target_round_trips_through_target_and_lock() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let c = ctx("dan@example.com");
    let ini = h
        .create_initiative(&c, "i1", "I", "", "Now", None, None, None)
        .await
        .unwrap();
    let epic = h.create_epic(&c, "e1", "E", None, "", None).await.unwrap();
    let s = story(&h, &c).await;
    let d = h
        .require_decision(&c, "d1", &s, "Pick", "dan@example.com", None, None)
        .await
        .unwrap();
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    for on in [
        CommentTarget::Item(ItemType::Initiative, ini.key().clone()),
        CommentTarget::Item(ItemType::Epic, epic.key().clone()),
        CommentTarget::Item(ItemType::Story, s),
        CommentTarget::Decision(d.id()),
    ] {
        let (id, _) = ports
            .comments
            .insert_comment(&mut tx, &on, &new("dan@example.com", None))
            .await
            .unwrap();
        assert_eq!(
            ports.comments.comment_target(&mut tx, id).await.unwrap(),
            Some(on.clone())
        );
        assert_eq!(
            ports.comments.lock_thread(&mut tx, id).await.unwrap(),
            Some(on)
        );
    }
}

/// Catches: a reply filed under a thread on another target, which would put it in the wrong conversation.
#[tokio::test]
async fn a_reply_to_a_thread_on_another_target_is_refused_and_writes_nothing() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let c = ctx("dan@example.com");
    let a = story(&h, &c).await;
    let b = h
        .create_story(
            &c,
            "s2",
            "S2",
            Kind::Chore,
            None,
            "",
            vec![],
            vec![],
            None,
            None,
        )
        .await
        .unwrap()
        .key()
        .clone();
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    let (root, _) = ports
        .comments
        .insert_comment(
            &mut tx,
            &CommentTarget::Item(ItemType::Story, a),
            &new("dan@example.com", None),
        )
        .await
        .unwrap();
    let e = ports
        .comments
        .insert_comment(
            &mut tx,
            &CommentTarget::Item(ItemType::Story, b),
            &new("eva@example.com", Some(root)),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, RepoError::NotFound), "{e:?}");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM comments")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

fn on_story(k: &Key) -> CommentTarget {
    CommentTarget::Item(ItemType::Story, k.clone())
}

/// Catches: a reply accepted on another item than its thread's, or onto a reply.
#[tokio::test]
async fn a_reply_joins_a_thread_on_its_own_target_only() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let (a, b) = (story(&h, &dan).await, story(&h, &dan).await);
    let (root, _) = h
        .comment_on(
            &dan,
            &on_story(&a),
            "purpose",
            None,
            &Conversation::default(),
            &[],
        )
        .await
        .unwrap();
    let reply = Conversation {
        reply_to: Some(root),
        ..Default::default()
    };
    let (r, _) = h
        .comment_on(&dan, &on_story(&a), "yes", None, &reply, &[])
        .await
        .unwrap();
    let last = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .rfind(|r| r.action == "commented")
        .unwrap()
        .payload
        .clone();
    assert_eq!(
        last["thread_id"], root,
        "the reply's activity names its thread"
    );
    assert_eq!(last["comment_id"], r);
    assert!(matches!(
        h.comment_on(&dan, &on_story(&b), "elsewhere", None, &reply, &[]).await,
        Err(HandlerError::Validation(m)) if m.contains("same item")
    ));
    let onto_reply = Conversation {
        reply_to: Some(r),
        ..Default::default()
    };
    assert!(matches!(
        h.comment_on(&dan, &on_story(&a), "nested", None, &onto_reply, &[]).await,
        Err(HandlerError::Validation(m)) if m.contains("not a thread")
    ));
}

/// Catches: a split that names a comment that does not exist, or a split stored without its link.
#[tokio::test]
async fn a_split_names_an_existing_comment_on_any_item() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let dan = ctx("dan@example.com");
    let (a, b) = (story(&h, &dan).await, story(&h, &dan).await);
    let (root, _) = h
        .comment_on(
            &dan,
            &on_story(&a),
            "schema",
            None,
            &Conversation::default(),
            &[],
        )
        .await
        .unwrap();
    let split = Conversation {
        split_from: Some(root),
        ..Default::default()
    };
    let (s, _) = h
        .comment_on(&dan, &on_story(&b), "deploy order", None, &split, &[])
        .await
        .unwrap();
    let stored = h.comments_for_story(&b).await.unwrap();
    assert_eq!(stored.last().unwrap().id, s);
    assert_eq!(stored.last().unwrap().split_from, Some(root));
    let gone = Conversation {
        split_from: Some(999_999),
        ..Default::default()
    };
    assert!(matches!(
        h.comment_on(&dan, &on_story(&b), "x", None, &gone, &[])
            .await,
        Err(HandlerError::Validation(m)) if m == "999999 is not a comment"
    ));
}

/// Catches: an over-long body that is stored, or a replay that writes a second activity entry.
#[tokio::test]
async fn comment_on_refuses_a_long_body_and_replays_by_key() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let a = story(&h, &dan).await;
    let long = "x".repeat(8_001);
    assert!(matches!(
        h.comment_on(
            &dan,
            &on_story(&a),
            &long,
            None,
            &Conversation::default(),
            &[]
        )
        .await,
        Err(HandlerError::Validation(_))
    ));
    let (one, made) = h
        .comment_on(
            &dan,
            &on_story(&a),
            "hi",
            Some("k1"),
            &Conversation::default(),
            &[],
        )
        .await
        .unwrap();
    let (two, again) = h
        .comment_on(
            &dan,
            &on_story(&a),
            "hi",
            Some("k1"),
            &Conversation::default(),
            &[],
        )
        .await
        .unwrap();
    assert!(made && !again);
    assert_eq!(one, two);
    assert_eq!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.action == "commented")
            .count(),
        1
    );
}

/// Catches: an answer or withdrawal that lands on a closed ask (the WHERE makes the close atomic, R3), recipients
/// read back wrong, and a comment that is no ask answering as one.
#[tokio::test]
async fn an_ask_is_stored_locked_and_closed_once() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let s = story(&h, &ctx("dan@example.com")).await;
    let ports = make_planning_ports(pool.clone());
    let on = CommentTarget::Item(ItemType::Story, s);
    let mut tx = pool.begin().await.unwrap();
    let (root, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("dan@example.com", None))
        .await
        .unwrap();
    let (plain, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("dan@example.com", None))
        .await
        .unwrap();
    let people = vec!["eva@example.com".to_string(), "bo@example.com".to_string()];
    ports
        .comments
        .insert_ask(&mut tx, root, &people)
        .await
        .unwrap();
    ports
        .comments
        .insert_mentions(&mut tx, plain, &["cy@example.com".to_string()])
        .await
        .unwrap();
    assert!(
        ports
            .comments
            .lock_ask(&mut tx, plain)
            .await
            .unwrap()
            .is_none()
    );
    let (facts, target) = ports
        .comments
        .lock_ask(&mut tx, root)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(target, on);
    assert_eq!(
        facts,
        AskFacts {
            thread_id: root,
            asker: "dan@example.com".into(),
            recipients: vec!["bo@example.com".into(), "eva@example.com".into()],
            open: true,
        }
    );
    let (reply, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("eva@example.com", Some(root)))
        .await
        .unwrap();
    ports
        .comments
        .set_answered(&mut tx, root, reply)
        .await
        .unwrap();
    assert!(
        !ports
            .comments
            .lock_ask(&mut tx, root)
            .await
            .unwrap()
            .unwrap()
            .0
            .open
    );
    assert!(matches!(
        ports.comments.set_answered(&mut tx, root, reply).await,
        Err(RepoError::NotFound)
    ));
    assert!(matches!(
        ports
            .comments
            .set_withdrawn(&mut tx, root, "dan@example.com", Utc::now())
            .await,
        Err(RepoError::NotFound)
    ));
    tx.commit().await.unwrap();
}

/// Catches: a withdrawal that leaves the ask open, or one that can be answered afterwards.
#[tokio::test]
async fn a_withdrawn_ask_is_closed() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let s = story(&h, &ctx("dan@example.com")).await;
    let ports = make_planning_ports(pool.clone());
    let on = CommentTarget::Item(ItemType::Story, s);
    let mut tx = pool.begin().await.unwrap();
    let (root, _) = ports
        .comments
        .insert_comment(&mut tx, &on, &new("dan@example.com", None))
        .await
        .unwrap();
    ports
        .comments
        .insert_ask(&mut tx, root, &["eva@example.com".to_string()])
        .await
        .unwrap();
    ports
        .comments
        .set_withdrawn(&mut tx, root, "dan@example.com", Utc::now())
        .await
        .unwrap();
    assert!(
        !ports
            .comments
            .lock_ask(&mut tx, root)
            .await
            .unwrap()
            .unwrap()
            .0
            .open
    );
    assert!(matches!(
        ports.comments.set_answered(&mut tx, root, root).await,
        Err(RepoError::NotFound)
    ));
    tx.commit().await.unwrap();
}

fn commented(sink: &MemSink) -> usize {
    sink.0
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.action == "commented")
        .count()
}

async fn ask_eva(h: &Handlers, dan: &Ctx, s: &Key) -> i64 {
    let (root, _) = h
        .comment_on(
            dan,
            &on_story(s),
            "schema?",
            None,
            &Conversation::default(),
            &[],
        )
        .await
        .unwrap();
    let ask = Conversation {
        reply_to: Some(root),
        asks: vec!["eva@example.com".into()],
        ..Default::default()
    };
    h.comment_on(dan, &on_story(s), "which column?", None, &ask, &[])
        .await
        .unwrap()
        .0
}

/// Catches: an ask that stays open after its answer, or a second answer accepted (first answer closes it).
#[tokio::test]
async fn the_first_answer_closes_an_ask_and_a_second_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    assert_eq!(h.waiting_on("eva@example.com").await.unwrap().len(), 1);
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    h.comment_on(&eva, &on_story(&s), "slug", None, &answer, &[])
        .await
        .unwrap();
    assert!(h.waiting_on("eva@example.com").await.unwrap().is_empty());
    assert!(matches!(
        h.comment_on(&eva, &on_story(&s), "again", None, &answer, &[]).await,
        Err(HandlerError::Validation(m)) if m.contains("already answered")
    ));
}

/// Catches: a retried answer (same idempotency key, response lost) refused as "already answered" instead of
/// replayed. kb/ADR-0005 R3: a retried create returns what it made. It fails if `comment_on`'s early
/// `comment_by_key` return is removed: the replay would then meet `check_answer` against its own closed ask.
#[tokio::test]
async fn a_retried_answer_returns_the_first() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    let (first, made) = h
        .comment_on(&eva, &on_story(&s), "slug", Some("ans-1"), &answer, &[])
        .await
        .unwrap();
    let (again, made_again) = h
        .comment_on(&eva, &on_story(&s), "slug", Some("ans-1"), &answer, &[])
        .await
        .unwrap();
    assert!(made && !made_again);
    assert_eq!(first, again);
}

/// Catches: a retry of an answer that overlaps its first attempt refused as "already answered" instead of
/// replayed (kb/ADR-0005 R3). The retry passes the first replay check before the first attempt commits, then waits
/// on the thread lock; it fails if `comment_on` does not repeat the replay check after taking the lock.
#[tokio::test]
async fn a_concurrent_retry_of_an_answer_is_replayed() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let ports = make_planning_ports(pool.clone());
    let on = on_story(&s);

    let mut t1 = pool.begin().await.unwrap();
    ports.comments.lock_thread(&mut t1, root).await.unwrap();
    let first = ports
        .comments
        .insert_comment(
            &mut t1,
            &on,
            &NewComment {
                idempotency_key: Some("K"),
                ..new("eva@example.com", Some(root))
            },
        )
        .await
        .unwrap()
        .0;
    ports
        .comments
        .set_answered(&mut t1, ask, first)
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *t1)
        .await
        .unwrap();

    let h = Arc::new(h);
    let (h2, on2) = (h.clone(), on.clone());
    let second = tokio::spawn(async move {
        let answer = Conversation {
            reply_to: Some(root),
            answers: Some(ask),
            ..Default::default()
        };
        h2.comment_on(&eva, &on2, "slug", Some("K"), &answer, &[])
            .await
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        assert!(
            !second.is_finished(),
            "the retry must wait for the thread lock"
        );
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) AND query LIKE '%FOR UPDATE%')",
        )
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
        if waiting {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the retry never blocked on the thread lock"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    t1.commit().await.unwrap();
    assert_eq!(second.await.unwrap().unwrap(), (first, false));
}

/// Catches: a plain reply from the person asked that answers by accident (a clarifying question must not).
#[tokio::test]
async fn a_reply_that_names_no_ask_answers_nothing() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let reply = Conversation {
        reply_to: Some(root),
        ..Default::default()
    };
    h.comment_on(&eva, &on_story(&s), "which environment?", None, &reply, &[])
        .await
        .unwrap();
    assert_eq!(h.waiting_on("eva@example.com").await.unwrap().len(), 1);
}

/// Catches: an answer through MCP, with an automation token, or carrying a local agent session that gets past the
/// handler (kb/ADR-0034 R3), (refused as Validation, so the reason reaches the caller).
#[tokio::test]
async fn an_answer_through_mcp_or_automation_is_refused_and_writes_nothing() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let before = commented(&sink);
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    let with_session = Conversation {
        local_agent_session: Some("s1".into()),
        ..answer.clone()
    };
    for (c, conv) in [
        (
            ctx_via("eva@example.com", Via::Interactive, Some("claude.ai")),
            &answer,
        ),
        (ctx_via("eva@example.com", Via::Automation, None), &answer),
        (ctx("eva@example.com"), &with_session),
    ] {
        assert!(matches!(
            h.comment_on(&c, &on_story(&s), "yes", None, conv, &[])
                .await,
            Err(HandlerError::Validation(m)) if m.contains("interactively")
        ));
    }
    assert_eq!(
        h.comments_for_story(&s).await.unwrap().len(),
        2,
        "a refused answer writes no comment"
    );
    assert_eq!(
        commented(&sink),
        before,
        "a refused answer records no activity"
    );
}

/// Catches: an answer from someone who was not asked (kb/ADR-0034 R3), accepted or refused without its reason.
#[tokio::test]
async fn an_answer_from_someone_not_asked_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    assert!(matches!(
        h.comment_on(&ctx("bo@example.com"), &on_story(&s), "yes", None, &answer, &[]).await,
        Err(HandlerError::Validation(m)) if m.contains("only a person asked")
    ));
    assert_eq!(h.waiting_on("eva@example.com").await.unwrap().len(), 1);
}

/// Catches: a withdraw by someone other than the asker or an admin.
#[tokio::test]
async fn only_the_asker_or_an_admin_withdraws() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    assert!(matches!(
        h.withdraw_ask(&eva, ask, false).await,
        Err(HandlerError::Forbidden)
    ));
    h.withdraw_ask(&eva, ask, true).await.unwrap();
    assert!(h.waiting_on("eva@example.com").await.unwrap().is_empty());
    // The asker withdraws without admin; the upper case checks the emails are compared normalised.
    let ask2 = ask_eva(&h, &dan, &s).await;
    h.withdraw_ask(&ctx("DAN@example.com"), ask2, false)
        .await
        .unwrap();
    assert!(h.waiting_on("eva@example.com").await.unwrap().is_empty());
    assert_eq!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.action == "ask_withdrawn")
            .count(),
        2
    );
}

/// Catches: a withdrawal of an ask that is already answered or withdrawn accepted, or refused with a bare error.
#[tokio::test]
async fn withdrawing_a_closed_ask_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    h.comment_on(&eva, &on_story(&s), "slug", None, &answer, &[])
        .await
        .unwrap();
    assert!(matches!(
        h.withdraw_ask(&dan, ask, false).await,
        Err(HandlerError::Validation(m)) if m.contains("already answered or withdrawn")
    ));
}

/// Catches: `answers` naming a comment that is no ask reported as a missing resource, and a "commented" entry that
/// carries `answers: null` when nothing was answered.
#[tokio::test]
async fn answering_a_comment_that_is_no_ask_is_a_validation_error() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let bad = Conversation {
        reply_to: Some(root),
        answers: Some(root),
        ..Default::default()
    };
    assert!(matches!(
        h.comment_on(&eva, &on_story(&s), "x", None, &bad, &[]).await,
        Err(HandlerError::Validation(m)) if m == format!("{root} is not an ask")
    ));
    let good = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    h.comment_on(&eva, &on_story(&s), "y", None, &good, &[])
        .await
        .unwrap();
    let log = sink.0.lock().unwrap();
    let payloads: Vec<_> = log
        .iter()
        .filter(|r| r.action == "commented")
        .map(|r| r.payload.clone())
        .collect();
    assert_eq!(payloads.len(), 3);
    assert!(payloads[..2].iter().all(|p| p.get("answers").is_none()));
    assert_eq!(payloads[2]["answers"], ask);
}

/// Catches: mentions, ask state or the answered link lost between the write and the read.
#[tokio::test]
async fn mentions_asks_and_answers_read_back() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let (root, _) = h
        .comment_on(
            &dan,
            &on_story(&s),
            "hi",
            None,
            &Conversation {
                mentions: vec!["bo@example.com".into()],
                ..Default::default()
            },
            &[],
        )
        .await
        .unwrap();
    let (ask, _) = h
        .comment_on(
            &dan,
            &on_story(&s),
            "q",
            None,
            &Conversation {
                reply_to: Some(root),
                asks: vec!["eva@example.com".into()],
                ..Default::default()
            },
            &[],
        )
        .await
        .unwrap();
    let w = h.waiting_on("EVA@example.com").await.unwrap();
    assert_eq!(w.len(), 1);
    assert_eq!(
        (w[0].ask, w[0].thread_id, w[0].on_item.as_ref()),
        (ask, root, Some(&s))
    );
    let (ans, _) = h
        .comment_on(
            &eva,
            &on_story(&s),
            "a",
            None,
            &Conversation {
                reply_to: Some(root),
                answers: Some(ask),
                ..Default::default()
            },
            &[],
        )
        .await
        .unwrap();
    let all = h.comments_for_story(&s).await.unwrap();
    let by = |id| all.iter().find(|c| c.id == id).unwrap();
    assert_eq!(by(root).mentions, vec!["bo@example.com".to_string()]);
    let a = by(ask).ask.clone().unwrap();
    assert_eq!(a.state, reeve_protocol::AskState::Answered);
    assert_eq!(
        (a.answered_by, a.asked),
        (Some(ans), vec!["eva@example.com".to_string()])
    );
    assert_eq!(by(ans).answers, Some(ask));
    assert!(by(root).ask.is_none() && by(root).answers.is_none());
}

/// Catches: an answer and a withdrawal of one ask racing into a database error, or both succeeding. t1 withdraws
/// and holds the ask's lock; the answer starts and must block on it; once t1 commits the answer must find the ask
/// closed and say so.
#[tokio::test]
async fn an_answer_racing_a_withdrawal_loses_cleanly() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let ports = make_planning_ports(pool.clone());

    let mut t1 = pool.begin().await.unwrap();
    assert!(
        ports
            .comments
            .lock_ask(&mut t1, ask)
            .await
            .unwrap()
            .is_some()
    );
    ports
        .comments
        .set_withdrawn(&mut t1, ask, "dan@example.com", Utc::now())
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *t1)
        .await
        .unwrap();

    let h = Arc::new(h);
    let (h2, s2) = (h.clone(), s.clone());
    let answering = tokio::spawn(async move {
        let answer = Conversation {
            reply_to: Some(root),
            answers: Some(ask),
            ..Default::default()
        };
        h2.comment_on(&eva, &on_story(&s2), "slug", None, &answer, &[])
            .await
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        assert!(
            !answering.is_finished(),
            "the answer must wait for the withdrawal"
        );
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) AND query LIKE '%FOR UPDATE%')",
        )
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
        if waiting {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the answer never blocked on the ask"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    t1.commit().await.unwrap();
    assert!(matches!(
        answering.await.unwrap(),
        Err(HandlerError::Validation(m)) if m.contains("already answered or withdrawn")
    ));
    let a = h.comments_for_story(&s).await.unwrap();
    assert_eq!(
        a.iter()
            .find(|c| c.id == ask)
            .unwrap()
            .ask
            .as_ref()
            .unwrap()
            .state,
        reeve_protocol::AskState::Withdrawn
    );
    assert_eq!(a.len(), 2, "the losing answer wrote no comment");
}

/// Catches: a comment, reply, mention, ask or answer that changes a story's version, readiness, delivery, rank or
/// progress (kb/ADR-0034 R6). Every kind of comment write runs between two snapshots taken the same way.
#[tokio::test]
async fn conversation_writes_change_nothing_the_gate_reads() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let i = h
        .create_initiative(&dan, "i", "I", "", "Now", None, None, None)
        .await
        .unwrap()
        .key()
        .clone();
    let e = h
        .create_epic(&dan, "e", "E", Some(i.clone()), "", None)
        .await
        .unwrap()
        .key()
        .clone();
    let s = h
        .create_story(
            &dan,
            "s",
            "S",
            Kind::Story,
            Some(e.clone()),
            "",
            vec!["ok".into()],
            vec![],
            None,
            None,
        )
        .await
        .unwrap()
        .key()
        .clone();
    let other = h
        .create_story(
            &dan,
            "t",
            "T",
            Kind::Story,
            Some(e.clone()),
            "",
            vec!["ok".into()],
            vec![],
            None,
            None,
        )
        .await
        .unwrap()
        .key()
        .clone();
    // A decision required on `s` blocks it; commenting on it must not change what the gate reads.
    let d = h
        .require_decision(&dan, "d", &s, "Pick", "dan@example.com", None, None)
        .await
        .unwrap();
    let snapshot = || async {
        let board: Vec<_> = h
            .list_stories(
                &StoryFilter::default(),
                None,
                None,
                false,
                DoneFilter::All,
                dan.now,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| {
                (
                    r.story.key,
                    r.readiness,
                    r.story.rank,
                    r.story.delivery,
                    r.story.resolution,
                    r.story.version,
                )
            })
            .collect();
        let initiatives: Vec<_> = h
            .list_initiatives(dan.now)
            .await
            .unwrap()
            .into_iter()
            .map(|i| (i.key, i.progress, i.version))
            .collect();
        // The split below is written on the epic, so the epic's version is checked too.
        let epics: Vec<_> = h
            .epic_dtos(None, dan.now)
            .await
            .unwrap()
            .into_iter()
            .map(|e| (e.key, e.version))
            .collect();
        (board, initiatives, epics, h.readiness(&s).await.unwrap())
    };
    let before = snapshot().await;
    let ask = ask_eva(&h, &dan, &s).await;
    let _open = ask_eva(&h, &dan, &s).await; // stays open while the snapshots are compared
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let mention = Conversation {
        reply_to: Some(root),
        mentions: vec!["bo@example.com".into()],
        ..Default::default()
    };
    h.comment_on(&dan, &on_story(&s), "cc", None, &mention, &[])
        .await
        .unwrap();
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    h.comment_on(&eva, &on_story(&s), "a", None, &answer, &[])
        .await
        .unwrap();
    let split = Conversation {
        split_from: Some(root),
        ..Default::default()
    };
    h.comment_on(
        &dan,
        &CommentTarget::Item(ItemType::Epic, e.clone()),
        "moved",
        None,
        &split,
        &[],
    )
    .await
    .unwrap();
    h.comment_on(
        &eva,
        &CommentTarget::Decision(d.id()),
        "leaning to A",
        None,
        &Conversation::default(),
        &[],
    )
    .await
    .unwrap();
    let ask2 = ask_eva(&h, &dan, &other).await;
    h.withdraw_ask(&dan, ask2, false).await.unwrap();
    // GRA-1054: an edit of a comment and an ask, and a removal of a thread's first comment, change nothing either.
    h.edit_comment(&dan, root, "schema, again?").await.unwrap();
    h.remove_comment(&dan, root).await.unwrap();
    let after = snapshot().await;
    assert_eq!(before, after);
}

fn actions(sink: &MemSink, action: &str) -> Vec<serde_json::Value> {
    sink.0
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.action == action)
        .map(|r| r.payload.clone())
        .collect()
}

async fn plain(h: &Handlers, c: &Ctx, on: &CommentTarget, body: &str, reply: Option<i64>) -> i64 {
    let conv = Conversation {
        reply_to: reply,
        ..Default::default()
    };
    h.comment_on(c, on, body, None, &conv, &[]).await.unwrap().0
}

/// Catches (GRA-1054): an edit that does not change the text, is not marked edited in the thread, or is logged
/// with text in its entry; on a story and on a required decision alike.
#[tokio::test]
async fn the_author_edits_a_comment_and_the_thread_shows_it_edited() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let d = h
        .require_decision(&dan, "d", &s, "Pick", "dan@example.com", None, None)
        .await
        .unwrap();
    for on in [on_story(&s), CommentTarget::Decision(d.id())] {
        let id = plain(&h, &dan, &on, "teh plan", None).await;
        let edited_at = Utc.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).unwrap();
        let later = Ctx {
            now: edited_at,
            ..ctx("DAN@example.com")
        };
        assert_eq!(h.edit_comment(&later, id, "  the plan ").await.unwrap(), on);
        let all = match &on {
            CommentTarget::Decision(d) => h.comments_for_decision(*d).await.unwrap(),
            _ => h.comments_for_story(&s).await.unwrap(),
        };
        let c = all.iter().find(|c| c.id == id).unwrap();
        assert_eq!(c.body, "the plan");
        assert_eq!(c.edited_at, Some(edited_at));
        assert_eq!(c.removed_at, None);
        assert_eq!(c.at, dan.now, "an edit keeps the comment's own time");
    }
    let edits = actions(&sink, "comment_edited");
    assert_eq!(edits.len(), 2);
    // An edit's entry names the comment and its thread, and holds no text.
    let keys: Vec<&String> = edits[0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["comment_id", "thread_id"], "{}", edits[0]);
}

/// Catches (GRA-1054): someone other than the author editing or removing a comment. The handler takes no admin flag,
/// so no caller has more power than another; a refusal writes nothing and logs nothing.
#[tokio::test]
async fn only_the_author_edits_or_removes_a_comment() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let id = plain(&h, &dan, &on_story(&s), "mine", None).await;
    let before = sink.0.lock().unwrap().len();
    assert!(matches!(
        h.edit_comment(&eva, id, "hers now").await,
        Err(HandlerError::Forbidden)
    ));
    assert!(matches!(
        h.remove_comment(&eva, id).await,
        Err(HandlerError::Forbidden)
    ));
    let c = &h.comments_for_story(&s).await.unwrap()[0];
    assert_eq!(
        (c.body.as_str(), c.edited_at, c.removed_at),
        ("mine", None, None)
    );
    assert_eq!(sink.0.lock().unwrap().len(), before);
    // A comment that does not exist is not found, for edit and removal alike.
    assert!(matches!(
        h.edit_comment(&dan, id + 100, "x").await,
        Err(HandlerError::NotFound)
    ));
    assert!(matches!(
        h.remove_comment(&dan, id + 100).await,
        Err(HandlerError::NotFound)
    ));
}

/// Catches (GRA-1054): a removal that deletes the row (the thread and its replies would break), keeps the text, or
/// logs it; a second removal that logs again; an edit of a removed comment accepted.
#[tokio::test]
async fn a_removed_comment_stays_as_a_marker_without_its_text() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool.clone());
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let root = plain(&h, &dan, &on_story(&s), "secret plan", None).await;
    let reply = plain(&h, &eva, &on_story(&s), "nice", Some(root)).await;
    let removed_at = Utc.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap();
    let later = Ctx {
        now: removed_at,
        ..dan.clone()
    };
    assert_eq!(h.remove_comment(&later, root).await.unwrap(), on_story(&s));
    let all = h.comments_for_story(&s).await.unwrap();
    assert_eq!(all.len(), 2, "the marker and the reply both stay");
    let (m, r) = (&all[0], &all[1]);
    assert_eq!(
        (m.id, m.body.as_str(), m.removed_at),
        (root, "", Some(removed_at))
    );
    assert_eq!(
        m.author, "dan@example.com",
        "the marker says who removed it: its author"
    );
    assert_eq!((r.id, r.thread_id), (reply, Some(root)));
    let stored: String = sqlx::query_scalar("SELECT body FROM comments WHERE id = $1")
        .bind(root)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, "", "the text leaves the row");
    let removals = actions(&sink, "comment_removed");
    assert_eq!(removals.len(), 1);
    assert!(
        !removals[0].to_string().contains("secret"),
        "a removal entry must not keep the text: {}",
        removals[0]
    );
    assert_eq!(
        (
            removals[0]["comment_id"].as_i64(),
            removals[0]["thread_id"].as_i64()
        ),
        (Some(root), Some(root))
    );
    // A retried removal is answered as done and logs nothing more.
    h.remove_comment(&dan, root).await.unwrap();
    assert_eq!(actions(&sink, "comment_removed").len(), 1);
    assert!(matches!(
        h.edit_comment(&dan, root, "back again").await,
        Err(HandlerError::Validation(m)) if m.contains("removed")
    ));
    // A reply can still join the thread whose first comment was removed.
    plain(&h, &eva, &on_story(&s), "still here", Some(root)).await;
}

/// Catches (GRA-1054): removing an unanswered ask that leaves it open (the person asked stays waited on), and a
/// withdrawal that is not logged as one.
#[tokio::test]
async fn removing_an_open_ask_withdraws_it() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    h.remove_comment(&dan, ask).await.unwrap();
    assert!(h.waiting_on("eva@example.com").await.unwrap().is_empty());
    let c = h
        .comments_for_story(&s)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == ask)
        .unwrap();
    let a = c.ask.unwrap();
    assert_eq!(a.state, reeve_protocol::AskState::Withdrawn);
    assert_eq!(a.asked, vec!["eva@example.com".to_string()]);
    assert_eq!(actions(&sink, "ask_withdrawn").len(), 1);
    assert_eq!(actions(&sink, "comment_removed").len(), 1);
}

/// Catches (r124): an ask edited at all. An answer names the ask, not the words its person read, so an edit could make
/// an answer close a question nobody answered; an ask is removed (which withdraws it) and asked again instead.
#[tokio::test]
async fn an_ask_is_never_edited() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let open = ask_eva(&h, &dan, &s).await;
    let answered = ask_eva(&h, &dan, &s).await;
    let all = h.comments_for_story(&s).await.unwrap();
    let root = all.iter().find(|c| c.id == answered).unwrap().thread_id;
    let answer = Conversation {
        reply_to: root,
        answers: Some(answered),
        ..Default::default()
    };
    h.comment_on(&eva, &on_story(&s), "slug", None, &answer, &[])
        .await
        .unwrap();
    for ask in [open, answered] {
        assert!(matches!(
            h.edit_comment(&dan, ask, "something else").await,
            Err(HandlerError::Validation(m)) if m.contains("an ask can't be edited")
        ));
    }
    let w = h.waiting_on("eva@example.com").await.unwrap();
    assert_eq!((w.len(), w[0].excerpt.as_str()), (1, "which column?"));
    assert!(actions(&sink, "comment_edited").is_empty());
}

/// Catches (GRA-1054): an edit that skips the new-comment checks (blank, too long), or an unchanged text that
/// marks the comment edited and logs an entry (a retry must write nothing). Mentions stay as created.
#[tokio::test]
async fn an_edit_is_checked_like_a_new_comment_and_a_repeat_writes_nothing() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let mention = Conversation {
        mentions: vec!["bo@example.com".into()],
        ..Default::default()
    };
    let (id, _) = h
        .comment_on(&dan, &on_story(&s), "hi bo", None, &mention, &[])
        .await
        .unwrap();
    for bad in ["   ".to_string(), "x".repeat(BODY_MAX_CHARS + 1)] {
        assert!(matches!(
            h.edit_comment(&dan, id, &bad).await,
            Err(HandlerError::Validation(_))
        ));
    }
    h.edit_comment(&dan, id, " hi bo ").await.unwrap();
    let c = &h.comments_for_story(&s).await.unwrap()[0];
    assert_eq!(c.edited_at, None, "the same text is no edit");
    assert!(actions(&sink, "comment_edited").is_empty());
    h.edit_comment(&dan, id, "hi eva").await.unwrap();
    let c = &h.comments_for_story(&s).await.unwrap()[0];
    assert_eq!(
        c.mentions,
        vec!["bo@example.com".to_string()],
        "mentions stay as created"
    );
}

/// Catches (GRA-1054): a migration that lets a removed comment keep its text.
#[tokio::test]
async fn a_removed_comment_cannot_hold_text() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool.clone());
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let id = plain(&h, &dan, &on_story(&s), "x", None).await;
    let e = sqlx::query("UPDATE comments SET removed_at = now() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(
        sqlstate(&e),
        ("23514".into(), Some("comments_removed_has_no_body".into()))
    );
}

/// Catches (r124): an answer to an ask rewritten or removed by its person's automation token or a connected app.
/// An answer is written only interactively (kb/ADR-0034 R3), so changing it is held to the same rule; the same answer
/// is tried with each token kind.
#[tokio::test]
async fn an_answer_is_changed_only_interactively() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let (dan, eva) = (ctx("dan@example.com"), ctx("eva@example.com"));
    let s = story(&h, &dan).await;
    let ask = ask_eva(&h, &dan, &s).await;
    let root = h.comments_for_story(&s).await.unwrap()[0].id;
    let answer = Conversation {
        reply_to: Some(root),
        answers: Some(ask),
        ..Default::default()
    };
    let (ans, _) = h
        .comment_on(&eva, &on_story(&s), "slug", None, &answer, &[])
        .await
        .unwrap();
    let before = sink.0.lock().unwrap().len();
    for c in [
        ctx_via("eva@example.com", Via::Automation, None),
        ctx_via("eva@example.com", Via::Interactive, Some("claude.ai")),
    ] {
        assert!(matches!(
            h.edit_comment(&c, ans, "id").await,
            Err(HandlerError::Validation(m)) if m.contains("interactively")
        ));
        assert!(matches!(
            h.remove_comment(&c, ans).await,
            Err(HandlerError::Validation(m)) if m.contains("interactively")
        ));
    }
    assert_eq!(
        sink.0.lock().unwrap().len(),
        before,
        "a refusal logs nothing"
    );
    let c = h
        .comments_for_story(&s)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == ans)
        .unwrap();
    assert_eq!((c.body.as_str(), c.removed_at), ("slug", None));
    // Interactively, the person who answered still may.
    h.edit_comment(&eva, ans, "slug, lower case").await.unwrap();
}

/// Catches (r124): a stale edit (another tab's, or a delayed retry) overwriting newer text. An edit may name the
/// revision it read; a different one is a conflict naming the current revision, unless the text is already the one
/// sent (a retry of the edit that made it). Without a revision an edit is applied as before.
#[tokio::test]
async fn an_edit_from_a_stale_revision_is_a_conflict() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let dan = ctx("dan@example.com");
    let s = story(&h, &dan).await;
    let id = plain(&h, &dan, &on_story(&s), "v1", None).await;
    assert_eq!(h.comments_for_story(&s).await.unwrap()[0].revision, 1);
    h.edit_comment_at(&dan, id, "v2", Some(1)).await.unwrap();
    assert_eq!(h.comments_for_story(&s).await.unwrap()[0].revision, 2);
    assert!(matches!(
        h.edit_comment_at(&dan, id, "v2 from the other tab", Some(1))
            .await,
        Err(HandlerError::Conflict { current: 2 })
    ));
    h.edit_comment_at(&dan, id, "v2", Some(1)).await.unwrap();
    let c = &h.comments_for_story(&s).await.unwrap()[0];
    assert_eq!((c.body.as_str(), c.revision), ("v2", 2));
    assert_eq!(actions(&sink, "comment_edited").len(), 1);
    h.edit_comment_at(&dan, id, "v3", None).await.unwrap();
    h.remove_comment(&dan, id).await.unwrap();
    assert_eq!(h.comments_for_story(&s).await.unwrap()[0].revision, 4);
}
