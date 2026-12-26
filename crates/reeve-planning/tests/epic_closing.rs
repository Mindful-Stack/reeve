//! Closing an epic (GRA-570): as completed, dropped or merged into another, refused while it has open stories unless
//! a merge is asked to move them, left out of the epic list, still read by key and found by search, and reopened.
mod common;
use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use reeve_planning::*;
use reeve_protocol::{DeliveryState, EpicResolution, ItemType, Key, Kind, Reason, Resolution, Via};
use std::sync::{Arc, Mutex};

/// Keeps every entry; refuses (after keeping it) one whose action is `refuse`, so a test can see that the write it
/// belongs to is rolled back with it; pauses on the first entry whose action is `pause`, inside the write and so while
/// it holds its locks, until the test opens the gate (the race tests order their writes with it).
struct Sink {
    seen: Mutex<Vec<ActivityRecord>>,
    refuse: Mutex<Option<&'static str>>,
    pause: Mutex<Option<&'static str>>,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
#[async_trait]
impl ActivitySink for Sink {
    async fn record(
        &self,
        _tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        rec: ActivityRecord,
    ) -> Result<(), RepoError> {
        let refused = *self.refuse.lock().unwrap() == Some(rec.action);
        let pause = {
            let mut p = self.pause.lock().unwrap();
            let hit = *p == Some(rec.action);
            if hit {
                *p = None;
            }
            hit
        };
        self.seen.lock().unwrap().push(rec);
        if pause {
            self.entered.notify_one();
            self.release.notified().await;
        }
        if refused {
            return Err(RepoError::Db(sqlx::Error::Protocol(
                "the test's sink refuses this entry".into(),
            )));
        }
        Ok(())
    }
}
impl Sink {
    fn entries(&self, action: &str) -> Vec<ActivityRecord> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.action == action)
            .cloned()
            .collect()
    }
}

fn ctx() -> Ctx {
    Ctx {
        client: None,
        actor: "dan@example.com".into(),
        via: Via::Interactive,
        now: Utc.with_ymd_and_hms(2026, 12, 26, 9, 0, 0).unwrap(),
    }
}

fn mk(pool: sqlx::PgPool) -> (Handlers, Arc<Sink>) {
    let sink = Arc::new(Sink {
        seen: Mutex::new(vec![]),
        refuse: Mutex::new(None),
        pause: Mutex::new(None),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let h = Handlers {
        ports: make_planning_ports(pool.clone()),
        activity: sink.clone(),
        pool,
        settings: Settings {
            key_prefix: "ABC".into(),
            horizon_buckets: vec!["Now".into()],
            repos: vec![],
            done_window_days: 14,
            sprint_length_days: 14,
            upkeep_line: 20,
        },
    };
    (h, sink)
}

async fn epic(h: &Handlers, title: &str) -> Key {
    h.create_epic(&ctx(), &format!("e-{title}"), title, None, "", None)
        .await
        .unwrap()
        .key()
        .clone()
}

async fn story(h: &Handlers, title: &str, epic: &Key) -> Key {
    h.create_story(
        &ctx(),
        &format!("s-{title}"),
        title,
        Kind::Story,
        Some(epic.clone()),
        "",
        vec!["works".into()],
        vec![],
        None,
        None,
    )
    .await
    .unwrap()
    .key()
    .clone()
}

/// A story in `epic`, dropped (done) from todo.
async fn done_story(h: &Handlers, title: &str, epic: &Key) -> Key {
    let k = story(h, title, epic).await;
    h.move_story(
        &ctx(),
        &k,
        1,
        DeliveryState::Done,
        Some(Resolution::Dropped),
        None,
    )
    .await
    .unwrap();
    k
}

/// Catches a close that writes no resolution, no closer or no entry, or leaves the version where it was (an editor
/// holding the old version would then overwrite a closed epic unawares).
#[tokio::test]
async fn closing_as_completed_records_the_resolution_who_and_when_and_an_entry() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Billing").await;
    done_story(&h, "old", &e).await;

    let (closed, moved) = h
        .close_epic(&ctx(), &e, EpicResolution::Completed, None, false)
        .await
        .unwrap();
    assert!(moved.is_empty());
    let c = closed.closure().expect("the epic is closed");
    assert_eq!(c.resolution, EpicResolution::Completed);
    assert_eq!(c.merged_into, None);
    assert_eq!(c.by, "dan@example.com");
    assert_eq!(c.at, ctx().now);
    assert_eq!(closed.version(), 2);

    let dto = h.epic_dto(&e, ctx().now).await.unwrap();
    let wire = dto.closed.expect("the read carries the closing");
    assert_eq!(wire.resolution, EpicResolution::Completed);
    assert_eq!(wire.by, "dan@example.com");
    assert_eq!(dto.version, 2);

    let entries = sink.entries("closed");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].entity_type, "epic");
    assert_eq!(entries[0].entity_key, e.to_string());
    assert_eq!(
        entries[0].payload,
        serde_json::json!({"resolution": "completed"})
    );
}

