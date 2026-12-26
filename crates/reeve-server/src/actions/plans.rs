//! `reeve apply`: the plan the planning handler applies, with the owner check only the server can make.
use super::{Acting, allowed_owner};
use crate::{error::AppError, state::AppState};
use reeve_protocol::{ApplyPlan, PlanApplied};

/// Shared by `POST /api/v1/plans`. An initiative's owner must be an allowed user, as on `POST /initiatives`
/// (`allowed_owner`): who is allowed is identity's to say and planning has no port to ask (kb/ADR-0010), so the
/// server hands the handler this check, and its refusals join the plan's other validation problems in one list,
/// before anything is written. A blank owner is no owner and is not judged, nor is the owner of an initiative an
/// earlier apply of the plan already created (a replay leaves it as stored).
pub(crate) async fn apply_plan(
    state: &AppState,
    who: &Acting<'_>,
    p: ApplyPlan,
) -> Result<PlanApplied, AppError> {
    let refuse = |owner: &str| match allowed_owner(who.policy, Some(owner.to_string())) {
        Ok(_) => None,
        Err(AppError::Validation(m)) => Some(m),
        // `allowed_owner` answers only a validation error; anything else is a bug that must not pass as allowed.
        Err(e) => Some(format!("the owner could not be checked: {e:?}")),
    };
    Ok(state
        .handlers
        .apply_plan_judging_owners(&who.ctx, p, &refuse)
        .await?)
}
