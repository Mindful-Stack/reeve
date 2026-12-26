//! Promises (kb/ADR-0025) in the handlers: setting, changing and clearing one (R2), and the per-snapshot clock every
//! promise classification reads.
use super::*;
use crate::domain::promise::{Clock, PromiseError, PromiseItem, Request, change};
use reeve_protocol::{PromiseMark, SetPromise};

/// A domain refusal as the person reads it; `PromiseError` owns the wording.
fn refused(e: PromiseError) -> HandlerError {
    HandlerError::Validation(e.to_string())
}

/// R1: an initiative is never promised. No route reaches here with one; a direct caller gets a refusal before the
/// port is touched.
fn promisable(item: ItemType) -> Result<PromiseItem, HandlerError> {
    PromiseItem::of(item)
        .ok_or_else(|| HandlerError::Validation("an initiative cannot be promised".into()))
}

/// The `from` value of the two entries a conversion writes.
const URGENT_MARK: &str = "urgent_mark";

impl Handlers {
    /// Today (the UTC date of `now`) and the active and draft sprints' planned ends, read once on the caller's snapshot
    /// in one statement and assembled by `Clock::at`. Every story and epic assembler classifies promises against this
    /// one value, beside `urgency_in`.
    pub async fn promise_clock_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        now: DateTime<Utc>,
    ) -> Result<Clock, HandlerError> {
        let open = self.ports.sprints.active_and_draft_in(tx).await?;
        Ok(Clock::at(now, &open))
    }

    /// Sets, changes or replaces the promise on a story or an epic (kb/ADR-0025 R2). Interactive only; takes and
    /// changes no version; logged as `promised` with the promise it replaced. An unchanged date and recipient writes and
    /// logs nothing (`change` returns None). Answers the item as it was when the promise was written, read on the
    /// write's transaction under its row lock (`WrittenItem`).
    pub async fn set_promise(
        &self,
        c: &Ctx,
        item: ItemType,
        key: &Key,
        body: SetPromise,
    ) -> Result<WrittenItem, HandlerError> {
        interactive(c)?;
        let mut tx = self.pool.begin().await?;
        self.set_promise_in(&mut tx, c, item, key, body).await?;
        let written = self.written_in(&mut tx, item, key).await?;
        tx.commit().await?;
        Ok(written)
    }

    /// Turns the urgent mark on a story or an epic into a promise (kb/ADR-0024 R4) in one transaction: the promise is
    /// set as `set_promise` sets it (logged `promised` only when it changes), then the mark is cleared (logged
    /// `urgent_cleared`), both entries with `"from": "urgent_mark"`. The row lock taken first holds the item until
    /// commit, and the mark it reads in the same statement is the one the clear removes, so a concurrent clear or
    /// renewal cannot slip in between. An item without a mark is refused and nothing is saved. With `mark_at`, only
    /// the mark with that `at` is converted: any other mark, or none, is refused and nothing is saved. Both writes
    /// land before the first entry, so the activity lock is taken last and a refusal never takes it (architecture.md:
    /// the entry is recorded last). Interactive only; takes and changes no version (kb/ADR-0024 R7).
    pub async fn promise_mark(&self, c: &Ctx, body: PromiseMark) -> Result<(), HandlerError> {
        interactive(c)?;
        match (&body.on, &body.shortcut) {
            (None, None) => {
                return Err(HandlerError::Validation(
                    "give a date or a sprint shortcut".into(),
                ));
            }
            (Some(_), Some(_)) => return Err(refused(PromiseError::Both)),
            _ => {}
        }
        let (item, key, shown) = (body.item.item, body.item.key, body.mark_at);
        let set = SetPromise {
            on: body.on,
            shortcut: body.shortcut,
            to: body.to,
        };
        let mut tx = self.pool.begin().await?;
        let (target, which) = self.lock_promise_target(&mut tx, item, &key).await?;
        // The row is locked now: the mark read with it is the one the clear below removes. A caller that names the
        // mark it showed converts only that one; a mark renewed, replaced or cleared meanwhile refuses the whole
        // action. Dropping `tx` on a refusal rolls back anything written.
        let marked_at = target.urgent_at;
        let promised = self
            .write_promise_locked(
                &mut tx,
                c,
                item,
                key.clone(),
                which,
                target,
                set,
                Some(URGENT_MARK),
            )
            .await?;
        if shown.is_some() && marked_at != shown {
            return Err(HandlerError::Validation(format!(
                "the urgent mark on {key} changed; nothing was saved"
            )));
        }
        if marked_at.is_none()
            || !self
                .ports
                .urgency
                .clear_urgent_mark(&mut tx, item, &key)
                .await?
        {
            return Err(HandlerError::Validation(format!(
                "{key} has no urgent mark"
            )));
        }
        if let Some(rec) = promised {
            self.activity.record(&mut tx, rec).await?;
        }
        self.record_cleared(&mut tx, c, item, &key, Some(URGENT_MARK))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Inside the caller's transaction: lock the row, apply the rules, write, and record the entry last. `previous` is
    /// the promise read under the row lock. An unchanged date and recipient writes and logs nothing.
    pub(super) async fn set_promise_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: &Key,
        body: SetPromise,
    ) -> Result<(), HandlerError> {
        let (target, which) = self.lock_promise_target(tx, item, key).await?;
        if let Some(rec) = self
            .write_promise_locked(tx, c, item, key.clone(), which, target, body, None)
            .await?
        {
            self.activity.record(tx, rec).await?;
        }
        Ok(())
    }

    /// Locks the item's row and reads what a promise write needs (kb/ADR-0025 R1: never an initiative). Interactive
    /// only.
    async fn lock_promise_target(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        item: ItemType,
        key: &Key,
    ) -> Result<(PromiseTarget, PromiseItem), HandlerError> {
        let which = promisable(item)?;
        let target = self
            .ports
            .promises
            .lock_for_promise(tx, which, key)
            .await?
            .ok_or(HandlerError::NotFound)?;
        Ok((target, which))
    }

    /// With the row locked (`target` read under that lock): apply the rules and write, and answer the `promised` entry
    /// for the caller to record once its writes are done; None when nothing changes (no write, no entry). `from` names
    /// the action the promise came from (`urgent_mark`) and is added to the payload.
    #[allow(clippy::too_many_arguments)]
    async fn write_promise_locked(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: Key,
        which: PromiseItem,
        target: PromiseTarget,
        body: SetPromise,
        from: Option<&str>,
    ) -> Result<Option<ActivityRecord>, HandlerError> {
        interactive(c)?;
        // `change` judges dates by the clock's today and stamps `at`: both come from `c.now` (its contract).
        let clock = self.promise_clock_in(tx, c.now).await?;
        let req = Request::from(body);
        let Some(p) = change(
            &key,
            target.item,
            target.promise.as_ref(),
            req,
            &c.actor,
            c.now,
            &clock,
        )
        .map_err(refused)?
        else {
            // Nothing changes (a retry or a double submit): no write, no entry, and the promise keeps its `by`.
            return Ok(None);
        };
        if !self.ports.promises.set_promise(tx, which, &key, &p).await? {
            return Err(HandlerError::NotFound);
        }
        let name = item_name(item);
        let previous = target
            .promise
            .as_ref()
            .map(|q| serde_json::json!({"on": q.on(), "to": q.to()}));
        let mut payload = serde_json::json!({"item_type": name, "on": p.on(), "to": p.to(), "previous": previous});
        if let Some(f) = from {
            payload["from"] = f.into();
        }
        Ok(Some(self.rec(
            c,
            name,
            &key.to_string(),
            "promised",
            payload,
        )))
    }

    /// Clears the promise on a story or an epic (R2), logged as `promise_cleared`. Interactive only; allowed on a done
    /// story (R2 refuses only setting). Answers whether it cleared one: false, with no entry, when the item had no
    /// promise of its own (a story may still inherit its epic's); NotFound when no item of that type has the key.
    pub async fn clear_promise(
        &self,
        c: &Ctx,
        item: ItemType,
        key: &Key,
    ) -> Result<bool, HandlerError> {
        self.clear_promise_reporting(c, item, key)
            .await
            .map(|(cleared, _)| cleared)
    }

    /// `clear_promise`, and the item as it was when the promise was cleared, read on the write's transaction under
    /// its row lock (`WrittenItem`).
    pub async fn clear_promise_reporting(
        &self,
        c: &Ctx,
        item: ItemType,
        key: &Key,
    ) -> Result<(bool, WrittenItem), HandlerError> {
        interactive(c)?;
        let mut tx = self.pool.begin().await?;
        let cleared = self.clear_promise_in(&mut tx, c, item, key).await?;
        let written = self.written_in(&mut tx, item, key).await?;
        tx.commit().await?;
        Ok((cleared, written))
    }

    /// Inside the caller's transaction: lock the row, clear, and record the entry last, with the promise read under the
    /// lock as `previous`. Whether it cleared is decided under the row lock. GRA-632 composes it with an urgent mark's
    /// actions.
    pub(super) async fn clear_promise_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        c: &Ctx,
        item: ItemType,
        key: &Key,
    ) -> Result<bool, HandlerError> {
        interactive(c)?;
        let which = promisable(item)?;
        let target = self
            .ports
            .promises
            .lock_for_promise(tx, which, key)
            .await?
            .ok_or(HandlerError::NotFound)?;
        let Some(prev) = target.promise else {
            return Ok(false);
        };
        self.ports.promises.clear_promise(tx, which, key).await?;
        let name = item_name(item);
        self.activity
            .record(
                tx,
                self.rec(
                    c,
                    name,
                    &key.to_string(),
                    "promise_cleared",
                    serde_json::json!({"item_type": name, "previous": {"on": prev.on(), "to": prev.to()}}),
                ),
            )
            .await?;
        Ok(true)
    }
}