/// Criterion 2. Catches a list that still shows a closed epic by default, a read by key or a search that no longer
/// finds one, and an "all" list that drops it.
#[tokio::test]
async fn a_closed_epic_leaves_the_list_but_is_read_by_key_and_found_by_search() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let open = epic(&h, "Payments").await;
    let gone = epic(&h, "Invoices").await;
    h.close_epic(&ctx(), &gone, EpicResolution::Dropped, None, false)
        .await
        .unwrap();

    let keys = |xs: Vec<reeve_protocol::EpicDto>| xs.into_iter().map(|e| e.key).collect::<Vec<_>>();
    assert_eq!(
        keys(h.epic_dtos(None, false, ctx().now).await.unwrap()),
        vec![open.clone()]
    );
    assert_eq!(
        keys(h.epic_dtos(None, true, ctx().now).await.unwrap()),
        vec![open, gone.clone()]
    );
    assert!(h.epic_dto(&gone, ctx().now).await.unwrap().closed.is_some());
    let hits = h.search("Invoices").await.unwrap();
    assert!(
        hits.iter()
            .any(|x| x.key == gone && x.item == ItemType::Epic),
        "{hits:?}"
    );
}

/// Criterion 3. Catches a close that goes through with open stories, names none or the done ones too, or writes
/// anything before it refuses.
#[tokio::test]
async fn closing_an_epic_with_open_stories_is_refused_naming_them() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Search").await;
    let a = story(&h, "a", &e).await;
    done_story(&h, "b", &e).await;
    let c = story(&h, "c", &e).await;

    for resolution in [EpicResolution::Completed, EpicResolution::Dropped] {
        let err = h
            .close_epic(&ctx(), &e, resolution, None, false)
            .await
            .unwrap_err();
        match err {
            HandlerError::Refused(r) => assert_eq!(
                r,
                vec![Reason::EpicHasOpenStories {
                    stories: vec![a.clone(), c.clone()]
                }]
            ),
            other => panic!("{other:?}"),
        }
    }
    let other = epic(&h, "Other").await;
    let err = h
        .close_epic(&ctx(), &e, EpicResolution::Merged, Some(other), false)
        .await
        .unwrap_err();
    assert!(matches!(err, HandlerError::Refused(_)), "{err:?}");
    let dto = h.epic_dto(&e, ctx().now).await.unwrap();
    assert!(dto.closed.is_none());
    assert_eq!(dto.version, 1);
    assert!(sink.entries("closed").is_empty());
}

/// Criterion 3, the move when asked. Catches a merge that moves done stories too, moves none, leaves a moved story
/// without its own entry, or names the moved stories nowhere.
#[tokio::test]
async fn a_merge_asked_to_move_open_stories_moves_them_into_the_other_epic() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let from = epic(&h, "Old").await;
    let into = epic(&h, "New").await;
    let a = story(&h, "a", &from).await;
    let b = done_story(&h, "b", &from).await;

    let (closed, moved) = h
        .close_epic(
            &ctx(),
            &from,
            EpicResolution::Merged,
            Some(into.clone()),
            true,
        )
        .await
        .unwrap();
    assert_eq!(moved, vec![a.clone()]);
    let c = closed.closure().unwrap();
    assert_eq!(c.resolution, EpicResolution::Merged);
    assert_eq!(c.merged_into.as_ref(), Some(&into));

    let sa = h.get_story(&a).await.unwrap();
    assert_eq!(sa.epic(), Some(&into));
    assert_eq!(sa.version(), 2);
    assert_eq!(h.get_story(&b).await.unwrap().epic(), Some(&from));

    let edited: Vec<_> = sink
        .entries("edited")
        .into_iter()
        .filter(|r| r.entity_key == a.to_string())
        .collect();
    assert_eq!(edited.len(), 1);
    assert_eq!(
        edited[0].payload,
        serde_json::json!({"fields": ["epic"], "from": {"epic": from.to_string()}, "to": {"epic": into.to_string()}})
    );
    assert_eq!(
        sink.entries("closed")[0].payload,
        serde_json::json!({"resolution": "merged", "merged_into": into.to_string(), "moved": [a.to_string()]})
    );
}

