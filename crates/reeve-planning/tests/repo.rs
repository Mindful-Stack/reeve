mod common;
use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use reeve_planning::{
    ActivityRecord, ActivitySink, BlockerFact, BriefTemplate, Closed, CommentTarget, Ctx,
    DoneWindow, Epic, Handlers, Initiative, ItemLink, ItemType, NewComment, PlanningPorts,
    Promisable, Promise, PromiseFacts, PromiseItem, PromiseTarget, PromisedStoryRow, RepoError,
    RequiredDecision, Settings, StoredBriefTemplate, StoredWebLink, Story, StoryFilter,
    StoryPromiseRow, StoryText, UrgentMark, WebLink, compute_readiness, make_planning_ports,
};
use reeve_protocol::{
    BriefTemplateLevel, CheckResult, ClosureKind, DeliveryState, ItemLinkType, Key, Kind, Reason,
    Resolution, Reversibility, SprintState, TokenKind, Via,
};
use std::sync::Arc;

#[tokio::test]
async fn keys_items_versions_and_readiness_inputs() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let now = Utc.with_ymd_and_hms(2026, 10, 26, 9, 0, 0).unwrap();
    let buckets = vec!["Now".to_string(), "Later".to_string()];

    let mut tx = pool.begin().await.unwrap();
    let k1 = ports.keys.next_key(&mut tx, "ABC").await.unwrap();
    let k2 = ports.keys.next_key(&mut tx, "ABC").await.unwrap();
    assert_eq!(
        (k1.to_string(), k2.to_string()),
        ("ABC-1".to_string(), "ABC-2".to_string())
    );
    let ini = Initiative::new(k1.clone(), "Orion", "", "Now", &buckets, None, None).unwrap();
    assert!(
        ports
            .initiatives
            .insert_initiative(&mut tx, &ini, "idem-ini", now)
            .await
            .unwrap()
    );
    let epic = Epic::new(k2.clone(), "Orion v2", Some(k1.clone()), "").unwrap();
    assert!(
        ports
            .epics
            .insert_epic(&mut tx, &epic, "idem-epic", now)
            .await
            .unwrap()
    );
    let k3 = ports.keys.next_key(&mut tx, "ABC").await.unwrap();
    let story = Story::new(
        k3.clone(),
        "Booking flow",
        Kind::Story,
        Some(k2.clone()),
        "",
        vec!["works".into()],
        None,
        vec![],
    )
    .unwrap();
    assert!(
        ports
            .stories
            .insert_story(&mut tx, &story, "idem-story", now)
            .await
            .unwrap()
    );
    let dup = Story::new(
        ports.keys.next_key(&mut tx, "ABC").await.unwrap(),
        "Dup",
        Kind::Story,
        None,
        "",
        vec![],
        None,
        vec![],
    )
    .unwrap();
    assert!(
        !ports
            .stories
            .insert_story(&mut tx, &dup, "idem-story", now)
            .await
            .unwrap(),
        "a repeated idempotency key inserts nothing"
    );
    let (d, inserted) = ports
        .decisions
        .insert_decision(
            &mut tx,
            ItemType::Epic,
            &k2,
            "Pick queue",
            "dan@example.com",
            None,
            None,
            "idem-d",
            now,
        )
        .await
        .unwrap();
    assert!(inserted);
    let (again, inserted_again) = ports
        .decisions
        .insert_decision(
            &mut tx,
            ItemType::Epic,
            &k2,
            "Pick queue",
            "dan@example.com",
            None,
            None,
            "idem-d",
            now,
        )
        .await
        .unwrap();
    assert!(!inserted_again);
    assert_eq!(
        again.id(),
        d.id(),
        "a repeated idempotency key returns the existing decision"
    );
    tx.commit().await.unwrap();

    // Idempotency lookups find the same keys.
    assert_eq!(
        ports
            .keys
            .find_by_idempotency(ItemType::Story, "idem-story")
            .await
            .unwrap(),
        Some(k3.clone())
    );
    assert_eq!(
        ports
            .keys
            .find_by_idempotency(ItemType::Story, "nope")
            .await
            .unwrap(),
        None
    );

    // Readiness input carries ancestors epic-first, their decisions, and criteria count.
    let mut tx = pool.begin().await.unwrap();
    let input = ports
        .reads
        .readiness_inputs(&mut tx, std::slice::from_ref(&k3))
        .await
        .unwrap()
        .remove(&k3)
        .unwrap();
    assert_eq!(
        input
            .ancestors
            .iter()
            .map(|a| a.key.to_string())
            .collect::<Vec<_>>(),
        ["ABC-2", "ABC-1"]
    );
    assert!(!input.ancestors[0].discovery_complete);
    assert_eq!(input.ancestors[0].decisions[0].id, d.id());
    assert_eq!(input.criteria_count, 1);
    tx.rollback().await.unwrap();

    // Version check: a stale update is refused with the current version.
    let mut tx = pool.begin().await.unwrap();
    let fresh = ports.stories.get_story(&k3).await.unwrap();
    ports
        .stories
        .set_delivery(
            &mut tx,
            &target(
                &k3,
                DeliveryState::InProgress,
                None,
                Some("dan@example.com"),
            ),
            fresh.version(),
            now,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let err = ports
        .stories
        .set_delivery(
            &mut tx,
            &target(&k3, DeliveryState::InReview, None, None),
            fresh.version(),
            now,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        reeve_planning::RepoError::Conflict { current: 2 }
    ));
    tx.rollback().await.unwrap();
    let after = ports.stories.get_story(&k3).await.unwrap();
    assert_eq!(
        after.owner(),
        Some("dan@example.com"),
        "owner_if_none fills an empty owner"
    );
    assert_eq!(after.version(), 2);
    assert_eq!(after.delivery(), DeliveryState::InProgress);

    // Done with a resolution: owner_if_none does not overwrite an existing owner; counts see the completion.
    let mut tx = pool.begin().await.unwrap();
    ports
        .stories
        .set_delivery(
            &mut tx,
            &target(
                &k3,
                DeliveryState::Done,
                Some(Resolution::Completed),
                Some("other@example.com"),
            ),
            2,
            now,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let done = ports.stories.get_story(&k3).await.unwrap();
    assert_eq!(done.owner(), Some("dan@example.com"));
    assert_eq!(done.delivery(), DeliveryState::Done);
    assert_eq!(done.resolution(), Some(Resolution::Completed));
    let mut tx = pool.begin().await.unwrap();
    let counts = ports
        .reads
        .story_counts_under_initiative_in(&mut tx, &k1)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!((counts.completed, counts.dropped, counts.total), (1, 0, 1));

    // Reopening to todo with no resolution clears the resolution.
    let mut tx = pool.begin().await.unwrap();
    ports
        .stories
        .set_delivery(
            &mut tx,
            &target(&k3, DeliveryState::Todo, None, None),
            3,
            now,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let reopened = ports.stories.get_story(&k3).await.unwrap();
    assert_eq!(reopened.delivery(), DeliveryState::Todo);
    assert_eq!(reopened.resolution(), None);
    assert_eq!(reopened.version(), 4);
    let mut tx = pool.begin().await.unwrap();
    let counts = ports
        .reads
        .story_counts_under_initiative_in(&mut tx, &k1)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!((counts.completed, counts.dropped, counts.total), (0, 0, 1));

    // update_story, update_epic and update_initiative: success, stale write, missing row.
    // update_story answers the row as it wrote it. Catches: an answer that is the argument handed back (the
    // version would still be 4).
    let mut tx = pool.begin().await.unwrap();
    let edited = ports
        .stories
        .update_story(&mut tx, &reopened, None, 4, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(edited.version(), 5, "one above the expected version");
    assert_eq!(ports.stories.get_story(&k3).await.unwrap(), edited);
    let mut tx = pool.begin().await.unwrap();
    assert!(matches!(
        ports
            .stories
            .update_story(&mut tx, &reopened, None, 4, now)
            .await
            .unwrap_err(),
        reeve_planning::RepoError::Conflict { current: 5 }
    ));
    tx.rollback().await.unwrap();

    // A content update writes rank only when one is supplied: `reopened` carries the rank read earlier, and a rerank
    // committed since must survive an update that supplies none. The answer carries the rank the row has, which is
    // not the argument's. Catches: an answer built from the argument (it would show the stale rank).
    let stale_rank = reopened.rank();
    let mut tx = pool.begin().await.unwrap();
    ports
        .stories
        .set_ranks(&mut tx, &[(k3.clone(), stale_rank + 7)])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let kept = ports
        .stories
        .update_story(&mut tx, &reopened, None, 5, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        (kept.rank(), kept.version()),
        (stale_rank + 7, 6),
        "a rank-less update restored a stale rank, or answered the argument's"
    );
    assert_eq!(ports.stories.get_story(&k3).await.unwrap(), kept);
    let mut tx = pool.begin().await.unwrap();
    let ranked = ports
        .stories
        .update_story(&mut tx, &reopened, Some(3), 6, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!((ranked.rank(), ranked.version()), (3, 7));
    assert_eq!(ports.stories.get_story(&k3).await.unwrap().rank(), 3);

    let mut tx = pool.begin().await.unwrap();
    ports
        .epics
        .update_epic(&mut tx, &epic, 1, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(ports.epics.get_epic(&k2).await.unwrap().version(), 2);
    let mut tx = pool.begin().await.unwrap();
    assert!(matches!(
        ports
            .epics
            .update_epic(&mut tx, &epic, 1, now)
            .await
            .unwrap_err(),
        reeve_planning::RepoError::Conflict { current: 2 }
    ));
    tx.rollback().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    ports
        .initiatives
        .update_initiative(&mut tx, &ini, 1, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        ports
            .initiatives
            .get_initiative(&k1)
            .await
            .unwrap()
            .version(),
        2
    );
    let mut tx = pool.begin().await.unwrap();
    assert!(matches!(
        ports
            .initiatives
            .update_initiative(&mut tx, &ini, 1, now)
            .await
            .unwrap_err(),
        reeve_planning::RepoError::Conflict { current: 2 }
    ));
    tx.rollback().await.unwrap();

    let ghost: reeve_protocol::Key = "ABC-99".parse().unwrap();
    let mut tx = pool.begin().await.unwrap();
    let ghost_epic = Epic::new(ghost.clone(), "Ghost", None, "").unwrap();
    assert!(matches!(
        ports
            .epics
            .update_epic(&mut tx, &ghost_epic, 1, now)
            .await
            .unwrap_err(),
        reeve_planning::RepoError::NotFound
    ));
    assert!(matches!(
        ports
            .stories
            .set_delivery(
                &mut tx,
                &target(&ghost, DeliveryState::Done, None, None),
                1,
                now,
            )
            .await
            .unwrap_err(),
        reeve_planning::RepoError::NotFound
    ));
    tx.rollback().await.unwrap();
    assert!(matches!(
        ports.stories.get_story(&ghost).await.unwrap_err(),
        reeve_planning::RepoError::NotFound
    ));

    // Saving a decision's check result round-trips through JSONB.
    let mut tx = pool.begin().await.unwrap();
    let d2 = ports.decisions.get_decision(d.id()).await.unwrap();
    let d2 = written(
        &d2,
        CheckResult::Accepted {
            commit: "abc123".into(),
            reversibility: None,
        },
        Some(now),
        d2.closed().cloned(),
    );
    ports.decisions.save_decision(&mut tx, &d2).await.unwrap();
    tx.commit().await.unwrap();
    let after_d = ports.decisions.get_decision(d.id()).await.unwrap();
    assert_eq!(
        after_d.check(),
        &CheckResult::Accepted {
            commit: "abc123".into(),
            reversibility: None,
        }
    );
    assert_eq!(after_d.version(), 2);
    let mut tx = pool.begin().await.unwrap();
    assert!(
        matches!(
            ports
                .decisions
                .save_decision(&mut tx, &d2)
                .await
                .unwrap_err(),
            reeve_planning::RepoError::Conflict { current: 2 }
        ),
        "saving with the old version is refused"
    );
    tx.rollback().await.unwrap();

    // A second story without an epic: untriaged, labelled, blocked by the first.
    let mut tx = pool.begin().await.unwrap();
    let ku = ports.keys.next_key(&mut tx, "ABC").await.unwrap();
    let loose = Story::new(
        ku.clone(),
        "Loose",
        Kind::Story,
        None,
        "",
        vec![],
        None,
        vec!["watches".to_string()],
    )
    .unwrap();
    assert!(
        ports
            .stories
            .insert_story(&mut tx, &loose, "idem-loose", now)
            .await
            .unwrap()
    );
    ports.stories.add_block(&mut tx, &ku, &k3).await.unwrap();
    ports.stories.add_block(&mut tx, &ku, &k3).await.unwrap();
    let input = ports
        .reads
        .readiness_inputs(&mut tx, std::slice::from_ref(&ku))
        .await
        .unwrap()
        .remove(&ku)
        .unwrap();
    assert_eq!(
        input.blockers,
        vec![BlockerFact {
            key: k3.clone(),
            delivery: DeliveryState::Todo,
            owner: Some("dan@example.com".into())
        }],
        "the duplicate edge is one fact"
    );
    tx.commit().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        ports
            .reads
            .blockers_of_many(&mut tx, std::slice::from_ref(&ku))
            .await
            .unwrap()
            .remove(&ku)
            .unwrap()
            .into_iter()
            .map(|(k, title)| (k, !title.is_empty()))
            .collect::<Vec<_>>(),
        vec![(k3.clone(), true)],
        "each blocker comes with its title"
    );
    tx.rollback().await.unwrap();

    // The loader returns facts, not policy: every blocker (done included) with its delivery and owner, and the
    // story's own owner. Rolled back, so the rest of the test sees only k3 blocking.
    let mut tx = pool.begin().await.unwrap();
    let mut extra = Vec::new();
    for owner in [Some("mia@example.com"), None] {
        let k = ports.keys.next_key(&mut tx, "ABC").await.unwrap();
        let st = Story::new(
            k.clone(),
            "Extra",
            Kind::Story,
            None,
            "",
            vec![],
            owner.map(Into::into),
            vec![],
        )
        .unwrap();
        assert!(
            ports
                .stories
                .insert_story(&mut tx, &st, &format!("idem-{k}"), now)
                .await
                .unwrap()
        );
        ports.stories.add_block(&mut tx, &ku, &k).await.unwrap();
        extra.push(k);
    }
    sqlx::query("UPDATE stories SET owner = 'dan@example.com' WHERE key = $1")
        .bind(ku.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let (k_review, k_done) = (extra[0].clone(), extra[1].clone());
    for (k, to, res) in [
        (&k_review, DeliveryState::InReview, None),
        (&k_done, DeliveryState::Done, Some(Resolution::Completed)),
    ] {
        let v = ports
            .stories
            .get_story_for_update(&mut tx, k)
            .await
            .unwrap()
            .version();
        ports
            .stories
            .set_delivery(&mut tx, &target(k, to, res, None), v, now)
            .await
            .unwrap();
    }
    let input = ports
        .reads
        .readiness_inputs(&mut tx, std::slice::from_ref(&ku))
        .await
        .unwrap()
        .remove(&ku)
        .unwrap();
    assert_eq!(
        input.owner.as_deref(),
        Some("dan@example.com"),
        "the story's own owner is loaded"
    );
    assert_eq!(
        input.blockers,
        vec![
            BlockerFact {
                key: k3.clone(),
                delivery: DeliveryState::Todo,
                owner: Some("dan@example.com".into())
            },
            BlockerFact {
                key: k_review.clone(),
                delivery: DeliveryState::InReview,
                owner: Some("mia@example.com".into())
            },
            BlockerFact {
                key: k_done.clone(),
                delivery: DeliveryState::Done,
                owner: None
            },
        ],
        "every blocker, done included, with its delivery and owner, in key-number order"
    );
    tx.rollback().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    assert!(
        ports.stories.add_block(&mut tx, &ku, &ku).await.is_err(),
        "a story cannot block itself"
    );
    drop(tx);

    // Comments: the same external_ref returns the existing row.
    let mut tx = pool.begin().await.unwrap();
    let (c1, fresh_c) = ports
        .comments
        .insert_comment(
            &mut tx,
            &CommentTarget::Item(ItemType::Story, k3.clone()),
            &NewComment {
                author: "dan@example.com",
                body: "hi",
                at: now,
                thread: None,
                split_from: None,
                local_agent_session: None,
                external_ref: Some("jira-c1"),
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    let (c2, fresh_c2) = ports
        .comments
        .insert_comment(
            &mut tx,
            &CommentTarget::Item(ItemType::Story, k3.clone()),
            &NewComment {
                author: "dan@example.com",
                body: "hi again",
                at: now,
                thread: None,
                split_from: None,
                local_agent_session: None,
                external_ref: Some("jira-c1"),
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(fresh_c && !fresh_c2);
    assert_eq!(c1, c2);
    assert_eq!(
        ports
            .comments
            .list_comments_for_story(&k3)
            .await
            .unwrap()
            .len(),
        1
    );

    // Filters.
    let keys = |v: Vec<Story>| v.iter().map(|s| s.key().to_string()).collect::<Vec<_>>();
    let f = |f: StoryFilter| {
        let ports = ports.clone();
        let pool = pool.clone();
        async move {
            let mut tx = pool.begin().await.unwrap();
            let found = ports
                .stories
                .list_stories(&mut tx, &f, DoneWindow::All)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            keys(found)
        }
    };
    assert_eq!(
        f(StoryFilter {
            untriaged: true,
            ..Default::default()
        })
        .await,
        [ku.to_string()]
    );
    assert_eq!(
        f(StoryFilter {
            label: Some("watches".into()),
            ..Default::default()
        })
        .await,
        [ku.to_string()]
    );
    assert_eq!(
        f(StoryFilter {
            epic: Some(k2.clone()),
            ..Default::default()
        })
        .await,
        [k3.to_string()]
    );
    assert_eq!(
        f(StoryFilter {
            owner: Some("dan@example.com".into()),
            ..Default::default()
        })
        .await,
        [k3.to_string()]
    );
    assert_eq!(
        f(StoryFilter {
            delivery: Some(DeliveryState::Todo),
            ..Default::default()
        })
        .await
        .len(),
        2
    );
    assert_eq!(
        f(StoryFilter {
            delivery: Some(DeliveryState::Done),
            ..Default::default()
        })
        .await
        .len(),
        0
    );
}

#[tokio::test]
async fn statement_counter_counts_each_statement() {
    let (_c, pool) = common::pg_counted().await;
    let one = common::statements(&pool, || async {
        sqlx::query("SELECT 1").execute(&pool).await.unwrap();
    })
    .await;
    let three = common::statements(&pool, || async {
        for _ in 0..3 {
            sqlx::query("SELECT 1").execute(&pool).await.unwrap();
        }
    })
    .await;
    assert_eq!(three - one, 2, "one={one} three={three}");
    let tx_cost = common::statements(&pool, || async {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT 1").execute(&mut *tx).await.unwrap();
        tx.rollback().await.unwrap();
    })
    .await;
    assert_eq!(tx_cost - one, 2, "BEGIN and ROLLBACK are counted");
    let concurrent = common::statements(&pool, || async {
        let (a, b) = tokio::join!(
            sqlx::query("SELECT pg_sleep(0.2)").execute(&pool),
            sqlx::query("SELECT 1").execute(&pool)
        );
        a.unwrap();
        b.unwrap();
    })
    .await;
    assert_eq!(
        concurrent - one,
        1,
        "statements on a second connection are counted"
    );
}

struct NoSink;
#[async_trait]
impl ActivitySink for NoSink {
    async fn record(
        &self,
        _tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        _rec: ActivityRecord,
    ) -> Result<(), RepoError> {
        Ok(())
    }
}

fn handlers(pool: &sqlx::PgPool) -> Handlers {
    Handlers {
        ports: make_planning_ports(pool.clone()),
        activity: Arc::new(NoSink),
        pool: pool.clone(),
        settings: Settings {
            key_prefix: "ABC".into(),
            horizon_buckets: vec!["Now".into(), "Later".into()],
            repos: vec!["knowledge-base".into(), "kb".into()],
            done_window_days: 14,
            sprint_length_days: 14,
            upkeep_line: 20,
        },
    }
}

fn dan() -> Ctx {
    Ctx {
        client: None,
        actor: "dan@example.com".into(),
        via: Via::Interactive,
        now: Utc.with_ymd_and_hms(2026, 10, 26, 9, 0, 0).unwrap(),
    }
}

async fn story(
    h: &Handlers,
    idem: &str,
    kind: Kind,
    epic: Option<&Key>,
    criteria: &[&str],
) -> Story {
    h.create_story(
        &dan(),
        idem,
        idem,
        kind,
        epic.cloned(),
        "",
        criteria.iter().map(|c| c.to_string()).collect(),
        vec![],
        None,
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn stories_by_keys_keeps_the_order_given() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let k1 = story(&h, "s1", Kind::Story, None, &[]).await.key().clone();
    let k2 = story(&h, "s2", Kind::Story, None, &[]).await.key().clone();
    let k3 = story(&h, "s3", Kind::Story, None, &[]).await.key().clone();
    let missing: Key = "ABC-99".parse().unwrap();
    let mut tx = pool.begin().await.unwrap();
    let got = h
        .ports
        .reads
        .stories_by_keys(&mut tx, &[k3.clone(), k1.clone(), missing, k2.clone()])
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(
        got.iter().map(|s| s.key().clone()).collect::<Vec<_>>(),
        vec![k3, k1, k2]
    );
}

#[tokio::test]
async fn batched_readiness_equals_one_key_at_a_time() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let c = dan();
    let i1 = h
        .create_initiative(&c, "i1", "I1", "", "Now", None, None, None)
        .await
        .unwrap();
    let i2 = h
        .create_initiative(&c, "i2", "I2", "", "Now", None, None, None)
        .await
        .unwrap();
    h.mark_initiative_discovery(&c, i1.key(), i1.version(), true)
        .await
        .unwrap();
    let e1 = h
        .create_epic(&c, "e1", "E1", Some(i1.key().clone()), "", None)
        .await
        .unwrap();
    let e2 = h
        .create_epic(&c, "e2", "E2", Some(i2.key().clone()), "", None)
        .await
        .unwrap();
    let e3 = h.create_epic(&c, "e3", "E3", None, "", None).await.unwrap();
    h.mark_epic_discovery(&c, e1.key(), e1.version(), true)
        .await
        .unwrap();

    let s1 = story(&h, "S1", Kind::Story, Some(e1.key()), &["c"]).await;
    let s2 = story(&h, "S2", Kind::Story, Some(e2.key()), &[]).await;
    let s3 = story(&h, "S3", Kind::Story, None, &["c"]).await;
    let b1 = story(&h, "B1", Kind::Bug, None, &["c"]).await;
    let c1 = story(&h, "C1", Kind::Chore, None, &[]).await;
    let s4 = story(&h, "S4", Kind::Story, Some(e1.key()), &["c"]).await;
    let s5 = story(&h, "S5", Kind::Story, Some(e1.key()), &["c"]).await;
    let s6 = story(&h, "S6", Kind::Story, Some(e1.key()), &["c"]).await;
    let d1 = story(&h, "D1", Kind::Story, Some(e1.key()), &["c"]).await;
    let s7 = story(&h, "S7", Kind::Story, Some(e3.key()), &["c"]).await;

    // Decisions: unchecked, no record on I2; closed and accepted on E1; not found on S1.
    let d_i2 = h
        .require_decision(&c, "d-i2", i2.key(), "On I2", "dan", None, None)
        .await
        .unwrap();
    let d_closed = h
        .require_decision(&c, "d-closed", e1.key(), "Closed on E1", "dan", None, None)
        .await
        .unwrap();
    h.close_decision(
        &c,
        d_closed.id(),
        ClosureKind::Withdrawn,
        "no longer needed",
    )
    .await
    .unwrap();
    let d_acc = h
        .require_decision(&c, "d-acc", e1.key(), "Accepted on E1", "dan", None, None)
        .await
        .unwrap();
    let d_s1 = h
        .require_decision(&c, "d-s1", s1.key(), "On S1", "dan", None, None)
        .await
        .unwrap();
    for (d, rid, check) in [
        (
            &d_acc,
            "kb/ADR-0001",
            CheckResult::Accepted {
                commit: "abc".into(),
                reversibility: None,
            },
        ),
        (&d_s1, "kb/ADR-0002", CheckResult::NotFound),
    ] {
        let linked = h
            .link_record(&c, d.id(), "kb", "knowledge/adrs/x.md", rid, None)
            .await
            .unwrap();
        h.record_check(&c, d.id(), rid, linked.version(), check, true)
            .await
            .unwrap();
    }

    h.add_block(&c, s4.key(), s5.key()).await.unwrap();
    h.add_block(&c, s5.key(), s4.key()).await.unwrap();
    h.add_block(&c, s6.key(), d1.key()).await.unwrap();
    let d1m = h
        .move_story(
            &c,
            d1.key(),
            d1.version(),
            DeliveryState::InProgress,
            None,
            None,
        )
        .await
        .unwrap();
    h.move_story(
        &c,
        d1.key(),
        d1m.version(),
        DeliveryState::Done,
        Some(Resolution::Completed),
        None,
    )
    .await
    .unwrap();

    let all: Vec<Key> = [&s1, &s2, &s3, &b1, &c1, &s4, &s5, &s6, &d1, &s7]
        .iter()
        .map(|s| s.key().clone())
        .collect();
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .unwrap();
    let batched = h.ports.reads.readiness_inputs(&mut tx, &all).await.unwrap();
    assert_eq!(batched.len(), all.len());
    let reasons_of = |k: &Key| compute_readiness(&batched[k]).reasons;
    for k in &all {
        let one = h
            .ports
            .reads
            .readiness_inputs(&mut tx, std::slice::from_ref(k))
            .await
            .unwrap();
        assert_eq!(
            compute_readiness(&one[k]),
            compute_readiness(&batched[k]),
            "{k}"
        );
    }
    let unknown: Key = "ABC-999".parse().unwrap();
    assert!(
        h.ports
            .reads
            .readiness_inputs(&mut tx, &[unknown])
            .await
            .unwrap()
            .is_empty()
    );
    tx.rollback().await.unwrap();

    assert_eq!(
        reasons_of(s1.key()),
        vec![Reason::DecisionRecordNotFound {
            decision_id: d_s1.id(),
            title: "On S1".into()
        }]
    );
    assert_eq!(
        reasons_of(s2.key()),
        vec![
            Reason::AncestorDiscoveryIncomplete {
                item: e2.key().clone()
            },
            Reason::AncestorDiscoveryIncomplete {
                item: i2.key().clone()
            },
            Reason::DecisionNoRecord {
                decision_id: d_i2.id(),
                title: "On I2".into()
            },
            Reason::NoCriteria,
        ]
    );
    assert_eq!(reasons_of(s3.key()), vec![Reason::Untriaged]);
    assert_eq!(reasons_of(b1.key()), vec![Reason::Untriaged]);
    assert_eq!(
        reasons_of(c1.key()),
        vec![Reason::Untriaged, Reason::NoCriteria]
    );
    assert_eq!(
        reasons_of(s4.key()),
        vec![Reason::BlockedBy {
            story: s5.key().clone(),
            delivery: DeliveryState::Todo,
            owner: None
        }]
    );
    assert_eq!(
        reasons_of(s5.key()),
        vec![Reason::BlockedBy {
            story: s4.key().clone(),
            delivery: DeliveryState::Todo,
            owner: None
        }]
    );
    assert_eq!(reasons_of(s6.key()), vec![]);
    assert_eq!(reasons_of(d1.key()), vec![]);
    assert_eq!(
        reasons_of(s7.key()),
        vec![Reason::AncestorDiscoveryIncomplete {
            item: e3.key().clone()
        }]
    );
}

/// Seeds `n` stories (idempotency keys prefixed `tag`), spread over `epics` new epics (each under its own new initiative), one decision per
/// story and a blocker edge to the previous story; returns their keys.
async fn seed(h: &Handlers, tag: &str, n: usize, epics: usize) -> Vec<Key> {
    let c = dan();
    let mut epic_keys = vec![];
    for e in 0..epics {
        let i = h
            .create_initiative(&c, &format!("{tag}-i{e}"), "I", "", "Now", None, None, None)
            .await
            .unwrap();
        let ep = h
            .create_epic(
                &c,
                &format!("{tag}-e{e}"),
                "E",
                Some(i.key().clone()),
                "",
                None,
            )
            .await
            .unwrap();
        epic_keys.push(ep.key().clone());
    }
    let mut keys: Vec<Key> = vec![];
    for j in 0..n {
        let s = story(
            h,
            &format!("{tag}-s{j}"),
            Kind::Story,
            Some(&epic_keys[j % epics]),
            &["c"],
        )
        .await;
        h.require_decision(&c, &format!("{tag}-d{j}"), s.key(), "D", "dan", None, None)
            .await
            .unwrap();
        if let Some(prev) = keys.last() {
            h.add_block(&c, s.key(), prev).await.unwrap();
        }
        keys.push(s.key().clone());
    }
    keys
}

#[tokio::test]
async fn readiness_inputs_costs_the_same_for_three_and_thirty_stories() {
    let (_c, pool) = common::pg_counted().await;
    let h = handlers(&pool);
    let mut keys = seed(&h, "a", 3, 2).await;
    let measure = |keys: Vec<Key>| {
        let pool = pool.clone();
        let ports = h.ports.clone();
        async move {
            common::statements(&pool.clone(), || async move {
                let mut tx = pool
                    .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
                    .await
                    .unwrap();
                ports.reads.readiness_inputs(&mut tx, &keys).await.unwrap();
                tx.rollback().await.unwrap();
            })
            .await
        }
    };
    let three = measure(keys.clone()).await;
    keys.extend(seed(&h, "b", 27, 9).await);
    assert_eq!(keys.len(), 30);
    let thirty = measure(keys).await;
    assert_eq!(three, thirty);
}

async fn done_at_of(pool: &sqlx::PgPool, key: &Key) -> Option<chrono::DateTime<Utc>> {
    sqlx::query_scalar("SELECT done_at FROM stories WHERE key = $1")
        .bind(key.to_string())
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `d` as stored, with the check, `checked_at` and closure an adapter test writes (built directly, not through the
/// aggregate's methods, since these are adapter tests).
fn written(
    d: &RequiredDecision,
    check: CheckResult,
    checked_at: Option<chrono::DateTime<Utc>>,
    closed: Option<Closed>,
) -> RequiredDecision {
    RequiredDecision::from_persisted(
        d.id(),
        d.on().clone(),
        d.on_type(),
        d.title().into(),
        d.decider().into(),
        d.due(),
        d.reversibility(),
        d.record().cloned(),
        d.pr_url().map(Into::into),
        check,
        checked_at,
        closed,
        d.created_at(),
        d.version(),
    )
}

/// The input `set_delivery` writes, carrying exactly the fields its SQL binds (key, delivery, resolution, owner); built
/// directly rather than through `Story::move_to`, since these are adapter tests.
fn target(
    key: &Key,
    delivery: DeliveryState,
    resolution: Option<Resolution>,
    owner: Option<&str>,
) -> Story {
    Story::from_persisted(
        key.clone(),
        "t".into(),
        Kind::Story,
        None,
        String::new(),
        vec![],
        owner.map(Into::into),
        vec![],
        0,
        delivery,
        resolution,
        None,
        0,
    )
}

fn day(d: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, d, 9, 0, 0).unwrap()
}

/// Moves `key` to `to` through the repository at `now`, reading the current version first.
async fn move_to(
    pool: &sqlx::PgPool,
    key: &Key,
    to: DeliveryState,
    resolution: Option<Resolution>,
    now: chrono::DateTime<Utc>,
) {
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    let v = ports
        .stories
        .get_story_for_update(&mut tx, key)
        .await
        .unwrap()
        .version();
    ports
        .stories
        .set_delivery(&mut tx, &target(key, to, resolution, None), v, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn done_at_follows_delivery() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let k = story(&h, "s", Kind::Story, None, &[]).await.key().clone();
    let done = Some(Resolution::Completed);

    move_to(&pool, &k, DeliveryState::InProgress, None, day(1)).await;
    assert_eq!(done_at_of(&pool, &k).await, None);
    move_to(&pool, &k, DeliveryState::Done, done, day(2)).await;
    assert_eq!(done_at_of(&pool, &k).await, Some(day(2)));
    move_to(
        &pool,
        &k,
        DeliveryState::Done,
        Some(Resolution::Dropped),
        day(3),
    )
    .await;
    assert_eq!(done_at_of(&pool, &k).await, Some(day(2)));
    move_to(&pool, &k, DeliveryState::Todo, None, day(4)).await;
    assert_eq!(done_at_of(&pool, &k).await, None);
}

async fn insert_imported_done(pool: &sqlx::PgPool) -> Key {
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    let k = ports.keys.next_key(&mut tx, "ABC").await.unwrap();
    let s = Story::from_persisted(
        k.clone(),
        "Old".into(),
        Kind::Story,
        None,
        String::new(),
        vec![],
        None,
        vec![],
        0,
        DeliveryState::Done,
        Some(Resolution::Completed),
        Some("SCRUM-1".into()),
        1,
    );
    assert!(
        ports
            .stories
            .insert_story(&mut tx, &s, "imp", day(1))
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    k
}

#[tokio::test]
async fn done_at_stays_null_on_an_imported_done_story_until_it_leaves_done() {
    let (_c, pool) = common::pg().await;
    let k = insert_imported_done(&pool).await;
    assert_eq!(done_at_of(&pool, &k).await, None);
    move_to(
        &pool,
        &k,
        DeliveryState::Done,
        Some(Resolution::Completed),
        day(2),
    )
    .await;
    assert_eq!(done_at_of(&pool, &k).await, None);
    move_to(&pool, &k, DeliveryState::InProgress, None, day(3)).await;
    assert_eq!(done_at_of(&pool, &k).await, None);
    move_to(
        &pool,
        &k,
        DeliveryState::Done,
        Some(Resolution::Completed),
        day(5),
    )
    .await;
    assert_eq!(done_at_of(&pool, &k).await, Some(day(5)));
}

#[tokio::test]
async fn the_backfill_dates_native_done_stories_only() {
    let (_c, pool) = common::pg_unmigrated().await;
    let mut partial = reeve_planning::migrator();
    partial.migrations = std::borrow::Cow::Owned(
        partial
            .migrations
            .iter()
            .filter(|m| m.version < 1005)
            .cloned()
            .collect(),
    );
    partial.run(&pool).await.unwrap();
    let t0 = day(7);
    for (key, delivery, ext) in [
        ("ABC-1", "done", None),
        ("ABC-2", "done", Some("SCRUM-1")),
        ("ABC-3", "todo", None),
    ] {
        sqlx::query("INSERT INTO stories (key, title, kind, delivery, external_ref, version, idempotency_key, created_at, updated_at) VALUES ($1, 't', 'story', $2, $3, 1, $1, $5, $4)")
            .bind(key).bind(delivery).bind(ext).bind(t0).bind(day(6)).execute(&pool).await.unwrap();
    }
    reeve_planning::migrator().run(&pool).await.unwrap();
    for (k, want) in [("ABC-1", Some(t0)), ("ABC-2", None), ("ABC-3", None)] {
        assert_eq!(done_at_of(&pool, &k.parse().unwrap()).await, want, "{k}");
    }
}

/// Catches: stored titles, criteria, web link titles or template names left holding a tab, a line break or a
/// direction character after migration 1019 (every write now judges stored text strictly), and the cleaning
/// differing from the Jira importer's: a break run is one space, a direction character is deleted, ordinary spaces
/// are kept, the ends are trimmed of what Rust's `trim` takes (a no-break space too), an emptied title is `untitled`
/// and an emptied criterion is dropped. Also two template names at one level that clean to one key aborting the
/// migration (unique per level since 1015): both are kept, the later one given the next free number (`Spec (2)` is
/// taken) and shortened so it stays within the edit handler's 100 characters. And a changed row keeping its version,
/// so a write conditioned on the version read before the upgrade overwrites the cleaned text: each changed row
/// moves on by one, a story whose title and criteria both changed by one too, and an unchanged row keeps its own.
#[tokio::test]
async fn migration_1019_makes_stored_one_line_text_clean() {
    let (_c, pool) = common::pg_unmigrated().await;
    let mut partial = reeve_planning::migrator();
    partial.migrations = std::borrow::Cow::Owned(
        partial
            .migrations
            .iter()
            .filter(|m| m.version < 1019)
            .cloned()
            .collect(),
    );
    partial.run(&pool).await.unwrap();
    let t0 = day(1);
    let seed = [
        "INSERT INTO initiatives (key, title, horizon, created_at, updated_at) VALUES ('ABC-1', E'Grow\\tsales', 'Now', $1, $1)",
        "INSERT INTO epics (key, title, created_at, updated_at) VALUES ('ABC-2', E'Sign  up \\n  now\\u202E', $1, $1)",
        "INSERT INTO epics (key, title, created_at, updated_at) VALUES ('ABC-4', E'\\u200F', $1, $1)",
        "INSERT INTO epics (key, title, created_at, updated_at) VALUES ('ABC-5', E'\\u200E\\u00A0\\u200E', $1, $1)",
        "INSERT INTO epics (key, title, created_at, updated_at) VALUES ('ABC-6', E'\\u00A0Go\\u3000\\u200E', $1, $1)",
        "INSERT INTO epics (key, title, created_at, updated_at) VALUES ('ABC-7', 'Clean', $1, $1)",
        "INSERT INTO stories (key, title, kind, criteria, created_at, updated_at) VALUES ('ABC-3', E'Fix\\u2028it', 'story', \
           jsonb_build_array(jsonb_build_object('text', E'one\\r\\ntwo', 'done', true), \
                             jsonb_build_object('text', E'\\u202A', 'done', false), \
                             jsonb_build_object('text', E'\\u200E\\u00A0\\u200E', 'done', false), \
                             jsonb_build_object('text', 'clean  text', 'done', false)), $1, $1)",
        "INSERT INTO web_links (item_key, title, url) VALUES ('ABC-3', E'Spec\\u2066 page', 'https://example.com/')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('epic', E'Scen\\u200Eario', E'scen\\u200Eario', 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('epic', E'S\\u200Epec', E's\\u200Epec', 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('epic', 'Spec', 'spec', 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('epic', 'Spec (2)', 'spec (2)', 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('epic', repeat('X', 99), repeat('x', 99), 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('epic', repeat('X', 99) || E'\\u200E', repeat('x', 99) || E'\\u200E', 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('initiative', E'\\u200E', E'\\u200E', 'b')",
        "INSERT INTO brief_templates (level, name, name_key, body) VALUES ('initiative', E'\\u200F', E'\\u200F', 'b')",
    ];
    for q in seed {
        sqlx::query(q).bind(t0).execute(&pool).await.unwrap();
    }
    reeve_planning::migrator().run(&pool).await.unwrap();
    let text = |q: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(q)
                .fetch_all(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(text("SELECT title FROM initiatives").await, ["Grow sales"]);
    assert_eq!(
        text("SELECT title FROM epics ORDER BY key").await,
        ["Sign  up now", "untitled", "untitled", "Go", "Clean"]
    );
    assert_eq!(text("SELECT title FROM stories").await, ["Fix it"]);
    assert_eq!(text("SELECT title FROM web_links").await, ["Spec page"]);
    assert_eq!(
        text("SELECT name || '/' || name_key FROM brief_templates ORDER BY id").await,
        [
            "Scenario/scenario",
            "Spec (3)/spec (3)",
            "Spec/spec",
            "Spec (2)/spec (2)",
            format!("{}/{}", "X".repeat(99), "x".repeat(99)).as_str(),
            format!("{} (2)/{} (2)", "X".repeat(96), "x".repeat(96)).as_str(),
            "untitled/untitled",
            "untitled (2)/untitled (2)"
        ]
    );
    let versions = |q: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(q)
                .fetch_all(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(versions("SELECT version FROM initiatives").await, [2]);
    assert_eq!(
        versions("SELECT version FROM epics ORDER BY key").await,
        [2, 2, 2, 2, 1]
    );
    assert_eq!(
        versions("SELECT version FROM stories").await,
        [2],
        "title and criteria: one write"
    );
    assert_eq!(
        versions("SELECT version FROM brief_templates ORDER BY id").await,
        [2, 2, 1, 1, 1, 2, 2, 2]
    );
    let criteria: serde_json::Value = sqlx::query_scalar("SELECT criteria FROM stories")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        criteria,
        serde_json::json!([{"text": "one two", "done": true}, {"text": "clean  text", "done": false}])
    );
}

#[tokio::test]
async fn list_stories_with_a_cutoff() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let cutoff = day(10);
    let mk = |i: &'static str| {
        let h = &h;
        async move { story(h, i, Kind::Story, None, &[]).await.key().clone() }
    };
    let t = mk("t").await;
    let p = mk("p").await;
    let r = mk("r").await;
    let e = mk("e").await;
    let o = mk("o").await;
    let n = insert_imported_done(&pool).await;
    move_to(&pool, &p, DeliveryState::InProgress, None, day(1)).await;
    let done = Some(Resolution::Completed);
    for (k, at) in [
        (&r, cutoff + chrono::Duration::seconds(1)),
        (&e, cutoff),
        (&o, cutoff - chrono::Duration::seconds(1)),
    ] {
        move_to(&pool, k, DeliveryState::Done, done, at).await;
    }
    let ports = make_planning_ports(pool.clone());
    let list = |f: StoryFilter, since: DoneWindow| {
        let (ports, pool) = (ports.clone(), pool.clone());
        async move {
            let mut tx = pool.begin().await.unwrap();
            let got = ports
                .stories
                .list_stories(&mut tx, &f, since)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            got.iter().map(|s| s.key().clone()).collect::<Vec<Key>>()
        }
    };
    let sorted = |mut v: Vec<Key>| {
        v.sort_by_key(|k| k.to_string());
        v
    };
    assert_eq!(
        sorted(list(StoryFilter::default(), DoneWindow::Since(cutoff)).await),
        sorted(vec![t.clone(), p.clone(), r.clone(), e.clone()])
    );
    assert_eq!(
        sorted(list(StoryFilter::default(), DoneWindow::All).await),
        sorted(vec![t, p, r.clone(), e.clone(), o, n])
    );
    let only_done = StoryFilter {
        delivery: Some(DeliveryState::Done),
        ..Default::default()
    };
    assert_eq!(
        sorted(list(only_done, DoneWindow::Since(cutoff)).await),
        sorted(vec![r, e])
    );
}

/// The three new facts survive a save and a read: reversibility set at insert, closure kind and closer's token kind
/// set at close. Catches a column left out of DECISION_COLS, decision_from or save_decision.
#[tokio::test]
async fn decision_reversibility_and_closure_round_trip() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let s = story(&h, "rt-story", Kind::Story, None, &["works"]).await;
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    let (d, _) = ports
        .decisions
        .insert_decision(
            &mut tx,
            ItemType::Story,
            s.key(),
            "Pick a db",
            "dan@example.com",
            None,
            Some(Reversibility::OneWay),
            "rt-1",
            dan().now,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        ports
            .decisions
            .get_decision(d.id())
            .await
            .unwrap()
            .reversibility(),
        Some(Reversibility::OneWay)
    );

    let d = ports.decisions.get_decision(d.id()).await.unwrap();
    let d = written(
        &d,
        d.check().clone(),
        d.checked_at(),
        Some(Closed {
            at: dan().now,
            by: "dan@example.com".into(),
            reason: "not needed".into(),
            kind: Some(ClosureKind::Withdrawn),
            via: Some(TokenKind::Automation),
        }),
    );
    let mut tx = pool.begin().await.unwrap();
    ports.decisions.save_decision(&mut tx, &d).await.unwrap();
    tx.commit().await.unwrap();
    let c = ports
        .decisions
        .get_decision(d.id())
        .await
        .unwrap()
        .closed()
        .cloned()
        .unwrap();
    assert_eq!(
        (c.kind, c.via),
        (Some(ClosureKind::Withdrawn), Some(TokenKind::Automation))
    );
}

/// The CHECKs refuse values outside the enums (`system` never closes), and a row closed before this migration reads
/// back with no kind and no via. Catches a missing CHECK and a decision_from that defaults legacy closes to a kind.
#[tokio::test]
async fn decision_columns_refuse_unknown_values_and_read_legacy_closes() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let s = story(&h, "ck-story", Kind::Story, None, &["works"]).await;
    let d = h
        .require_decision(
            &dan(),
            "ck-1",
            s.key(),
            "Pick",
            "dan@example.com",
            None,
            None,
        )
        .await
        .unwrap();
    for (col, v) in [
        ("reversibility", "sideways"),
        ("closed_kind", "maybe"),
        ("closed_via", "system"),
    ] {
        let r = sqlx::query(&format!(
            "UPDATE required_decisions SET {col} = $1 WHERE id = $2"
        ))
        .bind(v)
        .bind(d.id())
        .execute(&pool)
        .await;
        assert!(
            matches!(r, Err(sqlx::Error::Database(ref e)) if e.code().as_deref() == Some("23514")),
            "{col} = {v} must be refused by its CHECK"
        );
    }
    sqlx::query(
        "UPDATE required_decisions SET closed_at = now(), closed_by = 'dan@example.com', \
         closed_reason = 'old' WHERE id = $1",
    )
    .bind(d.id())
    .execute(&pool)
    .await
    .unwrap();
    let c = make_planning_ports(pool.clone())
        .decisions
        .get_decision(d.id())
        .await
        .unwrap()
        .closed()
        .cloned()
        .unwrap();
    assert_eq!((c.reason.as_str(), c.kind, c.via), ("old", None, None));
}

#[tokio::test]
async fn urgent_columns_refuse_half_a_mark() {
    let (_c, pool) = common::pg().await;
    sqlx::query("INSERT INTO initiatives (key, title, horizon, created_at, updated_at) VALUES ('ABC-1','i','Now',now(),now())").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO epics (key, title, initiative_key, created_at, updated_at) VALUES ('ABC-2','e','ABC-1',now(),now())").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO stories (key, title, kind, epic_key, created_at, updated_at) VALUES ('ABC-3','s','story','ABC-2',now(),now())").execute(&pool).await.unwrap();
    for (table, key) in [
        ("initiatives", "ABC-1"),
        ("epics", "ABC-2"),
        ("stories", "ABC-3"),
    ] {
        for set in [
            "urgent_reason = 'x'",
            "urgent_at = now()",
            "urgent_by = 'a@b.c'",
        ] {
            let e = sqlx::query(&format!("UPDATE {table} SET {set} WHERE key = $1"))
                .bind(key)
                .execute(&pool)
                .await
                .unwrap_err();
            let code = e
                .as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.to_string());
            assert_eq!(code.as_deref(), Some("23514"), "{table}: {set}");
        }
        sqlx::query(&format!("UPDATE {table} SET urgent_at = now(), urgent_by = 'a@b.c', urgent_reason = 'why' WHERE key = $1"))
            .bind(key)
            .execute(&pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn promise_columns_refuse_half_a_promise_and_a_long_recipient() {
    let (_c, pool) = common::pg().await;
    sqlx::query("INSERT INTO initiatives (key, title, horizon, created_at, updated_at) VALUES ('ABC-1','i','Now',now(),now())").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO epics (key, title, initiative_key, created_at, updated_at) VALUES ('ABC-2','e','ABC-1',now(),now())").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO stories (key, title, kind, epic_key, created_at, updated_at) VALUES ('ABC-3','s','story','ABC-2',now(),now())").execute(&pool).await.unwrap();
    let whole = "promised_on = '2026-11-20', promised_by = 'a@b.c', promised_at = now()";
    let long_ok = "é".repeat(200);
    let long_bad = "é".repeat(201);
    assert_eq!(long_ok.len(), 400);
    let refused = [
        ("on alone", "promised_on = '2026-11-20'".to_string()),
        ("by alone", "promised_by = 'a@b.c'".to_string()),
        ("at alone", "promised_at = now()".to_string()),
        ("to alone", "promised_to = 'Acme'".to_string()),
        ("201 chars", format!("{whole}, promised_to = '{long_bad}'")),
        ("blank recipient", format!("{whole}, promised_to = '   '")),
        ("empty recipient", format!("{whole}, promised_to = ''")),
        (
            "empty by",
            "promised_on = '2026-11-20', promised_by = '', promised_at = now()".to_string(),
        ),
        (
            "blank by",
            "promised_on = '2026-11-20', promised_by = '  ', promised_at = now()".to_string(),
        ),
    ];
    let accepted = [
        ("whole, no recipient", whole.to_string()),
        ("200 chars", format!("{whole}, promised_to = '{long_ok}'")),
    ];
    for (table, key) in [("epics", "ABC-2"), ("stories", "ABC-3")] {
        for (label, set) in &refused {
            let e = sqlx::query(&format!("UPDATE {table} SET {set} WHERE key = $1"))
                .bind(key)
                .execute(&pool)
                .await
                .unwrap_err();
            let code = e
                .as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.to_string());
            assert_eq!(code.as_deref(), Some("23514"), "{table}: {label}");
        }
        for (label, set) in &accepted {
            sqlx::query(&format!("UPDATE {table} SET {set} WHERE key = $1"))
                .bind(key)
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("{table}: {label}: {e}"));
            sqlx::query(&format!("UPDATE {table} SET promised_on = NULL, promised_by = NULL, promised_at = NULL, promised_to = NULL WHERE key = $1"))
                .bind(key)
                .execute(&pool)
                .await
                .unwrap();
        }
    }
}

/// Inserts I ABC-1, its epic ABC-2 (stories ABC-3 done, ABC-4 todo) and an unrelated epic ABC-5.
async fn seed_urgent_tree(pool: &sqlx::PgPool) {
    let t = "2026-11-01T00:00:00Z";
    for sql in [
        "INSERT INTO initiatives (key, title, horizon, created_at, updated_at) VALUES ('ABC-1','I','Now',$1::timestamptz,$1::timestamptz)",
        "INSERT INTO epics (key, title, initiative_key, created_at, updated_at) VALUES ('ABC-2','E','ABC-1',$1::timestamptz,$1::timestamptz)",
        "INSERT INTO stories (key, title, kind, epic_key, delivery, resolution, done_at, created_at, updated_at) VALUES ('ABC-3','S3','story','ABC-2','done','completed',$1::timestamptz,$1::timestamptz,$1::timestamptz)",
        "INSERT INTO stories (key, title, kind, epic_key, created_at, updated_at) VALUES ('ABC-4','S4','story','ABC-2',$1::timestamptz,$1::timestamptz)",
        "INSERT INTO epics (key, title, created_at, updated_at) VALUES ('ABC-5','E5',$1::timestamptz,$1::timestamptz)",
    ] {
        sqlx::query(sql).bind(t).execute(pool).await.unwrap();
    }
}

/// A mark is written and cleared without touching version or updated_at, and is read back with its lineage facts.
#[tokio::test]
async fn urgent_marks_round_trip_without_touching_the_item() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    seed_urgent_tree(&pool).await;
    let before: (i64, chrono::DateTime<Utc>) =
        sqlx::query_as("SELECT version, updated_at FROM stories WHERE key='ABC-4'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let at = Utc.with_ymd_and_hms(2026, 11, 9, 9, 0, 0).unwrap();
    let m = UrgentMark {
        at,
        by: "dan@example.com".into(),
        reason: Some("why".into()),
    };
    let k = |s: &str| s.parse::<Key>().unwrap();
    let mut tx = pool.begin().await.unwrap();
    assert!(
        ports
            .urgency
            .set_urgent_mark(&mut tx, ItemType::Story, &k("ABC-4"), &m)
            .await
            .unwrap()
    );
    assert!(
        ports
            .urgency
            .set_urgent_mark(&mut tx, ItemType::Initiative, &k("ABC-1"), &m)
            .await
            .unwrap()
    );
    assert!(
        !ports
            .urgency
            .set_urgent_mark(&mut tx, ItemType::Epic, &k("ABC-4"), &m)
            .await
            .unwrap(),
        "ABC-4 is not an epic"
    );
    let marks = ports.urgency.urgent_marks_in(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(marks.len(), 2);
    let story = marks.iter().find(|f| f.key.to_string() == "ABC-4").unwrap();
    assert_eq!(
        (
            story.item,
            story.parent.as_ref().map(ToString::to_string),
            story.done
        ),
        (ItemType::Story, Some("ABC-2".into()), false)
    );
    assert_eq!(story.mark, m);
    let after: (i64, chrono::DateTime<Utc>) =
        sqlx::query_as("SELECT version, updated_at FROM stories WHERE key='ABC-4'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(before, after, "a mark is not item content (kb/ADR-0017 R5)");

    let mut tx = pool.begin().await.unwrap();
    let lineage = ports
        .reads
        .urgency_lineage_in(&mut tx, &[k("ABC-2")], &[k("ABC-1")])
        .await
        .unwrap();
    assert!(
        lineage
            .stories
            .iter()
            .any(|(s, _, d)| s.to_string() == "ABC-3" && *d),
        "done fact comes from delivery"
    );
    assert!(
        lineage.epics.iter().all(|(e, _)| e.to_string() != "ABC-5"),
        "an unrelated epic is not loaded"
    );
    let none = ports
        .reads
        .urgency_lineage_in(&mut tx, &[], &[])
        .await
        .unwrap();
    assert!(none.epics.is_empty() && none.stories.is_empty());
    assert!(
        ports
            .urgency
            .clear_urgent_mark(&mut tx, ItemType::Story, &k("ABC-4"))
            .await
            .unwrap()
    );
    assert!(
        !ports
            .urgency
            .clear_urgent_mark(&mut tx, ItemType::Story, &k("ABC-4"))
            .await
            .unwrap(),
        "second clear is a no-op"
    );
    tx.commit().await.unwrap();
    let after: (i64, chrono::DateTime<Utc>) =
        sqlx::query_as("SELECT version, updated_at FROM stories WHERE key='ABC-4'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(before, after, "clearing leaves the item alone too");
}

fn pday(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}
fn pkey(s: &str) -> Key {
    s.parse().unwrap()
}
fn mk_promise(on: NaiveDate, by: &str, to: Option<&str>) -> Promise {
    Promise::from_persisted(
        on,
        by.into(),
        Utc.with_ymd_and_hms(2026, 11, 2, 8, 0, 0).unwrap(),
        to.map(Into::into),
    )
}
async fn promise_story(pool: &sqlx::PgPool, key: &str, epic: Option<&str>, delivery: &str) {
    sqlx::query("INSERT INTO stories (key, title, kind, epic_key, delivery, resolution, done_at, created_at, updated_at) VALUES ($1,'T '||$1,'story',$2,$3, CASE WHEN $3='done' THEN 'completed' END, CASE WHEN $3='done' THEN '2026-11-05T10:00:00Z'::timestamptz END, '2026-11-01T00:00:00Z','2026-11-01T00:00:00Z')")
        .bind(key).bind(epic).bind(delivery).execute(pool).await.unwrap();
}
async fn promise_epic(pool: &sqlx::PgPool, key: &str) {
    sqlx::query("INSERT INTO epics (key, title, created_at, updated_at) VALUES ($1,'Epic '||$1,'2026-11-01T00:00:00Z','2026-11-01T00:00:00Z')")
        .bind(key).execute(pool).await.unwrap();
}
async fn put_promise(pool: &sqlx::PgPool, table: &str, key: &str, p: &Promise) {
    sqlx::query(&format!("UPDATE {table} SET promised_on=$2, promised_by=$3, promised_at=$4, promised_to=$5 WHERE key=$1"))
        .bind(key).bind(p.on()).bind(p.by()).bind(p.at()).bind(p.to()).execute(pool).await.unwrap();
}

#[tokio::test]
async fn promise_set_and_clear_touch_only_the_promise_columns() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    promise_epic(&pool, "ABC-1").await;
    promise_story(&pool, "ABC-2", Some("ABC-1"), "todo").await;
    let p = mk_promise(pday(11, 20), "dan@example.com", Some("Acme"));
    for (item, table, key) in [
        (PromiseItem::Story, "stories", "ABC-2"),
        (PromiseItem::Epic, "epics", "ABC-1"),
    ] {
        let q = format!("SELECT version, updated_at FROM {table} WHERE key='{key}'");
        let before: (i64, chrono::DateTime<Utc>) =
            sqlx::query_as(&q).fetch_one(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert!(
            !ports
                .promises
                .clear_promise(&mut tx, item, &pkey(key))
                .await
                .unwrap(),
            "nothing to clear"
        );
        assert!(
            ports
                .promises
                .set_promise(&mut tx, item, &pkey(key), &p)
                .await
                .unwrap()
        );
        let first = mk_promise(pday(12, 1), "ann@example.com", None);
        assert!(
            ports
                .promises
                .set_promise(&mut tx, item, &pkey(key), &first)
                .await
                .unwrap()
        );
        assert!(
            ports
                .promises
                .set_promise(&mut tx, item, &pkey(key), &p)
                .await
                .unwrap()
        );
        let got = ports
            .promises
            .lock_for_promise(&mut tx, item, &pkey(key))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            got.promise,
            Some(p.clone()),
            "the second set replaces the first"
        );
        tx.commit().await.unwrap();
        assert_eq!(before, sqlx::query_as(&q).fetch_one(&pool).await.unwrap());
        let mut tx = pool.begin().await.unwrap();
        assert!(
            ports
                .promises
                .clear_promise(&mut tx, item, &pkey(key))
                .await
                .unwrap()
        );
        assert!(
            !ports
                .promises
                .clear_promise(&mut tx, item, &pkey(key))
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        assert_eq!(before, sqlx::query_as(&q).fetch_one(&pool).await.unwrap());
    }
    let mut tx = pool.begin().await.unwrap();
    assert!(
        !ports
            .promises
            .set_promise(&mut tx, PromiseItem::Story, &pkey("ABC-99"), &p)
            .await
            .unwrap(),
        "unknown key"
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn lock_for_promise_returns_delivery_the_current_promise_and_the_mark_time() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    promise_epic(&pool, "ABC-1").await;
    promise_story(&pool, "ABC-2", None, "done").await;
    promise_story(&pool, "ABC-3", None, "todo").await;
    let p = mk_promise(pday(11, 20), "dan@example.com", None);
    put_promise(&pool, "stories", "ABC-2", &p).await;
    let marked = Utc.with_ymd_and_hms(2026, 11, 1, 9, 0, 0).unwrap();
    sqlx::query(
        "UPDATE stories SET urgent_at = $1, urgent_by = 'dan@example.com' WHERE key = 'ABC-3'",
    )
    .bind(marked)
    .execute(&pool)
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let done = ports
        .promises
        .lock_for_promise(&mut tx, PromiseItem::Story, &pkey("ABC-2"))
        .await
        .unwrap();
    assert_eq!(
        done,
        Some(PromiseTarget {
            item: Promisable::Story(DeliveryState::Done),
            promise: Some(p),
            urgent_at: None
        })
    );
    let todo = ports
        .promises
        .lock_for_promise(&mut tx, PromiseItem::Story, &pkey("ABC-3"))
        .await
        .unwrap();
    assert_eq!(
        todo,
        Some(PromiseTarget {
            item: Promisable::Story(DeliveryState::Todo),
            promise: None,
            urgent_at: Some(marked)
        })
    );
    let epic = ports
        .promises
        .lock_for_promise(&mut tx, PromiseItem::Epic, &pkey("ABC-1"))
        .await
        .unwrap();
    assert_eq!(
        epic,
        Some(PromiseTarget {
            item: Promisable::Epic,
            promise: None,
            urgent_at: None
        })
    );
    assert_eq!(
        ports
            .promises
            .lock_for_promise(&mut tx, PromiseItem::Story, &pkey("ABC-1"))
            .await
            .unwrap(),
        None,
        "an epic key is no story"
    );
    assert_eq!(
        ports
            .promises
            .lock_for_promise(&mut tx, PromiseItem::Epic, &pkey("ABC-77"))
            .await
            .unwrap(),
        None
    );
    tx.rollback().await.unwrap();
}

/// The lock is real, and is a `FOR NO KEY UPDATE`: a second lock waits (55P03), a foreign-key insert does not.
#[tokio::test]
async fn lock_for_promise_holds_the_row_without_blocking_foreign_key_inserts() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    promise_epic(&pool, "ABC-1").await;
    let mut tx1 = pool.begin().await.unwrap();
    ports
        .promises
        .lock_for_promise(&mut tx1, PromiseItem::Epic, &pkey("ABC-1"))
        .await
        .unwrap();
    let mut tx2 = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '100ms'")
        .execute(&mut *tx2)
        .await
        .unwrap();
    let e = ports
        .promises
        .lock_for_promise(&mut tx2, PromiseItem::Epic, &pkey("ABC-1"))
        .await
        .unwrap_err();
    let code = match e {
        RepoError::Db(sqlx::Error::Database(d)) => d.code().map(|c| c.to_string()),
        _ => None,
    };
    assert_eq!(code.as_deref(), Some("55P03"));
    drop(tx2);
    let mut tx3 = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '100ms'")
        .execute(&mut *tx3)
        .await
        .unwrap();
    sqlx::query("INSERT INTO stories (key, title, kind, epic_key, created_at, updated_at) VALUES ('ABC-2','T','story','ABC-1','2026-11-01T00:00:00Z','2026-11-01T00:00:00Z')")
        .execute(&mut *tx3)
        .await
        .expect("a story under the locked epic is not blocked");
    tx3.rollback().await.unwrap();
    tx1.rollback().await.unwrap();
}

#[tokio::test]
async fn promise_facts_in_returns_own_epic_and_done_at_for_the_listed_keys_only() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    promise_epic(&pool, "ABC-1").await;
    promise_epic(&pool, "ABC-2").await;
    promise_epic(&pool, "ABC-6").await;
    put_promise(
        &pool,
        "epics",
        "ABC-6",
        &mk_promise(pday(11, 18), "ann@example.com", None),
    )
    .await;
    promise_story(&pool, "ABC-3", Some("ABC-1"), "done").await;
    promise_story(&pool, "ABC-4", Some("ABC-1"), "todo").await;
    promise_story(&pool, "ABC-5", Some("ABC-2"), "todo").await;
    let ep = mk_promise(pday(11, 15), "ann@example.com", Some("Acme"));
    let s3 = mk_promise(pday(11, 9), "bob@example.com", None);
    let s5 = mk_promise(pday(11, 30), "bob@example.com", None);
    put_promise(&pool, "epics", "ABC-1", &ep).await;
    put_promise(&pool, "stories", "ABC-3", &s3).await;
    put_promise(&pool, "stories", "ABC-5", &s5).await;
    let mut tx = pool.begin().await.unwrap();
    let facts = ports
        .reads
        .promise_facts_in(
            &mut tx,
            &[pkey("ABC-3"), pkey("ABC-5")],
            &[pkey("ABC-1"), pkey("ABC-9")],
        )
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let done_at = Utc.with_ymd_and_hms(2026, 11, 5, 10, 0, 0).unwrap();
    let mut want = PromiseFacts::default();
    want.stories.insert(
        pkey("ABC-3"),
        StoryPromiseRow {
            own: Some(s3),
            epic: Some((pkey("ABC-1"), ep.clone())),
            epic_title: Some((pkey("ABC-1"), "Epic ABC-1".into())),
            done_at: Some(done_at),
        },
    );
    want.stories.insert(
        pkey("ABC-5"),
        StoryPromiseRow {
            own: Some(s5),
            epic: None,
            epic_title: Some((pkey("ABC-2"), "Epic ABC-2".into())),
            done_at: None,
        },
    );
    want.epics.insert(pkey("ABC-1"), ep);
    assert!(
        !facts.epics.contains_key(&pkey("ABC-6")),
        "ABC-6 was not asked for"
    );
    assert_eq!(facts, want);
}

#[tokio::test]
async fn promise_facts_in_is_one_statement_whatever_the_key_count() {
    let (_c, pool) = common::pg_counted().await;
    let ports = make_planning_ports(pool.clone());
    for e in 1..=3 {
        promise_epic(&pool, &format!("ABC-{e}")).await;
    }
    let mut stories = vec![];
    for n in 0..20 {
        let key = format!("ABC-{}", 10 + n);
        promise_story(&pool, &key, Some("ABC-1"), "todo").await;
        stories.push(pkey(&key));
    }
    let epics: Vec<Key> = (1..=3).map(|e| pkey(&format!("ABC-{e}"))).collect();
    let baseline = common::statements(&pool, || async {
        let tx = pool.begin().await.unwrap();
        tx.rollback().await.unwrap();
    })
    .await;
    let measure = |s: Vec<Key>, e: Vec<Key>| {
        let (pool, ports) = (pool.clone(), ports.clone());
        async move {
            common::statements(&pool.clone(), || async move {
                let mut tx = pool.begin().await.unwrap();
                ports.reads.promise_facts_in(&mut tx, &s, &e).await.unwrap();
                tx.rollback().await.unwrap();
            })
            .await
                - baseline
        }
    };
    assert_eq!(measure(vec![], vec![]).await, 0);
    assert_eq!(measure(stories[..1].to_vec(), vec![]).await, 1);
    assert_eq!(measure(stories.clone(), epics).await, 1);
}

#[tokio::test]
async fn promised_between_in_returns_candidates_by_own_or_epic_date() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    promise_epic(&pool, "ABC-1").await;
    put_promise(
        &pool,
        "epics",
        "ABC-1",
        &mk_promise(pday(11, 15), "a@b.c", None),
    )
    .await;
    promise_epic(&pool, "ABC-20").await;
    // Promised on 6 Nov, after ABC-21 was done on 5 Nov, so ABC-21 does not inherit it (R3).
    put_promise(
        &pool,
        "epics",
        "ABC-20",
        &Promise::from_persisted(
            pday(11, 15),
            "a@b.c".into(),
            Utc.with_ymd_and_hms(2026, 11, 6, 8, 0, 0).unwrap(),
            None,
        ),
    )
    .await;
    for (key, epic, delivery, on) in [
        ("ABC-2", None, "todo", Some(pday(11, 9))),
        ("ABC-3", None, "todo", Some(pday(11, 10))),
        ("ABC-4", None, "todo", Some(pday(11, 11))),
        ("ABC-5", None, "todo", Some(pday(11, 24))),
        ("ABC-6", Some("ABC-1"), "todo", None),
        ("ABC-7", None, "todo", None),
        ("ABC-8", None, "todo", Some(pday(11, 11))),
        ("ABC-21", Some("ABC-20"), "done", Some(pday(11, 20))),
        ("ABC-22", None, "done", Some(pday(11, 12))),
        ("ABC-23", Some("ABC-1"), "todo", Some(pday(12, 3))),
        // Its own date and its epic's are both in range: both branches find it, and it is listed once.
        ("ABC-24", Some("ABC-1"), "todo", Some(pday(11, 20))),
    ] {
        promise_story(&pool, key, epic, delivery).await;
        if let Some(on) = on {
            put_promise(&pool, "stories", key, &mk_promise(on, "a@b.c", None)).await;
        }
    }
    sqlx::query("UPDATE stories SET resolution = 'dropped' WHERE key = 'ABC-22'")
        .execute(&pool)
        .await
        .unwrap();
    let keys = |rows: &[PromisedStoryRow]| -> Vec<String> {
        rows.iter().map(|r| r.key.to_string()).collect()
    };
    let mut tx = pool.begin().await.unwrap();
    let got = ports
        .reads
        .promised_between_in(&mut tx, Some(pday(11, 10)), pday(11, 24))
        .await
        .unwrap();
    // Ordered by key; ABC-4 and ABC-8 share a date. ABC-23's own date is out of range, its epic's is in. ABC-24 is
    // found by its own date and by its epic's, and listed once.
    assert_eq!(
        keys(&got),
        [
            "ABC-4", "ABC-5", "ABC-6", "ABC-8", "ABC-21", "ABC-22", "ABC-23", "ABC-24"
        ]
    );
    let both = got.iter().find(|r| r.key.to_string() == "ABC-24").unwrap();
    assert_eq!(both.row.own.as_ref().unwrap().on(), pday(11, 20));
    assert_eq!(both.row.epic.as_ref().unwrap().1.on(), pday(11, 15));
    let by = |k: &str| got.iter().find(|r| r.key.to_string() == k).unwrap();
    let inherited = by("ABC-6");
    assert_eq!(inherited.title, "T ABC-6");
    assert_eq!(inherited.delivery, DeliveryState::Todo);
    assert_eq!(inherited.resolution, None);
    assert_eq!(inherited.row.own, None);
    assert_eq!(inherited.row.done_at, None);
    assert_eq!(inherited.row.epic.as_ref().unwrap().0, pkey("ABC-1"));
    let epic_only = by("ABC-23");
    assert_eq!(epic_only.row.own.as_ref().unwrap().on(), pday(12, 3));
    assert_eq!(epic_only.row.epic.as_ref().unwrap().1.on(), pday(11, 15));
    let done_at = Utc.with_ymd_and_hms(2026, 11, 5, 10, 0, 0).unwrap();
    let done = by("ABC-21");
    assert_eq!(done.delivery, DeliveryState::Done);
    assert_eq!(done.resolution, Some(Resolution::Completed));
    assert_eq!(done.row.done_at, Some(done_at));
    let dropped = by("ABC-22");
    assert_eq!(dropped.delivery, DeliveryState::Done);
    assert_eq!(dropped.resolution, Some(Resolution::Dropped));
    assert_eq!(dropped.row.done_at, Some(done_at));
    let got = ports
        .reads
        .promised_between_in(&mut tx, None, pday(11, 10))
        .await
        .unwrap();
    assert_eq!(keys(&got), ["ABC-2", "ABC-3"]);
    // The epic branch's bounds: ABC-6 has only its epic's date (15 Nov); `after` is exclusive, `upto` inclusive.
    let got = ports
        .reads
        .promised_between_in(&mut tx, None, pday(11, 15))
        .await
        .unwrap();
    assert!(keys(&got).contains(&"ABC-6".to_string()));
    let got = ports
        .reads
        .promised_between_in(&mut tx, Some(pday(11, 15)), pday(11, 24))
        .await
        .unwrap();
    assert!(!keys(&got).contains(&"ABC-6".to_string()));
    // Done before its epic promised: not inheriting, but its own date is in the range (17 Nov, 1 Dec]; ABC-24 by its own.
    let got = ports
        .reads
        .promised_between_in(&mut tx, Some(pday(11, 17)), pday(12, 1))
        .await
        .unwrap();
    assert_eq!(keys(&got), ["ABC-5", "ABC-21", "ABC-24"]);
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn active_and_draft_in_reads_both_in_one_statement() {
    let (_c, pool) = common::pg_counted().await;
    let ports = make_planning_ports(pool.clone());
    let ends = || async {
        let mut tx = pool.begin().await.unwrap();
        let r = ports.sprints.active_and_draft_in(&mut tx).await.unwrap();
        tx.rollback().await.unwrap();
        let end = |st: SprintState| r.iter().find(|s| s.state == st).map(|s| s.ends_on);
        assert!(r.iter().all(|s| s.state != SprintState::Closed));
        (end(SprintState::Active), end(SprintState::Draft))
    };
    assert_eq!(ends().await, (None, None));
    let at = Utc.with_ymd_and_hms(2026, 11, 3, 8, 0, 0).unwrap();
    sqlx::query("INSERT INTO sprints (state, starts_on, ends_on, opened_at, closed_at, created_at) VALUES ('closed','2026-10-01','2026-10-15',$1,$1,$1)")
        .bind(at).execute(&pool).await.unwrap();
    assert_eq!(ends().await, (None, None), "a closed sprint is ignored");
    sqlx::query("INSERT INTO sprints (state, starts_on, ends_on, created_at) VALUES ('draft','2026-11-17','2026-12-01',$1)")
        .bind(at).execute(&pool).await.unwrap();
    assert_eq!(ends().await, (None, Some(pday(12, 1))));
    sqlx::query("INSERT INTO sprints (state, starts_on, ends_on, opened_at, created_at) VALUES ('active','2026-11-03','2026-11-17',$1,$1)")
        .bind(at).execute(&pool).await.unwrap();
    assert_eq!(ends().await, (Some(pday(11, 17)), Some(pday(12, 1))));
    sqlx::query("DELETE FROM sprints WHERE state='draft'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(ends().await, (Some(pday(11, 17)), None));
    let baseline = common::statements(&pool, || async {
        let tx = pool.begin().await.unwrap();
        tx.rollback().await.unwrap();
    })
    .await;
    let one = common::statements(&pool, || async {
        ends().await;
    })
    .await;
    assert_eq!(one - baseline, 1);
}

#[tokio::test]
async fn untriaged_filter_lists_every_kind_without_an_epic_and_agrees_with_readiness() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let c = dan();
    let e = h.create_epic(&c, "e", "E", None, "", None).await.unwrap();
    let s = story(&h, "S", Kind::Story, None, &["c"]).await;
    let b = story(&h, "B", Kind::Bug, None, &["c"]).await;
    let ch = story(&h, "C", Kind::Chore, None, &["c"]).await;
    let placed = story(&h, "P", Kind::Bug, Some(e.key()), &["c"]).await;
    let dropped = story(&h, "D", Kind::Bug, None, &["c"]).await;
    let dropped = h
        .move_story(
            &c,
            dropped.key(),
            dropped.version(),
            DeliveryState::Done,
            Some(Resolution::Dropped),
            None,
        )
        .await
        .unwrap();
    let active = story(&h, "A", Kind::Bug, None, &["c"]).await;
    let active = h
        .move_story(
            &c,
            active.key(),
            active.version(),
            DeliveryState::InProgress,
            None,
            Some("hotfix".into()),
        )
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let listed: Vec<String> = h
        .ports
        .stories
        .list_stories(
            &mut tx,
            &StoryFilter {
                untriaged: true,
                ..Default::default()
            },
            DoneWindow::All,
        )
        .await
        .unwrap()
        .iter()
        .map(|s| s.key().to_string())
        .collect();
    tx.rollback().await.unwrap();
    assert_eq!(
        listed,
        [s.key(), b.key(), ch.key(), active.key()].map(|k| k.to_string())
    );

    let all = [&s, &b, &ch, &placed, &dropped, &active];
    let keys = all.map(|x| x.key().clone());
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .unwrap();
    let inputs = h
        .ports
        .reads
        .readiness_inputs(&mut tx, &keys)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    for x in all {
        let k = x.key();
        let untriaged = compute_readiness(&inputs[k]).reasons.first() == Some(&Reason::Untriaged);
        assert_eq!(
            listed.contains(&k.to_string()),
            untriaged && x.delivery() != DeliveryState::Done,
            "filter and readiness disagree on {k}"
        );
    }
}

// Measured once with `SELECT title, similarity(title, 'PDF export shows a blank page') FROM stories`:
// "The export PDF is blank" 0.47, "PDF export blank page" 0.72, "Export to PDF shows a blank page" 0.91,
// "Login redirects twice" 0.0. So SIMILAR_MIN (0.3) straddles the reworded titles and the unrelated one.
#[tokio::test]
async fn similar_stories_finds_reworded_titles_and_recent_done_only() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let mut c = dan();
    c.now = Utc.with_ymd_and_hms(2026, 9, 1, 9, 0, 0).unwrap();
    let e = h.create_epic(&c, "e", "E", None, "", None).await.unwrap();
    let mk = |idem: &'static str, title: &'static str| {
        let (h, c, e) = (&h, &c, e.key().clone());
        async move {
            h.create_story(
                c,
                idem,
                title,
                Kind::Bug,
                Some(e),
                "",
                vec!["c".into()],
                vec![],
                None,
                None,
            )
            .await
            .unwrap()
        }
    };
    // Created in this order, so neither creation order nor its reverse is the similarity order (0.72, 0.91, 0.47).
    let second = mk("1", "PDF export blank page").await;
    let first = mk("2", "Export to PDF shows a blank page").await;
    let third = mk("3", "The export PDF is blank").await;
    let other = mk("4", "Login redirects twice").await;
    let old = mk("5", "Export PDF shows blank page").await;
    let imported = mk("6", "PDF export shows a blank page").await;
    // the window is 10-12 onwards; `old` was dropped on 09-26, before it, and `first` on 10-24, inside it
    c.now = Utc.with_ymd_and_hms(2026, 9, 26, 9, 0, 0).unwrap();
    h.move_story(
        &c,
        old.key(),
        old.version(),
        DeliveryState::Done,
        Some(Resolution::Dropped),
        None,
    )
    .await
    .unwrap();
    let done_in_window = Utc.with_ymd_and_hms(2026, 10, 24, 9, 0, 0).unwrap();
    c.now = done_in_window;
    h.move_story(
        &c,
        first.key(),
        first.version(),
        DeliveryState::Done,
        Some(Resolution::Dropped),
        None,
    )
    .await
    .unwrap();
    // An imported done story keeps no done_at; it never counts as recent.
    sqlx::query("UPDATE stories SET delivery = 'done', resolution = 'completed', done_at = NULL WHERE key = $1")
        .bind(imported.key().to_string())
        .execute(&pool)
        .await
        .unwrap();
    let since = Utc.with_ymd_and_hms(2026, 10, 12, 9, 0, 0).unwrap();

    let text = "PDF export shows a blank page";
    let keys = |v: Vec<Story>| v.iter().map(|s| s.key().to_string()).collect::<Vec<_>>();
    let got = keys(
        h.ports
            .stories
            .similar_stories(text, reeve_planning::SIMILAR_MIN, since, 5)
            .await
            .unwrap(),
    );
    let want: Vec<String> = [&first, &second, &third]
        .iter()
        .map(|s| s.key().to_string())
        .collect();
    assert_eq!(
        got, want,
        "similar titles, most similar first; not the old done, the imported done or the unrelated"
    );
    // The exclusions are not vacuous: the old story and the unrelated one differ only by the window and the threshold.
    let wide = keys(
        h.ports
            .stories
            .similar_stories(
                text,
                reeve_planning::SIMILAR_MIN,
                Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
                9,
            )
            .await
            .unwrap(),
    );
    assert!(
        wide.contains(&old.key().to_string()),
        "old is similar enough: {wide:?}"
    );
    assert!(
        !wide.contains(&other.key().to_string()),
        "an unrelated title is below the threshold: {wide:?}"
    );
    // The window is inclusive at its start.
    let edge = keys(
        h.ports
            .stories
            .similar_stories(text, reeve_planning::SIMILAR_MIN, done_in_window, 5)
            .await
            .unwrap(),
    );
    assert_eq!(edge, want, "done exactly at `done_since` is kept");
    let after = keys(
        h.ports
            .stories
            .similar_stories(
                text,
                reeve_planning::SIMILAR_MIN,
                done_in_window + chrono::Duration::seconds(1),
                5,
            )
            .await
            .unwrap(),
    );
    assert!(
        !after.contains(&first.key().to_string()),
        "done just before `done_since` is not: {after:?}"
    );
    assert_eq!(
        keys(
            h.ports
                .stories
                .similar_stories(text, reeve_planning::SIMILAR_MIN, since, 1)
                .await
                .unwrap()
        ),
        vec![first.key().to_string()]
    );
    assert!(
        h.ports
            .stories
            .similar_stories(text, 0.99, since, 5)
            .await
            .unwrap()
            .is_empty()
    );
}

/// A story with every field the story list's predicates read.
struct Spec<'a> {
    title: &'a str,
    kind: Kind,
    epic: Option<&'a Key>,
    description: &'a str,
    external_ref: Option<&'a str>,
    owner: Option<&'a str>,
}

impl Default for Spec<'_> {
    fn default() -> Self {
        Spec {
            title: "plain",
            kind: Kind::Story,
            epic: None,
            description: "",
            external_ref: None,
            owner: None,
        }
    }
}

async fn spec_story(h: &Handlers, idem: &str, s: Spec<'_>) -> Key {
    h.create_story(
        &dan(),
        idem,
        s.title,
        s.kind,
        s.epic.cloned(),
        s.description,
        vec![],
        vec![],
        s.external_ref.map(Into::into),
        s.owner.map(Into::into),
    )
    .await
    .unwrap()
    .key()
    .clone()
}

/// The keys `list_stories` returns for `f` and `done`, in order.
async fn listed(pool: &sqlx::PgPool, f: StoryFilter, done: DoneWindow) -> Vec<Key> {
    let ports = make_planning_ports(pool.clone());
    let mut tx = pool.begin().await.unwrap();
    let got = ports.stories.list_stories(&mut tx, &f, done).await.unwrap();
    tx.rollback().await.unwrap();
    got.iter().map(|s| s.key().clone()).collect()
}

fn text(t: &str, key: Option<&Key>) -> Option<StoryText> {
    Some(StoryText {
        text: t.into(),
        key: key.cloned(),
    })
}

fn sorted(mut v: Vec<Key>) -> Vec<Key> {
    v.sort_by_key(|k| k.to_string());
    v
}

/// Text matches the title, the description and the external reference, in any case; a story matching none is absent.
#[tokio::test]
async fn story_list_text_matches_title_description_and_ref_case_insensitively() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let by_title = spec_story(
        &h,
        "t",
        Spec {
            title: "Invoice export",
            ..Default::default()
        },
    )
    .await;
    let by_description = spec_story(
        &h,
        "d",
        Spec {
            description: "the INVOICE pdf is blank",
            ..Default::default()
        },
    )
    .await;
    let by_ref = spec_story(
        &h,
        "r",
        Spec {
            external_ref: Some("INVOICE-9"),
            ..Default::default()
        },
    )
    .await;
    let distractor = spec_story(
        &h,
        "x",
        Spec {
            title: "Receipts",
            description: "no match here",
            external_ref: Some("JPD-1"),
            ..Default::default()
        },
    )
    .await;
    let got = listed(
        &pool,
        StoryFilter {
            text: text("iNvOiCe", None),
            ..Default::default()
        },
        DoneWindow::All,
    )
    .await;
    assert_eq!(
        sorted(got),
        sorted(vec![by_title, by_description, by_ref]),
        "not {distractor}"
    );
}

/// `%`, `_` and `\` in the text are literal, as in search. Catches an unescaped pattern, which matches every row.
#[tokio::test]
async fn story_list_text_escapes_like_wildcards() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let mut k = std::collections::HashMap::new();
    for (idem, title) in [
        ("pct", "100% done"),
        ("und", "a_b"),
        ("bsl", "back\\slash"),
        ("both", "x\\%y"),
        ("plain", "plain words"),
    ] {
        k.insert(
            idem,
            spec_story(
                &h,
                idem,
                Spec {
                    title,
                    ..Default::default()
                },
            )
            .await,
        );
    }
    for (t, want) in [
        ("%", vec!["pct", "both"]),
        ("_", vec!["und"]),
        ("\\", vec!["bsl", "both"]),
        ("\\%", vec!["both"]),
    ] {
        let got = listed(
            &pool,
            StoryFilter {
                text: text(t, None),
                ..Default::default()
            },
            DoneWindow::All,
        )
        .await;
        assert_eq!(
            sorted(got),
            sorted(want.iter().map(|w| k[w].clone()).collect()),
            "{t:?}"
        );
    }
}

/// A key-shaped text matches that key exactly, never as a substring of a longer key (`ABC-1` is not `ABC-12`).
/// Catches a key ILIKE.
#[tokio::test]
async fn story_list_key_text_matches_only_the_exact_key() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let mut keys = vec![];
    for i in 1..=12 {
        keys.push(
            story(&h, &format!("s{i}"), Kind::Story, None, &[])
                .await
                .key()
                .clone(),
        );
    }
    let (one, twelve) = (&keys[0], &keys[11]);
    assert_eq!(
        (one.to_string(), twelve.to_string()),
        ("ABC-1".into(), "ABC-12".into())
    );
    let got = listed(
        &pool,
        StoryFilter {
            text: text("ABC-1", Some(one)),
            ..Default::default()
        },
        DoneWindow::All,
    )
    .await;
    assert_eq!(got, vec![one.clone()]);
}

/// Each new predicate alone: an epic set keeps its stories (and `Some([])` keeps none); a kind keeps that kind.
#[tokio::test]
async fn story_list_epics_some_empty_lists_nothing() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let c = dan();
    let e1 = h.create_epic(&c, "e1", "E1", None, "", None).await.unwrap();
    let e2 = h.create_epic(&c, "e2", "E2", None, "", None).await.unwrap();
    let e3 = h.create_epic(&c, "e3", "E3", None, "", None).await.unwrap();
    let in1 = story(&h, "in1", Kind::Story, Some(e1.key()), &[])
        .await
        .key()
        .clone();
    let in2 = story(&h, "in2", Kind::Bug, Some(e2.key()), &[])
        .await
        .key()
        .clone();
    let in3 = story(&h, "in3", Kind::Chore, Some(e3.key()), &[])
        .await
        .key()
        .clone();
    let loose = story(&h, "loose", Kind::Bug, None, &[]).await.key().clone();
    let epics = |v: Vec<&Key>| StoryFilter {
        epics: Some(v.into_iter().cloned().collect()),
        ..Default::default()
    };
    assert_eq!(
        listed(&pool, epics(vec![]), DoneWindow::All).await,
        Vec::<Key>::new()
    );
    assert_eq!(
        sorted(listed(&pool, epics(vec![e1.key(), e2.key()]), DoneWindow::All).await),
        sorted(vec![in1.clone(), in2.clone()])
    );
    let kind = |k: Kind| StoryFilter {
        kind: Some(k),
        ..Default::default()
    };
    assert_eq!(
        sorted(listed(&pool, kind(Kind::Bug), DoneWindow::All).await),
        sorted(vec![in2, loose])
    );
    assert_eq!(
        listed(&pool, kind(Kind::Chore), DoneWindow::All).await,
        vec![in3]
    );
    assert_eq!(
        listed(&pool, kind(Kind::Story), DoneWindow::All).await,
        vec![in1]
    );
}

/// Predicates combine as a conjunction: each distractor fails exactly one of them. On the done-window fixture, text
/// combines with every done window, and `delivery=done` with no done stories lists nothing.
#[tokio::test]
async fn story_list_filters_combine() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let c = dan();
    let e1 = h.create_epic(&c, "e1", "E1", None, "", None).await.unwrap();
    let e2 = h.create_epic(&c, "e2", "E2", None, "", None).await.unwrap();
    let zebra_bug = spec_story(
        &h,
        "zb",
        Spec {
            title: "zebra crossing",
            kind: Kind::Bug,
            ..Default::default()
        },
    )
    .await;
    let zebra_story = spec_story(
        &h,
        "zs",
        Spec {
            title: "zebra stripes",
            ..Default::default()
        },
    )
    .await;
    let other_bug = spec_story(
        &h,
        "ob",
        Spec {
            title: "horse",
            kind: Kind::Bug,
            ..Default::default()
        },
    )
    .await;
    let mine_in_e1 = spec_story(
        &h,
        "m1",
        Spec {
            epic: Some(e1.key()),
            owner: Some("ann@example.com"),
            ..Default::default()
        },
    )
    .await;
    let theirs_in_e1 = spec_story(
        &h,
        "t1",
        Spec {
            epic: Some(e1.key()),
            owner: Some("bob@example.com"),
            ..Default::default()
        },
    )
    .await;
    let mine_in_e2 = spec_story(
        &h,
        "m2",
        Spec {
            epic: Some(e2.key()),
            owner: Some("ann@example.com"),
            ..Default::default()
        },
    )
    .await;
    let got = listed(
        &pool,
        StoryFilter {
            text: text("zebra", None),
            kind: Some(Kind::Bug),
            ..Default::default()
        },
        DoneWindow::All,
    )
    .await;
    assert_eq!(
        got,
        vec![zebra_bug.clone()],
        "not {zebra_story} nor {other_bug}"
    );
    let got = listed(
        &pool,
        StoryFilter {
            epics: Some(vec![e1.key().clone()]),
            owner: Some("ann@example.com".into()),
            ..Default::default()
        },
        DoneWindow::All,
    )
    .await;
    assert_eq!(got, vec![mine_in_e1], "not {theirs_in_e1} nor {mine_in_e2}");

    // The done-window fixture (as in `list_stories_with_a_cutoff`): every story's title says "lion".
    let cutoff = day(10);
    let lion = |idem: &'static str| {
        let h = &h;
        async move {
            spec_story(
                h,
                idem,
                Spec {
                    title: "lion",
                    ..Default::default()
                },
            )
            .await
        }
    };
    let t = lion("lt").await;
    let p = lion("lp").await;
    let r = lion("lr").await;
    let e = lion("le").await;
    let o = lion("lo").await;
    let unrelated_todo = story(&h, "u", Kind::Story, None, &[]).await.key().clone();
    move_to(&pool, &p, DeliveryState::InProgress, None, day(1)).await;
    for (k, at) in [
        (&r, cutoff + chrono::Duration::seconds(1)),
        (&e, cutoff),
        (&o, cutoff - chrono::Duration::seconds(1)),
    ] {
        move_to(
            &pool,
            k,
            DeliveryState::Done,
            Some(Resolution::Completed),
            at,
        )
        .await;
    }
    let lions = || StoryFilter {
        text: text("lion", None),
        ..Default::default()
    };
    assert_eq!(
        sorted(listed(&pool, lions(), DoneWindow::All).await),
        sorted(vec![t.clone(), p.clone(), r.clone(), e.clone(), o.clone()])
    );
    assert_eq!(
        sorted(listed(&pool, lions(), DoneWindow::Since(cutoff)).await),
        sorted(vec![t.clone(), p.clone(), r.clone(), e.clone()])
    );
    let open = listed(&pool, lions(), DoneWindow::None).await;
    assert_eq!(sorted(open), sorted(vec![t, p]));
    assert!(
        listed(&pool, StoryFilter::default(), DoneWindow::None)
            .await
            .contains(&unrelated_todo),
        "no done stories still keeps every other state"
    );
    assert_eq!(
        listed(
            &pool,
            StoryFilter {
                delivery: Some(DeliveryState::Done),
                ..Default::default()
            },
            DoneWindow::None
        )
        .await,
        Vec::<Key>::new()
    );
}

