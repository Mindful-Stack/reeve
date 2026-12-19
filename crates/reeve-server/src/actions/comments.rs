use super::Acting;
use crate::{error::AppError, state::AppState};
use reeve_protocol::{AddComment, ItemType, Key};

/// What adding a comment answers, beside the thread its route sends: what a tool's receipt needs.
pub(crate) struct Commented {
    /// The comment's id: the new one, or the one its idempotency key already made (which may be on another item:
    /// a key names one comment across the instance).
    pub(crate) id: i64,
    /// Whether this call inserted it.
    pub(crate) created: bool,
}

/// `reeve comment add --item <KEY>`. Shared by `POST /api/v1/items/{key}/comments` and the MCP tool
/// `add_comment`. `key` and `b` are what the route takes: its path parameter (any item's key) and its body.
/// Answers the item as resolved (its type and key) and the comment; the route reads the thread from the first,
/// the tool builds its receipt from both.
pub(crate) async fn add_item_comment(
    state: &AppState,
    who: &Acting<'_>,
    key: &str,
    b: AddComment,
) -> Result<((ItemType, Key), Commented), AppError> {
    // The key's space is the caller's to decide, never the body's.
    let idem = b
        .idempotency_key
        .as_deref()
        .map(|key| who.write_key(key))
        .transpose()?;
    let (item, key) = state.handlers.resolve_any(key).await?;
    let conv = conversation(who, &b)?;
    let (id, created) = state
        .handlers
        .comment_on(
            &who.ctx,
            &reeve_planning::CommentTarget::Item(item, key.clone()),
            &b.body,
            idem.as_deref(),
            &conv,
            &b.attachments,
        )
        .await?;
    Ok(((item, key), Commented { id, created }))
}

/// `reeve comment add --decision <ID>`. Shared by `POST /api/v1/decisions/{id}/comments` and the MCP tool
/// `add_comment`. `decision` and `b` are what the route takes: its path parameter and its body.
pub(crate) async fn add_decision_comment(
    state: &AppState,
    who: &Acting<'_>,
    decision: i64,
    b: AddComment,
) -> Result<Commented, AppError> {
    let idem = b
        .idempotency_key
        .as_deref()
        .map(|key| who.write_key(key))
        .transpose()?;
    let conv = conversation(who, &b)?;
    let (id, created) = state
        .handlers
        .comment_on(
            &who.ctx,
            &reeve_planning::CommentTarget::Decision(decision),
            &b.body,
            idem.as_deref(),
            &conv,
            &b.attachments,
        )
        .await?;
    Ok(Commented { id, created })
}

/// The conversation a request asks for. Everyone it names must be an allowed user, as an owner must (kb/ADR-0034
/// R2); emails are normalised.
pub(crate) fn conversation(
    who: &Acting<'_>,
    b: &AddComment,
) -> Result<reeve_planning::Conversation, AppError> {
    let people = |list: &[String]| -> Result<Vec<String>, AppError> {
        list.iter()
            .map(|e| {
                let e = reeve_protocol::normalise_email(e);
                super::allowed_owner(who.policy(), Some(e.clone()))?;
                Ok(e)
            })
            .collect()
    };
    Ok(reeve_planning::Conversation {
        reply_to: b.reply_to,
        split_from: b.split_from,
        mentions: people(&b.mention)?,
        asks: people(&b.ask)?,
        answers: b.answers,
        local_agent_session: b.local_agent_session.clone(),
    })
}

/// Removes every local agent session the caller did not write (kb/ADR-0034 R5).
pub(crate) fn redact_sessions(who: &Acting<'_>, cs: &mut [reeve_protocol::CommentDto]) {
    let me = reeve_protocol::normalise_email(&who.ctx.actor);
    for c in cs {
        if reeve_protocol::normalise_email(&c.author) != me {
            c.local_agent_session = None;
        }
    }
}

/// The comments on `on`, oldest first, with every session the caller did not write removed. The one reader the
/// comment routes use, for their lists and for what an add answers.
pub(crate) async fn list_comments(
    state: &AppState,
    who: &Acting<'_>,
    on: &reeve_planning::CommentTarget,
) -> Result<Vec<reeve_protocol::CommentDto>, AppError> {
    use reeve_planning::CommentTarget;
    let mut cs = match on {
        CommentTarget::Item(ItemType::Story, key) => state.handlers.comments_for_story(key).await?,
        CommentTarget::Item(item, key) => state.handlers.comments_for_item(*item, key).await?,
        CommentTarget::Decision(id) => state.handlers.comments_for_decision(*id).await?,
    };
    redact_sessions(who, &mut cs);
    Ok(cs)
}

/// `POST /api/v1/stories/{key}/comments`: the story route, through the same handler as the others.
pub(crate) async fn add_story_comment(
    state: &AppState,
    who: &Acting<'_>,
    key: &str,
    b: AddComment,
) -> Result<Key, AppError> {
    let idem = b
        .idempotency_key
        .as_deref()
        .map(|k| who.write_key(k))
        .transpose()?;
    let key = state.handlers.resolve_ref(key, ItemType::Story).await?;
    let conv = conversation(who, &b)?;
    state
        .handlers
        .comment_on(
            &who.ctx,
            &reeve_planning::CommentTarget::Item(ItemType::Story, key.clone()),
            &b.body,
            idem.as_deref(),
            &conv,
            &b.attachments,
        )
        .await?;
    Ok(key)
}
