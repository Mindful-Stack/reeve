use crate::{
    actions::{StoryQuery, resolve_opt},
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use axum::{Json, extract::State};
use reeve_protocol::*;
use serde::Deserialize;
use utoipa_axum::{router::OpenApiRouter, routes};

#[utoipa::path(get, path = "/stories", params(StoryQuery), responses((status = 200, body = Response<Vec<StoryWithReadiness>>)))]
async fn list(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<StoryQuery>,
) -> Result<Json<Response<Vec<StoryWithReadiness>>>, AppError> {
    Ok(ok(crate::actions::list_stories(&s, &c.acting(), &q).await?))
}
#[utoipa::path(post, path = "/stories", request_body = CreateStory, responses((status = 200, body = Response<StoryDto>)))]
async fn create(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<CreateStory>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    Ok(ok(crate::actions::create_story(&s, &c.acting(), b)
        .await?
        .0))
}
#[utoipa::path(get, path = "/stories/{key}", params(("key" = String, Path)), responses((status = 200, body = Response<StoryDto>)))]
async fn get(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    Ok(ok(crate::actions::read_story(&s, &c.acting(), &key).await?))
}
#[utoipa::path(patch, path = "/stories/{key}", params(("key" = String, Path)), request_body = EditItem, responses((status = 200, body = Response<StoryDto>)))]
async fn edit(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<EditItem>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    // What the story carries is as this edit wrote it, and the rest is read after the commit (`Edited`): the CLI
    // and the web client reuse the version it carries.
    let edited = crate::actions::edit_story(&s, &c.acting(), &key, b).await?;
    Ok(ok(edited.answer))
}
#[utoipa::path(post, path = "/stories/{key}/move", params(("key" = String, Path)), request_body = MoveStory, responses((status = 200, body = Response<StoryDto>), (status = 422, body = Response<StoryDto>)))]
async fn mv(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<MoveStory>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    Ok(ok(
        crate::actions::move_story(&s, &c.acting(), &key, b).await?
    ))
}
/// Places a todo story before another todo story, or at the end of todo when `before` is absent: one write, one
/// `reranked` entry, and only this story's version changes.
#[utoipa::path(post, path = "/stories/{key}/rank", params(("key" = String, Path)), request_body = RankStory, responses((status = 200, body = Response<StoryDto>)))]
async fn rank(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<RankStory>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let st = s
        .handlers
        .rank_story(
            &c.ctx(),
            &key,
            b.version,
            resolve_opt(&s.handlers, b.before.as_ref(), ItemType::Story)
                .await?
                .as_ref(),
        )
        .await?;
    // What the story carries is as this rerank left it; the rest is read after the commit.
    Ok(ok(s
        .handlers
        .story_dto_as_written(&st, c.ctx().now)
        .await?))
}
#[utoipa::path(get, path = "/stories/{key}/ready", params(("key" = String, Path)), responses((status = 200, body = Response<Readiness>)))]
async fn ready(
    State(s): State<AppState>,
    _c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<Readiness>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    Ok(ok(s.handlers.readiness(&key).await?))
}
#[utoipa::path(get, path = "/stories/{key}/context", params(("key" = String, Path)), responses((status = 200, body = Response<StoryContextDto>)))]
async fn context(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<StoryContextDto>>, AppError> {
    Ok(ok(
        crate::actions::story_context(&s, &c.acting(), &key).await?
    ))
}
#[utoipa::path(post, path = "/stories/{key}/blocks", params(("key" = String, Path)), request_body = BlockEdge, responses((status = 200, body = Response<Empty>)))]
async fn block(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<BlockEdge>,
) -> Result<Json<EmptyResponse>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let blocker = s
        .handlers
        .resolve_ref(b.blocker.as_str(), ItemType::Story)
        .await?;
    s.handlers.add_block(&c.ctx(), &key, &blocker).await?;
    Ok(ok(Empty {}))
}

/// Removes "`blocker` blocks `key`". Both segments resolve like every key input; removing an edge that does not exist
/// answers ok and changes nothing.
#[utoipa::path(delete, path = "/stories/{key}/blocks/{blocker}", params(("key" = String, Path), ("blocker" = String, Path)), responses((status = 200, body = Response<Empty>)))]
async fn unblock(
    State(s): State<AppState>,
    c: Caller,
    ApiPath((key, blocker)): ApiPath<(String, String)>,
) -> Result<Json<EmptyResponse>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let blocker = s.handlers.resolve_ref(&blocker, ItemType::Story).await?;
    s.handlers.remove_block(&c.ctx(), &key, &blocker).await?;
    Ok(ok(Empty {}))
}

