use super::dto::{epic_promise_field, urgent_fields};
use super::import::{Claim, with_ref};
use super::*;
use crate::domain::promise::{Clock, Promise};
use crate::domain::{items::*, urgency::Urgency};
use crate::ports::{DoneWindow, StoryFilter};
use reeve_protocol::{DeliveryState, EpicDto, EpicResolution, ItemType, Key, Reason};

/// The move an epic edit wrote: the initiative the epic left and the one it joined (`None`: none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpicMove {
    pub from: Option<Key>,
    pub to: Option<Key>,
}

impl Handlers {
    pub async fn create_epic(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        initiative: Option<Key>,
        brief: &str,
        external_ref: Option<String>,
    ) -> Result<Epic, HandlerError> {
        self.create_epic_attaching(c, idem, title, initiative, brief, external_ref, &[])
            .await
    }

    /// `create_epic`, claiming `attachments` for the new epic in its transaction (kb/ADR-0022 R2).
    pub async fn create_epic_attaching(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        initiative: Option<Key>,
        brief: &str,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Epic, HandlerError> {
        self.create_epic_reporting(c, idem, title, initiative, brief, external_ref, attachments)
            .await
            .map(|(x, _)| x)
    }

    /// `create_epic`, and whether this call inserted it (false when its idempotency key already had one). Public for
    /// the server's create action, whose MCP receipt says whether this call created the item.
    pub async fn create_epic_reporting(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        initiative: Option<Key>,
        brief: &str,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<(Epic, bool), HandlerError> {
        let (attachments, made) = self
            .before_epic_create(idem, initiative.as_ref(), attachments)
            .await?;
        if let Some(k) = made {
            return Ok((self.ports.epics.get_epic(&k).await?, false));
        }
        let tx = self.pool.begin().await?;
        self.finish_epic_create(
            tx,
            c,
            idem,
            title,
            initiative,
            brief,
            external_ref,
            &attachments,
        )
        .await
    }

    /// `create_epic_reporting` for plan apply (`create_initiative_guarded` says what it adds).
    pub(super) async fn create_epic_guarded(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        initiative: Option<Key>,
        brief: &str,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Guarded<Epic>, HandlerError> {
        let (attachments, made) = self
            .before_epic_create(idem, initiative.as_ref(), attachments)
            .await?;
        if let Some(k) = made {
            let item = self.ports.epics.get_epic(&k).await?;
            return Ok(Guarded::Item {
                item,
                created: false,
            });
        }
        let mut tx = self.pool.begin().await?;
        // First in the transaction: before the external reference's lock, the key sequence and the activity lock.
        if let Some((level, key)) = self
            .idempotency_holder_elsewhere(&mut tx, ItemType::Epic, idem)
            .await?
        {
            tx.rollback().await?;
            return Ok(Guarded::HeldElsewhere { level, key });
        }
        let (item, created) = self
            .finish_epic_create(
                tx,
                c,
                idem,
                title,
                initiative,
                brief,
                external_ref,
                &attachments,
            )
            .await?;
        Ok(Guarded::Item { item, created })
    }

    /// What a create of an epic does before it writes anything, in this order: `before_create` (the attachment ids
    /// and the lookup of `idem` among epics), and, when no epic has it, that the named initiative exists. Answers
    /// the ids to claim and the key a create under `idem` already made, if one did. Every epic create entry calls
    /// it, as every story create entry calls `before_story_create`. `made_under` keeps calling `before_create`
    /// alone: a replay is judged before the initiative is looked at.
    async fn before_epic_create(
        &self,
        idem: &str,
        initiative: Option<&Key>,
        attachments: &[Uuid],
    ) -> Result<(Vec<Uuid>, Option<Key>), HandlerError> {
        let (attachments, made) = self
            .before_create(ItemType::Epic, idem, attachments)
            .await?;
        if made.is_some() {
            return Ok((attachments, made));
        }
        if let Some(ik) = initiative {
            self.ports.initiatives.get_initiative(ik).await?;
        }
        Ok((attachments, None))
    }

    /// The insert every epic create entry shares, in `tx`, which it ends (`finish_initiative_create` says how). Its
    /// caller has run `before_epic_create` and taken any lock of its own before calling it.
    async fn finish_epic_create(
        &self,
        mut tx: Transaction<'_, Postgres>,
        c: &Ctx,
        idem: &str,
        title: &str,
        initiative: Option<Key>,
        brief: &str,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<(Epic, bool), HandlerError> {
        let r = match self
            .claim_ref(&mut tx, ItemType::Epic, idem, external_ref)
            .await?
        {
            Claim::Free(r) => r,
            Claim::Retried(k) => {
                tx.rollback().await?;
                return Ok((self.ports.epics.get_epic(&k).await?, false));
            }
        };
        let key = self
            .ports
            .keys
            .next_key(&mut tx, &self.settings.key_prefix)
            .await?;
        let e = Epic::new(key, title, initiative, brief)?.with_external_ref(r);
        if !self
            .ports
            .epics
            .insert_epic(&mut tx, &e, idem, c.now)
            .await?
        {
            tx.rollback().await?;
            let k = self
                .ports
                .keys
                .find_by_idempotency(ItemType::Epic, idem)
                .await?
                .ok_or(HandlerError::NotFound)?;
            return Ok((self.ports.epics.get_epic(&k).await?, false));
        }
        self.claim_attachments(&mut tx, c, attachments, ItemType::Epic, e.key())
            .await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "epic",
                    &e.key().to_string(),
                    "created",
                    with_ref(serde_json::json!({"title": e.title()}), e.external_ref()),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok((e, true))
    }

    pub async fn edit_epic(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        brief: Option<String>,
        initiative: Option<Option<Key>>,
        external_ref: Option<String>,
    ) -> Result<Epic, HandlerError> {
        self.edit_epic_attaching(c, key, version, title, brief, initiative, external_ref, &[])
            .await
    }

    /// `edit_epic`, claiming `attachments` for the epic in its transaction (kb/ADR-0022 R2).
    #[allow(clippy::too_many_arguments)]
    pub async fn edit_epic_attaching(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        brief: Option<String>,
        initiative: Option<Option<Key>>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Epic, HandlerError> {
        self.edit_epic_reporting(
            c,
            key,
            version,
            title,
            brief,
            initiative,
            external_ref,
            attachments,
        )
        .await
        .map(|(x, _)| x)
    }

    /// `edit_epic_attaching`, and the move this edit wrote (`None`: it did not change the initiative). Answers the
    /// epic as this write left it, not a later read of it. The `edited` entry names every field the edit changed,
    /// and the initiative the epic left and the one it joined when the edit moved it: the entry and the answer take
    /// the move from one value. Public for the server's edit action, whose MCP receipt says where the epic moved.
    #[allow(clippy::too_many_arguments)]
    pub async fn edit_epic_reporting(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        brief: Option<String>,
        initiative: Option<Option<Key>>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<(Epic, Option<EpicMove>), HandlerError> {
        let attachments = attachment_ids(attachments)?;
        let cur = self.ports.epics.get_epic(key).await?;
        // The version the caller read must be the row read here: the row written below is rebuilt from this read (the
        // discovery mark included), and the conditional update only proves the row is at the caller's version when it
        // is written, which a concurrent write can make true of a caller ahead of this read.
        if cur.version() != version {
            return Err(HandlerError::Conflict {
                current: cur.version(),
            });
        }
        let ini = initiative.unwrap_or(cur.initiative().cloned());
        if let Some(ik) = &ini {
            self.ports.initiatives.get_initiative(ik).await?;
        }
        let next = Epic::new(
            cur.key().clone(),
            title.as_deref().unwrap_or(cur.title()),
            ini,
            brief.as_deref().unwrap_or(cur.brief()),
        )?;
        // The entry names every field the edit changed, in the shape `edit_decision` gives its entry. Only a move
        // carries its values (the keys it left and joined, null for none): it changes whose discovery mark and
        // required decisions this epic's stories wait on, and a bare `edited` would not tell it from a retitle. A
        // title or a brief is named, never copied: the entry keeps no earlier text. An edit that changes nothing
        // names no field.
        let moved = (next.initiative() != cur.initiative()).then(|| EpicMove {
            from: cur.initiative().cloned(),
            to: next.initiative().cloned(),
        });
        let fields: Vec<&str> = [
            ("title", next.title() != cur.title()),
            ("brief", next.brief() != cur.brief()),
            ("initiative", moved.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, changed)| changed.then_some(field))
        .collect();
        let mut payload = serde_json::json!({});
        if !fields.is_empty() {
            payload["fields"] = serde_json::json!(fields);
        }
        if let Some(m) = &moved {
            payload["from"] =
                serde_json::json!({"initiative": m.from.as_ref().map(ToString::to_string)});
            payload["to"] =
                serde_json::json!({"initiative": m.to.as_ref().map(ToString::to_string)});
        }
        let mut tx = self.pool.begin().await?;
        let (r, set) = self
            .set_ref(&mut tx, key, cur.external_ref(), external_ref)
            .await?;
        let next = Epic::from_persisted(
            next.key().clone(),
            next.title().into(),
            next.initiative().cloned(),
            next.brief().into(),
            cur.discovery().cloned(),
            r,
            cur.closure().cloned(),
            cur.version(),
        );
        self.ports
            .epics
            .update_epic(&mut tx, &next, version, c.now)
            .await?;
        self.claim_attachments(&mut tx, c, &attachments, ItemType::Epic, key)
            .await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "epic",
                    &key.to_string(),
                    "edited",
                    with_ref(payload, set.as_deref()),
                ),
            )
            .await?;
        tx.commit().await?;
        // The row as this write left it: the update wrote `next` at `version` (the version read, checked above) and
        // raised it by one.
        let written = Epic::from_persisted(
            next.key().clone(),
            next.title().into(),
            next.initiative().cloned(),
            next.brief().into(),
            next.discovery().cloned(),
            next.external_ref().map(String::from),
            next.closure().cloned(),
            version + 1,
        );
        Ok((written, moved))
    }

    /// One epic with its urgency, from one `REPEATABLE READ READ ONLY` snapshot. Its item links are read on the same
    /// snapshot (kb/ADR-0031); a list read never carries them.
    pub async fn epic_dto(&self, key: &Key, now: DateTime<Utc>) -> Result<EpicDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            let e = self.ports.epics.get_epic_in(&mut tx, key).await?;
            self.whole_epic_dto_in(&mut tx, &e, now).await
        }
        .await;
        end_read(tx, out).await
    }

    /// The answer of an edit: `epic_dto` of the epic as the edit wrote it. Every field the `Epic` carries is
    /// `written`'s; what it does not carry (the urgent mark and the promise, on the epic's row but in no aggregate,
    /// and what other tables hold: its urgency, its item links and its web links) is read here, after the commit,
    /// in one read-only snapshot, and can be a moment newer than the written epic (`story_dto_as_written` says what
    /// follows).
    pub async fn epic_dto_as_written(
        &self,
        written: &Epic,
        now: DateTime<Utc>,
    ) -> Result<EpicDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = self.whole_epic_dto_in(&mut tx, written, now).await;
        end_read(tx, out).await
    }

    /// One epic as a read of one item answers it: `epic_dto_of` for `e`, with its item links and web links, all
    /// on the caller's snapshot. `e` is the row the caller read there or the epic an edit wrote.
    async fn whole_epic_dto_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        e: &Epic,
        now: DateTime<Utc>,
    ) -> Result<EpicDto, HandlerError> {
        let urg = self.urgency_in(tx, now).await?;
        let clock = self.promise_clock_in(tx, now).await?;
        let mut promises = self
            .ports
            .reads
            .promise_facts_in(tx, &[], std::slice::from_ref(e.key()))
            .await?;
        let mut dto = epic_dto_of(e, &urg, promises.epics.remove(e.key()).as_ref(), &clock);
        dto.links = Some(self.item_link_dtos_in(tx, e.key()).await?);
        dto.web_links = Some(self.web_link_dtos_in(tx, e.key()).await?);
        Ok(dto)
    }

