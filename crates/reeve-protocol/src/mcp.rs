//! Tool inputs and results of the MCP endpoint (kb/ADR-0029 R12). A tool's arguments deserialize into its `…Input`
//! type, and its `inputSchema` is generated from that type; so an input type is flat (or uses `#[schema(inline)]`,
//! never a reference to another schema) and refuses unknown fields.
use crate::activity::StoryWithReadiness;
use crate::context::StoryContextDto;
use crate::enums::{DeliveryState, Kind, Resolution};
use crate::ids::Key;
use crate::items::{EpicDto, InitiativeDto, RequiredDecisionDto, SearchHit, StoryDto};
use crate::links::ItemLinkType;
use crate::promise::PromisedFilter;
use crate::readiness::Reason;
use crate::sprints::SprintViewDto;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// `get_story`: read one story by key (`reeve story context <KEY>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StoryContextInput {
    /// The story's key.
    pub key: String,
}

/// What `get_story` answers: the API's story context with its comments bounded to the most recent ones, its long
/// text (the description, each comment's body) cut and the story's item links and web links bounded.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoryContextResult {
    #[serde(flatten)]
    pub context: StoryContextDto,
    /// How many older comments were left out; 0 when every comment is sent.
    pub comments_omitted: usize,
    /// How many of the story's item links were left out (at most the first 50 are sent, fewer when the answer has
    /// no room for them); 0 when all are.
    pub links_omitted: usize,
    /// How many of the item's web links were left out (at most the first 10 are sent, fewer when the answer has no
    /// room for them); 0 when all are.
    pub web_links_omitted: usize,
}

/// What `get_epic` answers: the API's epic with its brief cut and its item links and web links bounded.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetEpicResult {
    #[serde(flatten)]
    pub epic: EpicDto,
    /// How many of the epic's item links were left out (at most the first 50 are sent, fewer when the answer has
    /// no room for them); 0 when all are.
    pub links_omitted: usize,
    /// How many of the item's web links were left out (at most the first 10 are sent, fewer when the answer has no
    /// room for them); 0 when all are.
    pub web_links_omitted: usize,
}

/// What `get_initiative` answers: the API's initiative with its brief cut and its item links and web links bounded.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetInitiativeResult {
    #[serde(flatten)]
    pub initiative: InitiativeDto,
    /// How many of the initiative's item links were left out (at most the first 50 are sent, fewer when the answer
    /// has no room for them); 0 when all are.
    pub links_omitted: usize,
    /// How many of the item's web links were left out (at most the first 10 are sent, fewer when the answer has no
    /// room for them); 0 when all are.
    pub web_links_omitted: usize,
}

/// What `get_sprint` answers: the API's sprint view with its goals' texts cut and its two promise lists bounded. The
/// API and the CLI send both lists whole.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetSprintResult {
    #[serde(flatten)]
    pub view: SprintViewDto,
    /// How many of the sprint's promises were left out (at most the first 200 are sent, fewer when the answer has no
    /// room for them); 0 when all are.
    pub promises_omitted: usize,
    /// How many of the active sprint's earlier, unfinished promises were left out (at most the first 200 are sent,
    /// fewer when the answer has no room for them, after `promises`); 0 when all are.
    pub earlier_unfinished_omitted: usize,
}

/// `search_items`: find items by text (`reeve search <text>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchItemsInput {
    /// The text to find, 1 to 200 characters: a word or phrase from a title, brief or description, or a key.
    pub text: String,
}

/// What `search_items` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchItemsResult {
    /// At most 50 hits, best match first.
    pub hits: Vec<SearchHit>,
    /// How many of the at most 50 hits were left out to keep the answer small.
    pub omitted: usize,
}

/// `get_epic`: read one epic by key (`reeve epic show <KEY>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GetEpicInput {
    /// The epic's key.
    pub key: String,
}

/// One story in a list: what a person scans a backlog for, without the description, the criteria's text, the
/// pull requests or the nested marks. It carries the key, to read the story whole with `get_story`, and the
/// version, so a list is enough to prepare a move.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StorySummary {
    pub key: Key,
    pub title: String,
    pub kind: Kind,
    pub epic: Option<Key>,
    pub owner: Option<String>,
    pub delivery: DeliveryState,
    pub resolution: Option<Resolution>,
    pub labels: Vec<String>,
    pub version: i64,
    pub blocked_by: Vec<Key>,
    /// How many acceptance criteria are checked.
    pub criteria_done: usize,
    /// How many acceptance criteria there are.
    pub criteria_total: usize,
    pub ready: bool,
    /// Why the story is not ready; empty when it is.
    pub reasons: Vec<Reason>,
    /// Whether the story is shown as urgent, through its own mark or its epic's or initiative's.
    pub urgent: bool,
    /// The date the story is promised by (its own promise or the one it inherits from its epic), whatever the
    /// promise's state: kept, late and dropped ones included. The `promised` filter selects the open or overdue.
    pub promised_on: Option<NaiveDate>,
}

impl From<StoryWithReadiness> for StorySummary {
    fn from(row: StoryWithReadiness) -> Self {
        let StoryWithReadiness { story, readiness } = row;
        Self {
            criteria_done: story.criteria.iter().filter(|c| c.done).count(),
            criteria_total: story.criteria.len(),
            urgent: !story.urgent_sources.is_empty(),
            promised_on: story.promise.as_ref().map(|promise| promise.on),
            key: story.key,
            title: story.title,
            kind: story.kind,
            epic: story.epic,
            owner: story.owner,
            delivery: story.delivery,
            resolution: story.resolution,
            labels: story.labels,
            version: story.version,
            blocked_by: story.blocked_by,
            ready: readiness.ready,
            reasons: readiness.reasons,
        }
    }
}