/// Relevance orders by tier (the named key, an exact external reference in any case, a title match, the rest) and
/// within a tier by the default order (state, rank, key); the ranks are set so that the default order is the reverse
/// of the tier order, and the two title matches sit in different states.
#[tokio::test]
async fn story_list_relevance_orders_by_tier_then_rank_order() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let ports = make_planning_ports(pool.clone());
    let description_only = spec_story(
        &h,
        "d",
        Spec {
            title: "Unrelated words",
            description: "follow up on scrum-77",
            ..Default::default()
        },
    )
    .await;
    let title_started = spec_story(
        &h,
        "ts",
        Spec {
            title: "SCRUM-77 follow-up, started",
            ..Default::default()
        },
    )
    .await;
    let title_todo = spec_story(
        &h,
        "tt",
        Spec {
            title: "Also about scrum-77",
            ..Default::default()
        },
    )
    .await;
    let exact_ref = spec_story(
        &h,
        "r",
        Spec {
            title: "Imported",
            external_ref: Some("SCRUM-77"),
            ..Default::default()
        },
    )
    .await;
    let longer_ref = spec_story(
        &h,
        "lr",
        Spec {
            title: "Imported too",
            external_ref: Some("SCRUM-770"),
            ..Default::default()
        },
    )
    .await;
    // Rank order (todo first): exact_ref, longer_ref, title_todo, description_only; title_started is in progress.
    let mut tx = pool.begin().await.unwrap();
    ports
        .stories
        .set_ranks(
            &mut tx,
            &[
                (exact_ref.clone(), 1),
                (longer_ref.clone(), 2),
                (title_todo.clone(), 3),
                (description_only.clone(), 4),
            ],
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    move_to(
        &pool,
        &title_started,
        DeliveryState::InProgress,
        None,
        day(1),
    )
    .await;
    let rel = |t: &str, key: Option<&Key>| StoryFilter {
        text: text(t, key),
        sort: reeve_protocol::StorySort::Relevance,
        ..Default::default()
    };
    let rank = listed(
        &pool,
        StoryFilter {
            text: text("scrum-77", None),
            ..Default::default()
        },
        DoneWindow::All,
    )
    .await;
    assert_eq!(
        rank,
        vec![
            exact_ref.clone(),
            longer_ref.clone(),
            title_todo.clone(),
            description_only.clone(),
            title_started.clone()
        ],
        "rank, the default, is today's order"
    );
    // The handler derives SCRUM-77 as the key the text names; no story has that key.
    let named: Key = "SCRUM-77".parse().unwrap();
    assert_eq!(
        listed(&pool, rel("scrum-77", Some(&named)), DoneWindow::All).await,
        vec![
            exact_ref.clone(),
            title_todo.clone(),
            title_started.clone(),
            longer_ref.clone(),
            description_only.clone()
        ]
    );
    // A key match comes before every other tier, though its own fields do not contain the text.
    let target = story(&h, "target", Kind::Story, None, &[])
        .await
        .key()
        .clone();
    let mentions = spec_story(
        &h,
        "mentions",
        Spec {
            title: &format!("Blocked by {target}"),
            ..Default::default()
        },
    )
    .await;
    let mut tx = pool.begin().await.unwrap();
    ports
        .stories
        .set_ranks(&mut tx, &[(mentions.clone(), -1), (target.clone(), 9)])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        listed(
            &pool,
            rel(&target.to_string(), Some(&target)),
            DoneWindow::All
        )
        .await,
        vec![target, mentions]
    );
}