/// Catches a merge into nothing, into itself or into a closed epic, and a merge target or a move given with another
/// resolution. Each is answered before anything is written.
#[tokio::test]
async fn a_merge_names_another_open_epic_and_only_a_merge_names_one() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "One").await;
    let other = epic(&h, "Two").await;
    let shut = epic(&h, "Three").await;
    h.close_epic(&ctx(), &shut, EpicResolution::Completed, None, false)
        .await
        .unwrap();

    let validation = |r: Result<(Epic, Vec<Key>), HandlerError>| match r {
        Err(HandlerError::Validation(m)) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        validation(
            h.close_epic(&ctx(), &e, EpicResolution::Merged, None, false)
                .await
        ),
        "a merged epic names the epic it was merged into"
    );
    assert_eq!(
        validation(
            h.close_epic(&ctx(), &e, EpicResolution::Merged, Some(e.clone()), false)
                .await
        ),
        "an epic cannot be merged into itself"
    );
    assert_eq!(
        validation(
            h.close_epic(
                &ctx(),
                &e,
                EpicResolution::Dropped,
                Some(other.clone()),
                false
            )
            .await
        ),
        "only a merged epic names an epic it was merged into"
    );
    assert_eq!(
        validation(
            h.close_epic(&ctx(), &e, EpicResolution::Dropped, None, true)
                .await
        ),
        "only a merge moves open stories"
    );
    match h
        .close_epic(
            &ctx(),
            &e,
            EpicResolution::Merged,
            Some(shut.clone()),
            false,
        )
        .await
    {
        Err(HandlerError::Refused(r)) => assert_eq!(r, vec![Reason::EpicClosed { epic: shut }]),
        other => panic!("{other:?}"),
    }
    let missing: Key = "ABC-999".parse().unwrap();
    assert!(matches!(
        h.close_epic(&ctx(), &e, EpicResolution::Merged, Some(missing), false)
            .await,
        Err(HandlerError::NotFound)
    ));
    assert!(h.epic_dto(&e, ctx().now).await.unwrap().closed.is_none());
    assert_eq!(sink.entries("closed").len(), 1, "only the setup's close");
}

/// Catches a retried close that writes a second entry, and a second close that silently replaces the first one's
/// resolution instead of asking for a reopen.
#[tokio::test]
async fn closing_again_the_same_way_changes_nothing_and_another_way_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Again").await;
    h.close_epic(&ctx(), &e, EpicResolution::Dropped, None, false)
        .await
        .unwrap();
    let (again, _) = h
        .close_epic(&ctx(), &e, EpicResolution::Dropped, None, false)
        .await
        .unwrap();
    assert_eq!(again.version(), 2);
    assert_eq!(sink.entries("closed").len(), 1);
    match h
        .close_epic(&ctx(), &e, EpicResolution::Completed, None, false)
        .await
    {
        Err(HandlerError::Refused(r)) => {
            assert_eq!(r, vec![Reason::EpicClosed { epic: e.clone() }])
        }
        other => panic!("{other:?}"),
    }
}

/// Catches a reopen that leaves the closing behind, writes no entry, or writes one for an epic that was open.
#[tokio::test]
async fn reopening_clears_the_closing_and_is_logged() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Back").await;
    let into = epic(&h, "Into").await;
    h.close_epic(&ctx(), &e, EpicResolution::Merged, Some(into), false)
        .await
        .unwrap();
    let back = h.reopen_epic(&ctx(), &e).await.unwrap();
    assert!(back.closure().is_none());
    assert_eq!(back.version(), 3);
    assert!(h.epic_dto(&e, ctx().now).await.unwrap().closed.is_none());
    let entries = sink.entries("reopened");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].payload,
        serde_json::json!({"was": {"resolution": "merged", "merged_into": "ABC-2"}})
    );
    // Open already: nothing to do, nothing logged.
    let same = h.reopen_epic(&ctx(), &e).await.unwrap();
    assert_eq!(same.version(), 3);
    assert_eq!(sink.entries("reopened").len(), 1);
}