    /// Closes an epic as completed, dropped or merged into `merged_into` (GRA-570), and answers it as this write left
    /// it with the open stories it moved. An epic with stories that are not done is refused, naming them, unless a
    /// merge asks to `move_stories` into the epic it names; each moved story gets its own `edited` entry. Closing a
    /// closed epic the same way again changes nothing; another way is refused until it is reopened. A merge names an
    /// open epic. Takes no version: the close raises it, so an edit holding the old one is a conflict.
    pub async fn close_epic(
        &self,
        c: &Ctx,
        key: &Key,
        resolution: EpicResolution,
        merged_into: Option<Key>,
        move_stories: bool,
    ) -> Result<(Epic, Vec<Key>), HandlerError> {
        check_close(key, resolution, merged_into.as_ref(), move_stories)
            .map_err(|e| HandlerError::Validation(e.to_string()))?;
        let mut tx = self.pool.begin().await?;
        let named: Vec<Key> = std::iter::once(key.clone())
            .chain(merged_into.iter().cloned())
            .collect();
        let locked = self.ports.epics.lock_epics_in(&mut tx, &named).await?;
        let find = |k: &Key| locked.iter().find(|e| e.key() == k).cloned();
        let cur = find(key).ok_or(HandlerError::NotFound)?;
        if let Some(was) = cur.closure() {
            if was.resolution == resolution && was.merged_into == merged_into {
                tx.rollback().await?;
                return Ok((cur, vec![]));
            }
            return Err(HandlerError::Refused(vec![Reason::EpicClosed {
                epic: key.clone(),
            }]));
        }
        if let Some(target) = &merged_into {
            let t = find(target).ok_or(HandlerError::NotFound)?;
            if t.closure().is_some() {
                return Err(HandlerError::Refused(vec![Reason::EpicClosed {
                    epic: target.clone(),
                }]));
            }
        }
        let filter = StoryFilter {
            epic: Some(key.clone()),
            ..Default::default()
        };
        let mut open: Vec<Key> = self
            .ports
            .stories
            .list_stories(&mut tx, &filter, DoneWindow::None)
            .await?
            .iter()
            .map(|s| s.key().clone())
            .collect();
        open.sort_by_key(Key::number);
        // The story entries are kept and recorded last, after every row lock this close takes: the activity log's
        // lock is taken by the first entry and held to commit, and a close that held it while it went on to lock
        // the next story could deadlock with an edit holding that story and waiting for the log.
        let mut entries: Vec<ActivityRecord> = vec![];
        let moved = match (&merged_into, move_stories, open.is_empty()) {
            (_, _, true) => vec![],
            (Some(target), true, false) => {
                // Locked in byte key order, the order every other write that locks several stories takes them in
                // (the todo column's re-rank, the bulk urgency writes), so two such writes queue instead of
                // deadlocking; answered in key-number order.
                let mut by_bytes = open;
                by_bytes.sort_by_key(ToString::to_string);
                let mut moved = vec![];
                for k in by_bytes {
                    if let Some(entry) = self.move_into_epic(&mut tx, c, &k, key, target).await? {
                        entries.push(entry);
                        moved.push(k);
                    }
                }
                moved.sort_by_key(Key::number);
                entries
                    .sort_by_key(|e| e.entity_key.parse::<Key>().map(|k| k.number()).unwrap_or(0));
                moved
            }
            _ => {
                return Err(HandlerError::Refused(vec![Reason::EpicHasOpenStories {
                    stories: open,
                }]));
            }
        };
        let closure = EpicClosure {
            at: c.now,
            by: c.actor.clone(),
            resolution,
            merged_into,
        };
        let version = self
            .ports
            .epics
            .set_closure(&mut tx, key, Some(&closure), c.now)
            .await?;
        let mut payload = serde_json::json!({"resolution": resolution.as_str()});
        if let Some(t) = &closure.merged_into {
            payload["merged_into"] = serde_json::json!(t.to_string());
        }
        if !moved.is_empty() {
            payload["moved"] =
                serde_json::json!(moved.iter().map(ToString::to_string).collect::<Vec<_>>());
        }
        entries.push(self.rec(c, "epic", &key.to_string(), "closed", payload));
        for entry in entries {
            self.activity.record(&mut tx, entry).await?;
        }
        tx.commit().await?;
        Ok((with_closure(&cur, Some(closure), version), moved))
    }

