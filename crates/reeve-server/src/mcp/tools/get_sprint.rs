//! `get_sprint`: `reeve sprint show [id]` as a tool. Read-only.
use super::{
    Tool, ToolError,
    bound::{bound_rows, cut_goal, sent_bytes},
};
use crate::{
    actions::{self, Acting},
    error::AppError,
    state::AppState,
};
use futures_util::future::BoxFuture;
use reeve_protocol::{GetSprintInput, GetSprintResult, SprintViewDto};
use serde_json::Value;

pub(super) fn tool() -> Tool {
    Tool {
        name: "get_sprint",
        title: "Read a sprint",
        description: format!(
            "Read one sprint: its state and dates, its goals (the outcome, how the team will know, the owner, the confidence recorded and the verdict once closed, and the items linked to each), the counts of work completed, in flight, in review and still to do per goal, the stories completed in its last seven days (the demo list), the promises that fall due in it and, for the active sprint, the earlier promises still unfinished (`earlier_unfinished`). Of each promise list at most the first 200 rows are sent, fewer when the sprint itself is large, and `promises_omitted` and `earlier_unfinished_omitted` are the numbers left out. Without `id` it reads the current sprint: the active one, or the draft being planned when none is active. Use it for how the sprint is going, what its goals are, or what is promised in it. For the active sprint, list the stories serving its goals with list_stories and `goal`; that filter knows only the active sprint's goals, so for a draft or a closed sprint the stories linked to its goals cannot be listed that way. For a closed sprint the counts are as of now, not as of its close. {} Read-only. {}",
            super::CUT_TEXT,
            super::PEOPLES_TEXT
        ),
        input_schema: super::input_schema::<GetSprintInput>(),
        annotations: super::READ_ONLY,
        run,
    }
}

fn run<'a>(
    state: &'a AppState,
    who: &'a Acting<'a>,
    args: Value,
) -> BoxFuture<'a, Result<Value, ToolError>> {
    Box::pin(async move {
        let input: GetSprintInput = super::arguments(args)?;
        // The adapter does what `reeve sprint show` does without an id: read the list, take the active sprint,
        // else the draft, and read that one again by id. The list now carries the active sprint's promises too
        // (GRA-648); the read by id keeps one path for every sprint.
        let id = match input.id {
            Some(id) => id,
            None => {
                let sprints = actions::list_sprints(state, who)
                    .await
                    .map_err(super::told)?;
                match (sprints.active, sprints.draft) {
                    (Some(active), _) => active.sprint.id,
                    (None, Some(draft)) => draft.id,
                    (None, None) => {
                        return Err(ToolError::Told("There is no sprint yet.".into()));
                    }
                }
            }
        };
        let mut view = actions::get_sprint(state, who, id)
            .await
            .map_err(|e| match e {
                AppError::NotFound => ToolError::Told(format!("No sprint with id {id}.")),
                other => super::told(other),
            })?;
        view.sprint.goals.iter_mut().for_each(cut_goal);
        super::sent(bounded(view))
    })
}

