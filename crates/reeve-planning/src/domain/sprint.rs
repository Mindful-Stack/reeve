//! Sprints and goals (kb/ADR-0014): pure rules and the summary computation. No I/O and no clock: every instant comes
//! from the handler's `Ctx.now`.
use super::decision::RequiredDecision;
use super::items::{DiscoveryMark, Epic, Initiative, Story};
use super::readiness::{DecisionFact, decision_reason};
use chrono::{DateTime, Days, NaiveDate, Utc};
use reeve_protocol::{
    ClosureKind, Confidence, DeliveryState, GoalVia, ItemType, Key, Reason, Resolution,
    SprintState, SprintWarning, Verdict,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Sprint {
    pub id: i64,
    pub state: SprintState,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub opened_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Goal {
    pub id: i64,
    pub sprint_id: i64,
    pub outcome: String,
    pub check: String,
    pub owner: String,
    pub notes: String,
    pub confidence: Option<Confidence>,
    pub confidence_note: Option<String>,
    pub confidence_at: Option<DateTime<Utc>>,
    pub suggested_confidence: Option<Confidence>,
    pub suggested_note: Option<String>,
    pub suggested_at: Option<DateTime<Utc>>,
    pub suggested_by: Option<String>,
    pub verdict: Option<Verdict>,
    pub verdict_note: Option<String>,
    pub version: i64,
    /// When the goal was created (stored since `1008_sprints.sql`): the draft panel's "Waiting since".
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalLink {
    pub goal_id: i64,
    pub item_key: Key,
}

/// What `summarise` needs of one story: its place in the hierarchy and its two timestamps.
#[derive(Debug, Clone)]
pub struct StoryTimes {
    pub key: Key,
    pub title: String,
    pub epic: Option<Key>,
    pub initiative: Option<Key>,
    pub delivery: DeliveryState,
    pub resolution: Option<Resolution>,
    pub started_at: Option<DateTime<Utc>>,
    pub done_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Open,
    Close,
    AddGoal,
    EditGoal,
    RemoveGoal,
    Confidence,
    Suggest,
    Link,
    Unlink,
}

/// The one table of which write each state allows; every cell is explicit, so a new `Op` or state fails to compile.
/// Interactive-only is checked separately (it depends on the caller).
///
/// `(Active, Op::Open)` is a backstop only: opening targets the draft, and "a sprint is already active" really comes
/// from the partial unique index (23505 mapped to `sprint_active`), so handlers must not rely on this cell alone.
pub fn allow(state: SprintState, op: Op) -> Result<(), Reason> {
    use SprintState::*;
    match (state, op) {
        (Draft, Op::Open) => Ok(()),
        (Draft, Op::Close) => Err(Reason::SprintNotActive),
        (Draft, Op::AddGoal) => Ok(()),
        (Draft, Op::EditGoal) => Ok(()),
        (Draft, Op::RemoveGoal) => Ok(()),
        (Draft, Op::Confidence) => Err(Reason::SprintNotActive),
        (Draft, Op::Suggest) => Err(Reason::SprintNotActive),
        (Draft, Op::Link) => Ok(()),
        (Draft, Op::Unlink) => Ok(()),
        (Active, Op::Open) => Err(Reason::SprintActive),
        (Active, Op::Close) => Ok(()),
        (Active, Op::AddGoal) => Ok(()),
        (Active, Op::EditGoal) => Ok(()),
        (Active, Op::RemoveGoal) => Err(Reason::SprintNotDraft),
        (Active, Op::Confidence) => Ok(()),
        (Active, Op::Suggest) => Ok(()),
        (Active, Op::Link) => Ok(()),
        (Active, Op::Unlink) => Ok(()),
        (
            Closed,
            Op::Open
            | Op::Close
            | Op::AddGoal
            | Op::EditGoal
            | Op::RemoveGoal
            | Op::Confidence
            | Op::Suggest
            | Op::Link
            | Op::Unlink,
        ) => Err(Reason::SprintClosed),
    }
}

/// A new draft's dates: from the active sprint's end when there is one, else from today; one configured length long.
pub fn draft_dates(
    active_ends_on: Option<NaiveDate>,
    now: DateTime<Utc>,
    length_days: u32,
) -> (NaiveDate, NaiveDate) {
    let starts = active_ends_on.unwrap_or(now.date_naive());
    (starts, starts + Days::new(length_days.into()))
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SprintDatesError {
    #[error("ends_on {ends} must be after {starts}")]
    EndNotAfterStart { starts: NaiveDate, ends: NaiveDate },
}

/// The dates an opened sprint shows: today (UTC, from `Ctx.now`) to the given end or one configured length later.
pub fn open_dates(
    now: DateTime<Utc>,
    ends_on: Option<NaiveDate>,
    length_days: u32,
) -> Result<(NaiveDate, NaiveDate), SprintDatesError> {
    let starts = now.date_naive();
    let ends = ends_on.unwrap_or(starts + Days::new(length_days.into()));
    if ends <= starts {
        return Err(SprintDatesError::EndNotAfterStart { starts, ends });
    }
    Ok((starts, ends))
}

pub fn warnings(goal_count: usize) -> Vec<SprintWarning> {
    match goal_count {
        0 => vec![SprintWarning::NoGoals],
        1..=3 => vec![],
        _ => vec![SprintWarning::MoreThanThreeGoals],
    }
}

/// Which goals a story serves: links to it, to its epic or to its epic's initiative. The nearest link wins `via`.
pub fn serves(s: &StoryTimes, links: &[GoalLink]) -> Vec<(i64, GoalVia)> {
    serving(&s.key, s.epic.as_ref(), s.initiative.as_ref(), links)
}

/// `serves` over a story's lineage: its own key, its epic and that epic's initiative.
fn serving(
    story: &Key,
    epic: Option<&Key>,
    initiative: Option<&Key>,
    links: &[GoalLink],
) -> Vec<(i64, GoalVia)> {
    let mut out: Vec<(i64, GoalVia)> = Vec::new();
    for (k, via) in [
        (Some(story), GoalVia::Story),
        (epic, GoalVia::Epic),
        (initiative, GoalVia::Initiative),
    ] {
        let Some(k) = k else { continue };
        for l in links.iter().filter(|l| &l.item_key == k) {
            if !out.iter().any(|(g, _)| *g == l.goal_id) {
                out.push((l.goal_id, via));
            }
        }
    }
    out
}

/// One goal's gates: what its work waits on, derived on read and never stored (kb/ADR-0014 R6, kb/ADR-0027 R1).
#[derive(Debug, Clone, PartialEq)]
pub struct GoalGates {
    pub goal_id: i64,
    /// Each link's initiative (an initiative itself, an epic's, a story's epic's), once, in link order.
    pub initiatives: Vec<Key>,
    /// The goal's initiatives, then its epics, each by key number, that lack the discovery mark (kb/ADR-0002 R3).
    pub discoveries: Vec<DiscoveryGate>,
    /// The goal's decisions that are open and not satisfied, by decision id, each with its readiness reason.
    pub decisions: Vec<DecisionGate>,
    /// Every initiative and epic among the goal's items; the marked ones are this less `discoveries`.
    pub discovery_total: u32,
    /// Every decision on the goal's items and stories, withdrawn ones excluded (kb/ADR-0013 R3); the decided ones are
    /// this less `decisions`.
    pub decisions_total: u32,
}

/// An initiative or epic among a goal's items without its discovery mark.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveryGate {
    pub key: Key,
    pub item: ItemType,
    pub title: String,
    /// The goal's todo stories whose discovery item this is (`discovery_item`): the goal's share of what the queue's
    /// discovery row for the same item holds.
    pub holds: u32,
}

/// An open, unsatisfied decision among a goal's decisions: the item it is on and the reason `decision_reason` gives.
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionGate {
    pub on: Key,
    pub reason: Reason,
    /// The goal's todo stories under `on`, or `on` itself when it is a story.
    pub holds: u32,
}

/// A story's discovery item: the nearest item above it without its discovery mark, which its readiness names first
/// (`compute_readiness` lists the epic, then the epic's initiative). None when both are marked or it has no epic.
fn discovery_item<'a>(
    s: &Story,
    epic: &std::collections::HashMap<&Key, &'a Epic>,
    initiative: &std::collections::HashMap<&Key, &'a Initiative>,
) -> Option<&'a Key> {
    let e = *epic.get(s.epic()?)?;
    if e.discovery().is_none() {
        return Some(e.key());
    }
    let i = *initiative.get(e.initiative()?)?;
    i.discovery().is_none().then(|| i.key())
}

/// Each goal's gates, in `goals` order. A goal's items are a linked initiative and its epics, a linked epic and its
/// initiative, and a linked story's epic and that epic's initiative; a linked story itself is one of the goal's
/// stories, not an item. Its stories are the ones `serves` gives it (through `serving`), done ones included but not
/// those resolved as dropped (never delivered, as `summarise` skips them): ancestors widen the items, never the stories. A discovery gate
/// is an initiative or epic among the items without its mark, whatever its horizon, as readiness treats every
/// ancestor. The goal's decisions are those on its items and stories, withdrawn ones excluded; a gate is one for which
/// `decision_reason` gives a reason. A link to an item that no longer exists adds nothing. Nothing here reads urgency
/// (kb/ADR-0024 R7). `links` must be in key-number order per goal, as `SprintRepo::links_of_in` returns them: the fold
/// trusts it, and a goal's `initiatives` follow it. Each gate counts the goal's todo stories it holds (`holds`); within
/// `discoveries` and within `decisions` the gates go by `holds`, most first, then initiatives before epics by key
/// number, and decisions by id.
pub fn goal_gates(
    goals: &[i64],
    links: &[GoalLink],
    items: (&[Initiative], &[Epic], &[Story]),
    decisions: &[RequiredDecision],
    fact: impl Fn(&RequiredDecision) -> DecisionFact,
) -> Vec<GoalGates> {
    use std::collections::{HashMap, HashSet};
    let (initiatives, epics, stories) = items;
    let initiative: HashMap<&Key, &Initiative> = initiatives.iter().map(|i| (i.key(), i)).collect();
    let epic: HashMap<&Key, &Epic> = epics.iter().map(|e| (e.key(), e)).collect();
    let story: HashMap<&Key, &Story> = stories.iter().map(|s| (s.key(), s)).collect();
    let facts: Vec<DecisionFact> = decisions.iter().map(&fact).collect();
    // The stories each goal serves, from `serving`, dropped ones left out.
    let mut served: HashMap<i64, Vec<&Story>> = HashMap::new();
    for s in stories {
        if s.resolution() == Some(Resolution::Dropped) {
            continue; // never delivered, as `summarise` skips it
        }
        let initiative_of = s
            .epic()
            .and_then(|e| epic.get(e).copied())
            .and_then(Epic::initiative);
        for (g, _) in serving(s.key(), s.epic(), initiative_of, links) {
            served.entry(g).or_default().push(s);
        }
    }
    goals
        .iter()
        .map(|&goal_id| {
            let mut goal_items: HashSet<&Key> = HashSet::new();
            let mut goal_initiatives: Vec<Key> = Vec::new();
            for l in links.iter().filter(|l| l.goal_id == goal_id) {
                let k = &l.item_key;
                let parent: Option<&Key> = if initiative.contains_key(k) {
                    goal_items.extend(
                        epics
                            .iter()
                            .filter(|e| e.initiative() == Some(k))
                            .map(Epic::key),
                    );
                    Some(k)
                } else if let Some(e) = epic.get(k).copied() {
                    e.initiative()
                } else if let Some(s) = story.get(k).copied() {
                    goal_items.extend(s.epic());
                    s.epic()
                        .and_then(|e| epic.get(e).copied())
                        .and_then(Epic::initiative)
                } else {
                    continue; // removed since it was linked
                };
                if !story.contains_key(k) {
                    goal_items.insert(k); // a linked story is one of the goal's stories, not an item
                }
                if let Some(i) = parent {
                    goal_items.insert(i);
                    if !goal_initiatives.contains(i) {
                        goal_initiatives.push(i.clone());
                    }
                }
            }
            // "Held" is planning.md's word: a served story that is todo. Started and done ones are not held, and
            // dropped ones were never served.
            let todo: Vec<&Story> = served
                .get(&goal_id)
                .into_iter()
                .flatten()
                .copied()
                .filter(|s| s.delivery() == DeliveryState::Todo)
                .collect();
            let holds_discovery = |k: &Key| {
                todo.iter()
                    .filter(|s| discovery_item(s, &epic, &initiative) == Some(k))
                    .count() as u32
            };
            let holds_decision = |on: &Key| {
                todo.iter()
                    .filter(|s| {
                        s.key() == on
                            || s.epic() == Some(on)
                            || s.epic()
                                .and_then(|e| epic.get(e).copied())
                                .and_then(Epic::initiative)
                                == Some(on)
                    })
                    .count() as u32
            };
            let mut sorted: Vec<&Key> = goal_items.iter().copied().collect();
            sorted.sort_by_key(|k| (k.number(), k.to_string()));
            let mut discoveries = Vec::new();
            let mut discovery_total = 0u32;
            for k in &sorted {
                if let Some(i) = initiative.get(*k).copied() {
                    discovery_total += 1;
                    if i.discovery().is_none() {
                        discoveries.push(DiscoveryGate {
                            key: (*k).clone(),
                            item: ItemType::Initiative,
                            title: i.title().to_owned(),
                            holds: holds_discovery(k),
                        });
                    }
                }
            }
            for k in &sorted {
                if let Some(e) = epic.get(*k).copied() {
                    discovery_total += 1;
                    if e.discovery().is_none() {
                        discoveries.push(DiscoveryGate {
                            key: (*k).clone(),
                            item: ItemType::Epic,
                            title: e.title().to_owned(),
                            holds: holds_discovery(k),
                        });
                    }
                }
            }
            let mut under = goal_items;
            under.extend(served.get(&goal_id).into_iter().flatten().map(|s| s.key()));
            let mut gates = Vec::new();
            let mut decisions_total = 0u32;
            for (d, f) in decisions.iter().zip(&facts) {
                let withdrawn = d
                    .closed()
                    .is_some_and(|c| matches!(c.kind, Some(ClosureKind::Withdrawn)));
                if withdrawn || !under.contains(d.on()) {
                    continue;
                }
                decisions_total += 1;
                if let Some(reason) = decision_reason(f) {
                    gates.push(DecisionGate {
                        on: d.on().clone(),
                        reason,
                        holds: holds_decision(d.on()),
                    });
                }
            }
            // By what each holds, most first, then today's order (initiatives before epics by key number; decisions by
            // id). The sorts are stable.
            discoveries.sort_by_key(|d| std::cmp::Reverse(d.holds));
            gates.sort_by_key(|g| (std::cmp::Reverse(g.holds), g.reason.decision_id()));
            GoalGates {
                goal_id,
                initiatives: goal_initiatives,
                discoveries,
                decisions: gates,
                discovery_total,
                decisions_total,
            }
        })
        .collect()
}

/// Whether an initiative with `horizon` is in the first horizon bucket (kb/ADR-0016 R2): the one rule the queue, the
/// goals' initiatives and the bucket list all use. Never without a configured bucket.
pub fn is_first_bucket(first_bucket: Option<&str>, horizon: &str) -> bool {
    first_bucket == Some(horizon)
}

/// An initiative a goal reaches, with what a client shows beside the goal.
#[derive(Debug, Clone, PartialEq)]
pub struct ReachedInitiative {
    pub key: Key,
    pub title: String,
    pub horizon: String,
    pub in_first_bucket: bool,
}

/// One goal's planning read: its gates with the initiatives it reaches resolved (a view of `GoalGates`).
#[derive(Debug, Clone, PartialEq)]
pub struct PlanningGoal {
    pub goal_id: i64,
    pub initiatives: Vec<ReachedInitiative>,
    pub discoveries: Vec<DiscoveryGate>,
    pub decisions: Vec<DecisionGate>,
    pub discovery_total: u32,
    pub decisions_total: u32,
}

/// `gates` with each reached initiative resolved against `initiatives` (the snapshot `goal_gates` read them from).
/// `goal_gates` stays horizon-blind; the first-bucket mark is set here.
pub fn planning_goals(
    gates: Vec<GoalGates>,
    initiatives: &[Initiative],
    first_bucket: Option<&str>,
) -> Vec<PlanningGoal> {
    let by_key: std::collections::HashMap<&Key, &Initiative> =
        initiatives.iter().map(|i| (i.key(), i)).collect();
    gates
        .into_iter()
        .map(|g| PlanningGoal {
            goal_id: g.goal_id,
            initiatives: g
                .initiatives
                .iter()
                .map(|k| {
                    let i = by_key
                        .get(k)
                        .expect("goal_gates names only initiatives of the snapshot it was given");
                    ReachedInitiative {
                        key: i.key().clone(),
                        title: i.title().to_owned(),
                        horizon: i.horizon().to_owned(),
                        in_first_bucket: is_first_bucket(first_bucket, i.horizon()),
                    }
                })
                .collect(),
            discoveries: g.discoveries,
            decisions: g.decisions,
            discovery_total: g.discovery_total,
            decisions_total: g.decisions_total,
        })
        .collect()
}

/// A goal that reaches a bucket initiative.
#[derive(Debug, Clone, PartialEq)]
pub struct BucketGoal {
    pub id: i64,
    pub outcome: String,
    /// In the active sprint (false: in the draft).
    pub active: bool,
}

/// One initiative of the first horizon bucket with what a client shows: title, target month, discovery mark and the
/// goals whose links reach it.
#[derive(Debug, Clone, PartialEq)]
pub struct BucketInitiative {
    pub key: Key,
    pub title: String,
    pub target_month: Option<String>,
    pub discovery: Option<DiscoveryMark>,
    /// The active sprint's goals first, then the draft's; by id inside each.
    pub goals: Vec<BucketGoal>,
}

/// The initiatives whose horizon is `first_bucket`, each with the goals that reach it, for display beside the goals:
/// goals and horizons do not set each other (kb/ADR-0026, Consequences), so nothing here is a rule about either. The
/// order is target month, earliest first, none last; then title by code point; then key number. A goal reaches an
/// initiative when its gates name it (`GoalGates::initiatives`, from `goal_gates`). A month that is not a real
/// `YYYY-MM` month ranks as none. `goals` is expected to hold the active and the draft sprint's goals (any goal not in
/// the active sprint sorts after it). `first_bucket` is the configured name (kb/ADR-0016 R2), passed in: this function
/// knows no configuration. Nothing here reads urgency (kb/ADR-0024 R7).
pub fn first_bucket_initiatives(
    first_bucket: &str,
    initiatives: &[Initiative],
    gates: &[GoalGates],
    goals: &[Goal],
    active_sprint: Option<i64>,
) -> Vec<BucketInitiative> {
    let mut bucket: Vec<&Initiative> = initiatives
        .iter()
        .filter(|i| is_first_bucket(Some(first_bucket), i.horizon()))
        .collect();
    bucket.sort_by_key(|i| {
        let month = i.target_month().and_then(super::queue::real_month);
        (month.is_none(), month, i.title(), i.key().number())
    });
    bucket
        .into_iter()
        .map(|i| {
            let mut reaching: Vec<&Goal> = goals
                .iter()
                .filter(|g| {
                    gates
                        .iter()
                        .any(|x| x.goal_id == g.id && x.initiatives.contains(i.key()))
                })
                .collect();
            reaching.sort_by_key(|g| (Some(g.sprint_id) != active_sprint, g.id));
            BucketInitiative {
                key: i.key().clone(),
                title: i.title().to_owned(),
                target_month: i.target_month().map(str::to_owned),
                discovery: i.discovery().cloned(),
                goals: reaching
                    .iter()
                    .map(|g| BucketGoal {
                        id: g.id,
                        outcome: g.outcome.clone(),
                        active: Some(g.sprint_id) == active_sprint,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// One goal's counts over a sprint's window (kb/ADR-0014 R2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoalProgress {
    pub goal_id: i64,
    pub completed: u32,
    pub in_flight: u32,
    pub todo: u32,
    pub in_review: u32,
    /// Live: recomputed on every read from the decisions open now.
    pub blocked_decisions: u32,
}

/// The sprint's counts: what `summarise` folds, what the sprint view serves and what the `closed` entry carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SprintCounts {
    pub goals: Vec<GoalProgress>,
    pub completed: u32,
    pub upkeep_completed: u32,
}

/// A story completed inside the sprint's demo window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoStory {
    pub key: Key,
    pub title: String,
}

/// The counts and the demo list (oldest completion first).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub counts: SprintCounts,
    pub demo: Vec<DemoStory>,
}

/// Stories are read once and folded here; `blocked` maps an unfinished story to the decision ids in its readiness
/// reasons. The window is `[from, to)`: a completion exactly at `to` belongs to the next sprint (kb/ADR-0014 R2).
pub fn summarise(
    goal_ids: &[i64],
    links: &[GoalLink],
    stories: &[StoryTimes],
    blocked: &std::collections::HashMap<Key, Vec<i64>>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Summary {
    let completed = |s: &StoryTimes| s.resolution == Some(Resolution::Completed);
    let completed_inside =
        |s: &StoryTimes| completed(s) && s.done_at.is_some_and(|t| t >= from && t < to);
    let mut goals: Vec<GoalProgress> = goal_ids
        .iter()
        .map(|&goal_id| GoalProgress {
            goal_id,
            ..Default::default()
        })
        .collect();
    let mut decisions: Vec<std::collections::BTreeSet<i64>> =
        vec![Default::default(); goal_ids.len()];
    let mut out = Summary::default();
    for s in stories {
        // Imported stories are completed with no `done_at`: history, like any completion before the window.
        let before = completed(s) && s.done_at.is_none_or(|t| t < from);
        if before || s.resolution == Some(Resolution::Dropped) {
            continue; // history, or never delivered: not this sprint's work
        }
        let mut served = serves(s, links);
        served.retain(|(g, _)| goal_ids.contains(g)); // only this sprint's goals count
        if completed_inside(s) {
            out.counts.completed += 1;
            if served.is_empty() {
                out.counts.upkeep_completed += 1;
            }
        }
        for (gid, _) in &served {
            let Some(i) = goal_ids.iter().position(|g| g == gid) else {
                continue;
            };
            let g = &mut goals[i];
            if completed_inside(s) {
                g.completed += 1;
            } else if s.started_at.is_some_and(|t| t < to) {
                // Not completed inside the window and not before it, so unfinished at `to`: in flight (at close).
                g.in_flight += 1;
                if matches!(s.delivery, DeliveryState::InReview | DeliveryState::Testing) {
                    g.in_review += 1;
                }
            } else {
                g.todo += 1;
            }
            if s.delivery != DeliveryState::Done {
                decisions[i].extend(blocked.get(&s.key).into_iter().flatten().copied());
            }
        }
    }
    for (g, d) in goals.iter_mut().zip(&decisions) {
        g.blocked_decisions = d.len() as u32;
    }
    let demo_from = from.max(to - chrono::Duration::days(7));
    let mut demo: Vec<&StoryTimes> = stories
        .iter()
        .filter(|s| completed(s) && s.done_at.is_some_and(|t| t >= demo_from && t < to))
        .collect();
    demo.sort_by_key(|s| s.done_at);
    out.demo = demo
        .into_iter()
        .map(|s| DemoStory {
            key: s.key.clone(),
            title: s.title.clone(),
        })
        .collect();
    out.counts.goals = goals;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::decision::Closed;
    use crate::domain::items::DiscoveryMark;
    use crate::domain::readiness::decision_fact;
    use chrono::{NaiveDate, TimeZone, Utc};
    use reeve_protocol::{CheckResult, Kind};

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }
    fn t(day: u32, h: u32) -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, day, h, 0, 0).unwrap()
    }

    #[test]
    fn a_new_draft_starts_where_the_active_sprint_ends() {
        assert_eq!(
            draft_dates(Some(d(2026, 11, 17)), t(3, 18), 14),
            (d(2026, 11, 17), d(2026, 12, 1))
        );
        assert_eq!(
            draft_dates(None, t(3, 18), 14),
            (d(2026, 11, 3), d(2026, 11, 17))
        );
    }

    #[test]
    fn opening_dates_run_from_today_unless_an_end_is_given() {
        assert_eq!(
            open_dates(t(3, 18), None, 14).unwrap(),
            (d(2026, 11, 3), d(2026, 11, 17))
        );
        assert_eq!(
            open_dates(t(3, 18), Some(d(2026, 11, 20)), 14).unwrap(),
            (d(2026, 11, 3), d(2026, 11, 20))
        );
        assert!(open_dates(t(3, 18), Some(d(2026, 11, 3)), 14).is_err());
    }

    #[test]
    fn writes_follow_the_state() {
        use Op::*;
        use reeve_protocol::{Reason as R, SprintState::*};
        let ops = [
            Open, Close, AddGoal, EditGoal, RemoveGoal, Confidence, Suggest, Link, Unlink,
        ];
        // Rows: Draft, Active, Closed; columns in `ops` order.
        let ok = Ok(());
        let expected: [(_, [Result<(), R>; 9]); 3] = [
            (
                Draft,
                [
                    ok.clone(),
                    Err(R::SprintNotActive),
                    ok.clone(),
                    ok.clone(),
                    ok.clone(),
                    Err(R::SprintNotActive),
                    Err(R::SprintNotActive),
                    ok.clone(),
                    ok.clone(),
                ],
            ),
            (
                Active,
                [
                    Err(R::SprintActive),
                    ok.clone(),
                    ok.clone(),
                    ok.clone(),
                    Err(R::SprintNotDraft),
                    ok.clone(),
                    ok.clone(),
                    ok.clone(),
                    ok.clone(),
                ],
            ),
            (Closed, std::array::from_fn(|_| Err(R::SprintClosed))),
        ];
        for (state, row) in expected {
            for (op, want) in ops.iter().zip(row) {
                assert_eq!(allow(state, *op), want, "{state:?} {op:?}");
            }
        }
    }

    fn k(s: &str) -> Key {
        s.parse().unwrap()
    }
    fn demo_keys(s: &Summary) -> Vec<Key> {
        s.demo.iter().map(|d| d.key.clone()).collect()
    }
    #[allow(clippy::type_complexity)]
    fn st(
        key: &str,
        epic: Option<&str>,
        delivery: DeliveryState,
        res: Option<Resolution>,
        started: Option<(u32, u32)>,
        done: Option<(u32, u32)>,
    ) -> StoryTimes {
        StoryTimes {
            key: k(key),
            title: key.into(),
            epic: epic.map(k),
            initiative: None,
            delivery,
            resolution: res,
            started_at: started.map(|(d, h)| t(d, h)),
            done_at: done.map(|(d, h)| t(d, h)),
        }
    }

    #[test]
    fn summary_counts_completions_inside_the_window_only() {
        use DeliveryState::*;
        use Resolution::*;
        let links = vec![GoalLink {
            goal_id: 1,
            item_key: k("ABC-10"),
        }]; // an epic
        let stories = vec![
            st(
                "ABC-11",
                Some("ABC-10"),
                Done,
                Some(Completed),
                Some((4, 12)),
                Some((6, 12)),
            ), // goal, completed in the sprint
            st(
                "ABC-12",
                Some("ABC-10"),
                InReview,
                None,
                Some((5, 12)),
                None,
            ), // goal, in flight (and in review)
            st("ABC-13", Some("ABC-10"), Todo, None, None, None), // goal, todo
            st(
                "ABC-14",
                None,
                Done,
                Some(Completed),
                Some((4, 12)),
                Some((5, 12)),
            ), // upkeep, completed
            st("ABC-15", None, InProgress, None, Some((5, 12)), None), // upkeep, started not completed: not in the share
            st(
                "ABC-16",
                Some("ABC-10"),
                Done,
                Some(Dropped),
                Some((4, 12)),
                Some((5, 12)),
            ), // dropped: left out
            st(
                "ABC-17",
                Some("ABC-10"),
                Done,
                Some(Completed),
                Some((1, 12)),
                Some((2, 12)),
            ), // before the window: left out
            st(
                "ABC-18",
                Some("ABC-10"),
                Done,
                Some(Completed),
                Some((6, 12)),
                Some((12, 12)),
            ), // after the close: in flight at close
        ];
        let blocked = std::collections::HashMap::from([(k("ABC-13"), vec![7_i64, 7, 9])]);
        // Window 3 Nov 18:00 to 11 Nov 18:00 (a closed sprint); the demo list covers its last seven days (from 4 Nov 18:00).
        let s = summarise(&[1], &links, &stories, &blocked, t(3, 18), t(11, 18));
        let g = &s.counts.goals[0];
        assert_eq!(
            (
                g.completed,
                g.in_flight,
                g.todo,
                g.in_review,
                g.blocked_decisions
            ),
            (1, 2, 1, 1, 2)
        );
        assert_eq!((s.counts.completed, s.counts.upkeep_completed), (2, 1));
        assert_eq!(
            s.demo.iter().map(|d| d.key.to_string()).collect::<Vec<_>>(),
            vec!["ABC-14", "ABC-11"]
        );
    }

    #[test]
    fn the_window_is_half_open_and_a_boundary_completion_belongs_to_the_next_sprint() {
        use DeliveryState::*;
        use Resolution::*;
        let links = vec![GoalLink {
            goal_id: 1,
            item_key: k("ABC-10"),
        }];
        let at_open = st(
            "ABC-1",
            Some("ABC-10"),
            Done,
            Some(Completed),
            Some((1, 12)),
            Some((3, 18)),
        );
        let at_close = st(
            "ABC-2",
            Some("ABC-10"),
            Done,
            Some(Completed),
            Some((4, 12)),
            Some((11, 18)),
        );
        let stories = [at_open, at_close];
        let none = Default::default();
        // The first sprint: [3 Nov 18:00, 11 Nov 18:00). ABC-1 completes at its opening (inside); ABC-2 at its close (outside).
        let first = summarise(&[1], &links, &stories, &none, t(3, 18), t(11, 18));
        assert_eq!(first.counts.completed, 1);
        assert_eq!(first.counts.goals[0].completed, 1);
        assert_eq!(first.counts.goals[0].in_flight, 1); // ABC-2 started inside, not completed by the close
        assert!(first.demo.is_empty()); // ABC-1 is older than the last seven days, ABC-2 is outside
        // The next sprint: [11 Nov 18:00, 15 Nov 18:00). ABC-2 counts here; ABC-1 is history.
        let next = summarise(&[1], &links, &stories, &none, t(11, 18), t(15, 18));
        assert_eq!(next.counts.completed, 1);
        assert_eq!(next.counts.goals[0].completed, 1);
        assert_eq!(next.counts.goals[0].in_flight, 0);
        assert_eq!(next.counts.goals[0].todo, 0);
        assert_eq!(demo_keys(&next), vec![k("ABC-2")]);
    }

    #[test]
    fn a_story_started_at_the_close_is_not_in_flight() {
        let links = vec![GoalLink {
            goal_id: 1,
            item_key: k("ABC-10"),
        }];
        let late = st(
            "ABC-1",
            Some("ABC-10"),
            DeliveryState::InProgress,
            None,
            Some((11, 18)),
            None,
        );
        let s = summarise(
            &[1],
            &links,
            &[late],
            &Default::default(),
            t(3, 18),
            t(11, 18),
        );
        assert_eq!(
            (s.counts.goals[0].in_flight, s.counts.goals[0].todo),
            (0, 1)
        );
    }

    #[test]
    fn a_completed_story_without_a_completion_time_is_history() {
        // Imported stories are Done/Completed with no done_at: never todo, never counted.
        let links = vec![GoalLink {
            goal_id: 1,
            item_key: k("ABC-10"),
        }];
        let imported = st(
            "ABC-1",
            Some("ABC-10"),
            DeliveryState::Done,
            Some(Resolution::Completed),
            None,
            None,
        );
        let s = summarise(
            &[1],
            &links,
            &[imported],
            &Default::default(),
            t(3, 18),
            t(11, 18),
        );
        let g = &s.counts.goals[0];
        assert_eq!(
            (g.completed, g.in_flight, g.todo, s.counts.completed),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn a_story_serving_two_goals_counts_once_in_the_totals_and_once_per_goal() {
        use DeliveryState::Done;
        use Resolution::Completed;
        let links = vec![
            GoalLink {
                goal_id: 1,
                item_key: k("ABC-1"),
            },
            GoalLink {
                goal_id: 2,
                item_key: k("ABC-10"),
            },
        ];
        let both = st(
            "ABC-1",
            Some("ABC-10"),
            Done,
            Some(Completed),
            Some((4, 12)),
            Some((5, 12)),
        );
        let s = summarise(
            &[1, 2],
            &links,
            &[both],
            &Default::default(),
            t(3, 18),
            t(11, 18),
        );
        assert_eq!((s.counts.completed, s.counts.upkeep_completed), (1, 0));
        assert_eq!(
            (s.counts.goals[0].completed, s.counts.goals[1].completed),
            (1, 1)
        );
    }

    #[test]
    fn the_demo_list_never_reaches_before_a_short_window() {
        use DeliveryState::Done;
        use Resolution::Completed;
        let before = st(
            "ABC-1",
            None,
            Done,
            Some(Completed),
            Some((1, 12)),
            Some((3, 12)),
        );
        let inside = st(
            "ABC-2",
            None,
            Done,
            Some(Completed),
            Some((3, 12)),
            Some((4, 12)),
        );
        let s = summarise(
            &[],
            &[],
            &[before, inside],
            &Default::default(),
            t(3, 18),
            t(6, 18),
        );
        assert_eq!(demo_keys(&s), vec![k("ABC-2")]);
    }

    #[test]
    fn blocked_decisions_come_from_unfinished_stories_and_testing_is_in_review() {
        use DeliveryState::*;
        let links = vec![GoalLink {
            goal_id: 1,
            item_key: k("ABC-10"),
        }];
        let testing = st("ABC-1", Some("ABC-10"), Testing, None, Some((4, 12)), None);
        // Completed after the close (day 12, the window ends day 11): in flight at close, but Done now, so its decision
        // (8) is not counted; only unfinished stories add to blocked_decisions.
        let finished_later = st(
            "ABC-2",
            Some("ABC-10"),
            Done,
            Some(Resolution::Completed),
            Some((5, 12)),
            Some((12, 12)),
        );
        let blocked =
            std::collections::HashMap::from([(k("ABC-1"), vec![7_i64]), (k("ABC-2"), vec![8_i64])]);
        let s = summarise(
            &[1],
            &links,
            &[testing, finished_later],
            &blocked,
            t(3, 18),
            t(11, 18),
        );
        let g = &s.counts.goals[0];
        assert_eq!((g.in_flight, g.in_review, g.blocked_decisions), (2, 1, 1));
    }

    #[test]
    fn upkeep_is_decided_against_this_sprints_goals() {
        use DeliveryState::Done;
        use Resolution::Completed;
        // The link belongs to goal 9, which is not one of this sprint's goals: the story is upkeep here.
        let links = vec![GoalLink {
            goal_id: 9,
            item_key: k("ABC-1"),
        }];
        let story = st(
            "ABC-1",
            None,
            Done,
            Some(Completed),
            Some((4, 12)),
            Some((5, 12)),
        );
        let s = summarise(
            &[1],
            &links,
            &[story],
            &Default::default(),
            t(3, 18),
            t(11, 18),
        );
        assert_eq!((s.counts.completed, s.counts.upkeep_completed), (1, 1));
    }

    #[test]
    fn summary_carries_one_progress_per_goal() {
        let s = summarise(&[1], &[], &[], &Default::default(), t(3, 18), t(11, 18));
        assert_eq!(s.counts.goals.len(), 1);
    }

    #[test]
    fn warnings_start_above_three_goals() {
        use reeve_protocol::SprintWarning::*;
        assert_eq!(warnings(0), vec![NoGoals]);
        assert!(warnings(3).is_empty());
        assert_eq!(warnings(4), vec![MoreThanThreeGoals]);
    }

    #[test]
    fn the_nearest_link_names_how_a_story_serves_a_goal() {
        let k = |s: &str| s.parse::<Key>().unwrap();
        let s = StoryTimes {
            key: k("ABC-3"),
            title: "t".into(),
            epic: Some(k("ABC-2")),
            initiative: Some(k("ABC-1")),
            delivery: DeliveryState::Todo,
            resolution: None,
            started_at: None,
            done_at: None,
        };
        let link = |g, i: &str| GoalLink {
            goal_id: g,
            item_key: k(i),
        };
        let links = [
            link(1, "ABC-1"),
            link(1, "ABC-3"),
            link(2, "ABC-2"),
            link(3, "ABC-9"),
        ];
        assert_eq!(
            serves(&s, &links),
            vec![(1, GoalVia::Story), (2, GoalVia::Epic)]
        );
    }

    // --- goal_gates -------------------------------------------------------------------------------------------------

    fn ini(key: &str, marked: bool) -> Initiative {
        Initiative::from_persisted(
            k(key),
            format!("I {key}"),
            String::new(),
            "Now".into(),
            None,
            None,
            marked.then(|| DiscoveryMark {
                at: t(1, 0),
                by: "dan".into(),
            }),
            None,
            1,
        )
    }
    fn epic(key: &str, parent: Option<&str>, marked: bool) -> Epic {
        Epic::from_persisted(
            k(key),
            format!("E {key}"),
            parent.map(k),
            String::new(),
            marked.then(|| DiscoveryMark {
                at: t(1, 0),
                by: "dan".into(),
            }),
            None,
            None,
            1,
        )
    }
    fn story(key: &str, parent: Option<&str>) -> Story {
        story_with(key, parent, DeliveryState::Todo, None)
    }
    fn story_with(
        key: &str,
        parent: Option<&str>,
        delivery: DeliveryState,
        resolution: Option<Resolution>,
    ) -> Story {
        Story::from_persisted(
            k(key),
            key.into(),
            Kind::Story,
            parent.map(k),
            String::new(),
            vec![],
            None,
            vec![],
            0,
            delivery,
            resolution,
            None,
            1,
        )
    }
    /// A decision on `on`: open when `closed` is None, else closed with that kind (`Some(None)`: closed before close
    /// kinds existed). Its fact comes from the one builder, which the tests pass as the closure.
    fn dec(
        id: i64,
        on: &str,
        on_type: ItemType,
        check: CheckResult,
        closed: Option<Option<ClosureKind>>,
    ) -> RequiredDecision {
        RequiredDecision::from_persisted(
            id,
            k(on),
            on_type,
            format!("d{id}"),
            "dan".into(),
            None,
            None,
            None,
            None,
            check,
            None,
            closed.map(|kind| Closed {
                at: t(2, 0),
                by: "dan".into(),
                reason: "r".into(),
                kind,
                via: None,
            }),
            t(1, 0),
            1,
        )
    }
    /// Open, unchecked, no record: a `DecisionNoRecord` gate.
    fn pending(id: i64, on: &str, on_type: ItemType) -> RequiredDecision {
        dec(id, on, on_type, CheckResult::Unchecked, None)
    }
    fn lk(goal_id: i64, key: &str) -> GoalLink {
        GoalLink {
            goal_id,
            item_key: k(key),
        }
    }
    fn no_record(id: i64, on: &str, holds: u32) -> DecisionGate {
        DecisionGate {
            on: k(on),
            reason: Reason::DecisionNoRecord {
                decision_id: id,
                title: format!("d{id}"),
            },
            holds,
        }
    }
    fn gate(key: &str, item: ItemType, holds: u32) -> DiscoveryGate {
        let level = if item == ItemType::Initiative {
            "I"
        } else {
            "E"
        };
        DiscoveryGate {
            key: k(key),
            item,
            title: format!("{level} {key}"),
            holds,
        }
    }

    /// A story link takes in its epic and that epic's initiative as items, never its siblings: the sibling's decision
    /// is not the goal's, and the initiative's other epic (ABC-3) is not an item.
    #[test]
    fn gates_story_link_takes_in_ancestors_not_siblings() {
        let i = [ini("ABC-1", false)];
        let e = [
            epic("ABC-2", Some("ABC-1"), true),
            epic("ABC-3", Some("ABC-1"), false),
        ];
        let s = [story("ABC-4", Some("ABC-2")), story("ABC-5", Some("ABC-2"))];
        let decisions = [
            pending(1, "ABC-4", ItemType::Story),
            pending(2, "ABC-5", ItemType::Story),
            pending(3, "ABC-2", ItemType::Epic),
        ];
        assert_eq!(
            goal_gates(
                &[1],
                &[lk(1, "ABC-4")],
                (&i[..], &e[..], &s[..]),
                &decisions,
                decision_fact
            ),
            vec![GoalGates {
                goal_id: 1,
                initiatives: vec![k("ABC-1")],
                discoveries: vec![gate("ABC-1", ItemType::Initiative, 1)],
                decisions: vec![no_record(1, "ABC-4", 1), no_record(3, "ABC-2", 1)],
                discovery_total: 2,
                decisions_total: 2,
            }]
        );
    }

    /// An epic link (the header goal picker's usual case) takes in its initiative; an initiative link takes in all its
    /// epics, one without stories included; discovery gates list the initiative first even when its key is higher.
    #[test]
    fn gates_epic_and_initiative_links() {
        let i = [ini("ABC-9", false)];
        let e = [
            epic("ABC-2", Some("ABC-9"), true),
            epic("ABC-3", Some("ABC-9"), false),
        ];
        let s = [story("ABC-4", Some("ABC-2"))];
        let decisions = [
            pending(1, "ABC-3", ItemType::Epic),
            pending(2, "ABC-4", ItemType::Story),
        ];
        let got = goal_gates(
            &[1, 2],
            &[lk(1, "ABC-2"), lk(2, "ABC-9")],
            (&i[..], &e[..], &s[..]),
            &decisions,
            decision_fact,
        );
        assert_eq!(
            got,
            vec![
                GoalGates {
                    goal_id: 1,
                    initiatives: vec![k("ABC-9")],
                    discoveries: vec![gate("ABC-9", ItemType::Initiative, 1)],
                    decisions: vec![no_record(2, "ABC-4", 1)],
                    discovery_total: 2,
                    decisions_total: 1,
                },
                GoalGates {
                    goal_id: 2,
                    initiatives: vec![k("ABC-9")],
                    discoveries: vec![
                        gate("ABC-9", ItemType::Initiative, 1),
                        gate("ABC-3", ItemType::Epic, 0)
                    ],
                    // By what each holds: d1 on the story-less epic holds none, so it goes after d2.
                    decisions: vec![no_record(2, "ABC-4", 1), no_record(1, "ABC-3", 0)],
                    discovery_total: 3,
                    decisions_total: 2,
                },
            ]
        );
    }

    /// Satisfied, closed `decided` and closed before close kinds all count as decided; withdrawn is in neither count;
    /// each open, unsatisfied one is a gate with readiness's own reason.
    #[test]
    fn gates_each_decision_state_lands_in_its_count() {
        use ClosureKind::{Decided, Withdrawn};
        let accepted = CheckResult::Accepted {
            commit: "abc".into(),
            reversibility: None,
        };
        let i = [ini("ABC-1", true)];
        let e = [epic("ABC-2", Some("ABC-1"), true)];
        let s = [story("ABC-4", Some("ABC-2"))];
        let decisions = [
            dec(1, "ABC-1", ItemType::Initiative, accepted, None), // satisfied
            dec(
                2,
                "ABC-2",
                ItemType::Epic,
                CheckResult::Unchecked,
                Some(Some(Decided)),
            ), // closed decided
            dec(
                3,
                "ABC-2",
                ItemType::Epic,
                CheckResult::Unchecked,
                Some(None),
            ), // closed, no kind
            dec(
                4,
                "ABC-4",
                ItemType::Story,
                CheckResult::Unchecked,
                Some(Some(Withdrawn)),
            ), // withdrawn
            pending(5, "ABC-4", ItemType::Story),                  // a gate
            dec(
                6,
                "ABC-4",
                ItemType::Story,
                CheckResult::ProposedPrOpen,
                None,
            ), // a gate, its own reason
        ];
        let g = &goal_gates(
            &[1],
            &[lk(1, "ABC-2")],
            (&i[..], &e[..], &s[..]),
            &decisions,
            decision_fact,
        )[0];
        assert_eq!(
            g.decisions,
            vec![
                no_record(5, "ABC-4", 1),
                DecisionGate {
                    on: k("ABC-4"),
                    reason: Reason::DecisionProposedPrOpen {
                        decision_id: 6,
                        title: "d6".into(),
                    },
                    holds: 1,
                },
            ]
        );
        assert_eq!(g.decisions_total, 5);
        // What the page shows: marked and decided are the totals less the gates.
        assert_eq!(
            (
                g.discovery_total - g.discoveries.len() as u32,
                g.decisions_total - g.decisions.len() as u32
            ),
            (2, 3)
        );
    }

    /// A linked story without an epic: its own decisions only, no initiative, nothing to discover.
    #[test]
    fn gates_linked_story_without_epic() {
        let i: [Initiative; 0] = [];
        let e: [Epic; 0] = [];
        let s = [story("ABC-6", None)];
        let decisions = [pending(1, "ABC-6", ItemType::Story)];
        assert_eq!(
            goal_gates(
                &[1],
                &[lk(1, "ABC-6")],
                (&i[..], &e[..], &s[..]),
                &decisions,
                decision_fact
            ),
            vec![GoalGates {
                goal_id: 1,
                initiatives: vec![],
                discoveries: vec![],
                decisions: vec![no_record(1, "ABC-6", 1)],
                discovery_total: 0,
                decisions_total: 1,
            }]
        );
    }

    /// Each link resolves to its initiative in the order the links are given (the repo gives them by key number), once; a
    /// decision on the story reached through two links counts once.
    #[test]
    fn gates_initiatives_in_link_order_once() {
        let i = [ini("ABC-10", true), ini("ABC-11", true)];
        let e = [
            epic("ABC-2", Some("ABC-11"), true),
            epic("ABC-3", Some("ABC-10"), true),
        ];
        let s = [story("ABC-4", Some("ABC-2")), story("ABC-5", Some("ABC-3"))];
        let decisions = [pending(1, "ABC-4", ItemType::Story)];
        let got = goal_gates(
            &[1],
            &[lk(1, "ABC-2"), lk(1, "ABC-4"), lk(1, "ABC-5")],
            (&i[..], &e[..], &s[..]),
            &decisions,
            decision_fact,
        );
        assert_eq!(got[0].initiatives, vec![k("ABC-11"), k("ABC-10")]);
        assert_eq!(got[0].decisions_total, 1);

        // Mixed prefixes, links given by key number as the repo gives them: OLD-3 before ABC-12.
        let i = [ini("ABC-1", true), ini("OLD-1", true)];
        let e = [
            epic("ABC-12", Some("ABC-1"), true),
            epic("OLD-3", Some("OLD-1"), true),
        ];
        let got = goal_gates(
            &[1],
            &[lk(1, "OLD-3"), lk(1, "ABC-12")],
            (&i[..], &e[..], &[]),
            &[],
            decision_fact,
        );
        assert_eq!(got[0].initiatives, vec![k("OLD-1"), k("ABC-1")]);
    }

    /// A done story's decisions still count; a dropped story is not the goal's, whether reached through its epic or
    /// linked directly, so its open decision is neither a gate nor in the total.
    #[test]
    fn gates_done_story_counts_dropped_story_does_not() {
        let i = [ini("ABC-1", true)];
        let e = [epic("ABC-2", Some("ABC-1"), true)];
        let done = story_with("ABC-4", Some("ABC-2"), DeliveryState::Done, None);
        let dropped = story_with(
            "ABC-5",
            Some("ABC-2"),
            DeliveryState::Done,
            Some(Resolution::Dropped),
        );
        let s = [done, dropped];
        let decisions = [
            pending(1, "ABC-4", ItemType::Story),
            pending(2, "ABC-5", ItemType::Story),
        ];
        // Through the epic: only the done story's decision; linked directly: the dropped story is nothing.
        for (link, want) in [("ABC-2", vec![no_record(1, "ABC-4", 0)]), ("ABC-5", vec![])] {
            let g = &goal_gates(
                &[1],
                &[lk(1, link)],
                (&i[..], &e[..], &s[..]),
                &decisions,
                decision_fact,
            )[0];
            assert_eq!(g.decisions, want, "{link}");
            assert_eq!(g.decisions_total as usize, want.len(), "{link}");
            assert_eq!(g.initiatives, vec![k("ABC-1")]);
        }
    }

    /// A link to an item that no longer exists adds nothing.
    #[test]
    fn gates_link_to_a_removed_item_adds_nothing() {
        let i: [Initiative; 0] = [];
        let e: [Epic; 0] = [];
        let s: [Story; 0] = [];
        // A decision still on the removed key (no foreign key) is not the goal's.
        let decisions = [pending(1, "ABC-99", ItemType::Story)];
        assert_eq!(
            goal_gates(
                &[1],
                &[lk(1, "ABC-99")],
                (&i[..], &e[..], &s[..]),
                &decisions,
                decision_fact
            ),
            vec![GoalGates {
                goal_id: 1,
                initiatives: vec![],
                discoveries: vec![],
                decisions: vec![],
                discovery_total: 0,
                decisions_total: 0,
            }]
        );
    }

    /// A gate holds the goal's todo stories: a discovery gate those whose discovery item it is (the nearest unmarked
    /// item above the story: ABC-4 and ABC-9 count for their unmarked epic ABC-2, never also for the unmarked
    /// initiative; ABC-5, under the marked ABC-3, counts for ABC-1), a decision gate those under its item or the story
    /// itself. A started (ABC-6), a done (ABC-7) and a dropped (ABC-8) story are not held. A story with two decisions
    /// counts for both. Rows go by `holds`, most first, then today's order: ABC-2 before the initiative, d4 first.
    #[test]
    fn gates_hold_the_goals_todo_stories_and_go_by_what_they_hold() {
        let i = [ini("ABC-1", false)];
        let e = [
            epic("ABC-2", Some("ABC-1"), false),
            epic("ABC-3", Some("ABC-1"), true),
        ];
        let s = [
            story("ABC-4", Some("ABC-2")),
            story("ABC-5", Some("ABC-3")),
            story_with("ABC-6", Some("ABC-3"), DeliveryState::InProgress, None),
            story_with(
                "ABC-7",
                Some("ABC-2"),
                DeliveryState::Done,
                Some(Resolution::Completed),
            ),
            story_with(
                "ABC-8",
                Some("ABC-3"),
                DeliveryState::Done,
                Some(Resolution::Dropped),
            ),
            story("ABC-9", Some("ABC-2")),
        ];
        let decisions = [
            pending(1, "ABC-4", ItemType::Story),
            pending(2, "ABC-4", ItemType::Story),
            pending(3, "ABC-3", ItemType::Epic),
            pending(4, "ABC-1", ItemType::Initiative),
        ];
        assert_eq!(
            goal_gates(
                &[1],
                &[lk(1, "ABC-1")],
                (&i[..], &e[..], &s[..]),
                &decisions,
                decision_fact
            ),
            vec![GoalGates {
                goal_id: 1,
                initiatives: vec![k("ABC-1")],
                discoveries: vec![
                    gate("ABC-2", ItemType::Epic, 2),
                    gate("ABC-1", ItemType::Initiative, 1),
                ],
                decisions: vec![
                    no_record(4, "ABC-1", 3),
                    no_record(1, "ABC-4", 1),
                    no_record(2, "ABC-4", 1),
                    no_record(3, "ABC-3", 1),
                ],
                discovery_total: 3,
                decisions_total: 4,
            }]
        );
    }

    /// An initiative with a title, a horizon and a target month; `ini` takes neither a title, a horizon nor a month.
    fn ini_in(key: &str, title: &str, horizon: &str, month: Option<&str>) -> Initiative {
        Initiative::from_persisted(
            k(key),
            title.into(),
            String::new(),
            horizon.into(),
            month.map(str::to_owned),
            None,
            None,
            None,
            1,
        )
    }
    fn goal_in(id: i64, sprint_id: i64) -> Goal {
        Goal {
            id,
            sprint_id,
            outcome: format!("o{id}"),
            check: "c".into(),
            owner: "dan".into(),
            notes: String::new(),
            confidence: None,
            confidence_note: None,
            confidence_at: None,
            suggested_confidence: None,
            suggested_note: None,
            suggested_at: None,
            suggested_by: None,
            verdict: None,
            verdict_note: None,
            version: 1,
            created_at: t(1, 0),
        }
    }
    /// A goal's gates holding only the initiatives its links reach.
    fn reaches(goal_id: i64, keys: &[&str]) -> GoalGates {
        GoalGates {
            goal_id,
            initiatives: keys.iter().map(|s| k(s)).collect(),
            discoveries: vec![],
            decisions: vec![],
            discovery_total: 0,
            decisions_total: 0,
        }
    }
    /// A bucket row as (key, the ids of its goals); `active` is asserted where it matters.
    fn shape(rows: Vec<BucketInitiative>) -> Vec<(String, Vec<i64>)> {
        rows.into_iter()
            .map(|b| (b.key.to_string(), b.goals.iter().map(|g| g.id).collect()))
            .collect()
    }
    fn bucket(key: &str, goals: &[i64]) -> (String, Vec<i64>) {
        (key.to_owned(), goals.to_vec())
    }

    #[test]
    fn the_bucket_lists_only_its_own_initiatives_each_with_the_goals_that_reach_it() {
        let initiatives = [
            ini_in("ABC-1", "Bookings", "Now", None),
            ini_in("ABC-2", "Payments", "Later", None),
            ini_in("ABC-3", "Reports", "Now", None),
        ];
        let goals = [goal_in(10, 1), goal_in(11, 1)];
        let gates = [reaches(10, &["ABC-1", "ABC-2"]), reaches(11, &[])];
        assert_eq!(
            shape(first_bucket_initiatives(
                "Now",
                &initiatives,
                &gates,
                &goals,
                Some(1)
            )),
            vec![bucket("ABC-1", &[10]), bucket("ABC-3", &[])]
        );
    }

    #[test]
    fn the_bucket_orders_by_target_month_then_title_then_key_number() {
        let initiatives = [
            ini_in("ABC-10", "Same", "Now", None),
            ini_in("ABC-4", "Zeta", "Now", Some("2026-12")),
            ini_in("ABC-5", "alpha", "Now", None),
            ini_in("ABC-6", "Beta", "Now", Some("2027-01")),
            ini_in("ABC-9", "Same", "Now", None),
            ini_in("ABC-7", "Alpha", "Now", Some("2026-12")),
        ];
        let keys: Vec<String> = first_bucket_initiatives("Now", &initiatives, &[], &[], None)
            .iter()
            .map(|b| b.key.to_string())
            .collect();
        // Months first, earliest first; then no month. Titles by code point ("Same" before "alpha": upper case
        // sorts first). Two with the same title by key number, so ABC-9 before ABC-10 (not by text).
        assert_eq!(
            keys,
            ["ABC-7", "ABC-4", "ABC-6", "ABC-9", "ABC-10", "ABC-5"]
        );
    }

    #[test]
    fn a_target_month_that_is_not_a_real_month_ranks_as_none() {
        let initiatives = [
            ini_in("ABC-1", "d", "Now", Some("soon")),
            ini_in("ABC-2", "c", "Now", Some("2026-9")),
            ini_in("ABC-3", "b", "Now", Some("")),
            ini_in("ABC-4", "y", "Now", Some("2026-13")),
            ini_in("ABC-5", "z", "Now", Some("2026-12")),
        ];
        let keys: Vec<String> = first_bucket_initiatives("Now", &initiatives, &[], &[], None)
            .iter()
            .map(|b| b.key.to_string())
            .collect();
        assert_eq!(keys, ["ABC-5", "ABC-3", "ABC-2", "ABC-1", "ABC-4"]);
    }

    #[test]
    fn a_bucket_initiatives_goals_are_the_active_sprints_first_then_by_id() {
        let initiatives = [ini_in("ABC-1", "Bookings", "Now", None)];
        // Sprint 2 is active, sprint 3 the draft; goal ids do not follow that order.
        let goals = [
            goal_in(23, 2),
            goal_in(20, 3),
            goal_in(22, 3),
            goal_in(21, 2),
        ];
        let gates = [
            reaches(20, &["ABC-1"]),
            reaches(21, &["ABC-1"]),
            reaches(22, &["ABC-1"]),
            reaches(23, &["ABC-1"]),
        ];
        let with_active = first_bucket_initiatives("Now", &initiatives, &gates, &goals, Some(2));
        let got: Vec<(i64, &str, bool)> = with_active[0]
            .goals
            .iter()
            .map(|g| (g.id, g.outcome.as_str(), g.active))
            .collect();
        assert_eq!(
            got,
            [
                (21, "o21", true),
                (23, "o23", true),
                (20, "o20", false),
                (22, "o22", false)
            ]
        );
        // Without an active sprint every goal is the draft's: by id alone.
        let none_active = first_bucket_initiatives("Now", &initiatives, &gates, &goals, None);
        assert_eq!(
            shape(none_active.clone()),
            vec![bucket("ABC-1", &[20, 21, 22, 23])]
        );
        assert!(none_active[0].goals.iter().all(|g| !g.active));
    }

    #[test]
    fn a_bucket_row_carries_its_title_target_month_and_discovery_mark() {
        let marked = Initiative::from_persisted(
            k("ABC-1"),
            "Bookings".into(),
            String::new(),
            "Now".into(),
            Some("2026-12".into()),
            None,
            Some(DiscoveryMark {
                at: t(1, 0),
                by: "dan".into(),
            }),
            None,
            1,
        );
        let initiatives = [marked, ini_in("ABC-2", "Reports", "Now", None)];
        let rows = first_bucket_initiatives("Now", &initiatives, &[], &[], None);
        assert_eq!(rows[0].title, "Bookings");
        assert_eq!(rows[0].target_month.as_deref(), Some("2026-12"));
        assert_eq!(
            rows[0].discovery.as_ref().map(|d| d.by.as_str()),
            Some("dan")
        );
        assert_eq!(rows[1].target_month, None);
        assert!(rows[1].discovery.is_none());
    }

    #[test]
    fn one_rule_says_which_horizon_is_the_first_bucket() {
        assert!(is_first_bucket(Some("Now"), "Now"));
        assert!(!is_first_bucket(Some("Now"), "Later"));
        assert!(!is_first_bucket(None, "Now"));
    }

    #[test]
    fn the_goals_initiatives_are_resolved_and_marked_with_the_same_rule() {
        let initiatives = [
            ini_in("ABC-1", "Bookings", "Now", None),
            ini_in("ABC-2", "Payments", "Later", None),
        ];
        let gates = vec![reaches(10, &["ABC-2", "ABC-1"])];
        let got = planning_goals(gates.clone(), &initiatives, Some("Now"));
        let seen: Vec<(String, &str, bool)> = got[0]
            .initiatives
            .iter()
            .map(|i| (i.key.to_string(), i.horizon.as_str(), i.in_first_bucket))
            .collect();
        assert_eq!(
            seen,
            [
                ("ABC-2".to_owned(), "Later", false),
                ("ABC-1".to_owned(), "Now", true)
            ]
        );
        let none = planning_goals(gates, &initiatives, None);
        assert!(none[0].initiatives.iter().all(|i| !i.in_first_bucket));
    }
}