/// A story whose external reference is another story's key text (a key under an earlier prefix, which a reference may
/// name): the key tier comes before the exact-reference tier, though the default order puts the reference holder
/// first.
#[tokio::test]
async fn story_list_relevance_puts_the_named_key_before_an_equal_reference() {
    let (_c, pool) = common::pg().await;
    let mut old = handlers(&pool);
    old.settings.key_prefix = "OLD".into();
    let target = story(&old, "target", Kind::Story, None, &[])
        .await
        .key()
        .clone();
    assert_eq!(target.to_string(), "OLD-1");
    let h = handlers(&pool);
    let ports = make_planning_ports(pool.clone());
    let holder = spec_story(
        &h,
        "holder",
        Spec {
            title: "Imported",
            external_ref: Some(&target.to_string()),
            ..Default::default()
        },
    )
    .await;
    let mut tx = pool.begin().await.unwrap();
    ports
        .stories
        .set_ranks(&mut tx, &[(holder.clone(), 1), (target.clone(), 2)])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let f = |sort| StoryFilter {
        text: text(&target.to_string(), Some(&target)),
        sort,
        ..Default::default()
    };
    assert_eq!(
        listed(&pool, f(reeve_protocol::StorySort::Rank), DoneWindow::All).await,
        vec![holder.clone(), target.clone()],
        "rank order puts the holder first"
    );
    assert_eq!(
        listed(
            &pool,
            f(reeve_protocol::StorySort::Relevance),
            DoneWindow::All
        )
        .await,
        vec![target, holder]
    );
}