/// Criterion 4: the entry is written in the closing's transaction (kb/ADR-0010 R5). Catches a close committed before
/// its entry, which a failed entry would leave closed with no record of it.
#[tokio::test]
async fn a_close_whose_entry_fails_leaves_the_epic_open_and_its_stories_in_place() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let from = epic(&h, "From").await;
    let into = epic(&h, "To").await;
    let a = story(&h, "a", &from).await;
    *sink.refuse.lock().unwrap() = Some("closed");
    assert!(
        h.close_epic(&ctx(), &from, EpicResolution::Merged, Some(into), true)
            .await
            .is_err()
    );
    assert!(h.epic_dto(&from, ctx().now).await.unwrap().closed.is_none());
    assert_eq!(h.get_story(&a).await.unwrap().epic(), Some(&from));
}

/// A closed epic holds no open work: a story cannot be created in it or moved into it. Catches a closed epic that
/// fills up again unseen, now that no list shows it. A story already in it can still be edited.
#[tokio::test]
async fn a_story_cannot_be_placed_under_a_closed_epic() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let e = epic(&h, "Shut").await;
    let elsewhere = epic(&h, "Open").await;
    let kept = done_story(&h, "kept", &e).await;
    let loose = story(&h, "loose", &elsewhere).await;
    h.close_epic(&ctx(), &e, EpicResolution::Completed, None, false)
        .await
        .unwrap();

    let refused = vec![Reason::EpicClosed { epic: e.clone() }];
    match h
        .create_story(
            &ctx(),
            "s-new",
            "new",
            Kind::Bug,
            Some(e.clone()),
            "",
            vec![],
            vec![],
            None,
            None,
        )
        .await
    {
        Err(HandlerError::Refused(r)) => assert_eq!(r, refused),
        other => panic!("{other:?}"),
    }
    let edit = |k: Key, v: i64, epic: Option<Option<Key>>, title: Option<String>| {
        let h = &h;
        async move {
            h.edit_story(
                &ctx(),
                &k,
                v,
                title,
                None,
                None,
                epic,
                None,
                None,
                None,
                None,
                None,
            )
            .await
        }
    };
    match edit(loose.clone(), 1, Some(Some(e.clone())), None).await {
        Err(HandlerError::Refused(r)) => assert_eq!(r, refused),
        other => panic!("{other:?}"),
    }
    let v = h.get_story(&kept).await.unwrap().version();
    edit(kept, v, None, Some("kept, retitled".into()))
        .await
        .unwrap();
}

/// Runs `close` paused at its `closed` entry (its locks held, its closing written but not committed), runs `other`
/// meanwhile, and opens the gate a moment after `other` started, so `other` either waits for the close or has
/// already finished. Answers both results.
async fn during_close<A, B>(
    sink: &Sink,
    pause_on: &'static str,
    close: impl std::future::Future<Output = A>,
    other: impl std::future::Future<Output = B>,
) -> (A, B) {
    *sink.pause.lock().unwrap() = Some(pause_on);
    let second = async {
        tokio::time::timeout(std::time::Duration::from_secs(10), sink.entered.notified())
            .await
            .expect("the close never reached its entry");
        let (b, ()) = tokio::join!(other, async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            sink.release.notify_one();
        });
        b
    };
    tokio::join!(close, second)
}

/// The race on create (GRA-570 review S1): a story created while a close is in flight passed the early open-epic
/// check, which cannot see the uncommitted close. Catches a create that never looks again under a lock and lands an
/// open story in a closed epic.
#[tokio::test]
async fn a_story_created_during_a_close_waits_for_it_and_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Racing").await;
    let (closed, created) = during_close(
        &sink,
        "closed",
        h.close_epic(&ctx(), &e, EpicResolution::Completed, None, false),
        h.create_story(
            &ctx(),
            "s-late",
            "late",
            Kind::Story,
            Some(e.clone()),
            "",
            vec![],
            vec![],
            None,
            None,
        ),
    )
    .await;
    closed.unwrap();
    match created {
        Err(HandlerError::Refused(r)) => assert_eq!(r, vec![Reason::EpicClosed { epic: e }]),
        other => panic!("{other:?}"),
    }
}

/// The race on edit: a story moved into an epic while it is being closed. Catches an edit that only checks before
/// its transaction.
#[tokio::test]
async fn a_story_moved_in_during_a_close_waits_for_it_and_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Shutting").await;
    let other = epic(&h, "Elsewhere").await;
    let s = story(&h, "mover", &other).await;
    let (closed, edited) = during_close(
        &sink,
        "closed",
        h.close_epic(&ctx(), &e, EpicResolution::Dropped, None, false),
        h.edit_story(
            &ctx(),
            &s,
            1,
            None,
            None,
            None,
            Some(Some(e.clone())),
            None,
            None,
            None,
            None,
            None,
        ),
    )
    .await;
    closed.unwrap();
    match edited {
        Err(HandlerError::Refused(r)) => assert_eq!(r, vec![Reason::EpicClosed { epic: e }]),
        other => panic!("{other:?}"),
    }
    assert_eq!(h.get_story(&s).await.unwrap().epic(), Some(&other));
}