/// Sets, changes or replaces the promise (kb/ADR-0025 R2): a date or a sprint shortcut, not both; neither changes only
/// the recipient. Interactive only; takes no version.
#[utoipa::path(post, path = "/stories/{key}/promise", params(("key" = String, Path)), request_body = SetPromise, responses((status = 200, body = Response<StoryDto>)))]
async fn set_promise(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<SetPromise>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let ctx = c.ctx();
    let written = s
        .handlers
        .set_promise(&ctx, ItemType::Story, &key, b)
        .await?
        .story();
    Ok(ok(s
        .handlers
        .story_dto_as_written(&written, ctx.now)
        .await?))
}
/// Clears the promise (R2); clearing none changes nothing. Interactive only. `cleared` says whether this request
/// cleared the story's own promise; the story is read after the write.
#[utoipa::path(delete, path = "/stories/{key}/promise", params(("key" = String, Path)), responses((status = 200, body = Response<StoryPromiseCleared>)))]
async fn clear_promise(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<StoryPromiseCleared>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let ctx = c.ctx();
    let (cleared, written) = s
        .handlers
        .clear_promise_reporting(&ctx, ItemType::Story, &key)
        .await?;
    Ok(ok(StoryPromiseCleared {
        cleared,
        story: s
            .handlers
            .story_dto_as_written(&written.story(), ctx.now)
            .await?,
    }))
}
#[utoipa::path(post, path = "/stories/{key}/urgent", params(("key" = String, Path)), request_body = MarkUrgent, responses((status = 200, body = Response<StoryDto>)))]
async fn mark_urgent(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<MarkUrgent>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let ctx = c.ctx();
    let written = s
        .handlers
        .mark_urgent(&ctx, ItemType::Story, &key, b.reason)
        .await?
        .story();
    Ok(ok(s
        .handlers
        .story_dto_as_written(&written, ctx.now)
        .await?))
}
#[utoipa::path(delete, path = "/stories/{key}/urgent", params(("key" = String, Path)), responses((status = 200, body = Response<StoryDto>)))]
async fn clear_urgent(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<StoryDto>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let ctx = c.ctx();
    let written = s
        .handlers
        .clear_urgent(&ctx, ItemType::Story, &key)
        .await?
        .story();
    Ok(ok(s
        .handlers
        .story_dto_as_written(&written, ctx.now)
        .await?))
}
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SimilarQuery {
    /// The title being written, 8 to 200 characters.
    pub q: String,
    /// 1 to 10; default 5.
    pub limit: Option<i64>,
}

/// Open stories, and stories done within `[board] done_window_days`, whose title is similar to `q` (pg_trgm), most
/// similar first. A duplicate check: advice only.
#[utoipa::path(get, path = "/stories/similar", params(SimilarQuery), responses((status = 200, body = Response<Vec<SimilarStory>>)))]
async fn similar(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<SimilarQuery>,
) -> Result<Json<Response<Vec<SimilarStory>>>, AppError> {
    Ok(ok(s
        .handlers
        .similar_stories(&q.q, q.limit, c.ctx().now)
        .await?))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(mark_urgent, clear_urgent))
        .routes(routes!(set_promise, clear_promise))
        .routes(routes!(list, create))
        .routes(routes!(similar))
        .routes(routes!(get, edit))
        .routes(routes!(mv))
        .routes(routes!(rank))
        .routes(routes!(ready))
        .routes(routes!(context))
        .routes(routes!(block))
        .routes(routes!(unblock))
}