/// `epic_keys_in` reads the keys of one initiative's epics only: not another initiative's, not an unplaced epic's,
/// and none for an initiative with no epics.
#[tokio::test]
async fn epic_keys_in_reads_one_initiatives_epic_keys() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let c = dan();
    let ports = make_planning_ports(pool.clone());
    let i = h
        .create_initiative(&c, "i", "I", "", "Now", None, None, None)
        .await
        .unwrap();
    let j = h
        .create_initiative(&c, "j", "J", "", "Now", None, None, None)
        .await
        .unwrap();
    let bare = h
        .create_initiative(&c, "k", "K", "", "Now", None, None, None)
        .await
        .unwrap();
    let e1 = h
        .create_epic(&c, "e1", "E1", Some(i.key().clone()), "", None)
        .await
        .unwrap();
    let e2 = h
        .create_epic(&c, "e2", "E2", Some(i.key().clone()), "", None)
        .await
        .unwrap();
    let elsewhere = h
        .create_epic(&c, "e3", "E3", Some(j.key().clone()), "", None)
        .await
        .unwrap();
    let unplaced = h.create_epic(&c, "e4", "E4", None, "", None).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let under_i = ports.epics.epic_keys_in(&mut tx, i.key()).await.unwrap();
    let under_bare = ports.epics.epic_keys_in(&mut tx, bare.key()).await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(
        sorted(under_i),
        sorted(vec![e1.key().clone(), e2.key().clone()]),
        "not {} nor {}",
        elsewhere.key(),
        unplaced.key()
    );
    assert_eq!(under_bare, Vec::<Key>::new());
}

