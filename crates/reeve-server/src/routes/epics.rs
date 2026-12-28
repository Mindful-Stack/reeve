use crate::{
    actions::EpicQuery,
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use axum::{Json, extract::State};
use reeve_planning::Closing;
use reeve_protocol::*;
use utoipa_axum::{router::OpenApiRouter, routes};

#[utoipa::path(get, path = "/epics", params(EpicQuery), responses((status = 200, body = Response<Vec<EpicDto>>)))]
async fn list(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<EpicQuery>,
) -> Result<Json<Response<Vec<EpicDto>>>, AppError> {
    Ok(ok(crate::actions::list_epics(&s, &c.acting(), &q).await?))
}
#[utoipa::path(post, path = "/epics", request_body = CreateEpic, responses((status = 200, body = Response<EpicDto>)))]
async fn create(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<CreateEpic>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    Ok(ok(crate::actions::create_epic(&s, &c.acting(), b).await?.0))
}
#[utoipa::path(get, path = "/epics/{key}", params(("key" = String, Path)), responses((status = 200, body = Response<EpicDto>)))]
async fn get(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    Ok(ok(crate::actions::get_epic(&s, &c.acting(), &key).await?))
}
#[utoipa::path(patch, path = "/epics/{key}", params(("key" = String, Path)), request_body = EditItem, responses((status = 200, body = Response<EpicDto>)))]
async fn edit(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<EditItem>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    // What the epic carries is as this edit wrote it, and the rest is read after the commit (`Edited`); the move the
    // edit wrote is the MCP receipt's.
    let (edited, _moved) = crate::actions::edit_epic(&s, &c.acting(), &key, b).await?;
    Ok(ok(edited.answer))
}
#[utoipa::path(post, path = "/epics/{key}/discovery", params(("key" = String, Path)), request_body = DiscoveryMark, responses((status = 200, body = Response<EpicDto>)))]
async fn discovery(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<DiscoveryMark>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let written = s
        .handlers
        .mark_epic_discovery(&c.ctx(), &key, b.version, b.complete)
        .await?;
    Ok(ok(s
        .handlers
        .epic_dto_as_written(&written, c.ctx().now)
        .await?))
}

/// Closes the epic as completed, dropped or merged into another epic (kb/ADR-0036). Refused `epic_has_open_stories`,
/// naming them, while it has stories that are not done, unless a merge asks to `move_stories` into the epic it names;
/// refused `epic_closed` when it is closed another way or the epic it names is closed. Closing it again the same way
/// changes nothing.
#[utoipa::path(post, path = "/epics/{key}/close", params(("key" = String, Path)), request_body = CloseEpic, responses((status = 200, body = Response<EpicCloseAnswer>)))]
async fn close(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<CloseEpic>,
) -> Result<Json<Response<EpicCloseAnswer>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let into =
        crate::actions::resolve_opt(&s.handlers, b.merged_into.as_ref(), ItemType::Epic).await?;
    let how = match (b.resolution, into, b.move_stories) {
        (EpicResolution::Completed, None, false) => Closing::Completed,
        (EpicResolution::Dropped, None, false) => Closing::Dropped,
        (EpicResolution::Merged, Some(into), move_stories) => {
            Closing::Merged { into, move_stories }
        }
        _ => {
            return Err(AppError::Validation(
                "a merged epic names the epic it went into in merged_into, and only a merge names one or moves stories"
                    .into(),
            ));
        }
    };
    let ctx = c.ctx();
    let (written, moved) = s.handlers.close_epic(&ctx, &key, how).await?;
    // The epic as this close left it, never a later read another caller's reopen could fall before.
    Ok(ok(EpicCloseAnswer {
        epic: s.handlers.epic_dto_as_written(&written, ctx.now).await?,
        moved,
    }))
}
/// Reopens a closed epic (kb/ADR-0036 R5); reopening an open one changes nothing. Stories a merge moved stay where they went.
#[utoipa::path(post, path = "/epics/{key}/reopen", params(("key" = String, Path)), responses((status = 200, body = Response<EpicDto>)))]
async fn reopen(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let ctx = c.ctx();
    let written = s.handlers.reopen_epic(&ctx, &key).await?;
    Ok(ok(s
        .handlers
        .epic_dto_as_written(&written, ctx.now)
        .await?))
}

/// Advisory findings: computed on read, never stored, never consulted by a move.
#[utoipa::path(get, path = "/epics/{key}/findings", params(("key" = String, Path)), responses((status = 200, body = Response<Vec<Finding>>)))]
async fn findings(
    State(s): State<AppState>,
    _c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<Vec<Finding>>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    Ok(ok(s.handlers.findings(ItemType::Epic, &key).await?))
}

/// Sets, changes or replaces the promise (kb/ADR-0025 R2): a date or a sprint shortcut, not both; neither changes only
/// the recipient. Interactive only; takes no version.
#[utoipa::path(post, path = "/epics/{key}/promise", params(("key" = String, Path)), request_body = SetPromise, responses((status = 200, body = Response<EpicDto>)))]
async fn set_promise(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<SetPromise>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let ctx = c.ctx();
    s.handlers
        .set_promise(&ctx, ItemType::Epic, &key, b)
        .await?;
    Ok(ok(s.handlers.epic_dto(&key, ctx.now).await?))
}
/// Clears the promise (R2); clearing none changes nothing. Interactive only. `cleared` says whether this request
/// cleared the epic's promise; the epic is read after the write.
#[utoipa::path(delete, path = "/epics/{key}/promise", params(("key" = String, Path)), responses((status = 200, body = Response<EpicPromiseCleared>)))]
async fn clear_promise(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<EpicPromiseCleared>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let ctx = c.ctx();
    let cleared = s.handlers.clear_promise(&ctx, ItemType::Epic, &key).await?;
    Ok(ok(EpicPromiseCleared {
        cleared,
        epic: s.handlers.epic_dto(&key, ctx.now).await?,
    }))
}
#[utoipa::path(post, path = "/epics/{key}/urgent", params(("key" = String, Path)), request_body = MarkUrgent, responses((status = 200, body = Response<EpicDto>)))]
async fn mark_urgent(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<MarkUrgent>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let ctx = c.ctx();
    s.handlers
        .mark_urgent(&ctx, ItemType::Epic, &key, b.reason)
        .await?;
    Ok(ok(s.handlers.epic_dto(&key, ctx.now).await?))
}
#[utoipa::path(delete, path = "/epics/{key}/urgent", params(("key" = String, Path)), responses((status = 200, body = Response<EpicDto>)))]
async fn clear_urgent(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<EpicDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Epic).await?;
    let ctx = c.ctx();
    s.handlers.clear_urgent(&ctx, ItemType::Epic, &key).await?;
    Ok(ok(s.handlers.epic_dto(&key, ctx.now).await?))
}
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(mark_urgent, clear_urgent))
        .routes(routes!(set_promise, clear_promise))
        .routes(routes!(list, create))
        .routes(routes!(get, edit))
        .routes(routes!(discovery))
        .routes(routes!(close))
        .routes(routes!(reopen))
        .routes(routes!(findings))
}