// `list_stories` (`reeve story ls`). There is no `sort`: the answer is in backlog order. The doc comment is the
// schema's root description.
/// One page of the story list, filtered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ListStoriesInput {
    /// Only stories in this epic: the epic's key. A key that names nothing lists nothing.
    pub epic: Option<String>,
    /// Only stories in this initiative's epics: the initiative's key. A key that names nothing lists nothing.
    pub initiative: Option<String>,
    /// Only stories owned by this person: an email address. Not together with `mine`.
    pub owner: Option<String>,
    /// Only stories owned by the person asking. With `open`, this is their plate.
    #[serde(default)]
    pub mine: bool,
    /// Only stories in this delivery state.
    #[schema(inline)]
    pub delivery: Option<DeliveryState>,
    /// Only items of this kind.
    #[schema(inline)]
    pub kind: Option<Kind>,
    /// Only stories with this label.
    pub label: Option<String>,
    /// Only stories whose title, description or external reference contains this text (any case, 1 to 200 characters); a key also finds that story.
    pub text: Option<String>,
    /// Only items with no epic that are not done: work nobody has placed yet.
    #[serde(default)]
    pub untriaged: bool,
    /// Only work that can be picked up: ready stories still in todo.
    #[serde(default)]
    pub ready: bool,
    /// Only stories that are not done.
    #[serde(default)]
    pub open: bool,
    /// Only stories shown as urgent.
    #[serde(default)]
    pub urgent: bool,
    /// Only stories serving the active sprint's goals: a goal id, `any` (some goal) or `none` (upkeep).
    pub goal: Option<String>,
    /// Only stories with a promise in this state: `this_sprint` (overdue, or due this sprint), `next_sprint`, `overdue`, or `any` (open or overdue). Kept, late and dropped promises never match.
    #[schema(inline)]
    pub promised: Option<PromisedFilter>,
    /// At most this many stories, 1 to 50; 25 when left out.
    #[schema(minimum = 1, maximum = 50)]
    pub limit: Option<u32>,
    /// Stories to skip first: the `next_offset` of the page before; 0 when left out.
    pub offset: Option<u32>,
}

/// What `list_stories` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListStoriesResult {
    /// One page, in backlog order: by delivery state, then rank.
    pub stories: Vec<StorySummary>,
    /// Where the next page starts when there may be more (this page is full, or rows were left out to keep the answer small); null on the last page.
    pub next_offset: Option<u32>,
}

/// One epic in a list: what tells epics apart, without the brief or the nested marks. It carries the key, to read
/// the epic whole with `get_epic`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpicSummary {
    pub key: Key,
    pub title: String,
    pub initiative: Option<Key>,
    pub version: i64,
    /// Whether the epic's discovery is marked complete.
    pub discovery_complete: bool,
    /// The date the epic is promised by, when it is.
    pub promised_on: Option<NaiveDate>,
}

impl From<EpicDto> for EpicSummary {
    fn from(epic: EpicDto) -> Self {
        Self {
            key: epic.key,
            title: epic.title,
            initiative: epic.initiative,
            version: epic.version,
            discovery_complete: epic.discovery_complete.is_some(),
            promised_on: epic.promise.map(|promise| promise.fact.on),
        }
    }
}

/// `list_epics`: the epics, of one initiative when given (`reeve epic ls`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ListEpicsInput {
    /// Only the epics of this initiative: its key. A key that names nothing lists nothing.
    pub initiative: Option<String>,
}

/// What `list_epics` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListEpicsResult {
    /// At most 200 epics, oldest first.
    pub epics: Vec<EpicSummary>,
    /// How many more epics there are than `epics` lists, left out to keep the answer small; 0 when all are listed.
    pub omitted: usize,
}

/// One initiative in a list: what tells initiatives apart, without the brief or the nested marks. It carries the
/// key, to read the initiative whole with `get_initiative`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InitiativeSummary {
    pub key: Key,
    pub title: String,
    pub horizon: String,
    pub target_month: Option<String>,
    pub owner: Option<String>,
    pub version: i64,
    /// Whether the initiative's discovery is marked complete.
    pub discovery_complete: bool,
    /// The share of its stories completed, of those not dropped, 0 to 1; none when nothing counts yet.
    pub progress: Option<f32>,
}

impl From<InitiativeDto> for InitiativeSummary {
    fn from(initiative: InitiativeDto) -> Self {
        Self {
            key: initiative.key,
            title: initiative.title,
            horizon: initiative.horizon,
            target_month: initiative.target_month,
            owner: initiative.owner,
            version: initiative.version,
            discovery_complete: initiative.discovery_complete.is_some(),
            progress: initiative.progress,
        }
    }
}

/// `list_initiatives`: every initiative (`reeve initiative ls`). It takes no arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ListInitiativesInput {}

/// What `list_initiatives` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListInitiativesResult {
    /// At most 200 initiatives, oldest first.
    pub initiatives: Vec<InitiativeSummary>,
    /// How many more initiatives there are than `initiatives` lists, left out to keep the answer small; 0 when all are listed.
    pub omitted: usize,
}

/// `get_initiative`: read one initiative by key (`reeve initiative show <KEY>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GetInitiativeInput {
    /// The initiative's key.
    pub key: String,
}

// `list_decisions` (`reeve decision ls`, without `--queue`). The doc comment is the schema's root description.
/// Required decisions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ListDecisionsInput {
    /// Only the decisions on this item: the key of a story, an epic or an initiative. Closed ones are listed too. A key that names nothing lists nothing. Not together with `initiative`.
    pub on: Option<String>,
    /// Every decision under this initiative (on it, on its epics and on their stories): the initiative's key. Closed ones are listed too. A key that names nothing lists nothing. Not together with `on`.
    pub initiative: Option<String>,
    /// Only the decisions the person asking is the decider of.
    #[serde(default)]
    pub mine: bool,
}

/// What `list_decisions` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListDecisionsResult {
    /// At most 50 decisions, each whole except that a closed one's reason is cut when long.
    pub decisions: Vec<RequiredDecisionDto>,
    /// How many more decisions there are than `decisions` lists, left out to keep the answer small; 0 when all are listed.
    pub omitted: usize,
}

