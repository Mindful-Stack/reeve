//! Sprint and goal wire types (kb/ADR-0014): enums, counts, views and requests.
use crate::enums::ItemType;
use crate::ids::{Key, KeyRef};
use crate::items::DiscoveryMarkDto;
use crate::promise::SprintPromiseDto;
use crate::readiness::Reason;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SprintState {
    Draft,
    Active,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    OnTrack,
    AtRisk,
    OffTrack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Met,
    PartlyMet,
    Missed,
}

/// Through which item a story serves a goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoalVia {
    Story,
    Epic,
    Initiative,
}

/// Advice on opening or adding goals; never a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SprintWarning {
    NoGoals,
    MoreThanThreeGoals,
}

/// One goal's counts over a sprint's window (kb/ADR-0014 R2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GoalProgressDto {
    pub goal_id: i64,
    pub completed: u32,
    pub in_flight: u32,
    pub todo: u32,
    pub in_review: u32,
    /// Live: recomputed on every read from the decisions open now, even for a closed sprint. For a closed sprint, show
    /// the value at close instead, from the `counts` in the sprint's `closed` activity entry; this one is today's.
    pub blocked_decisions: u32,
}

/// The one counts type: `summarise` builds it, the sprint view serves it, and the `closed` activity entry carries it as
/// "at close" (kb/ADR-0014 R6), so the payload and `GET /sprints/{id}`'s counts are the same type, serialised the same way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SprintCountsDto {
    pub goals: Vec<GoalProgressDto>,
    pub completed: u32,
    pub upkeep_completed: u32,
}

/// One active-sprint goal a story serves, and through which item (the nearest link wins).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GoalRefDto {
    pub id: i64,
    pub outcome: String,
    pub via: GoalVia,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GoalDto {
    pub id: i64,
    pub sprint_id: i64,
    pub outcome: String,
    /// "We'll know when …".
    pub check: String,
    pub owner: String,
    pub notes: String,
    pub confidence: Option<Confidence>,
    pub confidence_note: Option<String>,
    pub confidence_at: Option<DateTime<Utc>>,
    /// A draft from an agent or automation, waiting for a person to record or discard it (kb/ADR-0014 R5).
    pub suggested_confidence: Option<Confidence>,
    pub suggested_note: Option<String>,
    pub suggested_at: Option<DateTime<Utc>>,
    pub suggested_by: Option<String>,
    pub verdict: Option<Verdict>,
    pub verdict_note: Option<String>,
    pub version: i64,
    /// When the goal was created; the sprint page's "Waiting since" on a draft goal. Servers always send it; JSON
    /// without it (an older server) reads as the Unix epoch.
    #[serde(default = "epoch")]
    #[schema(required = true)]
    pub created_at: DateTime<Utc>,
    /// The items linked to this goal, in key-number order; an epic or initiative link covers their stories.
    pub links: Vec<Key>,
}

fn epoch() -> DateTime<Utc> {
    DateTime::UNIX_EPOCH
}

/// A goal the story serves, for story context: the goal, its sprint's dates and through which item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GoalContextDto {
    pub goal: GoalDto,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub via: GoalVia,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SprintDto {
    pub id: i64,
    pub state: SprintState,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub opened_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i64,
    pub goals: Vec<GoalDto>,
    /// Advice from the goal count, for a draft or the active sprint only; a closed sprint has none.
    pub warnings: Vec<SprintWarning>,
}

/// A story completed in the window's last seven days (never before its start), oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct DemoStoryDto {
    pub key: Key,
    pub title: String,
}

