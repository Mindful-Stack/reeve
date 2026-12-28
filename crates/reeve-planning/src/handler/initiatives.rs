use super::dto::urgent_fields;
use super::import::{Claim, with_ref};
use super::*;
use crate::domain::{items::*, progress::progress, urgency::Urgency};
use reeve_protocol::{InitiativeDto, ItemType, Key};
use sqlx::{Postgres, Transaction};

/// The one place an `InitiativeDto` is filled: its progress and its urgency.
pub(super) fn initiative_dto_of(
    i: &Initiative,
    counts: &StoryCounts,
    urg: &Urgency,
) -> InitiativeDto {
    let mut dto = InitiativeDto::from(i);
    dto.progress = progress(counts.completed, counts.dropped, counts.total);
    (dto.urgent_mark, dto.urgent_sources) = urgent_fields(urg, i.key());
    dto
}

impl Handlers {
    /// Idempotent under overlap: the insert is `ON CONFLICT (idempotency_key) DO NOTHING`; when it inserts nothing the
    /// transaction (including the key the sequence handed out) rolls back and the existing item is returned without a second activity entry.
    pub async fn create_initiative(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        brief: &str,
        horizon: &str,
        target_month: Option<String>,
        owner: Option<String>,
        external_ref: Option<String>,
    ) -> Result<Initiative, HandlerError> {
        self.create_initiative_attaching(
            c,
            idem,
            title,
            brief,
            horizon,
            target_month,
            owner,
            external_ref,
            &[],
        )
        .await
    }

    /// `create_initiative`, claiming `attachments` for the new initiative in its transaction (kb/ADR-0022 R2).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_initiative_attaching(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        brief: &str,
        horizon: &str,
        target_month: Option<String>,
        owner: Option<String>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Initiative, HandlerError> {
        self.create_initiative_reporting(
            c,
            idem,
            title,
            brief,
            horizon,
            target_month,
            owner,
            external_ref,
            attachments,
        )
        .await
        .map(|(x, _)| x)
    }