/// The draft read sees only the draft sprint's goals and the active read only the active sprint's, each with its
/// nearest link. Catches a sprint-state filter dropped or swapped between the two reads.
#[tokio::test]
async fn draft_goals_of_stories_reads_only_the_draft_sprint() {
    use reeve_protocol::{GoalVia, SprintState};
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let e = h
        .create_epic(&dan(), "e", "E", None, "", None)
        .await
        .unwrap();
    let s = story(&h, "s", Kind::Story, Some(e.key()), &["c"]).await;
    let day = |d: u32| chrono::NaiveDate::from_ymd_opt(2026, 11, d).unwrap();
    let now = day(3).and_hms_opt(9, 0, 0).unwrap().and_utc();
    let ports = h.ports.clone();
    let mut tx = pool.begin().await.unwrap();
    let active = ports
        .sprints
        .insert_draft(&mut tx, day(3), day(17), now)
        .await
        .unwrap()
        .unwrap();
    let (a_goal, _) = ports
        .sprints
        .insert_goal(&mut tx, active.id, "active goal", "x", "dan", "", "ka", now)
        .await
        .unwrap();
    ports
        .sprints
        .insert_goal_link(&mut tx, a_goal.id, e.key(), "dan", now)
        .await
        .unwrap();
    let mut sp = ports
        .sprints
        .sprint_for_update(&mut tx, active.id)
        .await
        .unwrap();
    sp.state = SprintState::Active;
    sp.opened_at = Some(now);
    ports.sprints.save_sprint(&mut tx, &sp).await.unwrap();
    let draft = ports
        .sprints
        .insert_draft(&mut tx, day(17), day(30), now)
        .await
        .unwrap()
        .unwrap();
    let (d_goal, _) = ports
        .sprints
        .insert_goal(&mut tx, draft.id, "draft goal", "x", "dan", "", "kd", now)
        .await
        .unwrap();
    ports
        .sprints
        .insert_goal_link(&mut tx, d_goal.id, s.key(), "dan", now)
        .await
        .unwrap();

    let keys = [s.key().clone()];
    let drafts = ports
        .reads
        .draft_goals_of_stories(&mut tx, &keys)
        .await
        .unwrap();
    assert_eq!(
        drafts[s.key()],
        vec![(d_goal.id, "draft goal".to_string(), GoalVia::Story)]
    );
    let actives = ports
        .reads
        .active_goals_of_stories(&mut tx, &keys)
        .await
        .unwrap();
    assert_eq!(
        actives[s.key()],
        vec![(a_goal.id, "active goal".to_string(), GoalVia::Epic)]
    );
    tx.rollback().await.unwrap();
}

