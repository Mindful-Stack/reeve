use super::tokens::via_of;
use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::ApiPath,
    state::AppState,
};
use axum::{Json, extract::State};
use reeve_protocol::*;
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

/// The role check of every admin-only route that takes either kind of token: 403 `forbidden` for a member.
pub(super) fn require_admin(c: &Caller) -> Result<(), AppError> {
    require_admin_or(c, AppError::Forbidden)
}

/// `require_admin`, refusing a member with `refusal`: one that says what only an admin does, where a member can
/// reach the control and the bare `forbidden` would leave them guessing (brief templates, GRA-914).
pub(super) fn require_admin_or(c: &Caller, refusal: AppError) -> Result<(), AppError> {
    if c.0.role == Role::Admin {
        Ok(())
    } else {
        Err(refusal)
    }
}

#[utoipa::path(get, path = "/users", responses((status = 200, body = Response<Vec<UserDto>>), (status = 403, description = "admins only")))]
async fn list(
    State(s): State<AppState>,
    c: Caller,
) -> Result<Json<Response<Vec<UserDto>>>, AppError> {
    require_admin(&c)?;
    let rows = reeve_identity::list_users(&*s.tokens).await?;
    Ok(ok(rows
        .into_iter()
        .map(|u| UserDto {
            role: c.policy().role_for(&u.email),
            email: u.email,
            display_name: u.display_name,
            disabled: u.disabled,
            created_at: u.created_at,
        })
        .collect()))
}

#[utoipa::path(post, path = "/users/{email}/disable", params(("email" = String, Path)), responses((status = 200, body = Response<Empty>), (status = 403, description = "admins only")))]
async fn disable(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(email): ApiPath<String>,
) -> Result<Json<Response<Empty>>, AppError> {
    require_admin(&c)?;
    if normalise_email(&email) == normalise_email(&c.0.email) {
        return Err(AppError::Validation("you cannot disable yourself".into()));
    }
    // Checked here, not in `disable_user`: the operator's `reeve-server user-disable` keeps its semantics (any address,
    // configured admins included). kb/ADR-0015 R6: any existing user, allowed or not, except a configured admin.
    if c.policy().is_floor_admin(&email) {
        return Err(AppError::Validation(
            "admin in reeve.toml; change it there".into(),
        ));
    }
    if s.tokens
        .find_user(&normalise_email(&email))
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let log: Arc<dyn reeve_identity::IdentityActivity> = s.activity.clone();
    reeve_identity::disable_user(
        &s.pool,
        &*s.tokens,
        &*log,
        &c.0.email,
        via_of(&c),
        &email,
        c.1,
    )
    .await?;
    Ok(ok(Empty {}))
}

#[utoipa::path(post, path = "/users/{email}/enable", params(("email" = String, Path)), responses((status = 200, body = Response<Empty>), (status = 403, description = "admins only")))]
async fn enable(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(email): ApiPath<String>,
) -> Result<Json<Response<Empty>>, AppError> {
    require_admin(&c)?;
    let log: Arc<dyn reeve_identity::IdentityActivity> = s.activity.clone();
    reeve_identity::enable_user(
        &s.pool,
        &*s.tokens,
        &*log,
        c.policy(),
        &c.0.email,
        via_of(&c),
        &email,
        c.1,
    )
    .await?;
    Ok(ok(Empty {}))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(disable))
        .routes(routes!(enable))
}