/// `get_sprint`: read one sprint, the current one when no id is given (`reeve sprint show [id]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GetSprintInput {
    /// The sprint's id. Left out: the current sprint, which is the active one, or the draft being planned when none is active. No tool lists earlier sprints: ask the person for the id.
    pub id: Option<i64>,
}

// `create_story` (`reeve story create`). The doc comment is the schema's root description.
/// A new story, bug or chore.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateStoryInput {
    /// A key you make up for this one create, 1 to 100 characters, for example `slot-story-7f3k9`: end it with a few random characters so it never equals a key from an earlier conversation. Send the same key again only to retry the same create: a repeat writes nothing and answers the story the key already made.
    #[schema(min_length = 1, max_length = 100)]
    pub idempotency_key: String,
    /// A short title, at most 200 characters.
    pub title: String,
    /// The kind of work; a story when left out.
    #[schema(inline)]
    pub kind: Option<Kind>,
    /// The epic to place it in: the epic's key. Left out, the item is untriaged until someone places it.
    pub epic: Option<String>,
    /// A longer description.
    pub description: Option<String>,
    /// The acceptance criteria, one text each.
    #[serde(default)]
    pub criteria: Vec<String>,
    /// Labels.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The owner: the email of someone who can sign in here. Set it only when the person names an owner, and use the exact address. Do not make up an address from a name: ask the person.
    pub owner: Option<String>,
}

// `edit_story` (`reeve story edit`). The doc comment is the schema's root description.
/// A change to one story: only the fields sent are changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EditStoryInput {
    /// The story's key.
    pub key: String,
    /// The story's `version` as you last read it (get_story or list_stories). If the story changed since, the edit is refused and nothing is overwritten.
    pub version: i64,
    /// A new title.
    pub title: Option<String>,
    /// A new kind.
    #[schema(inline)]
    pub kind: Option<Kind>,
    /// Move the story to this epic: the epic's key. Not together with `detach_epic`.
    pub epic: Option<String>,
    /// True takes the story out of its epic, which makes it untriaged. Not together with `epic`.
    #[serde(default)]
    pub detach_epic: bool,
    /// A new description, replacing the whole text. Never send a text that ends with `[cut: N more characters]`.
    pub description: Option<String>,
    /// The story's acceptance criteria, replacing the list: send every criterion the story should have, not only a new one. A criterion keeps its done mark when its text and position are unchanged. Cannot be empty.
    pub criteria: Option<Vec<String>>,
    /// A new owner: the email of someone who can sign in here. Set it only when the person names an owner, and use the exact address. Do not make up an address from a name: ask the person. Not together with `clear_owner`.
    pub owner: Option<String>,
    /// True removes the owner. Not together with `owner`.
    #[serde(default)]
    pub clear_owner: bool,
    /// Labels to add to the ones the story has.
    #[serde(default)]
    pub add_labels: Vec<String>,
    /// Labels to remove from the ones the story has.
    #[serde(default)]
    pub remove_labels: Vec<String>,
}

/// What a tool that changes a story answers: enough to see that the change happened and to make the next one
/// (the key and the new version), and nothing whose size a person controls except the title, which the planner
/// limits to 200 characters. So an answer is small whatever was written, and reading the story whole is
/// `get_story`'s.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoryReceipt {
    pub key: Key,
    pub title: String,
    pub delivery: DeliveryState,
    pub resolution: Option<Resolution>,
    pub version: i64,
    /// `create_story` only: whether this call created the story. False: its idempotency key had already made
    /// this story, and nothing was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<bool>,
    /// What the model should know about this answer, when there is something.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl From<StoryDto> for StoryReceipt {
    fn from(story: StoryDto) -> Self {
        Self {
            key: story.key,
            title: story.title,
            delivery: story.delivery,
            resolution: story.resolution,
            version: story.version,
            created: None,
            note: None,
        }
    }
}

// `add_comment` (`reeve comment add`). The doc comment is the schema's root description.
/// A comment on one item or on one required decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddCommentInput {
    /// A key you make up for this one comment, 1 to 100 characters, for example `slot-comment-7f3k9`: end it with a few random characters so it never equals a key from an earlier conversation. Make a new key for every comment; send the same key again only to retry the same comment: a repeat writes nothing.
    #[schema(min_length = 1, max_length = 100)]
    pub idempotency_key: String,
    /// The story, epic or initiative to comment on: its key. Send this or `decision`, not both.
    pub item: Option<String>,
    /// The required decision to comment on: its id, a number, as list_decisions shows it. Send this or `item`, not both.
    pub decision: Option<i64>,
    /// The comment's text. At most 8 000 characters.
    pub body: String,
}

/// What `add_comment` answers: which comment, on what, and whether this call wrote it. Not the thread: read
/// that with `get_story`. A repeat (`created: false`) names no target: its key may have made the comment on
/// another item.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommentReceipt {
    pub comment_id: i64,
    /// The item commented on, by its key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<Key>,
    /// The required decision commented on, by its id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<i64>,
    /// False: the idempotency key had already made a comment, and nothing was written.
    pub created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

// `move_story` (`reeve story mv`). The doc comment is the schema's root description. There is no override reason,
// and there must never be one: kb/ADR-0029 R10.
/// A move of one story to another delivery state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveStoryInput {
    /// The story's key.
    pub key: String,
    /// The state to move it to.
    #[schema(inline)]
    pub to: DeliveryState,
    /// The story's `version` as you last read it (get_story or list_stories). If the story changed since, the move is refused.
    pub version: i64,
    /// Required when `to` is `done`, and only then: `completed` (only from in progress, in review or testing) or `dropped`.
    #[schema(inline)]
    pub resolution: Option<Resolution>,
}