/// The lineage runs nearest first and never includes the item's own story. Catches a level skipped, the horizon read
/// from the wrong row, a story listed in its own lineage, a missing key invented and a title or target month read
/// from the wrong row.
#[tokio::test]
async fn decision_lineage_in_walks_story_epic_initiative() {
    use reeve_planning::LineageItem;
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let c = dan();
    let ini = h
        .create_initiative(&c, "i", "I", "", "Later", None, None, None)
        .await
        .unwrap();
    let epic = h
        .create_epic(&c, "e", "E", Some(ini.key().clone()), "", None)
        .await
        .unwrap();
    let lone = h.create_epic(&c, "e2", "E2", None, "", None).await.unwrap();
    let s = story(&h, "s", Kind::Story, Some(epic.key()), &["c"]).await;
    // A second tree with another horizon, so a wrong join would pick up the wrong row.
    let ini2 = h
        .create_initiative(
            &c,
            "i2",
            "I2",
            "",
            "Now",
            Some("2026-12".into()),
            None,
            None,
        )
        .await
        .unwrap();
    let epic2 = h
        .create_epic(&c, "e3", "E3", Some(ini2.key().clone()), "", None)
        .await
        .unwrap();
    h.mark_epic_discovery(&c, epic.key(), epic.version(), true)
        .await
        .unwrap();

    let ports = h.ports.clone();
    let missing = Key::new("ABC", 999).unwrap();
    let items = vec![
        s.key().clone(),
        epic.key().clone(),
        ini.key().clone(),
        lone.key().clone(),
        missing.clone(),
        epic2.key().clone(),
    ];
    let mut tx = pool.begin().await.unwrap();
    let got = ports
        .reads
        .decision_lineage_in(&mut tx, &items)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let e_row = LineageItem {
        key: epic.key().clone(),
        level: ItemType::Epic,
        title: "E".into(),
        initiative_horizon: Some("Later".into()),
        initiative_target_month: None,
    };
    let i_row = LineageItem {
        key: ini.key().clone(),
        level: ItemType::Initiative,
        title: "I".into(),
        initiative_horizon: Some("Later".into()),
        initiative_target_month: None,
    };
    assert_eq!(got[s.key()], vec![e_row.clone(), i_row.clone()]);
    assert_eq!(got[epic.key()], vec![e_row, i_row.clone()]);
    assert_eq!(got[ini.key()], vec![i_row]);
    assert_eq!(
        got[lone.key()],
        vec![LineageItem {
            key: lone.key().clone(),
            level: ItemType::Epic,
            title: "E2".into(),
            initiative_horizon: None,
            initiative_target_month: None,
        }]
    );
    assert!(!got.contains_key(&missing));
    // The epic carries its initiative's target month; each row its own title.
    assert_eq!(
        got[epic2.key()],
        vec![
            LineageItem {
                key: epic2.key().clone(),
                level: ItemType::Epic,
                title: "E3".into(),
                initiative_horizon: Some("Now".into()),
                initiative_target_month: Some("2026-12".into()),
            },
            LineageItem {
                key: ini2.key().clone(),
                level: ItemType::Initiative,
                title: "I2".into(),
                initiative_horizon: Some("Now".into()),
                initiative_target_month: Some("2026-12".into()),
            }
        ]
    );
}