    /// Reopens a closed epic (GRA-570): clears its closing and logs what it was. An open epic is answered as it is,
    /// with nothing written. The stories a merge moved stay where they went.
    pub async fn reopen_epic(&self, c: &Ctx, key: &Key) -> Result<Epic, HandlerError> {
        let mut tx = self.pool.begin().await?;
        let cur = self
            .ports
            .epics
            .lock_epics_in(&mut tx, std::slice::from_ref(key))
            .await?
            .pop()
            .ok_or(HandlerError::NotFound)?;
        let Some(was) = cur.closure() else {
            tx.rollback().await?;
            return Ok(cur);
        };
        let mut payload = serde_json::json!({"resolution": was.resolution.as_str()});
        if let Some(t) = &was.merged_into {
            payload["merged_into"] = serde_json::json!(t.to_string());
        }
        let version = self
            .ports
            .epics
            .set_closure(&mut tx, key, None, c.now)
            .await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "epic",
                    &key.to_string(),
                    "reopened",
                    serde_json::json!({"was": payload}),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok(with_closure(&cur, None, version))
    }

    /// Moves one open story from `from` into `to` on the close's transaction, and answers the `edited` entry an epic
    /// change of the story carries, for the close to record last. The story was listed before its row was locked: one
    /// that has since left `from` or entered done is left as it is, and answers None.
    async fn move_into_epic(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        story: &Key,
        from: &Key,
        to: &Key,
    ) -> Result<Option<ActivityRecord>, HandlerError> {
        let s = self.ports.stories.get_story_for_update(tx, story).await?;
        if s.epic() != Some(from) || s.delivery() == DeliveryState::Done {
            return Ok(None);
        }
        let next = Story::from_persisted(
            s.key().clone(),
            s.title().into(),
            s.kind(),
            Some(to.clone()),
            s.description().into(),
            s.criteria().to_vec(),
            s.owner().map(String::from),
            s.labels().to_vec(),
            s.rank(),
            s.delivery(),
            s.resolution(),
            s.external_ref().map(String::from),
            s.version(),
        );
        self.ports
            .stories
            .update_story(tx, &next, None, s.version(), c.now)
            .await?;
        Ok(Some(self.rec(
            c,
            "story",
            &story.to_string(),
            "edited",
            serde_json::json!({
                "fields": ["epic"],
                "from": {"epic": from.to_string()},
                "to": {"epic": to.to_string()},
            }),
        )))
    }