    /// `create_initiative`, and whether this call inserted it (false when its idempotency key already had one).
    /// Public for the server's create action, whose MCP receipt says whether this call created the item.
    pub async fn create_initiative_reporting(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        brief: &str,
        horizon: &str,
        target_month: Option<String>,
        owner: Option<String>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<(Initiative, bool), HandlerError> {
        let (attachments, made) = self
            .before_create(ItemType::Initiative, idem, attachments)
            .await?;
        if let Some(k) = made {
            return Ok((self.ports.initiatives.get_initiative(&k).await?, false));
        }
        let tx = self.pool.begin().await?;
        self.finish_initiative_create(
            tx,
            c,
            idem,
            title,
            brief,
            horizon,
            target_month,
            owner,
            external_ref,
            &attachments,
        )
        .await
    }

    /// `create_initiative_reporting` for plan apply, where a plan's name must be one item across the three levels.
    /// A replay (`idem` already made an initiative) is answered first, as there, and writes nothing. Otherwise the
    /// transaction first takes the lock on `idem` and looks for it at the other two levels
    /// (`idempotency_holder_elsewhere`): an item found there is answered as `Guarded::HeldElsewhere` and nothing is
    /// written; none, and the initiative is created as `create_initiative_reporting` creates it.
    pub(super) async fn create_initiative_guarded(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        brief: &str,
        horizon: &str,
        target_month: Option<String>,
        owner: Option<String>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Guarded<Initiative>, HandlerError> {
        let (attachments, made) = self
            .before_create(ItemType::Initiative, idem, attachments)
            .await?;
        if let Some(k) = made {
            let item = self.ports.initiatives.get_initiative(&k).await?;
            return Ok(Guarded::Item {
                item,
                created: false,
            });
        }
        let mut tx = self.pool.begin().await?;
        // First in the transaction: before the external reference's lock, the key sequence and the activity lock.
        if let Some((level, key)) = self
            .idempotency_holder_elsewhere(&mut tx, ItemType::Initiative, idem)
            .await?
        {
            tx.rollback().await?;
            return Ok(Guarded::HeldElsewhere { level, key });
        }
        let (item, created) = self
            .finish_initiative_create(
                tx,
                c,
                idem,
                title,
                brief,
                horizon,
                target_month,
                owner,
                external_ref,
                &attachments,
            )
            .await?;
        Ok(Guarded::Item { item, created })
    }

    /// The insert every initiative create entry shares, in `tx`, which it ends. It claims the external reference,
    /// takes a key, builds the initiative, inserts it, claims `attachments` and records the entry, then commits and
    /// answers the initiative with true. When a retry of this create already holds the reference (before any key
    /// is taken), or the insert finds `idem` taken by a concurrent create (the key the sequence handed out rolls
    /// back with it), it rolls back and answers the initiative `idem` has, with false. Its caller has answered a
    /// replay and taken any lock of its own before calling it.
    async fn finish_initiative_create(
        &self,
        mut tx: Transaction<'_, Postgres>,
        c: &Ctx,
        idem: &str,
        title: &str,
        brief: &str,
        horizon: &str,
        target_month: Option<String>,
        owner: Option<String>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<(Initiative, bool), HandlerError> {
        let r = match self
            .claim_ref(&mut tx, ItemType::Initiative, idem, external_ref)
            .await?
        {
            Claim::Free(r) => r,
            Claim::Retried(k) => {
                tx.rollback().await?;
                return Ok((self.ports.initiatives.get_initiative(&k).await?, false));
            }
        };
        let key = self
            .ports
            .keys
            .next_key(&mut tx, &self.settings.key_prefix)
            .await?;
        let i = Initiative::new(
            key,
            title,
            brief,
            horizon,
            &self.settings.horizon_buckets,
            target_month,
            owner.map(|e| reeve_protocol::normalise_email(&e)),
        )?
        .with_external_ref(r);
        if !self
            .ports
            .initiatives
            .insert_initiative(&mut tx, &i, idem, c.now)
            .await?
        {
            tx.rollback().await?;
            let k = self
                .ports
                .keys
                .find_by_idempotency(ItemType::Initiative, idem)
                .await?
                .ok_or(HandlerError::NotFound)?;
            return Ok((self.ports.initiatives.get_initiative(&k).await?, false));
        }
        self.claim_attachments(&mut tx, c, attachments, ItemType::Initiative, i.key())
            .await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "initiative",
                    &i.key().to_string(),
                    "created",
                    with_ref(serde_json::json!({"title": i.title()}), i.external_ref()),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok((i, true))
    }

    pub async fn edit_initiative(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        brief: Option<String>,
        horizon: Option<String>,
        target_month: Option<Option<String>>,
        owner: Option<Option<String>>,
        external_ref: Option<String>,
    ) -> Result<Initiative, HandlerError> {
        self.edit_initiative_attaching(
            c,
            key,
            version,
            title,
            brief,
            horizon,
            target_month,
            owner,
            external_ref,
            &[],
        )
        .await
    }

    /// `edit_initiative`, claiming `attachments` for the initiative in its transaction (kb/ADR-0022 R2).
    #[allow(clippy::too_many_arguments)]
    pub async fn edit_initiative_attaching(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        brief: Option<String>,
        horizon: Option<String>,
        target_month: Option<Option<String>>,
        owner: Option<Option<String>>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Initiative, HandlerError> {
        let attachments = attachment_ids(attachments)?;
        let cur = self.ports.initiatives.get_initiative(key).await?;
        // The version the caller read must be the row read here: the row written below is rebuilt from this read (the
        // discovery mark included), and the conditional update only proves the row is at the caller's version when it
        // is written, which a concurrent write can make true of a caller ahead of this read.
        if cur.version() != version {
            return Err(HandlerError::Conflict {
                current: cur.version(),
            });
        }
        let new_horizon = horizon.as_deref().unwrap_or(cur.horizon());
        check_horizon_change(cur.horizon(), new_horizon, &self.settings.horizon_buckets)?;
        // Validated above, so the constructor sees the chosen horizon as its only bucket.
        let chosen = [new_horizon.to_string()];
        let next = Initiative::new(
            cur.key().clone(),
            title.as_deref().unwrap_or(cur.title()),
            brief.as_deref().unwrap_or(cur.brief()),
            new_horizon,
            &chosen,
            target_month.unwrap_or(cur.target_month().map(String::from)),
            owner
                .map(|o| o.map(|e| reeve_protocol::normalise_email(&e)))
                .unwrap_or(cur.owner().map(String::from)),
        )?;
        let mut tx = self.pool.begin().await?;
        let (r, set) = self
            .set_ref(&mut tx, key, cur.external_ref(), external_ref)
            .await?;
        let next = Initiative::from_persisted(
            next.key().clone(),
            next.title().into(),
            next.brief().into(),
            next.horizon().into(),
            next.target_month().map(String::from),
            next.owner().map(String::from),
            cur.discovery().cloned(),
            r,
            cur.version(),
        );
        self.ports
            .initiatives
            .update_initiative(&mut tx, &next, version, c.now)
            .await?;
        self.claim_attachments(&mut tx, c, &attachments, ItemType::Initiative, key)
            .await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "initiative",
                    &key.to_string(),
                    "edited",
                    with_ref(serde_json::json!({}), set.as_deref()),
                ),
            )
            .await?;
        tx.commit().await?;
        // The row as this write left it: the update wrote every field of `next` at `version` (the version read,
        // checked above) and raised it by one. Never a read after the commit, which another writer can land before.
        Ok(Initiative::from_persisted(
            next.key().clone(),
            next.title().into(),
            next.brief().into(),
            next.horizon().into(),
            next.target_month().map(String::from),
            next.owner().map(String::from),
            next.discovery().cloned(),
            next.external_ref().map(String::from),
            version + 1,
        ))
    }

    /// One initiative with its progress and urgency, all from one `REPEATABLE READ READ ONLY` snapshot. Its item links
    /// are read on the same snapshot (kb/ADR-0031); a list read never carries them.
    pub async fn initiative_dto(
        &self,
        key: &Key,
        now: DateTime<Utc>,
    ) -> Result<InitiativeDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            let i = self
                .ports
                .initiatives
                .get_initiative_in(&mut tx, key)
                .await?;
            self.whole_initiative_dto_in(&mut tx, &i, now).await
        }
        .await;
        end_read(tx, out).await
    }