/// One statement whatever the number of keys. Catches a read per key.
#[tokio::test]
async fn decision_lineage_in_costs_the_same_for_three_and_thirty() {
    let (_c, pool) = common::pg_counted().await;
    let h = handlers(&pool);
    let mut keys = seed(&h, "a", 3, 2).await;
    let measure = |keys: Vec<Key>| {
        let pool = pool.clone();
        let ports = h.ports.clone();
        async move {
            common::statements(&pool.clone(), || async move {
                let mut tx = pool
                    .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
                    .await
                    .unwrap();
                ports
                    .reads
                    .decision_lineage_in(&mut tx, &keys)
                    .await
                    .unwrap();
                tx.rollback().await.unwrap();
            })
            .await
        }
    };
    let three = measure(keys.clone()).await;
    keys.extend(seed(&h, "b", 27, 9).await);
    assert_eq!(keys.len(), 30);
    let thirty = measure(keys).await;
    assert_eq!(three, thirty);
}

/// `DoneWindow::None` (the decision queue's read) lists every story whose delivery is not done, and combines with the
/// other filters. Catches a done story listed, a started story dropped, and the window ignored.
#[tokio::test]
async fn done_none_excludes_done_and_keeps_started() {
    let (_c, pool) = common::pg().await;
    let h = handlers(&pool);
    let e = h
        .create_epic(&dan(), "e", "E", None, "", None)
        .await
        .unwrap();
    let todo = story(&h, "t", Kind::Story, Some(e.key()), &["c"]).await;
    let loose = story(&h, "l", Kind::Story, None, &[]).await;
    let done = insert_imported_done(&pool).await;
    let started = story(&h, "p", Kind::Chore, None, &[]).await;
    h.move_story(
        &dan(),
        started.key(),
        started.version(),
        DeliveryState::InProgress,
        None,
        Some("started".into()),
    )
    .await
    .unwrap();
    let ports = h.ports.clone();
    let list = |f: StoryFilter, done: DoneWindow| {
        let (ports, pool) = (ports.clone(), pool.clone());
        async move {
            let mut tx = pool.begin().await.unwrap();
            let got = ports.stories.list_stories(&mut tx, &f, done).await.unwrap();
            tx.rollback().await.unwrap();
            got.iter().map(|s| s.key().clone()).collect::<Vec<_>>()
        }
    };
    let all = list(StoryFilter::default(), DoneWindow::All).await;
    assert!(
        all.contains(&done),
        "without the window a done story is listed"
    );
    let un = list(StoryFilter::default(), DoneWindow::None).await;
    assert_eq!(un.len(), 3);
    assert!(
        un.contains(todo.key()) && un.contains(loose.key()) && un.contains(started.key()),
        "a started story is unfinished"
    );
    assert!(!un.contains(&done));
    assert!(all.contains(started.key()));
    let in_epic = list(
        StoryFilter {
            epic: Some(e.key().clone()),
            ..Default::default()
        },
        DoneWindow::None,
    )
    .await;
    assert_eq!(in_epic, vec![todo.key().clone()]);
}

async fn add_link(
    ports: &PlanningPorts,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    from: &str,
    t: ItemLinkType,
    to: &str,
) -> bool {
    let link = ItemLink::new(from.parse().unwrap(), t, to.parse().unwrap()).unwrap();
    ports.item_links.add_item_link(tx, &link).await.unwrap()
}

async fn remove_link(
    ports: &PlanningPorts,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    from: &str,
    t: ItemLinkType,
    to: &str,
) -> bool {
    let link = ItemLink::new(from.parse().unwrap(), t, to.parse().unwrap()).unwrap();
    ports.item_links.remove_item_link(tx, &link).await.unwrap()
}

/// kb/ADR-0031 R4: an item link is stored once. Add, add again, remove, remove again; `relates_to` named from
/// either end is one row and removable from either end; opposite directions and several names between one pair
/// are rows of their own; the read finds a link by its `from` and by its `to`. The table has no foreign key, so
/// no item row is needed here.
#[tokio::test]
async fn item_links_are_stored_once_and_read_from_either_end() {
    use ItemLinkType::{Duplicates, Follows, RelatesTo};
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let link = |from: &str, t, to: &str| {
        ItemLink::new(from.parse().unwrap(), t, to.parse().unwrap()).unwrap()
    };
    let key = |s: &str| -> Key { s.parse().unwrap() };
    let mut tx = pool.begin().await.unwrap();

    assert!(
        add_link(&ports, &mut tx, "ABC-2", Follows, "ABC-1").await,
        "the first add writes"
    );
    assert!(
        !add_link(&ports, &mut tx, "ABC-2", Follows, "ABC-1").await,
        "the second writes nothing"
    );
    assert!(
        add_link(&ports, &mut tx, "ABC-1", Follows, "ABC-2").await,
        "the opposite direction is its own link"
    );
    assert!(
        add_link(&ports, &mut tx, "ABC-2", Duplicates, "ABC-1").await,
        "another name is its own link"
    );
    assert!(add_link(&ports, &mut tx, "ABC-2", RelatesTo, "ABC-1").await);
    assert!(
        !add_link(&ports, &mut tx, "ABC-1", RelatesTo, "ABC-2").await,
        "relates_to from the other end is the same row"
    );
    // The domain's order and the table's check agree where byte order and key-number order differ.
    assert!(add_link(&ports, &mut tx, "ABC-9", RelatesTo, "ABC-10").await);
    assert!(add_link(&ports, &mut tx, "ABC-3", Follows, "ABC-8").await);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM item_links")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(rows, 6);

    let of_one = ports
        .item_links
        .item_links_of_in(&mut tx, &[key("ABC-1")])
        .await
        .unwrap();
    assert_eq!(
        of_one,
        vec![
            link("ABC-1", Follows, "ABC-2"),
            link("ABC-1", RelatesTo, "ABC-2"),
            link("ABC-2", Duplicates, "ABC-1"),
            link("ABC-2", Follows, "ABC-1"),
        ],
        "found as from and as to, ordered by from key, to key, name"
    );
    let by_to = ports
        .item_links
        .item_links_of_in(&mut tx, &[key("ABC-8")])
        .await
        .unwrap();
    assert_eq!(
        by_to,
        vec![link("ABC-3", Follows, "ABC-8")],
        "read by its to key"
    );
    let by_from = ports
        .item_links
        .item_links_of_in(&mut tx, &[key("ABC-3")])
        .await
        .unwrap();
    assert_eq!(by_from, by_to, "read by its from key");
    let several = ports
        .item_links
        .item_links_of_in(&mut tx, &[key("ABC-8"), key("ABC-10")])
        .await
        .unwrap();
    assert_eq!(several.len(), 2, "several keys in one read");
    assert!(
        ports
            .item_links
            .item_links_of_in(&mut tx, &[key("ABC-7")])
            .await
            .unwrap()
            .is_empty()
    );

    assert!(
        remove_link(&ports, &mut tx, "ABC-1", RelatesTo, "ABC-2").await,
        "removed from the end it was not added from"
    );
    assert!(
        !remove_link(&ports, &mut tx, "ABC-2", RelatesTo, "ABC-1").await,
        "removing again deletes nothing"
    );
    assert!(remove_link(&ports, &mut tx, "ABC-2", Follows, "ABC-1").await);
    let left = ports
        .item_links
        .item_links_of_in(&mut tx, &[key("ABC-1")])
        .await
        .unwrap();
    assert_eq!(
        left,
        vec![
            link("ABC-1", Follows, "ABC-2"),
            link("ABC-2", Duplicates, "ABC-1")
        ],
        "the opposite direction and the other name are untouched"
    );
    tx.rollback().await.unwrap();
}