/// A sprint with its numbers, derived on read over its window (kb/ADR-0014 R6): a story counts in the one sprint whose
/// window holds its completion; one started and not completed by the window's end is in flight, never done work
/// (kb/ADR-0014 R2). A draft has no window: its counts are zero and `demo` is empty. A closed sprint's counts at close
/// are its `closed` activity entry's `counts`, read from `GET /activity`, never from here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SprintViewDto {
    pub sprint: SprintDto,
    pub counts: SprintCountsDto,
    /// `[sprints] upkeep_line`: the team's reference percentage for the upkeep share (not a budget).
    pub upkeep_line: u8,
    pub demo: Vec<DemoStoryDto>,
    /// The sprint's promises (kb/ADR-0025 R8), derived on read: the stories whose effective date is after the previous
    /// sprint's planned end and up to this one's, by date then key. Never stored, at close or elsewhere. Filled for
    /// active and closed sprints, by `GET /sprints/{id}` and, for the active sprint, by `GET /sprints`; always empty for
    /// a draft.
    #[serde(default)]
    #[schema(required = true)]
    pub promises: Vec<SprintPromiseDto>,
    /// The previous sprint's planned end, which `promises` start after (kb/ADR-0025 R8): the dates listed run from the
    /// day after it to this sprint's `ends_on`. Null for the first sprint, which takes every date up to its end, and for
    /// a draft.
    #[serde(default)]
    #[schema(required = true)]
    pub promises_after: Option<NaiveDate>,
    /// The active sprint's open and overdue promises dated on or before `promises_after`, each with its state, by date
    /// then key (GRA-648): a promise of a sprint that closed before its planned end shows here rather than nowhere.
    /// Empty for a draft, a closed sprint and the first sprint. Not the sprint's promises (`promises` keeps R8's range).
    #[serde(default)]
    #[schema(required = true)]
    pub earlier_unfinished: Vec<SprintPromiseDto>,
}

/// `GET /sprints`: the active sprint with its numbers, the draft, and the closed sprints newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SprintsDto {
    pub active: Option<SprintViewDto>,
    pub draft: Option<SprintDto>,
    pub closed: Vec<SprintDto>,
    /// The server's UTC date for this request, so clients never read their own clock for promises (kb/ADR-0025). The
    /// server always fills it; it is optional only so that older JSON still parses.
    #[serde(default)]
    #[schema(required = true)]
    pub today: Option<NaiveDate>,
}

/// `POST /goals`: the goal and its sprint's warnings after the add.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct CreatedGoalDto {
    pub goal: GoalDto,
    pub warnings: Vec<SprintWarning>,
}

/// One goal of the active or the draft sprint in `GET /sprints/planning`, derived on read (kb/ADR-0014 R6,
/// kb/ADR-0027 R1): the initiatives its links reach, and what its work waits on. The gate numbers are not
/// sprint-membership counts: the kb/ADR-0014 R2 rule line does not go beside them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GoalGatesDto {
    pub goal_id: i64,
    /// Each link's initiative (an initiative itself, an epic's, a story's epic's), once, in link order (links come by
    /// key number). Empty when the goal's links reach none.
    pub initiatives: Vec<GoalInitiativeDto>,
    /// By `holds`, most first; then initiatives before epics, each by key number.
    pub discoveries: Vec<DiscoveryGateDto>,
    /// By `holds`, most first, then by decision id. Each a `Reason::Decision*` variant, which carries the decision's id
    /// and title.
    pub decisions: Vec<DecisionGateDto>,
    /// All the goal's initiatives and epics; marked = total - discoveries.len().
    pub discovery_total: u32,
    /// All the goal's decisions (withdrawn excluded); decided = total - decisions.len().
    pub decisions_total: u32,
}

/// Shaped like `ItemRefDto` plus a title, so the client links it with `itemRoute`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct DiscoveryGateDto {
    pub key: Key,
    pub item: ItemType,
    pub title: String,
    /// The goal's todo stories whose discovery item this is: the goal's share of what the queue's row for the same item
    /// holds, so a client words it "holds N of this goal's stories". Servers always send it; JSON without it reads as 0.
    #[serde(default)]
    #[schema(required = true)]
    pub holds: u32,
}

