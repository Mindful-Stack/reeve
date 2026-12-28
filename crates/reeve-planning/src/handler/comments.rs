use super::*;
use crate::{
    Answerer, ChangeOutcome, ChangeRefused, Changer, CommentChange, CommentTarget, Conversation,
    NewComment, check_answer, check_body, check_change,
};
use reeve_protocol::Via;
use reeve_protocol::{CommentDto, Key};

impl Handlers {
    /// `idem` is the caller's idempotency key: a repeat returns the first comment's id and writes nothing.
    /// This and the other `comment_*` wrappers are kept for tests and old call sites; production goes through
    /// `comment_on`.
    pub async fn comment_story(
        &self,
        c: &Ctx,
        story: &Key,
        body: &str,
        idem: Option<&str>,
    ) -> Result<i64, HandlerError> {
        self.comment_story_attaching(c, story, body, idem, &[])
            .await
            .map(|(id, _)| id)
    }

    /// `comment_story` claiming `attachments` for the story (see `comment_on`).
    pub async fn comment_story_attaching(
        &self,
        c: &Ctx,
        story: &Key,
        body: &str,
        idem: Option<&str>,
        attachments: &[Uuid],
    ) -> Result<(i64, bool), HandlerError> {
        self.comment_on(
            c,
            &CommentTarget::Item(ItemType::Story, story.clone()),
            body,
            idem,
            &Conversation::default(),
            attachments,
        )
        .await
    }

    pub async fn comment_decision(
        &self,
        c: &Ctx,
        decision: i64,
        body: &str,
        idem: Option<&str>,
    ) -> Result<i64, HandlerError> {
        self.comment_decision_attaching(c, decision, body, idem, &[])
            .await
            .map(|(id, _)| id)
    }

    /// `comment_decision`, refusing any attachment: a required decision holds no images (kb/ADR-0004).
    pub async fn comment_decision_attaching(
        &self,
        c: &Ctx,
        decision: i64,
        body: &str,
        idem: Option<&str>,
        attachments: &[Uuid],
    ) -> Result<(i64, bool), HandlerError> {
        self.comment_on(
            c,
            &CommentTarget::Decision(decision),
            body,
            idem,
            &Conversation::default(),
            attachments,
        )
        .await
    }

    /// A comment on any item by its key, claiming `attachments` (see `comment_on`). Kept for tests and old call
    /// sites; production goes through `comment_on`.
    pub async fn comment_item_attaching(
        &self,
        c: &Ctx,
        item: ItemType,
        on: &Key,
        body: &str,
        idem: Option<&str>,
        attachments: &[Uuid],
    ) -> Result<(i64, bool), HandlerError> {
        self.comment_on(
            c,
            &CommentTarget::Item(item, on.clone()),
            body,
            idem,
            &Conversation::default(),
            attachments,
        )
        .await
    }

