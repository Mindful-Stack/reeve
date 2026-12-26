//! `reeve apply`: the plan the planning handler applies, after the checks only the server can make.
use super::{Acting, allowed_owner};
use crate::{error::AppError, state::AppState};
use reeve_planning::HandlerError;
use reeve_protocol::{ApplyPlan, PlanApplied};

/// Shared by `POST /api/v1/plans`. An initiative's owner must be an allowed user, as on `POST /initiatives`
/// (`allowed_owner`): who is allowed is identity's to say and planning has no port to ask, so the server checks
/// the owners here, before the handler validates and writes anything. A blank owner is no owner and is not judged.
pub(crate) async fn apply_plan(
    state: &AppState,
    who: &Acting<'_>,
    p: ApplyPlan,
) -> Result<PlanApplied, AppError> {
    let problems: Vec<String> = p
        .initiatives
        .iter()
        .filter(|i| i.owner.as_deref().is_some_and(|o| !o.trim().is_empty()))
        .filter_map(|i| match allowed_owner(who.policy, i.owner.clone()) {
            Err(AppError::Validation(m)) => Some(format!(
                "initiative {:?}: {m}",
                crate::text::echo(&i.name).to_string()
            )),
            _ => None,
        })
        .collect();
    if !problems.is_empty() {
        return Err(HandlerError::Validation(problems.join("; ")).into());
    }
    Ok(state.handlers.apply_plan(&who.ctx, p).await?)
}
