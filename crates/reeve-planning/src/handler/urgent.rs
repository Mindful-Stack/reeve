//! Urgent marks (kb/ADR-0024): marking, renewing, clearing, the war room, and the urgency every DTO assembler reads.
use super::*;
use crate::domain::items::{Epic, Initiative, Story};
use crate::domain::urgency::{Lineage, MarkFact, MarkState, Urgency, UrgentMark, urgency};
use std::collections::HashMap;

const MAX_REASON: usize = 200;
const MAX_BULK: usize = 100;

/// The initiative a war room row belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct WarRoomInitiative {
    pub key: Key,
    pub title: String,
    pub horizon: String,
}

/// One row of the war room strip.
#[derive(Debug, Clone, PartialEq)]
pub struct WarRoomEntry {
    pub item: ItemType,
    pub key: Key,
    pub title: String,
    /// The marked item's initiative (itself for an initiative): key, title, horizon.
    pub initiative: Option<WarRoomInitiative>,
    pub state: MarkState,
}

fn clean_reason(r: Option<String>) -> Result<Option<String>, HandlerError> {
    let r = r.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if r.as_ref().is_some_and(|s| s.chars().count() > MAX_REASON) {
        return Err(HandlerError::Validation(format!(
            "reason must be at most {MAX_REASON} characters"
        )));
    }
    Ok(r)
}

/// One item as the answer gives it, for `urgency_with_in`: `parent` and `done` are what the answer says (a story's
/// epic and whether it is done, an epic's initiative), and `mark` its own urgent mark as a write left it.
pub(crate) struct OwnMark<'a> {
    pub(crate) item: ItemType,
    pub(crate) key: &'a Key,
    pub(crate) parent: Option<Key>,
    pub(crate) done: bool,
    /// `None`: no write read the mark, so the stored one is kept, with this item's `parent` and `done`.
    pub(crate) mark: Option<Option<UrgentMark>>,
}

