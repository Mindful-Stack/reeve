use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath},
    state::AppState,
};
use axum::{Json, extract::State};
use reeve_protocol::*;
use utoipa_axum::{router::OpenApiRouter, routes};

/// Any item's comments by its key alone: the key says what it is.
#[utoipa::path(get, path = "/items/{key}/comments", params(("key" = String, Path)), responses((status = 200, body = Response<Vec<CommentDto>>)))]
async fn item_list(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let (t, key) = s.handlers.resolve_any(&key).await?;
    let on = reeve_planning::CommentTarget::Item(t, key);
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}
#[utoipa::path(post, path = "/items/{key}/comments", params(("key" = String, Path)), request_body = AddComment, responses((status = 200, body = Response<Vec<CommentDto>>)))]
async fn item_add(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<AddComment>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let ((t, key), _) = crate::actions::add_item_comment(&s, &c.acting(), &key, b).await?;
    let on = reeve_planning::CommentTarget::Item(t, key);
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}
#[utoipa::path(get, path = "/stories/{key}/comments", params(("key" = String, Path)), responses((status = 200, body = Response<Vec<CommentDto>>)))]
async fn story_list(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let key = s.handlers.resolve_ref(&key, ItemType::Story).await?;
    let on = reeve_planning::CommentTarget::Item(ItemType::Story, key);
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}
#[utoipa::path(post, path = "/stories/{key}/comments", params(("key" = String, Path)), request_body = AddComment, responses((status = 200, body = Response<Vec<CommentDto>>)))]
async fn story_add(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(key): ApiPath<String>,
    ApiJson(b): ApiJson<AddComment>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let key = crate::actions::add_story_comment(&s, &c.acting(), &key, b).await?;
    let on = reeve_planning::CommentTarget::Item(ItemType::Story, key);
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}
#[utoipa::path(get, path = "/decisions/{id}/comments", params(("id" = i64, Path)), responses((status = 200, body = Response<Vec<CommentDto>>)))]
async fn decision_list(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let on = reeve_planning::CommentTarget::Decision(id);
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}
#[utoipa::path(post, path = "/decisions/{id}/comments", params(("id" = i64, Path)), request_body = AddComment, responses((status = 200, body = Response<Vec<CommentDto>>)))]
async fn decision_add(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
    ApiJson(b): ApiJson<AddComment>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    crate::actions::add_decision_comment(&s, &c.acting(), id, b).await?;
    let on = reeve_planning::CommentTarget::Decision(id);
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(story_list, story_add))
        .routes(routes!(decision_list, decision_add))
        .routes(routes!(item_list, item_add))
}