// `create_epic` (`reeve epic create`). The doc comment is the schema's root description. There is no external
// reference, no attachment and nothing about discovery: a new epic's discovery is not complete, and only a person
// marks it.
/// A new epic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateEpicInput {
    /// A key you make up for this one create, 1 to 100 characters, for example `checkout-epic-7f3k9`: end it with a few random characters so it never equals a key from an earlier conversation. Send the same key again only to retry the same create: a repeat writes nothing and answers the epic the key already made.
    #[schema(min_length = 1, max_length = 100)]
    pub idempotency_key: String,
    /// A short title, at most 200 characters.
    pub title: String,
    /// The initiative the epic belongs to: the initiative's key. Left out, the epic belongs to none.
    pub initiative: Option<String>,
    /// The brief, in Markdown: what this epic delivers.
    pub brief: Option<String>,
}

// `edit_epic` (`reeve epic edit`). The doc comment is the schema's root description.
/// A change to one epic: only the fields sent are changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EditEpicInput {
    /// The epic's key.
    pub key: String,
    /// The epic's `version` as you last read it (get_epic or list_epics). If the epic changed since, the edit is refused and nothing is overwritten.
    pub version: i64,
    /// A new title.
    pub title: Option<String>,
    /// A new brief, in Markdown, replacing the whole text: to change a part, send the brief exactly as get_epic gave it with only that part changed. Never send a text that ends with `[cut: N more characters]`.
    pub brief: Option<String>,
    /// Move the epic to this initiative: the initiative's key. Only when the person asked for the move: it changes what the epic's stories wait on. Not together with `detach_initiative`.
    pub initiative: Option<String>,
    /// True takes the epic out of its initiative. Only when the person asked for that: it changes what the epic's stories wait on. Not together with `initiative`.
    #[serde(default)]
    pub detach_initiative: bool,
}

/// What a tool that changes an epic answers: enough to see that the change happened and to make the next one (the
/// key and the new version), and nothing whose size a person controls except the title, which the planner limits
/// to 200 characters. Reading the epic whole is `get_epic`'s.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpicReceipt {
    pub key: Key,
    pub title: String,
    pub initiative: Option<Key>,
    pub version: i64,
    /// `create_epic` only: whether this call created the epic. False: its idempotency key had already made this
    /// epic, and nothing was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<bool>,
    /// What the model should know about this answer, when there is something.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl From<EpicDto> for EpicReceipt {
    fn from(epic: EpicDto) -> Self {
        Self {
            key: epic.key,
            title: epic.title,
            initiative: epic.initiative,
            version: epic.version,
            created: None,
            note: None,
        }
    }
}

// `create_initiative` (`reeve initiative create`). The doc comment is the schema's root description.
/// A new initiative.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateInitiativeInput {
    /// A key you make up for this one create, 1 to 100 characters, for example `bookings-initiative-7f3k9`: end it with a few random characters so it never equals a key from an earlier conversation. Send the same key again only to retry the same create: a repeat writes nothing and answers the initiative the key already made.
    #[schema(min_length = 1, max_length = 100)]
    pub idempotency_key: String,
    /// A short title, at most 200 characters.
    pub title: String,
    /// The horizon: how far off the team plans this initiative, one of this planner's horizons. The tool's schema lists them.
    pub horizon: String,
    /// The brief, in Markdown: why this initiative exists.
    pub brief: Option<String>,
    /// The target month, exactly as `YYYY-MM`, for example `2027-03` for March 2027. Any other form is refused.
    pub target_month: Option<String>,
    /// The owner: the email of someone who can sign in here. Set it only when the person names an owner, and use the exact address. Do not make up an address from a name: ask the person.
    pub owner: Option<String>,
}

// `edit_initiative` (`reeve initiative edit`). The doc comment is the schema's root description.
/// A change to one initiative: only the fields sent are changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EditInitiativeInput {
    /// The initiative's key.
    pub key: String,
    /// The initiative's `version` as you last read it (get_initiative or list_initiatives). If the initiative changed since, the edit is refused and nothing is overwritten.
    pub version: i64,
    /// A new title.
    pub title: Option<String>,
    /// A new brief, in Markdown, replacing the whole text: to change a part, send the brief exactly as get_initiative gave it with only that part changed. Never send a text that ends with `[cut: N more characters]`.
    pub brief: Option<String>,
    /// A new horizon (how far off the team plans this initiative), one of this planner's horizons. The tool's schema lists them.
    pub horizon: Option<String>,
    /// A new target month, exactly as `YYYY-MM`, for example `2027-03` for March 2027. Any other form is refused. Not together with `clear_target_month`.
    pub target_month: Option<String>,
    /// True removes the target month. Not together with `target_month`.
    #[serde(default)]
    pub clear_target_month: bool,
    /// A new owner: the email of someone who can sign in here. Set it only when the person names an owner, and use the exact address. Do not make up an address from a name: ask the person. Not together with `clear_owner`.
    pub owner: Option<String>,
    /// True removes the owner. Not together with `owner`.
    #[serde(default)]
    pub clear_owner: bool,
}

/// What a tool that changes an initiative answers: the key and the new version, and the title, which the planner
/// limits to 200 characters. Nothing else an initiative holds is in it, because nothing else has a length bound:
/// not the brief, not the owner, not the target month (a row from before the month was checked may hold any text),
/// and not the horizon (a configured bucket has no maximum length, and an initiative keeps a horizon that is no
/// longer configured). A receipt is sent after its write is committed, so it must never be too large to send.
/// Reading the initiative whole is `get_initiative`'s.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InitiativeReceipt {
    pub key: Key,
    pub title: String,
    pub version: i64,
    /// `create_initiative` only: whether this call created the initiative. False: its idempotency key had
    /// already made this initiative, and nothing was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<bool>,
    /// What the model should know about this answer, when there is something.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl From<InitiativeDto> for InitiativeReceipt {
    fn from(initiative: InitiativeDto) -> Self {
        Self {
            key: initiative.key,
            title: initiative.title,
            version: initiative.version,
            created: None,
            note: None,
        }
    }
}

