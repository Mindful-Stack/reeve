use super::*;
use crate::{CommentTarget, Conversation, NewComment, check_body};
use reeve_protocol::{CommentDto, Key};

impl Handlers {
    /// `idem` is the caller's idempotency key: a repeat returns the first comment's id and writes nothing.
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

    /// A comment on any item by its key; every target goes through `comment_on`. `idem` as for `comment_story`.
    pub async fn comment_item(
        &self,
        c: &Ctx,
        item: ItemType,
        on: &Key,
        body: &str,
        idem: Option<&str>,
    ) -> Result<i64, HandlerError> {
        self.comment_item_attaching(c, item, on, body, idem, &[])
            .await
            .map(|(id, _)| id)
    }

    /// `comment_item` claiming `attachments` for the item (see `comment_on`).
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
        let (entity, key) = match on {
            CommentTarget::Item(ItemType::Story, k) => {
                self.ports.stories.get_story(k).await?;
                ("story", k.to_string())
            }
            CommentTarget::Item(ItemType::Epic, k) => {
                self.ports.epics.get_epic(k).await?;
                ("epic", k.to_string())
            }
            CommentTarget::Item(ItemType::Initiative, k) => {
                self.ports.initiatives.get_initiative(k).await?;
                ("initiative", k.to_string())
            }
            CommentTarget::Decision(id) => {
                if !attachments.is_empty() {
                    return Err(HandlerError::Validation(
                        "images can't be attached to decisions".into(),
                    ));
                }
                self.ports.decisions.get_decision(*id).await?;
                ("decision", id.to_string())
            }
        };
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
        if let CommentTarget::Item(item, k) = on {
            self.claim_attachments(&mut tx, c, &attachments, *item, k)
                .await?;
        }
        let thread = conv.reply_to.unwrap_or(id);
        self.activity
            .record(
                &mut tx,
                self.rec(
                    c,
                    entity,
                    &key,
                    "commented",
                    serde_json::json!({"comment_id": id, "thread_id": thread}),
                ),
            )
            .await?;
        tx.commit().await?;
        Ok((id, true))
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