    /// The one way a person or agent writes a comment (imports use `import_comment`; kb/ADR-0034). Validates,
    /// locks the thread a reply joins before inserting (R1), inserts, then claims attachments and records the
    /// activity entry last, all in one transaction.
    /// Answers the comment's id and whether this call inserted it; a replayed key writes nothing.
    pub async fn comment_on(
        &self,
        c: &Ctx,
        on: &CommentTarget,
        body: &str,
        idem: Option<&str>,
        conv: &Conversation,
        attachments: &[Uuid],
    ) -> Result<(i64, bool), HandlerError> {
        check_body(body).map_err(HandlerError::Validation)?;
        conv.check().map_err(HandlerError::Validation)?;
        let (entity, key) = entity_of(on);
        match on {
            CommentTarget::Item(ItemType::Story, k) => {
                self.ports.stories.get_story(k).await?;
            }
            CommentTarget::Item(ItemType::Epic, k) => {
                self.ports.epics.get_epic(k).await?;
            }
            CommentTarget::Item(ItemType::Initiative, k) => {
                self.ports.initiatives.get_initiative(k).await?;
            }
            CommentTarget::Decision(id) => {
                if !attachments.is_empty() {
                    return Err(HandlerError::Validation(
                        "images can't be attached to decisions".into(),
                    ));
                }
                self.ports.decisions.get_decision(*id).await?;
            }
        }
        let attachments = attachment_ids(attachments)?;
        let mut tx = self.pool.begin().await?;
        // A replay is answered before any check that its own first write could now fail (an answer finds its ask
        // closed by itself): kb/ADR-0005 R3, a retried create returns what it made.
        if let Some(k) = idem
            && let Some(id) = self.ports.comments.comment_by_key(&mut tx, k).await?
        {
            tx.rollback().await?;
            return Ok((id, false));
        }
        if let Some(thread) = conv.reply_to {
            match self.ports.comments.lock_thread(&mut tx, thread).await? {
                None => {
                    return Err(HandlerError::Validation(format!(
                        "{thread} is not a thread"
                    )));
                }
                Some(t) if &t != on => {
                    return Err(HandlerError::Validation(
                        "a reply must be on the same item as its thread".into(),
                    ));
                }
                Some(_) => {}
            }
        }
        // A retry that overlapped its first attempt waited on the lock above: replay it, as above.
        if let Some(k) = idem
            && let Some(id) = self.ports.comments.comment_by_key(&mut tx, k).await?
        {
            tx.rollback().await?;
            return Ok((id, false));
        }
        if let Some(from) = conv.split_from
            && self
                .ports
                .comments
                .comment_target(&mut tx, from)
                .await?
                .is_none()
        {
            return Err(HandlerError::Validation(format!("{from} is not a comment")));
        }
        // The thread is locked above, the ask here: every path takes them in that order, so two answers cannot deadlock.
        if let Some(ask) = conv.answers {
            let Some((facts, _)) = self.ports.comments.lock_ask(&mut tx, ask).await? else {
                return Err(HandlerError::Validation(format!("{ask} is not an ask")));
            };
            check_answer(
                &facts,
                &Answerer {
                    email: reeve_protocol::normalise_email(&c.actor),
                    thread_id: conv.reply_to,
                    in_person: in_person(c),
                    local_agent_session: conv.local_agent_session.is_some(),
                },
            )
            .map_err(HandlerError::Validation)?;
        }
        let (id, inserted) = self
            .ports
            .comments
            .insert_comment(
                &mut tx,
                on,
                &NewComment {
                    author: &c.actor,
                    body: body.trim(),
                    at: c.now,
                    thread: conv.reply_to,
                    split_from: conv.split_from,
                    local_agent_session: conv.local_agent_session.as_deref().map(str::trim),
                    external_ref: None,
                    idempotency_key: idem,
                },
            )
            .await?;
        if !inserted {
            tx.rollback().await?;
            return Ok((id, false));
        }
        if !conv.mentions.is_empty() {
            self.ports
                .comments
                .insert_mentions(&mut tx, id, &conv.mentions)
                .await?;
        }
        if !conv.asks.is_empty() {
            self.ports
                .comments
                .insert_ask(&mut tx, id, &conv.asks)
                .await?;
        }
        if let Some(ask) = conv.answers {
            self.ports.comments.set_answered(&mut tx, ask, id).await?;
        }
        if let CommentTarget::Item(item, k) = on {
            self.claim_attachments(&mut tx, c, &attachments, *item, k)
                .await?;
        }
        let thread = conv.reply_to.unwrap_or(id);
        let mut payload = serde_json::json!({"comment_id": id, "thread_id": thread});
        if let Some(ask) = conv.answers {
            payload["answers"] = ask.into();
        }
        self.activity
            .record(&mut tx, self.rec(c, entity, &key, "commented", payload))
            .await?;
        tx.commit().await?;
        Ok((id, true))
    }