    /// The answer of an edit: `initiative_dto` of the initiative as the edit wrote it. Every field the `Initiative`
    /// carries is `written`'s; what it does not carry (the urgent mark, on the initiative's row but in no aggregate,
    /// and what other tables hold: its progress, its urgency, its item links and its web links; an initiative has no
    /// promise) is read here, after the commit, in one read-only snapshot.
    pub async fn initiative_dto_as_written(
        &self,
        written: &Initiative,
        now: DateTime<Utc>,
    ) -> Result<InitiativeDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = self.whole_initiative_dto_in(&mut tx, written, now).await;
        end_read(tx, out).await
    }

    /// One initiative as a read of one item answers it: its progress and urgency (`initiative_dto_of_in`), with its
    /// item links and web links, all on the caller's snapshot.
    async fn whole_initiative_dto_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        i: &Initiative,
        now: DateTime<Utc>,
    ) -> Result<InitiativeDto, HandlerError> {
        let urg = self.urgency_in(tx, now).await?;
        let mut dto = self.initiative_dto_of_in(tx, i, &urg).await?;
        dto.links = Some(self.item_link_dtos_in(tx, i.key()).await?);
        dto.web_links = Some(self.web_link_dtos_in(tx, i.key()).await?);
        Ok(dto)
    }

    /// `initiative_dto` on the caller's transaction: the initiative and its story counts from its snapshot, with the
    /// urgency read on that same snapshot.
    pub(crate) async fn initiative_dto_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
        urg: &Urgency,
    ) -> Result<InitiativeDto, HandlerError> {
        let i = self.ports.initiatives.get_initiative_in(tx, key).await?;
        self.initiative_dto_of_in(tx, &i, urg).await
    }

    /// `initiative_dto_of` for `i` with its story counts read on the caller's transaction.
    async fn initiative_dto_of_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        i: &Initiative,
        urg: &Urgency,
    ) -> Result<InitiativeDto, HandlerError> {
        let counts = self
            .ports
            .reads
            .story_counts_under_initiative_in(tx, i.key())
            .await?;
        Ok(initiative_dto_of(i, &counts, urg))
    }

    /// Every initiative with its progress and urgency, from one `REPEATABLE READ READ ONLY` snapshot in a fixed number
    /// of statements.
    pub async fn list_initiatives(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<InitiativeDto>, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            let urg = self.urgency_in(&mut tx, now).await?;
            let initiatives = self.ports.initiatives.list_initiatives_in(&mut tx).await?;
            let counts = self
                .ports
                .reads
                .story_counts_by_initiative_in(&mut tx)
                .await?;
            Ok(initiatives
                .iter()
                .map(|i| {
                    let c = counts.get(i.key()).copied().unwrap_or_default();
                    initiative_dto_of(i, &c, &urg)
                })
                .collect())
        }
        .await;
        end_read(tx, out).await
    }

    /// Advisory findings on an initiative or an epic (`domain::findings`), from one read-only snapshot: the item, the
    /// required decisions on it and above it, and the stories under it. Never consulted by a move.
    pub async fn findings(
        &self,
        item: ItemType,
        key: &Key,
    ) -> Result<Vec<reeve_protocol::Finding>, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let r = self.findings_in(&mut tx, item, key).await;
        let rb = tx.rollback().await;
        let v = r?;
        rb?;
        Ok(v)
    }

    async fn findings_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        item: ItemType,
        key: &Key,
    ) -> Result<Vec<reeve_protocol::Finding>, HandlerError> {
        use crate::domain::findings::{FindingsInput, compute_findings};
        let (brief, discovery_complete, above, stories) = match item {
            ItemType::Initiative => {
                let i = self.ports.initiatives.get_initiative_in(tx, key).await?;
                let counts = self
                    .ports
                    .reads
                    .story_counts_under_initiative_in(tx, key)
                    .await?;
                (
                    i.brief().to_string(),
                    i.discovery().is_some(),
                    None,
                    counts.total,
                )
            }
            ItemType::Epic => {
                let e = self.ports.epics.get_epic_in(tx, key).await?;
                let filter = crate::ports::StoryFilter {
                    epic: Some(key.clone()),
                    ..Default::default()
                };
                let stories = self
                    .ports
                    .stories
                    .list_stories(tx, &filter, crate::ports::DoneWindow::All)
                    .await?
                    .len() as u32;
                (
                    e.brief().to_string(),
                    e.discovery().is_some(),
                    e.initiative().cloned(),
                    stories,
                )
            }
            ItemType::Story => return Err(HandlerError::NotFound),
        };
        let own = self.ports.decisions.list_decisions_on_in(tx, key).await?;
        let ancestor_has_decision = match &above {
            Some(ik) => !self
                .ports
                .decisions
                .list_decisions_on_in(tx, ik)
                .await?
                .is_empty(),
            None => false,
        };
        Ok(compute_findings(&FindingsInput {
            brief: &brief,
            discovery_complete,
            own_decisions: &own,
            ancestor_has_decision,
            stories,
        }))
    }

    /// Discovery mark on an initiative; clearing it is logged like setting it. A stale version is a conflict like
    /// every other edit, even when the mark would not change; re-marking keeps the first mark and reopening an
    /// unmarked initiative is a no-op. Answers the initiative as this write left it, read on its transaction.
    pub async fn mark_initiative_discovery(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        complete: bool,
    ) -> Result<Initiative, HandlerError> {
        let i = self.ports.initiatives.get_initiative(key).await?;
        if version != i.version() {
            return Err(HandlerError::Conflict {
                current: i.version(),
            });
        }
        if complete == i.discovery().is_some() {
            return Ok(i);
        }
        let n = Initiative::from_persisted(
            i.key().clone(),
            i.title().into(),
            i.brief().into(),
            i.horizon().into(),
            i.target_month().map(String::from),
            i.owner().map(String::from),
            discovery_mark(c, complete),
            i.external_ref().map(String::from),
            i.version(),
        );
        let mut tx = self.pool.begin().await?;
        self.ports
            .initiatives
            .update_initiative(&mut tx, &n, version, c.now)
            .await?;
        let written = self
            .ports
            .initiatives
            .get_initiative_in(&mut tx, key)
            .await?;
        self.record_discovery(&mut tx, c, "initiative", key, complete)
            .await?;
        tx.commit().await?;
        Ok(written)
    }

    /// Discovery mark on an epic, as `mark_initiative_discovery` marks an initiative.
    pub async fn mark_epic_discovery(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        complete: bool,
    ) -> Result<Epic, HandlerError> {
        let e = self.ports.epics.get_epic(key).await?;
        if version != e.version() {
            return Err(HandlerError::Conflict {
                current: e.version(),
            });
        }
        if complete == e.discovery().is_some() {
            return Ok(e);
        }
        let n = Epic::from_persisted(
            e.key().clone(),
            e.title().into(),
            e.initiative().cloned(),
            e.brief().into(),
            discovery_mark(c, complete),
            e.external_ref().map(String::from),
            e.version(),
        );
        let mut tx = self.pool.begin().await?;
        self.ports
            .epics
            .update_epic(&mut tx, &n, version, c.now)
            .await?;
        let written = self.ports.epics.get_epic_in(&mut tx, key).await?;
        self.record_discovery(&mut tx, c, "epic", key, complete)
            .await?;
        tx.commit().await?;
        Ok(written)
    }

    /// The entry a discovery mark records, last in its transaction.
    async fn record_discovery(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        entity: &'static str,
        key: &Key,
        complete: bool,
    ) -> Result<(), HandlerError> {
        let action = if complete {
            "discovery_marked"
        } else {
            "discovery_reopened"
        };
        self.activity
            .record(
                tx,
                self.rec(
                    c,
                    entity,
                    &key.to_string(),
                    action,
                    serde_json::json!({"item_type": entity, "complete": complete}),
                ),
            )
            .await?;
        Ok(())
    }
}

/// The mark a discovery write sets: this caller's, now, when it completes discovery; none when it reopens it.
fn discovery_mark(c: &Ctx, complete: bool) -> Option<DiscoveryMark> {
    complete.then(|| DiscoveryMark {
        at: c.now,
        by: c.actor.clone(),
    })
}