impl Handlers {
    /// The urgency of every item, from the caller's snapshot: three statements when a mark on an unfinished item
    /// reaches an epic or initiative, one otherwise. Every DTO assembler reads it once per snapshot, on the transaction
    /// that reads its rows, and passes it down; the export computes it on its own transaction.
    pub async fn urgency_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        now: DateTime<Utc>,
    ) -> Result<Urgency, HandlerError> {
        self.urgency_with_in(tx, now, None).await
    }

    /// `urgency_in`, with one item as `own` gives it in place of what is read here: its own mark (the mark as a write
    /// left it, `Written`'s) when given, and for a story its epic and whether it is done, so the urgency the answer
    /// carries agrees with the delivery it carries (kb/ADR-0024 R5) whatever another writer did since.
    pub(crate) async fn urgency_with_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        now: DateTime<Utc>,
        own: Option<OwnMark<'_>>,
    ) -> Result<Urgency, HandlerError> {
        let mut marks = self.ports.urgency.urgent_marks_in(tx).await?;
        if let Some(o) = &own {
            let is_own = |m: &MarkFact| m.item == o.item && &m.key == o.key;
            match &o.mark {
                Some(written) => {
                    marks.retain(|m| !is_own(m));
                    if let Some(mark) = written {
                        marks.push(MarkFact {
                            item: o.item,
                            key: o.key.clone(),
                            mark: mark.clone(),
                            parent: o.parent.clone(),
                            done: o.done,
                        });
                    }
                }
                None => {
                    for m in marks.iter_mut().filter(|m| is_own(m)) {
                        m.parent = o.parent.clone();
                        m.done = o.done;
                    }
                }
            }
        }
        let mut epics = Vec::new();
        let mut initiatives = Vec::new();
        for m in &marks {
            // A mark on a done story makes nothing urgent, so its lineage is not needed; a stale mark spreads as a
            // fresh one does (kb/ADR-0024 R3, R5), so its lineage is read.
            if m.done {
                continue;
            }
            match m.item {
                ItemType::Initiative => initiatives.push(m.key.clone()),
                ItemType::Epic => epics.push(m.key.clone()),
                ItemType::Story => epics.extend(m.parent.clone()),
            }
        }
        let mut lineage = self
            .ports
            .reads
            .urgency_lineage_in(tx, &epics, &initiatives)
            .await?;
        // A story as `own` gives it: under its epic, done or not, so a mark above it reaches it as the answer says.
        if let Some(o) = own.filter(|o| o.item == ItemType::Story) {
            lineage.stories.retain(|(s, _, _)| s != o.key);
            if let Some(e) = o.parent {
                lineage.stories.push((o.key.clone(), e, o.done));
            }
        }
        Ok(urgency(
            &marks,
            &lineage,
            now,
            self.settings.sprint_length_days,
        ))
    }

    /// Marks one item, replacing any mark it had (its age restarts); the reason is optional. Interactive only
    /// (kb/ADR-0024 R2, R6). Answers the item as it was when marked, read on the write's transaction under the row
    /// lock its update took (`WrittenItem`).
    pub async fn mark_urgent(
        &self,
        c: &Ctx,
        item: ItemType,
        key: &Key,
        reason: Option<String>,
    ) -> Result<WrittenItem, HandlerError> {
        interactive(c)?;
        let reason = clean_reason(reason)?;
        let mut tx = self.pool.begin().await?;
        let written = self.mark_in(&mut tx, c, item, key, reason).await?;
        tx.commit().await?;
        Ok(written)
    }

    async fn mark_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: &Key,
        reason: Option<String>,
    ) -> Result<WrittenItem, HandlerError> {
        let mark = UrgentMark {
            at: c.now,
            by: c.actor.clone(),
            reason: reason.clone(),
        };
        if !self
            .ports
            .urgency
            .set_urgent_mark(tx, item, key, &mark)
            .await?
        {
            return Err(HandlerError::NotFound);
        }
        // The item as marked, read before the entry, which is recorded last.
        let written = self.written_in(tx, item, key).await?;
        self.record_marked(tx, c, item, key, "urgent_marked", &reason)
            .await?;
        Ok(written)
    }

    async fn record_marked(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: &Key,
        action: &'static str,
        reason: &Option<String>,
    ) -> Result<(), HandlerError> {
        let name = item_name(item);
        self.activity
            .record(
                tx,
                self.rec(
                    c,
                    name,
                    &key.to_string(),
                    action,
                    serde_json::json!({"item_type": name, "reason": reason}),
                ),
            )
            .await?;
        Ok(())
    }

    /// Clears one item's mark; no entry when it carried none. NotFound when no item of that type has the key.
    /// Answers the item as it was when cleared, read on the write's transaction under the row lock the clear took,
    /// whether or not there was a mark (`WrittenItem`).
    pub async fn clear_urgent(
        &self,
        c: &Ctx,
        item: ItemType,
        key: &Key,
    ) -> Result<WrittenItem, HandlerError> {
        interactive(c)?;
        if !self.ports.keys.key_exists(item, key).await? {
            return Err(HandlerError::NotFound);
        }
        let mut tx = self.pool.begin().await?;
        let written = self.clear_in(&mut tx, c, item, key).await?;
        tx.commit().await?;
        Ok(written)
    }

    /// Clears one item's mark inside the caller's transaction and answers the item as it then is (read before the
    /// entry, which is recorded last); no entry when it carried none. The clear locks the row even when there is no
    /// mark to clear, so the answer is read under that lock and no concurrent mark or edit shows in it.
    async fn clear_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: &Key,
    ) -> Result<WrittenItem, HandlerError> {
        let cleared = self.ports.urgency.clear_urgent_mark(tx, item, key).await?;
        let written = self.written_in(tx, item, key).await?;
        if cleared {
            self.record_cleared(tx, c, item, key, None).await?;
        }
        Ok(written)
    }

    /// Records `urgent_cleared` for a mark already cleared. `from` names the action that cleared it (`urgent_mark`
    /// when a promise replaced it) and is added to the payload.
    pub(super) async fn record_cleared(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: &Key,
        from: Option<&str>,
    ) -> Result<(), HandlerError> {
        let name = item_name(item);
        let mut payload = serde_json::json!({"item_type": name});
        if let Some(f) = from {
            payload["from"] = f.into();
        }
        self.activity
            .record(
                tx,
                self.rec(c, name, &key.to_string(), "urgent_cleared", payload),
            )
            .await?;
        Ok(())
    }

    /// Every stored mark: fresh marks, then stale ones, then marks on done stories, each group oldest first, from one
    /// read-only snapshot.
    pub async fn war_room(&self, now: DateTime<Utc>) -> Result<Vec<WarRoomEntry>, HandlerError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let out = self.war_room_in(&mut tx, now).await;
        end_read(tx, out).await
    }

    async fn war_room_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        now: DateTime<Utc>,
    ) -> Result<Vec<WarRoomEntry>, HandlerError> {
        // The strip needs only the marks themselves, not who inherits them, so no lineage is read.
        let marks = self.ports.urgency.urgent_marks_in(tx).await?;
        let urg = urgency(
            &marks,
            &Lineage::default(),
            now,
            self.settings.sprint_length_days,
        );
        if urg.marks().next().is_none() {
            return Ok(Vec::new());
        }
        // Whole-table reads of initiatives and epics: an instance holds tens of them, and this keeps the strip to a
        // fixed number of statements whatever the number of marks.
        let initiatives: HashMap<Key, Initiative> = self
            .ports
            .reads
            .initiatives_in(tx)
            .await?
            .into_iter()
            .map(|i| (i.key().clone(), i))
            .collect();
        let epics: HashMap<Key, Epic> = self
            .ports
            .reads
            .epics_in(tx)
            .await?
            .into_iter()
            .map(|e| (e.key().clone(), e))
            .collect();
        let story_keys: Vec<Key> = urg
            .marks()
            .filter(|(_, m)| m.item == ItemType::Story)
            .map(|(k, _)| k.clone())
            .collect();
        let stories: HashMap<Key, Story> = self
            .ports
            .reads
            .stories_by_keys(tx, &story_keys)
            .await?
            .into_iter()
            .map(|s| (s.key().clone(), s))
            .collect();
        let initiative = |k: Option<&Key>| {
            k.and_then(|k| initiatives.get(k))
                .map(|i| WarRoomInitiative {
                    key: i.key().clone(),
                    title: i.title().to_string(),
                    horizon: i.horizon().to_string(),
                })
        };
        let mut out: Vec<WarRoomEntry> = urg
            .marks()
            // The marks and these rows come from one snapshot, so a miss below is unreachable.
            .filter_map(|(k, m)| {
                let (title, init) = match m.item {
                    ItemType::Initiative => {
                        let i = initiatives.get(k)?;
                        (i.title().to_string(), initiative(Some(k)))
                    }
                    ItemType::Epic => {
                        let e = epics.get(k)?;
                        (e.title().to_string(), initiative(e.initiative()))
                    }
                    ItemType::Story => {
                        let s = stories.get(k)?;
                        let i = s
                            .epic()
                            .and_then(|e| epics.get(e))
                            .and_then(|e| e.initiative());
                        (s.title().to_string(), initiative(i))
                    }
                };
                Some(WarRoomEntry {
                    item: m.item,
                    key: k.clone(),
                    title,
                    initiative: init,
                    state: m.clone(),
                })
            })
            .collect();
        // Fresh, then stale, then done stories' (kb/ADR-0024 R4: the stale ones are the question the war room asks).
        out.sort_by_key(|e| {
            let group = if e.state.done {
                2
            } else if e.state.stale {
                1
            } else {
                0
            };
            (group, e.state.mark.at, e.key.number())
        });
        Ok(out)
    }

    /// Clears exactly the listed marks in one transaction (the rows the caller saw). An item of the wrong type or an
    /// unknown key fails the whole request. Every row is written before the first entry is recorded, so the activity
    /// lock is never held while a row lock is awaited (`bulk_begin` orders the rows).
    pub async fn war_room_clear(
        &self,
        c: &Ctx,
        items: &[(ItemType, Key)],
    ) -> Result<(), HandlerError> {
        interactive(c)?;
        let (mut tx, items) = self.bulk_begin(items).await?;
        let mut cleared = Vec::new();
        for (t, k) in &items {
            if self.ports.urgency.clear_urgent_mark(&mut tx, *t, k).await? {
                cleared.push((*t, k));
            }
        }
        for (t, k) in cleared {
            self.record_cleared(&mut tx, c, t, k, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Renews exactly the listed items (logged `urgent_renewed`), each keeping the reason its row holds when the
    /// renewal writes (never one read earlier, so a reason set meanwhile survives); an item without a mark is skipped.
    /// Every row is written before the first entry is recorded, as `war_room_clear` does.
    pub async fn war_room_renew(
        &self,
        c: &Ctx,
        items: &[(ItemType, Key)],
    ) -> Result<(), HandlerError> {
        interactive(c)?;
        let (mut tx, items) = self.bulk_begin(items).await?;
        let mut renewed = Vec::new();
        for (t, k) in &items {
            // Only a row still marked: a clear that committed meanwhile is not undone.
            if let Some(reason) = self
                .ports
                .urgency
                .renew_urgent_mark(&mut tx, *t, k, c.now, &c.actor)
                .await?
            {
                renewed.push((*t, k, reason));
            }
        }
        for (t, k, reason) in renewed {
            self.record_marked(&mut tx, c, t, k, "urgent_renewed", &reason)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn bulk_begin(
        &self,
        items: &[(ItemType, Key)],
    ) -> Result<(Transaction<'static, Postgres>, Vec<(ItemType, Key)>), HandlerError> {
        if items.len() > MAX_BULK {
            return Err(HandlerError::Validation(format!(
                "at most {MAX_BULK} items"
            )));
        }
        // A repeated item is one item: it writes one entry.
        let mut seen = std::collections::HashSet::new();
        let mut items: Vec<(ItemType, Key)> = items
            .iter()
            .filter(|(t, k)| seen.insert((item_name(*t), k.clone())))
            .cloned()
            .collect();
        // One order for every bulk write's row locks, so two of them over the same rows cannot deadlock.
        items.sort_by_cached_key(|(t, k)| (item_name(*t), k.to_string()));
        let mut tx = self.pool.begin().await?;
        let keys: Vec<Key> = items.iter().map(|(_, k)| k.clone()).collect();
        let types = self.ports.keys.item_types_in(&mut tx, &keys).await?;
        if let Some((t, k)) = items.iter().find(|(t, k)| types.get(k) != Some(t)) {
            return Err(HandlerError::Validation(format!(
                "{k} is not a {}",
                item_name(*t)
            )));
        }
        Ok((tx, items))
    }
}
