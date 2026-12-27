use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath, ApiQuery},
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

/// The only `forbidden` an edit or a removal answers is a caller who is not the comment's author: it says so, rather
/// than the bare `forbidden`, whose general advice is to sign in again.
fn not_the_author(e: reeve_planning::HandlerError) -> AppError {
    match e {
        reeve_planning::HandlerError::Forbidden => {
            AppError::ForbiddenBecause("only the comment's author can change it")
        }
        e => e.into(),
    }
}

/// GRA-1054: the author edits a comment's text; anyone else, admins included, is refused (403). Answers the comments
/// on what it is on, as an add does. The same text again writes nothing. A `revision` the comment is no longer at is
/// a conflict (409) naming the current one.
#[utoipa::path(patch, path = "/comments/{id}", params(("id" = i64, Path)), request_body = EditComment, responses((status = 200, body = Response<Vec<CommentDto>>), (status = 403, body = Response<Empty>, description = "not the comment's author")))]
async fn comment_edit(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
    ApiJson(b): ApiJson<EditComment>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let on = s
        .handlers
        .edit_comment_at(&c.ctx(), id, &b.body, b.revision)
        .await
        .map_err(not_the_author)?;
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}

/// GRA-1054: the author removes a comment; anyone else, admins included, is refused (403). It stays in its thread as
/// a marker without its text. Removing an open ask withdraws it. Answers the comments on what it was on; a repeat
/// writes nothing.
#[utoipa::path(delete, path = "/comments/{id}", params(("id" = i64, Path)), responses((status = 200, body = Response<Vec<CommentDto>>), (status = 403, body = Response<Empty>, description = "not the comment's author")))]
async fn comment_remove(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<Vec<CommentDto>>>, AppError> {
    let on = s
        .handlers
        .remove_comment(&c.ctx(), id)
        .await
        .map_err(not_the_author)?;
    Ok(ok(
        crate::actions::list_comments(&s, &c.acting(), &on).await?
    ))
}

// `Response<Empty>`, never `Response<()>`: utoipa 5 builds no schema for `()`.
#[utoipa::path(post, path = "/asks/{id}/withdraw", params(("id" = i64, Path)), responses((status = 200, body = Response<Empty>), (status = 403, body = Response<Empty>, description = "not the asker or an admin")))]
async fn ask_withdraw(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<Empty>>, AppError> {
    let admin = c.0.role == reeve_protocol::Role::Admin;
    s.handlers.withdraw_ask(&c.ctx(), id, admin).await?;
    Ok(ok(Empty {}))
}

#[derive(Debug, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct WaitingQuery {
    /// Whose open asks; the caller when absent.
    pub on: Option<String>,
}

#[utoipa::path(get, path = "/waiting", params(WaitingQuery), responses((status = 200, body = Response<Vec<WaitingDto>>)))]
async fn waiting(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<WaitingQuery>,
) -> Result<Json<Response<Vec<WaitingDto>>>, AppError> {
    let on =
        q.on.filter(|o| !o.trim().is_empty())
            .unwrap_or_else(|| c.0.email.clone());
    Ok(ok(s.handlers.waiting_on(&on).await?))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(story_list, story_add))
        .routes(routes!(decision_list, decision_add))
        .routes(routes!(item_list, item_add))
        .routes(routes!(comment_edit, comment_remove))
        .routes(routes!(ask_withdraw))
        .routes(routes!(waiting))
}
