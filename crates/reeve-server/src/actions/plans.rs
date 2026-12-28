//! `reeve apply`: the plan the planning handler applies, with the owner check only the server can make.
use super::{Acting, check_owner};
use crate::{error::AppError, state::AppState};
use reeve_protocol::{ApplyPlan, PlanApplied};

/// Shared by `POST /api/v1/plans`. An initiative's owner must be an allowed user, as on `POST /initiatives`
/// (`check_owner`); planning cannot ask identity (kb/ADR-0010), so the server hands the handler the check.
pub(crate) async fn apply_plan(
    state: &AppState,
    who: &Acting<'_>,
    p: ApplyPlan,
) -> Result<PlanApplied, AppError> {
    let refuse = |owner: &str| check_owner(who.policy, owner).err();
    Ok(state.handlers.apply_plan(&who.ctx, p, &refuse).await?)
}