// `add_item_link` (`reeve link add <KEY> <name> <OTHER>`). The doc comment is the schema's root description. One
// shape: a web link has a tool of its own.
/// An item link: `key` follows, duplicates or relates to `to`. Informational: it holds nothing back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddItemLinkInput {
    /// The item that follows, duplicates or relates: the key of a story, an epic or an initiative. To say the reverse ("A is followed by B"), this is B.
    pub key: String,
    /// The item link's name. `follows`: `key` comes after `to` in a sequence; it does not make `key` wait for `to`. `duplicates`: `key` covers the same work as `to`; it only records that, and neither item is closed, dropped, moved or merged. `relates_to`: the two are related, the same from both sides.
    #[serde(rename = "type")]
    #[schema(inline)]
    pub link_type: ItemLinkType,
    /// The other item: the key of a story, an epic or an initiative. To say the reverse ("A is followed by B"), this is A.
    pub to: String,
}

// `remove_item_link` (`reeve link rm <KEY> <name> <OTHER>`). The doc comment is the schema's root description.
/// The item link to remove, named as it was added: `key` follows, duplicates or relates to `to`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveItemLinkInput {
    /// The item that follows, duplicates or relates. For an item link an item shows with `direction: in`, this is the other item.
    pub key: String,
    /// The item link's name: `follows`, `duplicates` or `relates_to`; for `relates_to` either order of `key` and `to` names the same item link.
    #[serde(rename = "type")]
    #[schema(inline)]
    pub link_type: ItemLinkType,
    /// The other item: the key of a story, an epic or an initiative.
    pub to: String,
}

/// What a tool that adds or removes an item link answers: the item link as it was named, under the input's own
/// three names (`key`, `type`, `to`), with each key as the planner resolved it, and whether this call changed
/// anything. Nothing a person wrote is in it. Reading an item's item links is `get_story`'s, `get_epic`'s and
/// `get_initiative`'s.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemLinkReceipt {
    /// The item that follows, duplicates or relates: the input's `key`, as resolved.
    pub key: Key,
    #[serde(rename = "type")]
    pub link_type: ItemLinkType,
    /// The other item: the input's `to`, as resolved.
    pub to: Key,
    /// Whether this call added or removed the item link. False: it was already there, or was not there.
    pub changed: bool,
    /// What the model should know about this answer, when there is something.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

// `add_web_link` (`reeve link add <KEY> --url <URL> --title <TITLE>`). The doc comment is the schema's root
// description.
/// A web link on one item: a title and a URL. Informational: it holds nothing back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddWebLinkInput {
    /// The item to attach it to: the key of a story, an epic or an initiative.
    pub key: String,
    /// The web link's title, 1 to 200 characters on one line.
    pub title: String,
    /// An `http` or `https` URL, at most 1000 characters, with no user name or password in it. Use the address exactly as the person gave it.
    pub url: String,
}

// `remove_web_link` (`reeve link rm <KEY> --url <URL>`; the CLI finds the id by the URL, the tool is given it).
// The doc comment is the schema's root description.
/// The web link to remove from one item, by its id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveWebLinkInput {
    /// The item the web link is on: the key of a story, an epic or an initiative.
    pub key: String,
    /// The web link's `id`, a number, as get_story, get_epic and get_initiative show it in `web_links`.
    pub id: i64,
}