/// An open, unsatisfied required decision: the item it is on and the readiness reason it gives (kb/ADR-0027 R3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct DecisionGateDto {
    pub on: Key,
    pub reason: Reason,
    /// The goal's todo stories under `on` (or `on` itself, a story). Servers always send it; JSON without it reads as 0.
    #[serde(default)]
    #[schema(required = true)]
    pub holds: u32,
}

/// An initiative a goal's links reach, with what a client needs to show it beside the goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GoalInitiativeDto {
    pub key: Key,
    pub title: String,
    pub horizon: String,
    /// The initiative's horizon is the first configured bucket. False when no bucket is configured. For display
    /// only: a goal may link to any initiative or none (kb/ADR-0014 R3).
    pub in_first_bucket: bool,
}

/// A goal whose links reach a bucket initiative.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct BucketGoalDto {
    pub id: i64,
    pub outcome: String,
    /// In the active sprint; false when in the draft (the word `POST /goals` uses).
    pub active: bool,
}

/// An initiative of the first configured horizon bucket with the goals whose links reach it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct BucketInitiativeDto {
    pub key: Key,
    pub title: String,
    #[serde(default)]
    #[schema(required = true)]
    pub target_month: Option<String>,
    // The mark itself, as `InitiativeDto` sends it (kb/ADR-0002 R3); no doc comment, so the schema is identical.
    pub discovery_complete: Option<DiscoveryMarkDto>,
    /// The active sprint's goals first, then the draft's, by id inside each. Empty when no goal reaches it.
    pub goals: Vec<BucketGoalDto>,
}

/// `GET /sprints/planning`: each goal of the active and the draft sprint, and the first horizon bucket's initiatives
/// with their goals. Goals and horizons do not set each other (kb/ADR-0026); this compares them for display.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SprintPlanningDto {
    pub goals: Vec<GoalGatesDto>,
    /// The first configured horizon bucket's name (kb/ADR-0016 R2); null when none is configured.
    #[serde(default)]
    #[schema(required = true)]
    pub first_bucket: Option<String>,
    /// That bucket's initiatives: by target month (earliest first, none last), then title, then key number.
    pub first_bucket_initiatives: Vec<BucketInitiativeDto>,
}

/// Opens the draft; the end defaults to one `[sprints] length_days` after today. `leave_out` names draft goals that stay
/// in the next draft (kb/ADR-0026); empty or absent opens every goal.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OpenSprint {
    pub version: i64,
    #[serde(default)]
    pub ends_on: Option<NaiveDate>,
    #[serde(default)]
    pub leave_out: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct VerdictInput {
    pub goal_id: i64,
    pub verdict: Verdict,
    #[serde(default)]
    pub note: Option<String>,
}

/// Closes the active sprint; every goal needs a verdict.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CloseSprint {
    pub version: i64,
    pub verdicts: Vec<VerdictInput>,
}

/// Adds a goal to the draft, or to the active sprint with `active`. The owner defaults to the caller.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateGoal {
    pub idempotency_key: String,
    pub outcome: String,
    pub check: String,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub active: bool,
    /// Items the new goal links in its create, each a key; omitted means none. An unknown key refuses the whole create.
    /// A replay of the idempotency key returns the goal as it now stands, unchanged by this call, whatever `links` it
    /// sends.
    #[serde(default)]
    pub links: Vec<Key>,
}

/// Each field is optional; an absent one is left as it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct EditGoal {
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// A person's confidence (`POST /goals/{id}/confidence`, interactive only) or a suggestion for one
/// (`POST /goals/{id}/suggestion`, any token kind).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RecordConfidence {
    pub confidence: Confidence,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SuggestConfidence {
    pub confidence: Confidence,
    #[serde(default)]
    pub note: Option<String>,
}

/// Items to link, each a key or external reference of any level.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LinkGoal {
    pub items: Vec<KeyRef>,
}
