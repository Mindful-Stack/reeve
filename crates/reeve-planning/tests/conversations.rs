mod common;

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use reeve_planning::*;
use reeve_protocol::{ItemType, Key, Kind, Via};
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
    Ctx {
        client: None,
        actor: actor.into(),
        via: Via::Interactive,
        now: Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap(),
    }
}

async fn story(h: &Handlers, c: &Ctx) -> Key {
    h.create_story(
        c,
        "s",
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
/// `lock_thread` until the first commits, so its id is larger *and* it becomes visible later.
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
    assert_eq!(
        ports.comments.lock_thread(&mut t1, root).await.unwrap(),
        Some(on.clone())
    );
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
        p2.comments.lock_thread(&mut t2, root).await.unwrap();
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
