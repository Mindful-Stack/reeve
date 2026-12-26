use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::ApiQuery,
    state::AppState,
};
use axum::{Json, extract::State};
use reeve_activity::{AccountEntries, ActivityEntry, ActivityFilter};
use reeve_protocol::{ActivityEntryDto, Me, Response};
use serde::Deserialize;
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ActivityQuery {
    pub entity_type: Option<String>,
    /// A literal match on the logged key: an instance key only (`ABC-12`, a decision id, an email). A Jira reference is
    /// not resolved, since an entry records the instance key.
    pub entity_key: Option<String>,
    pub action: Option<String>,
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    pub limit: Option<i64>,
}

#[utoipa::path(get, path = "/activity", params(ActivityQuery), responses((status = 200, body = Response<Vec<ActivityEntryDto>>)),
    description = "Account entries (entity type `user`) are listed only to admins and to the account the entry is about.")]
async fn list(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<ActivityQuery>,
) -> Result<Json<Response<Vec<ActivityEntryDto>>>, AppError> {
    if let Some(l) = q.limit
        && !(1..=500).contains(&l)
    {
        return Err(AppError::Validation(
            "limit must be between 1 and 500".into(),
        ));
    }
    // The role the extractor read may be older than an entry committed since; the list takes it again, bounded.
    let viewer = Viewer::now(&s, c.secret())
        .await?
        .ok_or(AppError::Unauthenticated)?;
    let rows = s
        .activity
        .list(ActivityFilter {
            entity_type: q.entity_type,
            entity_key: q.entity_key,
            action: q.action,
            since: q.since,
            limit: q.limit,
            after_id: None,
            up_to_id: Some(viewer.ceiling),
            accounts: viewer.accounts,
        })
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(ok(rows.into_iter().map(to_dto).collect()))
}

/// What a reader may see of the log now: the newest id committed before its role was read, and the account entries
/// that role allows. Reading the id first bounds every page by it, so an entry written after a demotion is never
/// shown to the demoted reader (ids commit in order). The clock is read after both, so a token that expired while
/// they waited is refused, not shown entries committed since. `None` when the secret no longer authenticates.
pub(crate) struct Viewer {
    pub ceiling: i64,
    pub accounts: AccountEntries,
}

impl Viewer {
    pub(crate) async fn now(s: &AppState, secret: &str) -> Result<Option<Self>, AppError> {
        let ceiling = s
            .activity
            .max_id()
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        // Re-read, never cached (kb/ADR-0015 R5): the principal carries the role this policy gives now.
        let policy = s.access.load(&s.identity).await?;
        let at = s.clock.now();
        match reeve_identity::authenticate_api(&*s.tokens, &policy, secret, at).await {
            Ok(p) => Ok(Some(Self {
                ceiling,
                accounts: account_entries_for(&p),
            })),
            Err(reeve_identity::AuthError::Db(e)) => Err(AppError::from(e)),
            Err(_) => Ok(None),
        }
    }
}

/// Which account entries `p` may read (kb/ADR-0019 R6): an admin every one, anyone else those about itself. Shared
/// by the list and the event stream, which passes the principal it re-authenticated for each batch.
pub(crate) fn account_entries_for(p: &reeve_identity::Principal) -> AccountEntries {
    match p.role {
        reeve_protocol::Role::Admin => AccountEntries::All,
        reeve_protocol::Role::Member => AccountEntries::About(p.email.clone()),
    }
}

/// The wire form of a stored entry; shared by the list and the event stream.
pub(crate) fn to_dto(e: ActivityEntry) -> ActivityEntryDto {
    ActivityEntryDto {
        id: e.id.expect("persisted entries have ids"),
        at: e.at,
        actor: e.actor,
        via: e.via,
        entity_type: e.entity_type,
        entity_key: e.entity_key,
        action: e.action,
        payload: e.payload,
    }
}
#[utoipa::path(get, path = "/me", responses((status = 200, body = Response<Me>)))]
async fn me(_s: State<AppState>, c: Caller) -> Result<Json<Response<Me>>, AppError> {
    Ok(ok(Me {
        email: c.0.email.clone(),
        role: c.0.role,
        token_kind: c.0.token_kind,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(me))
}
