use super::dto::{story_promise_field, urgent_fields};
use super::epics::epic_dto_of;
use super::import::{Claim, with_ref};
use super::urgent::OwnMark;
use super::*;
use crate::domain::promise::{self, Clock, StoryFacts, StoryPromise, story_promise};
use crate::domain::{items::*, readiness::compute_readiness, urgency::Urgency};
use reeve_protocol::{
    DeliveryState, DoneFilter, GoalContextDto, GoalRefDto, ItemType, Key, Kind, Readiness,
    StoryContextDto, StoryDto, StorySort, StoryWithReadiness,
};
use sqlx::{Postgres, Transaction};

impl Handlers {
    pub async fn create_story(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        kind: Kind,
        epic: Option<Key>,
        description: &str,
        criteria: Vec<String>,
        labels: Vec<String>,
        external_ref: Option<String>,
        owner: Option<String>,
    ) -> Result<Story, HandlerError> {
        self.create_story_attaching(
            c,
            idem,
            title,
            kind,
            epic,
            description,
            criteria,
            labels,
            external_ref,
            owner,
            &[],
        )
        .await
        .map(|(story, _)| story)
    }

    /// `create_story`, claiming `attachments` for the new story in its transaction (kb/ADR-0022 R2), and whether
    /// this call inserted the story: false when its idempotency key already had one. The flag is the insert's own
    /// answer, true only from the insert itself, so of two calls racing on one key exactly one is told it created.
    /// The story is created in todo: only the plan's entry (`create_story_guarded`) creates one in another state.
    pub async fn create_story_attaching(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        kind: Kind,
        epic: Option<Key>,
        description: &str,
        criteria: Vec<String>,
        labels: Vec<String>,
        external_ref: Option<String>,
        owner: Option<String>,
        attachments: &[Uuid],
    ) -> Result<(Story, bool), HandlerError> {
        let delivery = DeliveryState::Todo;
        let (attachments, made) = self
            .before_story_create(
                idem,
                epic.as_ref(),
                external_ref.as_deref(),
                delivery,
                attachments,
            )
            .await?;
        if let Some(k) = made {
            return Ok((self.ports.stories.get_story(&k).await?, false));
        }
        let tx = self.pool.begin().await?;
        self.finish_story_create(
            tx,
            c,
            idem,
            title,
            kind,
            epic,
            description,
            criteria,
            labels,
            external_ref,
            owner,
            delivery,
            &attachments,
        )
        .await
    }

    /// `create_story_attaching` for plan apply (`create_initiative_guarded` says what it adds). A `delivery` other
    /// than todo grandfathers a migrated story (a plan's): it is inserted in that state and logged `imported` with
    /// its reference, exactly as the importer logs it; the gate is never consulted.
    pub(super) async fn create_story_guarded(
        &self,
        c: &Ctx,
        idem: &str,
        title: &str,
        kind: Kind,
        epic: Option<Key>,
        description: &str,
        criteria: Vec<String>,
        labels: Vec<String>,
        external_ref: Option<String>,
        owner: Option<String>,
        delivery: DeliveryState,
        attachments: &[Uuid],
    ) -> Result<Guarded<Story>, HandlerError> {
        let (attachments, made) = self
            .before_story_create(
                idem,
                epic.as_ref(),
                external_ref.as_deref(),
                delivery,
                attachments,
            )
            .await?;
        if let Some(k) = made {
            let item = self.ports.stories.get_story(&k).await?;
            return Ok(Guarded::Item {
                item,
                created: false,
            });
        }
        let mut tx = self.pool.begin().await?;
        // First in the transaction: before the external reference's lock, the key sequence and the activity lock.
        if let Some((level, key)) = self
            .idempotency_holder_elsewhere(&mut tx, ItemType::Story, idem)
            .await?
        {
            tx.rollback().await?;
            return Ok(Guarded::HeldElsewhere { level, key });
        }
        let (item, created) = self
            .finish_story_create(
                tx,
                c,
                idem,
                title,
                kind,
                epic,
                description,
                criteria,
                labels,
                external_ref,
                owner,
                delivery,
                &attachments,
            )
            .await?;
        Ok(Guarded::Item { item, created })
    }

    /// What a create of a story does before it writes anything, in this order: the attachment ids (deduplicated, at
    /// most `MAX_CLAIM`), the state it may be created in, the lookup of `idem` among stories, and, when no story
    /// has it, that the named epic exists. Answers the ids to claim and the key a create under `idem` already made,
    /// if one did. Every story create entry calls it, so a replay is answered for the same reasons whichever is
    /// called (`before_create` is the same for an initiative, `before_epic_create` for an epic).
    async fn before_story_create(
        &self,
        idem: &str,
        epic: Option<&Key>,
        external_ref: Option<&str>,
        delivery: DeliveryState,
        attachments: &[Uuid],
    ) -> Result<(Vec<Uuid>, Option<Key>), HandlerError> {
        let attachments = attachment_ids(attachments)?;
        if delivery != DeliveryState::Todo
            && (external_ref.is_none() || delivery == DeliveryState::Done)
        {
            return Err(HandlerError::Validation(
                "only a migrated story (with an external_ref) is created in a state, and never done".into(),
            ));
        }
        if let Some(k) = self
            .ports
            .keys
            .find_by_idempotency(ItemType::Story, idem)
            .await?
        {
            return Ok((attachments, Some(k)));
        }
        if let Some(ek) = epic {
            self.ports.epics.get_epic(ek).await?;
        }
        Ok((attachments, None))
    }