/// A merge lists the open stories before it locks each one. A story moved out of the epic in between stays where it
/// was moved, and is not named as moved. Catches a merge that drags it back.
#[tokio::test]
async fn a_merge_leaves_a_story_that_left_the_epic_after_it_was_listed() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let from = epic(&h, "From").await;
    let into = epic(&h, "Into").await;
    let away = epic(&h, "Away").await;
    let a = story(&h, "a", &from).await;
    let b = story(&h, "b", &from).await;
    // The close pauses at the entry for `a`, the first story it moves, holding only `a`'s row; `b` is edited away.
    let (closed, edited) = during_close(
        &sink,
        "edited",
        h.close_epic(
            &ctx(),
            &from,
            EpicResolution::Merged,
            Some(into.clone()),
            true,
        ),
        h.edit_story(
            &ctx(),
            &b,
            1,
            None,
            None,
            None,
            Some(Some(away.clone())),
            None,
            None,
            None,
            None,
            None,
        ),
    )
    .await;
    edited.unwrap();
    let (_, moved) = closed.unwrap();
    assert_eq!(moved, vec![a.clone()]);
    assert_eq!(h.get_story(&a).await.unwrap().epic(), Some(&into));
    assert_eq!(h.get_story(&b).await.unwrap().epic(), Some(&away));
}

/// Reopening clears the closing, the epic it was merged into included, and the stories the merge moved stay where
/// they went. Catches a reopen that moves them back or keeps `merged_into`.
#[tokio::test]
async fn stories_a_merge_moved_stay_moved_after_a_reopen() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let from = epic(&h, "Gone").await;
    let into = epic(&h, "Kept").await;
    let a = story(&h, "a", &from).await;
    h.close_epic(
        &ctx(),
        &from,
        EpicResolution::Merged,
        Some(into.clone()),
        true,
    )
    .await
    .unwrap();
    h.reopen_epic(&ctx(), &from).await.unwrap();
    assert!(h.epic_dto(&from, ctx().now).await.unwrap().closed.is_none());
    assert_eq!(h.get_story(&a).await.unwrap().epic(), Some(&into));
}

/// The Jira import places its stories like a create: never in a closed epic. Catches an importer that checks only
/// that the epic exists.
#[tokio::test]
async fn the_jira_import_does_not_place_a_story_in_a_closed_epic() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let e = epic(&h, "Imported into").await;
    h.close_epic(&ctx(), &e, EpicResolution::Completed, None, false)
        .await
        .unwrap();
    let body: reeve_protocol::ImportStory = serde_json::from_value(serde_json::json!({
        "external_ref": "SCRUM-11", "title": "Legacy", "kind": "story", "epic": e.to_string(), "description": "",
        "criteria": [], "owner": null, "labels": [], "delivery": "todo", "resolution": null
    }))
    .unwrap();
    match h.import_story(&ctx(), body).await {
        Err(HandlerError::Refused(r)) => assert_eq!(r, vec![Reason::EpicClosed { epic: e }]),
        other => panic!("{other:?}"),
    }
}

/// The import's race, as the create's: a story imported while a close is in flight passed the early check. Catches an
/// import that does not look again under a lock inside its transaction.
#[tokio::test]
async fn a_story_imported_during_a_close_waits_for_it_and_is_refused() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let e = epic(&h, "Import racing").await;
    let body: reeve_protocol::ImportStory = serde_json::from_value(serde_json::json!({
        "external_ref": "SCRUM-12", "title": "Legacy", "kind": "story", "epic": e.to_string(), "description": "",
        "criteria": [], "owner": null, "labels": [], "delivery": "todo", "resolution": null
    }))
    .unwrap();
    let (closed, imported) = during_close(
        &sink,
        "closed",
        h.close_epic(&ctx(), &e, EpicResolution::Completed, None, false),
        h.import_story(&ctx(), body),
    )
    .await;
    closed.unwrap();
    match imported {
        Err(HandlerError::Refused(r)) => assert_eq!(r, vec![Reason::EpicClosed { epic: e }]),
        other => panic!("{other:?}"),
    }
}