/// What a tool that adds or removes a web link answers: the item, the web link's id, and whether this call
/// changed anything. After an add, also the title and the URL as stored (the title trimmed, the URL in its
/// normalised form): at most 200 characters and 1 000, so the answer is small, and a URL is never cut.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebLinkReceipt {
    pub item: Key,
    pub id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether this call added or removed the web link. False: it was already there, or was not there.
    pub changed: bool,
    /// What the model should know about this answer, when there is something.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn story_context_input_takes_exactly_one_string_key() {
        let ok: StoryContextInput = serde_json::from_value(json!({"key": "TST-1"})).unwrap();
        assert_eq!(ok.key, "TST-1");
        for (bad, names) in [
            (json!({}), "key"),
            (json!({"key": "TST-1", "extra": 1}), "extra"),
            (json!({"key": 5}), "string"),
        ] {
            let e = serde_json::from_value::<StoryContextInput>(bad)
                .unwrap_err()
                .to_string();
            assert!(e.contains(names), "{e}");
        }
    }

    /// The summary's field names and derivations, pinned as literal JSON: a renamed field or a wrong derivation
    /// changes what every chat reads.
    #[test]
    fn an_epic_summary_is_these_six_fields() {
        let epic: EpicDto = serde_json::from_value(json!({
            "key": "TST-2", "title": "Booking flow", "initiative": "TST-1", "brief": "A long brief.",
            "discovery_complete": {"at": "2026-11-01T10:00:00Z", "by": "dan@example.com"},
            "external_ref": "JPD-7", "version": 3, "urgent_mark": null, "urgent_sources": [],
            "promise": {
                "fact": {"on": "2026-12-24", "by": "dan@example.com", "at": "2026-11-02T09:00:00Z", "to": null},
                "due": "later", "past": false
            }
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(EpicSummary::from(epic)).unwrap(),
            json!({
                "key": "TST-2", "title": "Booking flow", "initiative": "TST-1", "version": 3,
                "discovery_complete": true, "promised_on": "2026-12-24"
            })
        );
        // Neither derived field is a constant: no mark and no promise read as false and null.
        let bare: EpicDto = serde_json::from_value(json!({
            "key": "TST-3", "title": "Loose ends", "initiative": null, "brief": "",
            "discovery_complete": null, "external_ref": null, "version": 1
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(EpicSummary::from(bare)).unwrap(),
            json!({
                "key": "TST-3", "title": "Loose ends", "initiative": null, "version": 1,
                "discovery_complete": false, "promised_on": null
            })
        );
    }

    #[test]
    fn an_initiative_summary_is_these_eight_fields() {
        let initiative: InitiativeDto = serde_json::from_value(json!({
            "key": "TST-1", "title": "Bookings", "brief": "A long brief.", "horizon": "Now",
            "target_month": "2027-01", "owner": "dan@example.com", "discovery_complete": null,
            "progress": 0.5, "external_ref": "JPD-30", "version": 2
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(InitiativeSummary::from(initiative)).unwrap(),
            json!({
                "key": "TST-1", "title": "Bookings", "horizon": "Now", "target_month": "2027-01",
                "owner": "dan@example.com", "version": 2, "discovery_complete": false, "progress": 0.5
            })
        );
        // The derived field is not a constant, and absent values stay null.
        let marked: InitiativeDto = serde_json::from_value(json!({
            "key": "TST-9", "title": "Later", "brief": "", "horizon": "Later", "target_month": null,
            "owner": null, "discovery_complete": {"at": "2026-11-01T10:00:00Z", "by": "dan@example.com"},
            "progress": null, "external_ref": null, "version": 4
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(InitiativeSummary::from(marked)).unwrap(),
            json!({
                "key": "TST-9", "title": "Later", "horizon": "Later", "target_month": null,
                "owner": null, "version": 4, "discovery_complete": true, "progress": null
            })
        );
    }

    /// The one summary the design asks to be pinned as literal JSON: comparing a tool with its route through
    /// `StorySummary::from` on both sides would prove nothing about the conversion.
    #[test]
    fn a_story_summary_is_these_sixteen_fields() {
        let row: StoryWithReadiness = serde_json::from_value(json!({
            "story": {
                "key": "TST-7", "title": "Pick a slot", "kind": "bug", "epic": "TST-2",
                "description": "A long description.",
                "criteria": [
                    {"text": "a", "done": true}, {"text": "b", "done": false}, {"text": "c", "done": true}
                ],
                "owner": "bob@example.com", "labels": ["web"], "rank": 4, "blocked_by": ["TST-5"],
                "blocked_by_titled": [{"key": "TST-5", "title": "Earlier"}],
                "delivery": "in_review", "resolution": null, "external_ref": "SCRUM-9", "version": 6,
                "prs": [], "goals": [], "urgent_mark": null,
                "urgent_sources": [{"key": "TST-2", "item": "epic"}],
                "promise": {
                    "own": null, "epic": null, "on": "2026-12-01", "holder": "own", "state": "open",
                    "due": "this_sprint", "days": null
                }
            },
            "readiness": {"ready": false, "reasons": [{"reason": "no_criteria"}]}
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(StorySummary::from(row)).unwrap(),
            json!({
                "key": "TST-7", "title": "Pick a slot", "kind": "bug", "epic": "TST-2",
                "owner": "bob@example.com", "delivery": "in_review", "resolution": null,
                "labels": ["web"], "version": 6, "blocked_by": ["TST-5"],
                "criteria_done": 2, "criteria_total": 3,
                "ready": false, "reasons": [{"reason": "no_criteria"}],
                "urgent": true, "promised_on": "2026-12-01"
            })
        );
        // No derived field is a constant: a done, ready story with no criteria, no urgent source and no promise.
        let plain: StoryWithReadiness = serde_json::from_value(json!({
            "story": {
                "key": "TST-8", "title": "Tidy the footer", "kind": "chore", "epic": null,
                "description": "", "criteria": [], "owner": null, "labels": [], "rank": 0,
                "blocked_by": [], "blocked_by_titled": [], "delivery": "done", "resolution": "dropped", "external_ref": null,
                "version": 1, "prs": []
            },
            "readiness": {"ready": true, "reasons": []}
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(StorySummary::from(plain)).unwrap(),
            json!({
                "key": "TST-8", "title": "Tidy the footer", "kind": "chore", "epic": null,
                "owner": null, "delivery": "done", "resolution": "dropped",
                "labels": [], "version": 1, "blocked_by": [],
                "criteria_done": 0, "criteria_total": 0,
                "ready": true, "reasons": [],
                "urgent": false, "promised_on": null
            })
        );
    }

    /// A receipt's field names, pinned as literal JSON: `created` and `note` are sent only when set.
    #[test]
    fn a_story_receipt_is_these_fields() {
        let story: crate::items::StoryDto = serde_json::from_value(json!({
            "key": "TST-7", "title": "Pick a slot", "kind": "story", "epic": "TST-2",
            "description": "A long description.", "criteria": [{"text": "a slot can be picked", "done": false}],
            "owner": "bob@example.com", "labels": ["web"], "rank": 3, "blocked_by": [], "blocked_by_titled": [], "delivery": "in_progress",
            "resolution": null, "external_ref": null, "version": 4, "prs": [], "goals": [],
            "urgent_mark": null, "urgent_sources": []
        }))
        .unwrap();
        let mut receipt = StoryReceipt::from(story);
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-7", "title": "Pick a slot", "delivery": "in_progress", "resolution": null, "version": 4})
        );
        receipt.created = Some(false);
        receipt.note = Some("Nothing was written.".into());
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-7", "title": "Pick a slot", "delivery": "in_progress", "resolution": null,
                   "version": 4, "created": false, "note": "Nothing was written."})
        );
    }

    #[test]
    fn create_story_input_refuses_what_the_tool_withholds() {
        let ok: CreateStoryInput =
            serde_json::from_value(json!({"idempotency_key": "k1", "title": "Pick a slot"}))
                .unwrap();
        assert_eq!((ok.kind, ok.criteria.len(), ok.labels.len()), (None, 0, 0));
        for withheld in ["external_ref", "attachments", "rank", "delivery"] {
            let mut call = json!({"idempotency_key": "k1", "title": "Pick a slot"});
            call[withheld] = json!("x");
            let e = serde_json::from_value::<CreateStoryInput>(call)
                .unwrap_err()
                .to_string();
            assert!(e.contains(withheld), "{e}");
        }
    }

    #[test]
    fn a_comment_receipt_names_one_target_or_none_on_a_repeat() {
        let receipt = CommentReceipt {
            comment_id: 41,
            item: Some("TST-3".parse().unwrap()),
            decision: None,
            created: true,
            note: None,
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"comment_id": 41, "item": "TST-3", "created": true})
        );
        let receipt = CommentReceipt {
            comment_id: 42,
            item: None,
            decision: Some(17),
            created: true,
            note: None,
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"comment_id": 42, "decision": 17, "created": true})
        );
        let receipt = CommentReceipt {
            comment_id: 42,
            item: None,
            decision: None,
            created: false,
            note: Some("n".into()),
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"comment_id": 42, "created": false, "note": "n"})
        );
    }

    /// kb/ADR-0029 R10: "the move tool's input MUST NOT carry an override reason, and a call that sends one MUST
    /// be refused." The API's `MoveStory` has the field; this type does not, and refuses it by name.
    #[test]
    fn move_story_input_has_no_override_reason_and_refuses_one() {
        let ok: MoveStoryInput =
            serde_json::from_value(json!({"key": "TST-1", "to": "in_progress", "version": 3}))
                .unwrap();
        assert_eq!(
            (ok.to, ok.version, ok.resolution),
            (DeliveryState::InProgress, 3, None)
        );
        for sent in [json!("the person said so"), json!(null), json!("")] {
            let e = serde_json::from_value::<MoveStoryInput>(
                json!({"key": "TST-1", "to": "in_progress", "version": 3, "override_reason": sent}),
            )
            .unwrap_err()
            .to_string();
            assert!(e.contains("override_reason"), "{e}");
        }
        // The control: the API's own type accepts the same field.
        assert!(
            serde_json::from_value::<crate::requests::MoveStory>(
                json!({"version": 3, "to": "in_progress", "resolution": null, "override_reason": "x"})
            )
            .is_ok()
        );
    }

    /// A receipt's field names, pinned as literal JSON: `created` and `note` are sent only when set.
    #[test]
    fn an_epic_receipt_is_these_fields() {
        let epic: EpicDto = serde_json::from_value(json!({
            "key": "TST-2", "title": "Booking flow", "initiative": "TST-1", "brief": "A long brief.",
            "discovery_complete": {"at": "2026-11-01T10:00:00Z", "by": "dan@example.com"},
            "external_ref": "JPD-7", "version": 3
        }))
        .unwrap();
        let mut receipt = EpicReceipt::from(epic);
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-2", "title": "Booking flow", "initiative": "TST-1", "version": 3})
        );
        receipt.created = Some(false);
        receipt.note = Some("Nothing was written.".into());
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-2", "title": "Booking flow", "initiative": "TST-1", "version": 3,
                   "created": false, "note": "Nothing was written."})
        );
    }

    /// kb/ADR-0029 R12 and the owner's rule for GRA-901: the epic inputs have no way to an external reference,
    /// an attachment or the discovery mark, and refuse each by name.
    #[test]
    fn the_epic_inputs_refuse_what_the_tools_withhold() {
        let ok: CreateEpicInput =
            serde_json::from_value(json!({"idempotency_key": "k1", "title": "Checkout"})).unwrap();
        assert_eq!((ok.initiative, ok.brief), (None, None));
        let edit: EditEpicInput =
            serde_json::from_value(json!({"key": "TST-2", "version": 3})).unwrap();
        assert!(!edit.detach_initiative);
        for withheld in [
            "external_ref",
            "attachments",
            "discovery_complete",
            "complete",
            "owner",
            "rank",
        ] {
            let mut create = json!({"idempotency_key": "k1", "title": "Checkout"});
            create[withheld] = json!(true);
            let e = serde_json::from_value::<CreateEpicInput>(create)
                .unwrap_err()
                .to_string();
            assert!(e.contains(withheld), "create: {e}");
            let mut edit = json!({"key": "TST-2", "version": 3});
            edit[withheld] = json!(true);
            let e = serde_json::from_value::<EditEpicInput>(edit)
                .unwrap_err()
                .to_string();
            assert!(e.contains(withheld), "edit: {e}");
        }
    }

    /// An initiative's receipt carries nothing whose size the planner does not limit: no brief, and no horizon,
    /// target month or owner either (a stored horizon and a stored target month have no length bound).
    #[test]
    fn an_initiative_receipt_is_these_fields() {
        let initiative: InitiativeDto = serde_json::from_value(json!({
            "key": "TST-1", "title": "Bookings", "brief": "A long brief.", "horizon": "Now",
            "target_month": "2027-01", "owner": "dan@example.com", "discovery_complete": null,
            "progress": 0.5, "external_ref": "JPD-30", "version": 2
        }))
        .unwrap();
        let mut receipt = InitiativeReceipt::from(initiative);
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-1", "title": "Bookings", "version": 2})
        );
        receipt.created = Some(true);
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-1", "title": "Bookings", "version": 2, "created": true})
        );
    }

    #[test]
    fn the_initiative_inputs_refuse_what_the_tools_withhold() {
        let base = json!({"idempotency_key": "k1", "title": "Bookings", "horizon": "Now"});
        let ok: CreateInitiativeInput = serde_json::from_value(base.clone()).unwrap();
        assert_eq!((ok.brief, ok.target_month, ok.owner), (None, None, None));
        // The horizon is required, as `reeve initiative create --horizon` is.
        let e = serde_json::from_value::<CreateInitiativeInput>(
            json!({"idempotency_key": "k1", "title": "Bookings"}),
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("horizon"), "{e}");
        let edit: EditInitiativeInput =
            serde_json::from_value(json!({"key": "TST-1", "version": 2})).unwrap();
        assert_eq!((edit.clear_owner, edit.clear_target_month), (false, false));
        for withheld in [
            "external_ref",
            "attachments",
            "discovery_complete",
            "complete",
            "progress",
            "urgent",
        ] {
            let mut create = base.clone();
            create[withheld] = json!(true);
            let e = serde_json::from_value::<CreateInitiativeInput>(create)
                .unwrap_err()
                .to_string();
            assert!(e.contains(withheld), "create: {e}");
            let mut edit = json!({"key": "TST-1", "version": 2});
            edit[withheld] = json!(true);
            let e = serde_json::from_value::<EditInitiativeInput>(edit)
                .unwrap_err()
                .to_string();
            assert!(e.contains(withheld), "edit: {e}");
        }
    }

    /// Each link tool has exactly one input shape: the three fields, all required, nothing else. kb/ADR-0031 R2:
    /// no name that means holding work back is accepted.
    #[test]
    fn the_item_link_inputs_are_one_shape_and_take_only_the_three_names() {
        let call = json!({"key": "TST-2", "type": "follows", "to": "TST-1"});
        let add: AddItemLinkInput = serde_json::from_value(call.clone()).unwrap();
        assert_eq!(
            (add.key.as_str(), add.link_type, add.to.as_str()),
            ("TST-2", ItemLinkType::Follows, "TST-1")
        );
        let remove: RemoveItemLinkInput = serde_json::from_value(call.clone()).unwrap();
        assert_eq!(
            (remove.key.as_str(), remove.link_type, remove.to.as_str()),
            ("TST-2", ItemLinkType::Follows, "TST-1")
        );
        let refused = |sent: serde_json::Value| {
            let add = serde_json::from_value::<AddItemLinkInput>(sent.clone())
                .unwrap_err()
                .to_string();
            let remove = serde_json::from_value::<RemoveItemLinkInput>(sent)
                .unwrap_err()
                .to_string();
            (add, remove)
        };
        for name in ["blocks", "depends_on", "relates-to", ""] {
            let mut sent = call.clone();
            sent["type"] = json!(name);
            let (add, remove) = refused(sent);
            assert!(
                add.contains("unknown variant") && remove.contains("unknown variant"),
                "{name}: {add}"
            );
        }
        for missing in ["key", "type", "to"] {
            let mut sent = call.clone();
            sent.as_object_mut().unwrap().remove(missing);
            let (add, remove) = refused(sent);
            assert!(
                add.contains(missing) && remove.contains(missing),
                "{missing}: {add}"
            );
        }
        for extra in ["url", "title", "id", "blocker", "from"] {
            let mut sent = call.clone();
            sent[extra] = json!("x");
            let (add, remove) = refused(sent);
            assert!(
                add.contains(extra) && remove.contains(extra),
                "{extra}: {add}"
            );
        }
    }

    /// The receipt names the item link as the input does (`key`, `type`, `to`), so a model reads back what it
    /// sent; `from`, the word the activity entry uses, is not an argument and not a receipt field.
    #[test]
    fn an_item_link_receipt_is_these_fields() {
        let mut receipt = ItemLinkReceipt {
            key: "TST-2".parse().unwrap(),
            link_type: ItemLinkType::RelatesTo,
            to: "TST-1".parse().unwrap(),
            changed: true,
            note: None,
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-2", "type": "relates_to", "to": "TST-1", "changed": true})
        );
        receipt.changed = false;
        receipt.note = Some("n".into());
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            json!({"key": "TST-2", "type": "relates_to", "to": "TST-1", "changed": false, "note": "n"})
        );
        // The same three names are the input's, in both tools.
        let sent = json!({"key": "TST-2", "type": "relates_to", "to": "TST-1"});
        assert!(serde_json::from_value::<AddItemLinkInput>(sent.clone()).is_ok());
        assert!(serde_json::from_value::<RemoveItemLinkInput>(sent).is_ok());
    }

    #[test]
    fn the_web_link_inputs_are_one_shape_each() {
        let add: AddWebLinkInput = serde_json::from_value(
            json!({"key": "TST-2", "title": "Spec", "url": "https://example.com/spec"}),
        )
        .unwrap();
        assert_eq!(
            (add.key.as_str(), add.title.as_str(), add.url.as_str()),
            ("TST-2", "Spec", "https://example.com/spec")
        );
        let remove: RemoveWebLinkInput =
            serde_json::from_value(json!({"key": "TST-2", "id": 7})).unwrap();
        assert_eq!((remove.key.as_str(), remove.id), ("TST-2", 7));
        // A web link is removed by id only: no URL, no title.
        for extra in ["url", "title", "type", "to"] {
            let e = serde_json::from_value::<RemoveWebLinkInput>(
                json!({"key": "TST-2", "id": 7, extra: "x"}),
            )
            .unwrap_err()
            .to_string();
            assert!(e.contains(extra), "{e}");
        }
        for extra in ["id", "type", "to"] {
            let e = serde_json::from_value::<AddWebLinkInput>(
                json!({"key": "TST-2", "title": "Spec", "url": "https://example.com/spec", extra: "x"}),
            )
            .unwrap_err()
            .to_string();
            assert!(e.contains(extra), "{e}");
        }
        assert!(serde_json::from_value::<RemoveWebLinkInput>(json!({"key": "TST-2"})).is_err());
        assert!(
            serde_json::from_value::<AddWebLinkInput>(
                json!({"key": "TST-2", "url": "https://example.com/"})
            )
            .is_err()
        );
    }

    #[test]
    fn a_web_link_receipt_is_these_fields() {
        let added = WebLinkReceipt {
            item: "TST-2".parse().unwrap(),
            id: 7,
            title: Some("Spec".into()),
            url: Some("https://example.com/spec".into()),
            changed: true,
            note: None,
        };
        assert_eq!(
            serde_json::to_value(&added).unwrap(),
            json!({"item": "TST-2", "id": 7, "title": "Spec", "url": "https://example.com/spec", "changed": true})
        );
        let removed = WebLinkReceipt {
            title: None,
            url: None,
            ..added
        };
        assert_eq!(
            serde_json::to_value(&removed).unwrap(),
            json!({"item": "TST-2", "id": 7, "changed": true})
        );
    }
}
