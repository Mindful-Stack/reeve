use super::templates::{Start, starting_brief};
use super::{Acting, Edited, allowed_owner};
use crate::{error::AppError, state::AppState};
use reeve_planning::{HandlerError, Initiative, named_target_month};
use reeve_protocol::{BriefTemplateLevel, CreateInitiative, EditItem, InitiativeDto, ItemType};

/// `reeve initiative ls`: every initiative with its progress. Shared by `GET /api/v1/initiatives` and the MCP tool
/// `list_initiatives`. The route takes no input.
pub(crate) async fn list_initiatives(
    state: &AppState,
    who: &Acting<'_>,
) -> Result<Vec<InitiativeDto>, AppError> {
    Ok(state.handlers.list_initiatives(who.ctx.now).await?)
}

/// `reeve initiative show <KEY>`: one initiative. Shared by `GET /api/v1/initiatives/{key}` and the MCP tool
/// `get_initiative`. `key` is what the route takes: its path parameter, an initiative's key or external reference.
pub(crate) async fn get_initiative(
    state: &AppState,
    who: &Acting<'_>,
    key: &str,
) -> Result<InitiativeDto, AppError> {
    let key = state
        .handlers
        .resolve_ref(key, ItemType::Initiative)
        .await?;
    Ok(state.handlers.initiative_dto(&key, who.ctx.now).await?)
}

/// `reeve initiative create`. Shared by `POST /api/v1/initiatives` and the MCP tool `create_initiative`. `b` is
/// what the route takes: its body. The owner must be an allowed user and the target month a month. Answers the
/// initiative and whether this call created it. The brief is the caller's, or starts from a brief template when
/// the body asks for one (`templates::starting_brief`); nothing about the template is stored.
pub(crate) async fn create_initiative(
    state: &AppState,
    who: &Acting<'_>,
    b: CreateInitiative,
) -> Result<(InitiativeDto, bool), AppError> {
    let idem = who.write_key(&b.idempotency_key)?;
    let owner = allowed_owner(who.policy, b.owner)?;
    let target_month = named_target_month(b.target_month).map_err(HandlerError::from)?;
    // The brief the caller sent, or the template it asked for (`template`, `default_template`). A caller that asks
    // for neither, an MCP tool among them, gets exactly what it sent. A retry whose named template is gone since
    // is answered the item its key made (`Start::Made`), as the handler answers every other retry.
    let (made, created) = match starting_brief(
        state,
        BriefTemplateLevel::Initiative,
        &idem,
        &b.attachments,
        b.brief.as_deref(),
        b.template.as_deref(),
        b.default_template,
    )
    .await?
    {
        Start::Made(key) => (Err(key), false),
        Start::Brief(brief) => {
            let (initiative, created) = state
                .handlers
                .create_initiative_reporting(
                    &who.ctx,
                    &idem,
                    &b.title,
                    &brief,
                    &b.horizon,
                    target_month,
                    owner,
                    b.external_ref,
                    &b.attachments,
                )
                .await?;
            (Ok(initiative), created)
        }
    };
    // As `create_epic` answers: the initiative the handler answered, or on a replay answered before the handler, a
    // read of the one its key made.
    let dto = match made {
        Ok(i) => {
            state
                .handlers
                .initiative_dto_as_written(&i, who.ctx.now)
                .await?
        }
        Err(key) => state.handlers.initiative_dto(&key, who.ctx.now).await?,
    };
    Ok((dto, created))
}

/// `reeve initiative edit <KEY>`. Shared by `PATCH /api/v1/initiatives/{key}` and the MCP tool
/// `edit_initiative`. `key` and `b` are what the route takes. An owner the edit names must be an allowed user and a
/// target month it names must be a month; an edit that leaves either alone or clears it is not judged, so a stored
/// owner who is no longer allowed and a stored month in another shape never stand in the way of another change.
/// An edit never reads or writes the discovery mark. Answers the initiative as this edit wrote it: the DTO the route
/// sends, the rest read after the commit, and the item the receipt is built from.
pub(crate) async fn edit_initiative(
    state: &AppState,
    who: &Acting<'_>,
    key: &str,
    b: EditItem,
) -> Result<Edited<InitiativeDto, Initiative>, AppError> {
    let key = state
        .handlers
        .resolve_ref(key, ItemType::Initiative)
        .await?;
    // `Some(Some(_))` is a value the request names; `Some(None)` clears and `None` leaves alone, and neither is
    // judged.
    let owner = match b.owner {
        Some(Some(o)) => Some(allowed_owner(who.policy, Some(o))?),
        other => other,
    };
    let target_month = match b.target_month {
        Some(Some(m)) => Some(named_target_month(Some(m)).map_err(HandlerError::from)?),
        other => other,
    };
    let written = state
        .handlers
        .edit_initiative_attaching(
            &who.ctx,
            &key,
            b.version,
            b.title,
            b.brief,
            b.horizon,
            target_month,
            owner,
            b.external_ref,
            &b.attachments,
        )
        .await?;
    let answer = state
        .handlers
        .initiative_dto_as_written(&written, who.ctx.now)
        .await?;
    Ok(Edited { answer, written })
}