/// A merge lists the open stories before it locks each one. A story that entered done in between stays where it
/// is and is not named as moved. Catches a merge that moves a story that finished under the old epic.
#[tokio::test]
async fn a_merge_leaves_a_story_that_entered_done_after_it_was_listed() {
    let (_db, pool) = common::pg().await;
    let (h, sink) = mk(pool);
    let from = epic(&h, "From done").await;
    let into = epic(&h, "Into done").await;
    let a = story(&h, "a", &from).await;
    let b = story(&h, "b", &from).await;
    // The close pauses at the entry for `a`, holding only `a`'s row; `b` is dropped meanwhile.
    let (closed, dropped) = during_close(
        &sink,
        "edited",
        h.close_epic(
            &ctx(),
            &from,
            EpicResolution::Merged,
            Some(into.clone()),
            true,
        ),
        h.move_story(
            &ctx(),
            &b,
            1,
            DeliveryState::Done,
            Some(Resolution::Dropped),
            None,
        ),
    )
    .await;
    dropped.unwrap();
    let (_, moved) = closed.unwrap();
    assert_eq!(moved, vec![a.clone()]);
    assert_eq!(h.get_story(&a).await.unwrap().epic(), Some(&into));
    let sb = h.get_story(&b).await.unwrap();
    assert_eq!(sb.epic(), Some(&from));
    assert_eq!(sb.delivery(), DeliveryState::Done);
}

/// The items of every level that exist, counted from the tables.
async fn item_counts(h: &Handlers) -> (i64, i64, i64) {
    let n = |t: &'static str| async move {
        sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {t}"))
            .fetch_one(&h.pool)
            .await
            .unwrap()
    };
    (n("initiatives").await, n("epics").await, n("stories").await)
}

/// `reeve apply` refuses a new story under a closed epic before it writes anything (lorekeeper#75 review), with the
/// refusal a single create gets. Catches a plan that writes its initiatives, epics and earlier stories and only then
/// meets the closed epic at its story.
#[tokio::test]
async fn a_plan_whose_new_story_names_a_closed_epic_writes_nothing() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let shut = epic(&h, "Shut for plans").await;
    h.close_epic(&ctx(), &shut, EpicResolution::Completed, None, false)
        .await
        .unwrap();
    let before = item_counts(&h).await;
    let plan: reeve_protocol::ApplyPlan = serde_json::from_value(serde_json::json!({
        "id": "into-closed",
        "initiatives": [{"name": "i", "title": "I", "horizon": "Now"}],
        "epics": [{"name": "e", "title": "E", "initiative": "i"}],
        "stories": [
            {"name": "a", "title": "A", "epic": "e"},
            {"name": "b", "title": "B", "epic": shut.to_string()}
        ]
    }))
    .unwrap();
    match h.apply_plan(&ctx(), plan).await {
        Err(HandlerError::Refused(r)) => assert_eq!(r, vec![Reason::EpicClosed { epic: shut }]),
        other => panic!("{other:?}"),
    }
    assert_eq!(item_counts(&h).await, before, "nothing written");
}

/// A replay of a plan whose story already exists under an epic that has closed since resumes: only the stories the
/// plan still has to create are checked, as a replay answers what it made before as existing.
#[tokio::test]
async fn a_replayed_plan_whose_story_sits_under_a_since_closed_epic_resumes() {
    let (_db, pool) = common::pg().await;
    let (h, _) = mk(pool);
    let host = epic(&h, "Host").await;
    let plan = |with_c: bool| -> reeve_protocol::ApplyPlan {
        let mut stories =
            vec![serde_json::json!({"name": "a", "title": "A", "epic": host.to_string()})];
        if with_c {
            stories.push(serde_json::json!({"name": "c", "title": "C"}));
        }
        serde_json::from_value(serde_json::json!({"id": "replay-closed", "stories": stories}))
            .unwrap()
    };
    let first = h.apply_plan(&ctx(), plan(false)).await.unwrap();
    let a = first.items[0].key.clone();
    // `a` is done, so the epic can close; the plan's next apply adds `c`.
    h.move_story(
        &ctx(),
        &a,
        1,
        DeliveryState::Done,
        Some(Resolution::Dropped),
        None,
    )
    .await
    .unwrap();
    h.close_epic(&ctx(), &host, EpicResolution::Completed, None, false)
        .await
        .unwrap();
    let again = h.apply_plan(&ctx(), plan(true)).await.unwrap();
    assert_eq!(again.items[0].key, a);
    assert!(!again.items[0].created);
    assert!(again.items[1].created);
}