/// The table's own checks hold when a writer bypasses the domain: no self link, a closed set of names, and
/// `relates_to` only with the lower key (byte order) first.
#[tokio::test]
async fn the_item_links_table_refuses_what_the_domain_refuses() {
    let (_c, pool) = common::pg().await;
    let insert = |from: &'static str, to: &'static str, t: &'static str| {
        sqlx::query("INSERT INTO item_links (from_key, to_key, link_type) VALUES ($1, $2, $3)")
            .bind(from)
            .bind(to)
            .bind(t)
            .execute(&pool)
    };
    // The control: a well-formed row of each kind is accepted, so the refusals below are the checks' doing.
    assert!(insert("ABC-2", "ABC-1", "follows").await.is_ok());
    assert!(insert("ABC-10", "ABC-9", "relates_to").await.is_ok());
    assert!(insert("NEW-9", "OLD-9", "relates_to").await.is_ok());
    // Every name of the protocol's table, in its wire spelling, is one the table's check accepts: a name added to
    // `ItemLinkType` without a migration that widens the check fails here.
    for t in ItemLinkType::ALL {
        assert!(insert("ABC-20", "ABC-21", t.wire()).await.is_ok(), "{t:?}");
    }
    // The table's order check and the protocol's `directed` column say the same thing for every name: an
    // undirected name is refused with the higher key first, a directed one is accepted in both orders. A name
    // whose `directed` changes, or a new one, without a migration that changes the check fails here.
    assert!("ABC-30".as_bytes() < "ABC-31".as_bytes(), "the control");
    for t in ItemLinkType::ALL {
        let lower_first = insert("ABC-30", "ABC-31", t.wire()).await;
        let higher_first = insert("ABC-31", "ABC-30", t.wire()).await;
        assert!(lower_first.is_ok(), "{t:?}, the lower key first");
        assert_eq!(
            higher_first.is_ok(),
            t.directed(),
            "{t:?}: the higher key first is accepted exactly when the name is directed"
        );
    }

    assert!(
        insert("ABC-1", "ABC-1", "follows").await.is_err(),
        "a self link"
    );
    assert!(
        insert("ABC-1", "ABC-2", "blocks").await.is_err(),
        "a name outside the set"
    );
    assert!(
        insert("ABC-2", "ABC-1", "relates_to").await.is_err(),
        "relates_to with the higher key first"
    );
    assert!(
        insert("ABC-9", "ABC-10", "relates_to").await.is_err(),
        "byte order, not key-number order"
    );
    assert!(
        insert("ABC-2", "ABC-1", "follows").await.is_err(),
        "the same link twice"
    );
}

/// kb/ADR-0031 R5: a web link is on one item, one per URL on that item, listed oldest first, removed by its id on
/// that item only. The table has no foreign key, so no item row is needed here.
#[tokio::test]
async fn web_links_are_one_per_url_on_an_item_and_listed_oldest_first() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let key = |s: &str| -> Key { s.parse().unwrap() };
    let link = |title: &str, url: &str| WebLink::new(title, url).unwrap();
    let (a, b) = (key("ABC-1"), key("ABC-2"));
    let mut tx = pool.begin().await.unwrap();

    let first = ports
        .web_links
        .add_web_link(
            &mut tx,
            &a,
            &link("Scenario page", "https://example.com/wiki/scenario"),
        )
        .await
        .unwrap()
        .expect("the first add writes");
    assert_eq!(
        ports
            .web_links
            .add_web_link(
                &mut tx,
                &a,
                &link("Another title", "https://example.com/wiki/scenario")
            )
            .await
            .unwrap(),
        None,
        "the same URL on the same item writes nothing, whatever the title"
    );
    let second = ports
        .web_links
        .add_web_link(&mut tx, &a, &link("Board", "https://example.com/board"))
        .await
        .unwrap()
        .expect("another URL is another web link");
    assert!(second > first, "ids rise with insertion");
    let on_b = ports
        .web_links
        .add_web_link(
            &mut tx,
            &b,
            &link("Scenario page", "https://example.com/wiki/scenario"),
        )
        .await
        .unwrap()
        .expect("the same URL on another item is its own web link");

    let of_a = ports
        .web_links
        .web_links_of_in(&mut tx, std::slice::from_ref(&a))
        .await
        .unwrap();
    assert_eq!(
        of_a.iter()
            .map(|w| (w.id, w.item.clone(), w.link.title()))
            .collect::<Vec<_>>(),
        vec![
            (first, a.clone(), "Scenario page"),
            (second, a.clone(), "Board")
        ],
        "oldest first, and the first title is the one stored"
    );
    assert_eq!(
        ports
            .web_links
            .web_links_of_in(&mut tx, &[a.clone(), b.clone()])
            .await
            .unwrap()
            .len(),
        3,
        "several items in one read"
    );

    assert_eq!(
        ports
            .web_links
            .remove_web_link(&mut tx, &a, on_b)
            .await
            .unwrap(),
        None,
        "an id of another item's web link removes nothing"
    );
    assert_eq!(
        ports
            .web_links
            .remove_web_link(&mut tx, &a, first)
            .await
            .unwrap(),
        Some(link("Scenario page", "https://example.com/wiki/scenario")),
        "the removed link comes back, for the activity entry"
    );
    assert_eq!(
        ports
            .web_links
            .remove_web_link(&mut tx, &a, first)
            .await
            .unwrap(),
        None,
        "removing again removes nothing"
    );
    let left = ports
        .web_links
        .web_links_of_in(&mut tx, &[a, b])
        .await
        .unwrap();
    assert_eq!(
        left.iter().map(|w| w.id).collect::<Vec<_>>(),
        vec![second, on_b]
    );
    tx.rollback().await.unwrap();
}

/// The export's read of item links: every row, once, as stored, whatever items it names. No item list goes in, so
/// a row is found although nothing here says which items exist.
#[tokio::test]
async fn all_item_links_in_answers_every_row_once_as_stored() {
    use ItemLinkType::{Duplicates, Follows, RelatesTo};
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let link = |from: &str, t, to: &str| {
        ItemLink::new(from.parse().unwrap(), t, to.parse().unwrap()).unwrap()
    };
    let mut tx = pool.begin().await.unwrap();
    assert!(
        ports
            .item_links
            .all_item_links_in(&mut tx)
            .await
            .unwrap()
            .is_empty(),
        "the control: an empty table"
    );
    // Two links between one pair, both directions of a name, a `relates_to` named from its higher key, and a link
    // between two keys of another prefix that share nothing with the rest.
    let added = [
        ("ABC-2", Follows, "ABC-1"),
        ("ABC-1", Follows, "ABC-2"),
        ("ABC-2", Duplicates, "ABC-1"),
        ("ABC-9", RelatesTo, "ABC-10"),
        ("OLD-4", Follows, "OLD-5"),
    ];
    for (from, t, to) in added {
        assert!(
            add_link(&ports, &mut tx, from, t, to).await,
            "{from} {t:?} {to}"
        );
    }
    let all = ports.item_links.all_item_links_in(&mut tx).await.unwrap();
    assert_eq!(all.len(), added.len(), "every row, each once: {all:?}");
    for (from, t, to) in added {
        assert!(
            all.contains(&link(from, t, to)),
            "{from} {t:?} {to} in {all:?}"
        );
    }
    let related = all.iter().find(|l| l.link_type() == RelatesTo).unwrap();
    assert_eq!(
        (related.from_key().to_string(), related.to_key().to_string()),
        ("ABC-10".to_string(), "ABC-9".to_string()),
        "a relates_to comes back as stored: the lower key in byte order first"
    );
    tx.rollback().await.unwrap();
}

/// The export's read of web links: every row with its item, id, title and URL, whatever item it is on.
#[tokio::test]
async fn all_web_links_in_answers_every_row_with_its_item() {
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let key = |s: &str| -> Key { s.parse().unwrap() };
    let link = |title: &str, url: &str| WebLink::new(title, url).unwrap();
    let mut tx = pool.begin().await.unwrap();
    assert!(
        ports
            .web_links
            .all_web_links_in(&mut tx)
            .await
            .unwrap()
            .is_empty(),
        "the control: an empty table"
    );
    let added = [
        (
            "ABC-1",
            "Scenario page",
            "https://example.com/wiki/scenario",
        ),
        ("ABC-1", "Board", "https://example.com/board"),
        (
            "OLD-7",
            "Scenario page",
            "https://example.com/wiki/scenario",
        ),
    ];
    let mut want = vec![];
    for (item, title, url) in added {
        let id = ports
            .web_links
            .add_web_link(&mut tx, &key(item), &link(title, url))
            .await
            .unwrap()
            .expect("each of these is new on its item");
        want.push(StoredWebLink {
            id,
            item: key(item),
            link: link(title, url),
        });
    }
    let mut all = ports.web_links.all_web_links_in(&mut tx).await.unwrap();
    all.sort_by_key(|w| w.id);
    assert_eq!(all, want, "every row, each once, with the item it is on");
    tx.rollback().await.unwrap();
}
#[tokio::test]
async fn brief_templates_are_stored_per_level_under_a_unique_name_key() {
    use BriefTemplateLevel::{Epic, Initiative};
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let t = |level: BriefTemplateLevel, name: &str, body: &str| {
        BriefTemplate::new(level, name, body).unwrap()
    };
    let stored = |id: i64, level: BriefTemplateLevel, name: &str, body: &str, version: i64| {
        StoredBriefTemplate {
            id,
            template: t(level, name, body),
            is_default: false,
            version,
        }
    };
    let repo = &ports.brief_templates;

    let mut tx = pool.begin().await.unwrap();
    repo.lock_brief_templates(&mut tx).await.unwrap();
    assert!(
        repo.brief_templates_in(&mut tx, None)
            .await
            .unwrap()
            .is_empty(),
        "the control: an empty table"
    );
    let scenario = repo
        .insert_brief_template(&mut tx, &t(Initiative, "Scenario", "# Scenario\n"))
        .await
        .unwrap();
    // The same name at the other level is another template.
    let epic_scenario = repo
        .insert_brief_template(&mut tx, &t(Epic, "Scenario", "# Epic scenario\n"))
        .await
        .unwrap();
    assert!(epic_scenario > scenario, "ids rise with insertion");
    tx.commit().await.unwrap();

    // The same name at the same level, in another case and with spaces around it, is refused by the table itself.
    let mut tx = pool.begin().await.unwrap();
    let twice = repo
        .insert_brief_template(&mut tx, &t(Initiative, "  scenario ", "other"))
        .await;
    assert!(matches!(twice, Err(RepoError::Db(_))), "{twice:?}");
    tx.rollback().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        repo.brief_templates_in(&mut tx, None).await.unwrap(),
        vec![
            stored(scenario, Initiative, "Scenario", "# Scenario\n", 1),
            stored(epic_scenario, Epic, "Scenario", "# Epic scenario\n", 1),
        ]
    );
    assert_eq!(
        repo.brief_templates_in(&mut tx, Some(Epic)).await.unwrap(),
        vec![stored(
            epic_scenario,
            Epic,
            "Scenario",
            "# Epic scenario\n",
            1
        )]
    );

    // A save writes the name, its key and the body, and raises the version by one.
    repo.save_brief_template(&mut tx, scenario, &t(Initiative, "User scenario", "new"))
        .await
        .unwrap();
    assert_eq!(
        repo.brief_templates_in(&mut tx, Some(Initiative))
            .await
            .unwrap(),
        vec![stored(scenario, Initiative, "User scenario", "new", 2)]
    );
    // The old name is free again: the key was saved with the name.
    let again = repo
        .insert_brief_template(&mut tx, &t(Initiative, "scenario", "third"))
        .await
        .unwrap();
    assert!(matches!(
        repo.save_brief_template(&mut tx, 999_999, &t(Initiative, "Nobody", "x"))
            .await,
        Err(RepoError::NotFound)
    ));

    repo.delete_brief_template(&mut tx, scenario).await.unwrap();
    assert!(matches!(
        repo.delete_brief_template(&mut tx, scenario).await,
        Err(RepoError::NotFound)
    ));
    let left: Vec<i64> = repo
        .brief_templates_in(&mut tx, None)
        .await
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(left, vec![epic_scenario, again]);
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn the_default_mark_is_one_per_level_and_moves_in_either_id_order() {
    use BriefTemplateLevel::{Epic, Initiative};
    async fn marked(
        ports: &PlanningPorts,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> Vec<i64> {
        ports
            .brief_templates
            .brief_templates_in(tx, None)
            .await
            .unwrap()
            .into_iter()
            .filter(|t| t.is_default)
            .map(|t| t.id)
            .collect()
    }
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let repo = &ports.brief_templates;
    let mut tx = pool.begin().await.unwrap();
    let mut add = Vec::new();
    for (level, name) in [(Initiative, "A"), (Initiative, "B"), (Epic, "E")] {
        let t = BriefTemplate::new(level, name, "body").unwrap();
        add.push(repo.insert_brief_template(&mut tx, &t).await.unwrap());
    }
    let (a, b, e) = (add[0], add[1], add[2]);
    assert!(
        marked(&ports, &mut tx).await.is_empty(),
        "the control: a new template is not the default"
    );

    repo.set_default_brief_template(&mut tx, Initiative, Some(a))
        .await
        .unwrap();
    repo.set_default_brief_template(&mut tx, Epic, Some(e))
        .await
        .unwrap();
    assert_eq!(
        marked(&ports, &mut tx).await,
        vec![a, e],
        "one per level, each level its own"
    );
    // From the lower id to the higher, and back: the mark moves whichever row comes first.
    repo.set_default_brief_template(&mut tx, Initiative, Some(b))
        .await
        .unwrap();
    assert_eq!(marked(&ports, &mut tx).await, vec![b, e]);
    repo.set_default_brief_template(&mut tx, Initiative, Some(a))
        .await
        .unwrap();
    assert_eq!(marked(&ports, &mut tx).await, vec![a, e]);
    // The mark changes no version.
    let versions: Vec<i64> = repo
        .brief_templates_in(&mut tx, None)
        .await
        .unwrap()
        .iter()
        .map(|t| t.version)
        .collect();
    assert_eq!(versions, vec![1, 1, 1]);
    repo.set_default_brief_template(&mut tx, Initiative, None)
        .await
        .unwrap();
    assert_eq!(
        marked(&ports, &mut tx).await,
        vec![e],
        "a level may have none"
    );
    tx.commit().await.unwrap();

    // A template of another level cannot become this level's default.
    let mut tx = pool.begin().await.unwrap();
    assert!(matches!(
        repo.set_default_brief_template(&mut tx, Initiative, Some(e))
            .await,
        Err(RepoError::NotFound)
    ));
    tx.rollback().await.unwrap();

    // The table itself refuses two defaults at one level, whoever writes them.
    let mut tx = pool.begin().await.unwrap();
    let both =
        sqlx::query("UPDATE brief_templates SET is_default = true WHERE level = 'initiative'")
            .execute(&mut *tx)
            .await;
    assert!(
        both.is_err(),
        "the partial unique index holds one default per level"
    );
    tx.rollback().await.unwrap();
}

/// The template lock is a real lock: a second writer that asks for it waits until the first writer's transaction
/// ends. Every "is this name free" and "which template is the default" in the handlers rests on this.
#[tokio::test]
async fn the_brief_template_lock_holds_a_second_writer_until_the_first_ends() {
    use std::time::Duration;
    let (_c, pool) = common::pg().await;
    let ports = make_planning_ports(pool.clone());
    let mut first = pool.begin().await.unwrap();
    ports
        .brief_templates
        .lock_brief_templates(&mut first)
        .await
        .unwrap();
    let (repo, pool2) = (ports.brief_templates.clone(), pool.clone());
    let second = tokio::spawn(async move {
        let mut tx = pool2.begin().await.unwrap();
        repo.lock_brief_templates(&mut tx).await.unwrap();
        tx.commit().await.unwrap();
    });
    // Wait until the second writer is really queued on the advisory lock. pg_locks is server-wide and every test
    // has a database of its own on one server, so the count is scoped to this database.
    let mut conn = pool.acquire().await.unwrap();
    let mut waiting = false;
    for _ in 0..250 {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted \
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        if n >= 1 {
            waiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(conn);
    assert!(waiting, "no writer waited on the lock");
    assert!(
        !second.is_finished(),
        "the second lock returned while the first transaction held it"
    );
    first.commit().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("released when the first transaction ended")
        .unwrap();
}