/// The sprint as the tool answers it: its two promise lists bounded, the API's answer otherwise (with its goals'
/// texts cut by the caller). The planner caps neither list: an active sprint can inherit every unfinished story of an
/// epic promised before it. In a function of its own, like `get_epic`'s, so the bound is tested on a sprint built in
/// memory. The number of goals and demo stories is not capped here; the last guard in `call_tool` holds for those.
fn bounded(mut view: SprintViewDto) -> GetSprintResult {
    // Last: the answer with no row of either list sent and all of them counted (its baseline); then the sprint's own
    // promises, which are fitted first and keep their share; then the earlier, unfinished ones, which take what is left.
    let mut promises = std::mem::take(&mut view.promises);
    let mut earlier = std::mem::take(&mut view.earlier_unfinished);
    let mut result = GetSprintResult {
        promises_omitted: promises.len(),
        earlier_unfinished_omitted: earlier.len(),
        view,
    };
    result.promises_omitted = bound_rows(&mut promises, sent_bytes(&result));
    result.view.promises = promises;
    result.earlier_unfinished_omitted = bound_rows(&mut earlier, sent_bytes(&result));
    result.view.earlier_unfinished = earlier;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A promise row whose title is 200 four-byte characters, the longest a title may be: 800 bytes of text.
    fn row(n: usize, state: &str) -> Value {
        json!({"key": format!("TST-{n}"), "title": "𝄞".repeat(200), "on": "2026-11-10", "to": null,
               "holder": "epic", "epic_key": "TST-1", "state": state, "done_on": null, "days": null})
    }

    fn view(promises: usize, earlier: usize) -> SprintViewDto {
        serde_json::from_value(json!({
            "sprint": {"id": 2, "state": "active", "starts_on": "2026-11-12", "ends_on": "2026-11-24",
                       "opened_at": "2026-11-12T09:00:00Z", "closed_at": null, "version": 1, "goals": [],
                       "warnings": []},
            "counts": {"goals": [], "completed": 0, "upkeep_completed": 0},
            "upkeep_line": 20,
            "demo": [],
            "promises": (0..promises).map(|n| row(1_000 + n, "open")).collect::<Vec<_>>(),
            "promises_after": "2026-11-10",
            "earlier_unfinished": (0..earlier).map(|n| row(2_000 + n, "overdue")).collect::<Vec<_>>()
        }))
        .unwrap()
    }

    /// Codex's case on PR 98: an active sprint with no goals and nothing due in its range still inherits 100
    /// unfinished stories of one epic promised before it. Their rows alone are over the limit of one answer, so the
    /// call would fail and the caller lose the sprint's dates and counts too. The rows are fitted and counted instead.
    #[test]
    fn a_sprint_with_100_long_earlier_promises_fits_one_answer() {
        let limit = crate::mcp::tools::MAX_SENT;
        let whole = view(0, 100);
        assert!(
            serde_json::to_value(&whole).unwrap().to_string().len() > limit,
            "the control: the view as the API sends it is over the limit"
        );
        let sent = bounded(whole);
        let kept = &sent.view.earlier_unfinished;
        assert!(!kept.is_empty() && kept.len() < 100, "{} sent", kept.len());
        assert_eq!(
            kept.len() + sent.earlier_unfinished_omitted,
            100,
            "every row is either sent or counted"
        );
        assert_eq!(kept[0].key.to_string(), "TST-2000", "the first are kept");
        assert_eq!(sent.promises_omitted, 0);
        let bytes = serde_json::to_value(&sent).unwrap().to_string().len();
        assert!(bytes <= limit, "{bytes} bytes");
        assert!(
            bytes > limit - 2_000,
            "and the room is used, to within one row: {bytes} bytes"
        );
    }

    /// Both lists over the limit: the sprint's own promises are fitted first and keep their share; the earlier,
    /// unfinished ones take what is left, here nothing. More than 200 rows are capped at 200 before they are fitted.
    #[test]
    fn the_sprint_s_own_promises_come_before_the_earlier_ones() {
        let sent = bounded(view(250, 30));
        let kept = sent.view.promises.len();
        assert!(kept > 0 && kept < 200, "{kept} sent");
        assert_eq!(kept + sent.promises_omitted, 250);
        assert_eq!(
            (
                sent.view.earlier_unfinished.len(),
                sent.earlier_unfinished_omitted
            ),
            (0, 30)
        );
        let bytes = serde_json::to_value(&sent).unwrap().to_string().len();
        assert!(bytes <= crate::mcp::tools::MAX_SENT, "{bytes} bytes");
    }

    /// A small sprint is sent whole, with nothing counted as left out.
    #[test]
    fn a_small_sprint_is_sent_whole() {
        let whole = view(3, 2);
        let sent = bounded(whole.clone());
        assert_eq!(sent.view, whole);
        assert_eq!(
            (sent.promises_omitted, sent.earlier_unfinished_omitted),
            (0, 0)
        );
    }
}