    /// The insert every story create entry shares, in `tx`, which it ends (`finish_initiative_create` says how). Its
    /// caller has run `before_story_create` and taken any lock of its own before calling it.
    async fn finish_story_create(
        &self,
        mut tx: Transaction<'_, Postgres>,
        c: &Ctx,
        idem: &str,
        title: &str,
        kind: Kind,
        epic: Option<Key>,
        description: &str,
        criteria: Vec<String>,
        labels: Vec<String>,
        external_ref: Option<String>,
        owner: Option<String>,
        delivery: DeliveryState,
        attachments: &[Uuid],
    ) -> Result<(Story, bool), HandlerError> {
        let r = match self
            .claim_ref(&mut tx, ItemType::Story, idem, external_ref)
            .await?
        {
            Claim::Free(r) => r,
            Claim::Retried(k) => {
                tx.rollback().await?;
                return Ok((self.ports.stories.get_story(&k).await?, false));
            }
        };
        let key = self
            .ports
            .keys
            .next_key(&mut tx, &self.settings.key_prefix)
            .await?;
        let s = Story::new(
            key,
            title,
            kind,
            epic,
            description,
            criteria,
            owner.map(|e| reeve_protocol::normalise_email(&e)),
            labels,
        )?
        .with_external_ref(r)
        .grandfathered(delivery);
        if !self
            .ports
            .stories
            .insert_story(&mut tx, &s, idem, c.now)
            .await?
        {
            tx.rollback().await?;
            let k = self
                .ports
                .keys
                .find_by_idempotency(ItemType::Story, idem)
                .await?
                .ok_or(HandlerError::NotFound)?;
            return Ok((self.ports.stories.get_story(&k).await?, false));
        }
        self.claim_attachments(&mut tx, c, attachments, ItemType::Story, s.key())
            .await?;
        let (action, payload) = match s.external_ref() {
            Some(r) if delivery != DeliveryState::Todo => {
                ("imported", serde_json::json!({"external_ref": r}))
            }
            r => (
                "created",
                with_ref(serde_json::json!({"title": s.title(), "kind": s.kind()}), r),
            ),
        };
        self.activity
            .record(
                &mut tx,
                self.rec(c, "story", &s.key().to_string(), action, payload),
            )
            .await?;
        tx.commit().await?;
        Ok((s, true))
    }

    pub async fn edit_story(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        description: Option<String>,
        kind: Option<Kind>,
        epic: Option<Option<Key>>,
        criteria: Option<Vec<Criterion>>,
        owner: Option<Option<String>>,
        labels: Option<Vec<String>>,
        rank: Option<i32>,
        external_ref: Option<String>,
    ) -> Result<Story, HandlerError> {
        self.edit_story_attaching(
            c,
            key,
            version,
            title,
            description,
            kind,
            epic,
            criteria,
            owner,
            labels,
            rank,
            external_ref,
            &[],
        )
        .await
    }