    /// Every epic (of one initiative when given) with its urgency, from one `REPEATABLE READ READ ONLY` snapshot in a
    /// fixed number of statements; a closed epic only when `include_closed`.
    pub async fn epic_dtos(
        &self,
        initiative: Option<&Key>,
        include_closed: bool,
        now: DateTime<Utc>,
    ) -> Result<Vec<EpicDto>, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            let urg = self.urgency_in(&mut tx, now).await?;
            let clock = self.promise_clock_in(&mut tx, now).await?;
            let epics = self
                .ports
                .epics
                .list_epics_in(&mut tx, initiative, include_closed)
                .await?;
            let keys: Vec<Key> = epics.iter().map(|e| e.key().clone()).collect();
            let promises = self
                .ports
                .reads
                .promise_facts_in(&mut tx, &[], &keys)
                .await?;
            Ok(epics
                .iter()
                .map(|e| epic_dto_of(e, &urg, promises.epics.get(e.key()), &clock))
                .collect())
        }
        .await;
        end_read(tx, out).await
    }
}

/// The one place an `EpicDto` is filled: the epic, its urgency and its own promise (read by the caller on the same
/// snapshot), classified against `clock`.
pub(super) fn epic_dto_of(
    e: &Epic,
    urg: &Urgency,
    promise: Option<&Promise>,
    clock: &Clock,
) -> EpicDto {
    let mut dto = EpicDto::from(e);
    (dto.urgent_mark, dto.urgent_sources) = urgent_fields(urg, e.key());
    dto.promise = epic_promise_field(promise, clock);
    dto
}

/// `e` as a close or a reopen left it: its closing and the version the write raised it to.
fn with_closure(e: &Epic, closure: Option<EpicClosure>, version: i64) -> Epic {
    Epic::from_persisted(
        e.key().clone(),
        e.title().into(),
        e.initiative().cloned(),
        e.brief().into(),
        e.discovery().cloned(),
        e.external_ref().map(String::from),
        closure,
        version,
    )
}