    /// kb/ADR-0034 R3: the asker, or an admin (`admin` is told by the route), withdraws an open ask.
    pub async fn withdraw_ask(&self, c: &Ctx, ask: i64, admin: bool) -> Result<(), HandlerError> {
        let mut tx = self.pool.begin().await?;
        let Some((facts, on)) = self.ports.comments.lock_ask(&mut tx, ask).await? else {
            return Err(HandlerError::NotFound);
        };
        if !admin
            && reeve_protocol::normalise_email(&facts.asker)
                != reeve_protocol::normalise_email(&c.actor)
        {
            return Err(HandlerError::ForbiddenBecause(
                "only the asker or an admin can withdraw an ask",
            ));
        }
        if !facts.open {
            return Err(HandlerError::Validation(
                "this ask is already answered or withdrawn".into(),
            ));
        }
        self.ports
            .comments
            .set_withdrawn(&mut tx, ask, &c.actor, c.now)
            .await?;
        let (entity, key) = entity_of(&on);
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    entity,
                    &key,
                    "ask_withdrawn",
                    serde_json::json!({"comment_id": ask}),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// GRA-1054: the author edits a comment's text (`check_change` holds the rules). Mentions stay as created and
    /// nobody is told. Neither the row nor the activity entry keeps the earlier text. With a `version`, an edit of a
    /// comment at another version is a `Conflict` naming the current one. Answers what the comment is on.
    pub async fn edit_comment(
        &self,
        c: &Ctx,
        id: i64,
        body: &str,
        version: Option<i64>,
    ) -> Result<CommentTarget, HandlerError> {
        self.change_comment(c, id, CommentChange::Edit { body, version })
            .await
    }

    /// GRA-1054: the author removes a comment. Its row stays in the thread as a marker with its text emptied, so the
    /// thread and its replies stay whole. Answers what the comment is on.
    pub async fn remove_comment(&self, c: &Ctx, id: i64) -> Result<CommentTarget, HandlerError> {
        self.change_comment(c, id, CommentChange::Remove).await
    }

    async fn change_comment(
        &self,
        c: &Ctx,
        id: i64,
        change: CommentChange<'_>,
    ) -> Result<CommentTarget, HandlerError> {
        let mut tx = self.pool.begin().await?;
        let Some((facts, on)) = self.ports.comments.lock_comment(&mut tx, id).await? else {
            return Err(HandlerError::NotFound);
        };
        let email = reeve_protocol::normalise_email(&c.actor);
        let by = Changer {
            email: &email,
            in_person: in_person(c),
        };
        let outcome = check_change(&facts, by, change).map_err(|r| match r {
            ChangeRefused::NotTheAuthor => {
                HandlerError::ForbiddenBecause("only the comment's author can change it")
            }
            ChangeRefused::Invalid(m) => HandlerError::Validation(m),
            ChangeRefused::Stale { current } => HandlerError::Conflict { current },
        })?;
        let (entity, key) = entity_of(&on);
        let comments = &self.ports.comments;
        let (action, withdrew) = match outcome {
            ChangeOutcome::Nothing => return Ok(on),
            ChangeOutcome::Edit(body) => {
                comments.edit_comment(&mut tx, id, &body, c.now).await?;
                ("comment_edited", false)
            }
            ChangeOutcome::Remove { withdraw_ask } => {
                if withdraw_ask {
                    comments.set_withdrawn(&mut tx, id, &c.actor, c.now).await?;
                }
                comments.remove_comment(&mut tx, id, c.now).await?;
                ("comment_removed", withdraw_ask)
            }
        };
        // Activity last, right before the commit (architecture.md): the writer's lock is held only that long.
        if withdrew {
            let withdrawn = serde_json::json!({"comment_id": id});
            let rec = self.rec(c, entity, &key, "ask_withdrawn", withdrawn);
            self.activity.record(&mut tx, rec).await?;
        }
        let payload = serde_json::json!({"comment_id": id, "thread_id": facts.thread_id});
        self.activity
            .record(&mut tx, self.rec(c, entity, &key, action, payload))
            .await?;
        tx.commit().await?;
        Ok(on)
    }

    /// Open asks that wait on `email` (kb/ADR-0034 R3: "waiting on" means the open asks), oldest first.
    pub async fn waiting_on(
        &self,
        email: &str,
    ) -> Result<Vec<reeve_protocol::WaitingDto>, HandlerError> {
        Ok(self
            .ports
            .comments
            .waiting_on(&reeve_protocol::normalise_email(email))
            .await?)
    }

    pub async fn comments_for_item(
        &self,
        item: ItemType,
        on: &Key,
    ) -> Result<Vec<CommentDto>, HandlerError> {
        Ok(self.ports.comments.list_comments_for_item(item, on).await?)
    }

    pub async fn comments_for_story(&self, story: &Key) -> Result<Vec<CommentDto>, HandlerError> {
        Ok(self.ports.comments.list_comments_for_story(story).await?)
    }

    pub async fn comments_for_decision(&self, id: i64) -> Result<Vec<CommentDto>, HandlerError> {
        Ok(self.ports.comments.list_comments_for_decision(id).await?)
    }
}

fn entity_of(on: &CommentTarget) -> (&'static str, String) {
    match on {
        CommentTarget::Item(ItemType::Story, k) => ("story", k.to_string()),
        CommentTarget::Item(ItemType::Epic, k) => ("epic", k.to_string()),
        CommentTarget::Item(ItemType::Initiative, k) => ("initiative", k.to_string()),
        CommentTarget::Decision(id) => ("decision", id.to_string()),
    }
}

/// The person themself: an interactive token, not acting through a connected app (kb/ADR-0034 R3).
fn in_person(c: &Ctx) -> bool {
    c.via == Via::Interactive && c.client.is_none()
}