    /// `edit_story`, claiming `attachments` for the story in its transaction (kb/ADR-0022 R2). Answers the story as
    /// this write left it (`StoryRepo::update_story`'s answer), not a later read of it.
    pub async fn edit_story_attaching(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        title: Option<String>,
        description: Option<String>,
        kind: Option<Kind>,
        epic: Option<Option<Key>>,
        criteria: Option<Vec<Criterion>>,
        owner: Option<Option<String>>,
        labels: Option<Vec<String>>,
        rank: Option<i32>,
        external_ref: Option<String>,
        attachments: &[Uuid],
    ) -> Result<Story, HandlerError> {
        let attachments = attachment_ids(attachments)?;
        let cur = self.ports.stories.get_story(key).await?;
        // The version the caller read must be the row read here: the row written below is rebuilt from this read (its
        // owner, which a move may set, included), and the conditional update only proves the row is at the caller's version when it
        // is written, which a concurrent write can make true of a caller ahead of this read.
        if cur.version() != version {
            return Err(HandlerError::Conflict {
                current: cur.version(),
            });
        }
        let title = title.unwrap_or_else(|| cur.title().into());
        check_title(&title)?;
        let title = title.trim().to_string();
        let epic = epic.unwrap_or(cur.epic().cloned());
        if let Some(ek) = &epic {
            self.ports.epics.get_epic(ek).await?;
        }
        let mut criteria = criteria.unwrap_or_else(|| cur.criteria().to_vec());
        for x in criteria.iter_mut() {
            x.text = x.text.trim().to_string();
        }
        if criteria.iter().any(|x| x.text.is_empty()) {
            return Err(HandlerError::Validation(
                "a criterion must not be blank".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        let (r, set) = self
            .set_ref(&mut tx, key, cur.external_ref(), external_ref)
            .await?;
        let next = Story::from_persisted(
            cur.key().clone(),
            title,
            kind.unwrap_or(cur.kind()),
            epic,
            description.unwrap_or_else(|| cur.description().into()),
            criteria,
            owner
                .map(|o| o.map(|e| reeve_protocol::normalise_email(&e)))
                .unwrap_or(cur.owner().map(String::from)),
            labels.unwrap_or_else(|| cur.labels().to_vec()),
            cur.rank(),
            cur.delivery(),
            cur.resolution(),
            r,
            cur.version(),
        );
        // The story as this write left it: the row as written, that is the editable fields `next` carries, and
        // delivery, resolution and rank as the row holds them (the UPDATE does not write delivery or resolution,
        // and keeps the rank unless `rank` names one), with the version raised by one.
        let written = self
            .ports
            .stories
            .update_story(&mut tx, &next, rank, version, c.now)
            .await?;
        self.claim_attachments(&mut tx, c, &attachments, ItemType::Story, key)
            .await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "story",
                    &key.to_string(),
                    "edited",
                    with_ref(serde_json::json!({}), set.as_deref()),
                ),
            )
            .await?;
        tx.commit().await?;
        // Never a read after the commit, which another writer can land before.
        Ok(written)
    }

    pub async fn get_story(&self, key: &Key) -> Result<Story, HandlerError> {
        Ok(self.ports.stories.get_story(key).await?)
    }

    /// The story imported from `external_ref` (a Jira delivery key such as `SCRUM-11`), if any. A plain lookup of the
    /// reference alone; the webhook's legacy branch names go through `find_story_by_branch_token`, which checks native
    /// keys first.
    pub async fn find_story_by_external_ref(
        &self,
        external_ref: &str,
    ) -> Result<Option<Key>, HandlerError> {
        Ok(self
            .ports
            .keys
            .find_by_external_ref(ItemType::Story, external_ref)
            .await?)
    }

    /// The story a key-shaped branch token of a prefix other than the instance one names (`OLD-12`, `SCRUM-11`): the
    /// native story that has it as its key first (an item issued before a `key_prefix` change keeps its key), then,
    /// only when `legacy` (the webhook's `legacy_prefixes` allowlist), the story imported from it as an `external_ref`.
    /// Epics and initiatives are never matched.
    pub async fn find_story_by_branch_token(
        &self,
        token: &str,
        legacy: bool,
    ) -> Result<Option<Key>, HandlerError> {
        // Only called for tokens of another prefix (resolve_branch returns instance keys itself); an instance-prefix
        // token must still be checked, never returned unchecked.
        if let Ok(k) = token.parse::<Key>()
            && k.prefix() == self.settings.key_prefix
        {
            return Ok(self
                .ports
                .keys
                .key_exists(ItemType::Story, &k)
                .await?
                .then_some(k));
        }
        match self
            .resolve(token, Scope::One(ItemType::Story), legacy)
            .await
        {
            Ok((_, k)) => Ok(Some(k)),
            Err(HandlerError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The story list for `f`, read in one `REPEATABLE READ READ ONLY` snapshot: stories, readiness facts, blockers,
    /// pull requests and urgency, in a number of statements that does not depend on the number of stories.
    /// Readiness is computed for every story whatever its delivery state, but `ready_only` means pickable work: ready
    /// stories that are still in todo.
    ///
    /// `text` is the caller's raw text: it is trimmed and must be 1..=200 characters, and the key it names
    /// (`key_named_by`) is derived here, so `f.text` is ignored and replaced. `StorySort::Relevance` needs text. Both
    /// are validated before anything is read, so a filter that would list nothing is still refused when invalid.
    /// `initiative` narrows `f.epics` to that initiative's epics; `f.urgent` keeps the rows whose computed urgency has
    /// a source (kb/ADR-0021 R4); `f.promised` keeps the rows whose derived promise passes `promise::Filter::matches`
    /// against the snapshot's promise clock (kb/ADR-0025 R5).
    pub async fn list_stories(
        &self,
        f: &StoryFilter,
        text: Option<&str>,
        initiative: Option<&Key>,
        ready_only: bool,
        done: DoneFilter,
        now: DateTime<Utc>,
    ) -> Result<Vec<StoryWithReadiness>, HandlerError> {
        let mut f = f.clone();
        f.text = match text.map(str::trim) {
            None => None,
            Some(t) if t.is_empty() || t.chars().count() > 200 => {
                return Err(HandlerError::Validation(
                    "story text must be 1..=200 characters".into(),
                ));
            }
            Some(t) => Some(StoryText {
                key: self.key_named_by(t),
                text: t.to_string(),
            }),
        };
        if f.sort == StorySort::Relevance && f.text.is_none() {
            return Err(HandlerError::Validation(
                "sort=relevance needs text (q)".into(),
            ));
        }
        let done_window = match done {
            DoneFilter::All => DoneWindow::All,
            // An absurd window reaches before the oldest representable date: list everything rather than panic.
            DoneFilter::Recent => chrono::Duration::try_days(self.settings.done_window_days.into())
                .and_then(|window| now.checked_sub_signed(window))
                .map_or(DoneWindow::All, DoneWindow::Since),
            DoneFilter::None => DoneWindow::None,
        };
        // `promised` keeps only unfinished stories (`Filter::matches` passes open and overdue promises), so done ones
        // are not read at all rather than read and dropped.
        let done_window = if f.promised.is_some() {
            DoneWindow::None
        } else {
            done_window
        };
        f.owner = f.owner.map(|o| reeve_protocol::normalise_email(&o));
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            if let Some(i) = initiative {
                let under = self.ports.epics.epic_keys_in(&mut tx, i).await?;
                f.epics = Some(match f.epics.take() {
                    Some(given) => given.into_iter().filter(|k| under.contains(k)).collect(),
                    None => under,
                });
            }
            let urg = self.urgency_in(&mut tx, now).await?;
            let clock = self.promise_clock_in(&mut tx, now).await?;
            self.list_stories_in(&mut tx, &f, ready_only, done_window, &urg, &clock)
                .await
        }
        .await;
        end_read(tx, out).await
    }

    /// The story list for `f` on the caller's transaction, with `urg` as every row's urgency and `clock` classifying
    /// every row's promise. `f.goal`, `f.urgent` and `f.promised` filter after the read; `f.urgent` keeps the rows
    /// `urg` shows urgent, so a default `Urgency` (a caller that computed none) yields nothing under `f.urgent` rather
    /// than an unfiltered list.
    pub(super) async fn list_stories_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        f: &StoryFilter,
        ready_only: bool,
        done: DoneWindow,
        urg: &Urgency,
        clock: &Clock,
    ) -> Result<Vec<StoryWithReadiness>, HandlerError> {
        Ok(self
            .list_story_rows_in(tx, f, ready_only, done, urg, clock)
            .await?
            .into_iter()
            .map(|(s, _)| s)
            .collect())
    }

    /// `list_stories_in`, with each row's derived promise (the domain value) beside it, so the decision queue reads the
    /// promise from the domain and never back off the wire.
    pub(super) async fn list_story_rows_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        f: &StoryFilter,
        ready_only: bool,
        done: DoneWindow,
        urg: &Urgency,
        clock: &Clock,
    ) -> Result<Vec<(StoryWithReadiness, Option<StoryPromise>)>, HandlerError> {
        let stories = self.ports.stories.list_stories(tx, f, done).await?;
        let keys: Vec<Key> = stories.iter().map(|s| s.key().clone()).collect();
        let mut inputs = self.ports.reads.readiness_inputs(tx, &keys).await?;
        for i in inputs.values_mut() {
            self.mark_configured(i);
        }
        let mut kept = Vec::new();
        let mut readiness = Vec::new();
        for s in stories {
            // Cannot be missing: the inputs are read in the snapshot that listed the story.
            let input = inputs.remove(s.key()).ok_or(HandlerError::NotFound)?;
            let r = compute_readiness(&input);
            if !ready_only || (r.ready && s.delivery() == DeliveryState::Todo) {
                kept.push(s);
                readiness.push(r);
            }
        }
        // The promise filter classifies the promise each row shows, through the domain's one rule (kb/ADR-0025 R5).
        let filter = f.promised.map(promise::Filter::from);
        let mut out: Vec<(StoryWithReadiness, Option<StoryPromise>)> = self
            .story_rows_in(tx, &kept, urg, clock)
            .await?
            .into_iter()
            .zip(readiness)
            .filter(|((_, sp), _)| {
                filter.is_none_or(|p| sp.as_ref().is_some_and(|sp| p.matches(sp)))
            })
            .map(|((story, sp), readiness)| (StoryWithReadiness { story, readiness }, sp))
            .collect();
        // Goal membership is read with the DTOs (one statement), so it filters after them; it only drops rows and never
        // changes what a kept row shows (a started story still lists under its goal).
        if let Some(g) = f.goal {
            out.retain(|(s, _)| match g {
                GoalFilter::Id(id) => s.story.goals.iter().any(|x| x.id == id),
                GoalFilter::Any => !s.story.goals.is_empty(),
                GoalFilter::None => s.story.goals.is_empty(),
            });
        }
        // Urgency is computed once per snapshot (`urgency_in`) and shown on every row; the filter keeps exactly the
        // rows shown urgent rather than restating kb/ADR-0017 R3 in SQL.
        if f.urgent {
            out.retain(|(s, _)| !s.story.urgent_sources.is_empty());
        }
        Ok(out)
    }

    pub async fn readiness(&self, key: &Key) -> Result<Readiness, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let r = self.readiness_in(&mut tx, key, None).await;
        end_read(tx, r).await
    }

    /// Readiness of one story on the caller's transaction; NotFound when it has no row. `judge_as` is the mover when
    /// the gate judges a move: an unowned story is judged as theirs (kb/ADR-0027 R6). Reads pass `None`.
    pub(crate) async fn readiness_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
        judge_as: Option<&str>,
    ) -> Result<Readiness, HandlerError> {
        let mut m = self
            .ports
            .reads
            .readiness_inputs(tx, std::slice::from_ref(key))
            .await?;
        let mut input = m.remove(key).ok_or(HandlerError::NotFound)?;
        self.mark_configured(&mut input);
        if input.owner.is_none() {
            input.owner = judge_as.map(str::to_string);
        }
        Ok(compute_readiness(&input))
    }

    /// Readiness inputs come from the repo, which does not know the settings: each decision's record is marked by
    /// whether its repository is configured.
    pub(super) fn mark_configured(&self, i: &mut crate::domain::readiness::ReadinessInput) {
        for d in i
            .own_decisions
            .iter_mut()
            .chain(i.ancestors.iter_mut().flat_map(|a| a.decisions.iter_mut()))
        {
            self.mark_repo_configured(d);
        }
    }

    /// The one rule for a fact's `repo_configured`: no record, or a record in a configured repository
    /// (`DecisionRepoNotConfigured` otherwise). Readiness and the sprint planning read both call it.
    pub(super) fn mark_repo_configured(&self, d: &mut crate::domain::readiness::DecisionFact) {
        d.repo_configured = d
            .record_repo
            .as_ref()
            .is_none_or(|r| self.settings.repos.contains(r));
    }

    /// Places a todo story before `before` (another todo story), or at the end of the todo column. One transaction at the
    /// caller's version: the whole column is locked and renumbered 0..n-1 in one statement, only the moved story's version
    /// is bumped (rank is ordering metadata, so a neighbour's open editor keeps its base), and one `reranked` entry with the
    /// story's old and new 0-based positions is written last. A placement that changes nothing writes nothing. Answers
    /// the story as this rerank left it, read on its transaction.
    pub async fn rank_story(
        &self,
        c: &Ctx,
        key: &Key,
        version: i64,
        before: Option<&Key>,
    ) -> Result<Story, HandlerError> {
        if before == Some(key) {
            return Err(HandlerError::Validation(
                "a story cannot be ranked before itself".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        let column = self.ports.stories.todo_column_for_update(&mut tx).await?;
        // A story outside the column is refused before its row is locked: a bulk urgency write that holds that row
        // and next waits on a todo row this transaction holds would otherwise deadlock with it. The unlocked read
        // keeps the answers a locked one gave (NotFound, then a stale version's Conflict).
        let Some(from) = column.iter().position(|k| k == key) else {
            tx.rollback().await?;
            let cur = self.ports.stories.get_story(key).await?;
            if cur.version() != version {
                return Err(HandlerError::Conflict {
                    current: cur.version(),
                });
            }
            return Err(HandlerError::Validation(
                "only todo stories are ranked".into(),
            ));
        };
        let cur = self
            .ports
            .stories
            .get_story_for_update(&mut tx, key)
            .await?;
        if cur.version() != version {
            tx.rollback().await?;
            return Err(HandlerError::Conflict {
                current: cur.version(),
            });
        }
        let mut order: Vec<Key> = column.iter().filter(|k| *k != key).cloned().collect();
        let at = match before {
            None => order.len(),
            Some(b) => match order.iter().position(|k| k == b) {
                Some(i) => i,
                None => {
                    tx.rollback().await?;
                    return Err(HandlerError::Validation(
                        "a story can only be ranked before another todo story".into(),
                    ));
                }
            },
        };
        order.insert(at, key.clone());
        if at == from {
            tx.rollback().await?;
            return Ok(cur);
        }
        let ranks: Vec<(Key, i32)> = order
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, i as i32))
            .collect();
        self.ports.stories.set_ranks(&mut tx, &ranks).await?;
        self.ports
            .stories
            .touch_story(&mut tx, key, version, c.now)
            .await?;
        // The story as this rerank left it, read on its own transaction before the entry, which is recorded last.
        let written = self.written_story_in(&mut tx, key).await?;
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "story",
                    &key.to_string(),
                    "reranked",
                    serde_json::json!({"from": from, "to": at}),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok(written)
    }

    pub async fn add_block(&self, c: &Ctx, story: &Key, blocker: &Key) -> Result<(), HandlerError> {
        self.add_block_reporting(c, story, blocker)
            .await
            .map(|_| ())
    }

    /// `add_block`, and whether this call added the edge (false when it was already there).
    pub(crate) async fn add_block_reporting(
        &self,
        c: &Ctx,
        story: &Key,
        blocker: &Key,
    ) -> Result<bool, HandlerError> {
        if story == blocker {
            return Err(HandlerError::Validation(
                "a story cannot block itself".into(),
            ));
        }
        self.ports.stories.get_story(story).await?;
        self.ports.stories.get_story(blocker).await?;
        let mut tx = self.pool.begin().await?;
        if !self
            .ports
            .stories
            .add_block(&mut tx, story, blocker)
            .await?
        {
            tx.rollback().await?;
            return Ok(false);
        }
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "story",
                    &story.to_string(),
                    "blocked_by",
                    serde_json::json!({"blocker": blocker}),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Removes "`blocker` blocks `story`". Both stories must exist (NotFound otherwise, as for `add_block`); an edge that does
    /// not exist is a no-op that writes nothing. Readiness is computed from facts on read (kb/ADR-0027 R1), so the next read
    /// drops the reason; no story version moves, as with `add_block`.
    pub async fn remove_block(
        &self,
        c: &Ctx,
        story: &Key,
        blocker: &Key,
    ) -> Result<(), HandlerError> {
        self.ports.stories.get_story(story).await?;
        self.ports.stories.get_story(blocker).await?;
        let mut tx = self.pool.begin().await?;
        if !self
            .ports
            .stories
            .remove_block(&mut tx, story, blocker)
            .await?
        {
            tx.rollback().await?;
            return Ok(());
        }
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    "story",
                    &story.to_string(),
                    "unblocked",
                    serde_json::json!({"blocker": blocker}),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// One story's DTO in its own read-only snapshot (the single-story routes): the row, its assembly and its urgency
    /// all read there. NotFound when no story has the key. Its item links are read on the same snapshot (kb/ADR-0031); a
    /// list read never carries them.
    pub async fn story_dto(&self, key: &Key, now: DateTime<Utc>) -> Result<StoryDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            let story = self
                .ports
                .reads
                .stories_by_keys(&mut tx, std::slice::from_ref(key))
                .await?
                .pop()
                .ok_or(HandlerError::NotFound)?;
            self.whole_story_dto_in(&mut tx, &story, &RowFacts::default(), now)
                .await
        }
        .await;
        end_read(tx, out).await
    }

    /// The answer of an edit: `story_dto` of the story as the edit wrote it. Every field the `Story` carries is
    /// `written`'s, so the title and the version are this write's whatever commits afterwards; what it does not carry
    /// (the urgent mark and the promise, on the story's row or its epic's but in no aggregate, and what other tables
    /// hold: blockers, pull requests, goals, urgency, item links, web links) is read here, after the commit, in one
    /// read-only snapshot. Those fields can therefore be a moment newer than the written story: after a concurrent move
    /// to another epic, goals or the promise may be reached through that other epic (urgency may not: it is worked out
    /// with the written story's own epic and done flag). No rule depends on the pairing; the version is the write's, so a write based on this answer conflicts.
    pub async fn story_dto_as_written(
        &self,
        written: &Story,
        now: DateTime<Utc>,
    ) -> Result<StoryDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = self
            .whole_story_dto_in(&mut tx, written, &RowFacts::default(), now)
            .await;
        end_read(tx, out).await
    }

    /// `story_dto_as_written` for a write that also read the story's row on its own transaction (`Written`): the
    /// urgent mark, the promise and `done_at` it read are the answer's for this story, in place of the read after
    /// the commit, and the urgency and the promise are worked out from them. What the story's epic carries (its
    /// promise, its mark) is still read after the commit.
    pub async fn story_dto_written(
        &self,
        written: &Written<Story>,
        now: DateTime<Utc>,
    ) -> Result<StoryDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = self
            .whole_story_dto_in(&mut tx, &written.item, &written.row, now)
            .await;
        end_read(tx, out).await
    }

    /// One story as a read of one item answers it: `story_dtos_in` for `story`, with its item links and web links
    /// (kb/ADR-0031: a read of one item is whole), all on the caller's snapshot. `story` is the row the caller read
    /// there (`story_dto`) or the story a write wrote (`story_dto_as_written`, `story_dto_written`); what `row`
    /// holds is used for this story in place of what is read here.
    async fn whole_story_dto_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        story: &Story,
        row: &RowFacts,
        now: DateTime<Utc>,
    ) -> Result<StoryDto, HandlerError> {
        // Always this story as given: its delivery and epic are the answer's, even where its mark is read here.
        let own = OwnMark {
            item: ItemType::Story,
            key: story.key(),
            parent: story.epic().cloned(),
            done: story.delivery() == DeliveryState::Done,
            mark: row.mark.clone(),
        };
        let urg = self.urgency_with_in(tx, now, Some(own)).await?;
        let clock = self.promise_clock_in(tx, now).await?;
        let mut dto = self
            .story_dtos_in(tx, std::slice::from_ref(story), &urg, &clock)
            .await?
            .pop()
            // Never NotFound: `story_dtos_in` answers one DTO per story passed in, and one was passed. This
            // also holds for the written story, which is not read from the store.
            .ok_or(HandlerError::NotFound)?;
        if row.promise.is_some() || row.done_at.is_some() {
            // The promise again, judged with the story's own promise and `done_at` as the write left them; the
            // epic's promise is the one read here.
            let mut facts = self
                .ports
                .reads
                .promise_facts_in(tx, std::slice::from_ref(story.key()), &[])
                .await?;
            let mut read = facts.stories.remove(story.key()).unwrap_or_default();
            if let Some(own) = &row.promise {
                read.own = own.clone();
            }
            if let Some(done_at) = row.done_at {
                read.done_at = done_at;
            }
            let facts = StoryFacts {
                delivery: story.delivery(),
                resolution: story.resolution(),
                done_at: read.done_at,
                own: read.own.as_ref(),
                epic: read.epic.as_ref().map(|(k, p)| (k, p)),
            };
            dto.promise = story_promise_field(story_promise(&facts, &clock).as_ref());
        }
        dto.links = Some(self.item_link_dtos_in(tx, story.key()).await?);
        dto.web_links = Some(self.web_link_dtos_in(tx, story.key()).await?);
        Ok(dto)
    }

    /// The one place a `StoryDto` is built: blockers, pull requests and the active sprint's goals for all the stories in
    /// one statement each, on the caller's transaction, in the order of `stories`, with the urgency and the promise clock
    /// the caller read on that same transaction. Each promise is derived through `story_promise` (kb/ADR-0025 R3-R5).
    /// Callers pass distinct stories: a repeated story gets its blockers, pull requests and goals only on its first
    /// occurrence; its promise, derived from facts that are only read, is on every occurrence.
    pub async fn story_dtos_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Story],
        urg: &Urgency,
        clock: &Clock,
    ) -> Result<Vec<StoryDto>, HandlerError> {
        Ok(self
            .story_rows_in(tx, stories, urg, clock)
            .await?
            .into_iter()
            .map(|(dto, _)| dto)
            .collect())
    }

    /// `story_dtos_in`, with each story's derived promise beside its DTO, so a filter and the decision queue classify
    /// through the domain (`promise::Filter::matches`, `PromiseWindow::of`) and never re-read the wire enums.
    async fn story_rows_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Story],
        urg: &Urgency,
        clock: &Clock,
    ) -> Result<Vec<(StoryDto, Option<StoryPromise>)>, HandlerError> {
        if stories.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<Key> = stories.iter().map(|s| s.key().clone()).collect();
        let mut blockers = self.ports.reads.blockers_of_many(tx, &keys).await?;
        let mut prs = self.ports.reads.pull_requests_for_many(tx, &keys).await?;
        let mut goals = self.ports.reads.active_goals_of_stories(tx, &keys).await?;
        let promises = self.ports.reads.promise_facts_in(tx, &keys, &[]).await?;
        // `promise_facts_in` answers every listed story that has a row, promised or not; a story read in this snapshot
        // always has one, so the empty row is only a guard.
        let no_row = StoryPromiseRow::default();
        Ok(stories
            .iter()
            .map(|s| {
                let mut dto = StoryDto::from(s);
                dto.blocked_by = blockers.remove(s.key()).unwrap_or_default();
                dto.prs = prs
                    .remove(s.key())
                    .unwrap_or_default()
                    .iter()
                    .map(Into::into)
                    .collect();
                dto.goals = goals
                    .remove(s.key())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(id, outcome, via)| GoalRefDto { id, outcome, via })
                    .collect();
                (dto.urgent_mark, dto.urgent_sources) = urgent_fields(urg, s.key());
                let row = promises.stories.get(s.key()).unwrap_or(&no_row);
                let facts = StoryFacts {
                    delivery: s.delivery(),
                    resolution: s.resolution(),
                    done_at: row.done_at,
                    own: row.own.as_ref(),
                    epic: row.epic.as_ref().map(|(k, p)| (k, p)),
                };
                let sp = story_promise(&facts, clock);
                dto.promise = story_promise_field(sp.as_ref());
                (dto, sp)
            })
            .collect())
    }

    /// The story, its ancestors, open decisions, blockers, comments, attachments, readiness and the active sprint's goals
    /// it serves, all from one `REPEATABLE READ READ ONLY` snapshot, in a number of statements that does not depend on the number
    /// of blockers or goals. The story's item links are read on the same snapshot (kb/ADR-0031); a list read never
    /// carries them.
    pub async fn story_context(
        &self,
        key: &Key,
        now: DateTime<Utc>,
    ) -> Result<StoryContextDto, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = async {
            let urg = self.urgency_in(&mut tx, now).await?;
            let clock = self.promise_clock_in(&mut tx, now).await?;
            self.story_context_in(&mut tx, key, &urg, &clock).await
        }
        .await;
        end_read(tx, out).await
    }

    pub(super) async fn story_context_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
        urg: &Urgency,
        clock: &Clock,
    ) -> Result<StoryContextDto, HandlerError> {
        let s = self
            .ports
            .reads
            .stories_by_keys(tx, std::slice::from_ref(key))
            .await?
            .pop()
            .ok_or(HandlerError::NotFound)?;
        let epic = match s.epic() {
            Some(k) => Some(self.ports.epics.get_epic_in(tx, k).await?),
            None => None,
        };
        let initiative = match epic.as_ref().and_then(|e| e.initiative()) {
            Some(k) => Some(self.initiative_dto_in(tx, k, urg).await?),
            None => None,
        };
        let mut required_decisions = Vec::new();
        if let Some(i) = &initiative {
            required_decisions.extend(
                self.ports
                    .decisions
                    .list_decisions_on_in(tx, &i.key)
                    .await?,
            );
        }
        if let Some(e) = &epic {
            required_decisions.extend(
                self.ports
                    .decisions
                    .list_decisions_on_in(tx, e.key())
                    .await?,
            );
        }
        required_decisions.extend(self.ports.decisions.list_decisions_on_in(tx, key).await?);
        // A closed decision no longer gates anything; it stays out of the bundle so an agent never reads it as pending.
        required_decisions.retain(|d| d.closed().is_none());
        // Blockers in three statements whatever their number: the edges (in key-number order), the blocker rows (in
        // that order), and one assembly for the story and its blockers together.
        let blocker_keys = self
            .ports
            .reads
            .blockers_of_many(tx, std::slice::from_ref(key))
            .await?
            .remove(key)
            .unwrap_or_default();
        let mut stories = vec![s];
        stories.extend(self.ports.reads.stories_by_keys(tx, &blocker_keys).await?);
        let mut dtos = self
            .story_dtos_in(tx, &stories, urg, clock)
            .await?
            .into_iter();
        let epic_promise = match &epic {
            Some(e) => self
                .ports
                .reads
                .promise_facts_in(tx, &[], std::slice::from_ref(e.key()))
                .await?
                .epics
                .remove(e.key()),
            None => None,
        };
        let mut story = dtos.next().ok_or(HandlerError::NotFound)?;
        // Only the context's own story carries its item links; the blockers, the epic and the initiative come
        // along as they are listed.
        story.links = Some(self.item_link_dtos_in(tx, key).await?);
        story.web_links = Some(self.web_link_dtos_in(tx, key).await?);
        let blockers = dtos.collect();
        let goals = self.goals_context_in(tx, &story.goals).await?;
        let attachments = self
            .ports
            .attachments
            .list_context_attachments_in(
                tx,
                key,
                epic.as_ref().map(|e| e.key()),
                initiative.as_ref().map(|i| &i.key),
            )
            .await?;
        Ok(StoryContextDto {
            story,
            epic: epic
                .as_ref()
                .map(|e| epic_dto_of(e, urg, epic_promise.as_ref(), clock)),
            initiative,
            required_decisions: required_decisions
                .iter()
                .map(reeve_protocol::RequiredDecisionDto::from)
                .collect(),
            blockers,
            comments: self
                .ports
                .comments
                .list_comments_for_story_in(tx, key)
                .await?,
            readiness: self.readiness_in(tx, key, None).await?,
            goals,
            attachments: attachments.iter().map(super::dto::attachment_dto).collect(),
        })
    }

    /// The goals a story serves, in full, with the active sprint's dates: three statements whatever their number (the
    /// goals, their links, the active sprint), none when the story serves no goal.
    async fn goals_context_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        refs: &[GoalRefDto],
    ) -> Result<Vec<GoalContextDto>, HandlerError> {
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = refs.iter().map(|r| r.id).collect();
        let goals = self.ports.sprints.goals_by_ids_in(tx, &ids).await?;
        let links = self.ports.sprints.links_of_in(tx, &ids).await?;
        // The refs name the active sprint's goals, read in this snapshot, so it exists.
        let sprint = self
            .ports
            .sprints
            .sprint_in_state(tx, reeve_protocol::SprintState::Active)
            .await?
            .ok_or(HandlerError::NotFound)?;
        refs.iter()
            .map(|r| {
                let g = goals
                    .iter()
                    .find(|g| g.id == r.id)
                    .ok_or(HandlerError::NotFound)?;
                Ok(GoalContextDto {
                    goal: super::dto::goal_dto(g, &links),
                    starts_on: sprint.starts_on,
                    ends_on: sprint.ends_on,
                    via: r.via,
                })
            })
            .collect()
    }
}
