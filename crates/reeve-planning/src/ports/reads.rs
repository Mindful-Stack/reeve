use super::*;
use crate::domain::queue::LineageItem;

/// Reads that join other aggregates' tables, and the export readers.
#[async_trait]
pub trait PlanningReads: Send + Sync {
    /// Readiness facts for many stories in a fixed number of statements, whatever their number, on the caller's
    /// transaction. A key with no story row has no entry.
    async fn readiness_inputs(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Key],
    ) -> Result<HashMap<Key, ReadinessInput>, RepoError>;
    /// The blockers of many stories in one statement on the caller's transaction, each list in key-number order
    /// (`ABC-9` before `ABC-10`), each with its title (read by the same statement); a story without blockers has no
    /// entry.
    async fn blockers_of_many(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Key],
    ) -> Result<HashMap<Key, Vec<reeve_protocol::BlockerDto>>, RepoError>;
    /// The stories with these keys, in the order given; a key with no row is skipped. One statement. Callers pass
    /// distinct keys.
    async fn stories_by_keys(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        keys: &[Key],
    ) -> Result<Vec<Story>, RepoError>;
    /// The level and title of each key that names an item of any level, in one statement on the caller's
    /// transaction; a key that names none is absent. Callers may pass a key twice.
    async fn item_heads_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        keys: &[Key],
    ) -> Result<HashMap<Key, ItemHead>, RepoError>;
    /// The pull requests linked to many stories in one statement on the caller's transaction, each list by repo then
    /// number; a story without pull requests has no entry.
    async fn pull_requests_for_many(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Key],
    ) -> Result<HashMap<Key, Vec<PullRequest>>, RepoError>;
    /// Initiatives, epics and stories whose title, brief or description, or external reference contains `text`
    /// (case-insensitive, taken literally: `%` and `_` are not wildcards), or whose key is `exact`; at most `limit`,
    /// in tiers: that key, an exact external reference, title matches, the rest; newest first within a tier.
    async fn search_items(
        &self,
        text: &str,
        exact: Option<&Key>,
        limit: i64,
    ) -> Result<Vec<SearchRow>, RepoError>;
    /// The story counts under one initiative (through its epics), on the caller's transaction.
    async fn story_counts_under_initiative_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
    ) -> Result<StoryCounts, RepoError>;
    /// Story counts for every initiative that has a story, in one statement on the caller's transaction; an initiative
    /// absent from the map has none.
    async fn story_counts_by_initiative_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<HashMap<Key, StoryCounts>, RepoError>;
    /// The decisions on an initiative, on its epics and on their stories, closed ones included, oldest first:
    /// each read where it lives, never copied.
    async fn list_decisions_under_initiative(
        &self,
        initiative: &Key,
    ) -> Result<Vec<RequiredDecision>, RepoError>;
    /// `list_decisions_under_initiative` on the caller's transaction.
    async fn list_decisions_under_initiative_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        initiative: &Key,
    ) -> Result<Vec<RequiredDecision>, RepoError>;
    /// The active sprint's goals each story serves (through itself, its epic or its epic's initiative), in one statement.
    async fn active_goals_of_stories(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Key],
    ) -> Result<HashMap<Key, Vec<(i64, String, reeve_protocol::GoalVia)>>, RepoError>;
    /// The draft sprint's goals each story serves, in one statement; same shape and order as `active_goals_of_stories`.
    async fn draft_goals_of_stories(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Key],
    ) -> Result<HashMap<Key, Vec<(i64, String, reeve_protocol::GoalVia)>>, RepoError>;
    /// Each item's lineage for the readiness queue, nearest first (a story starts at its epic; an epic or initiative
    /// at itself), with each item's title and its initiative's horizon and target month, in one statement. An item
    /// that does not exist is absent from the map, and so is a story without an epic.
    async fn decision_lineage_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        items: &[Key],
    ) -> Result<HashMap<Key, Vec<LineageItem>>, RepoError>;
    /// The stories a sprint's numbers need, in one statement: covered by `linked` keys (as story, epic or initiative),
    /// or completed in `[from, to)` (the upkeep share's denominator); `started_at` comes along for "in flight".
    async fn sprint_story_times(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        linked: &[Key],
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<StoryTimes>, RepoError>;
    // The export readers: every row of one table, read on the caller's transaction so the export is one
    // snapshot. Items order by key number, decisions and comments by id, all ascending.
    async fn initiatives_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<Initiative>, RepoError>;
    async fn epics_in(&self, tx: &mut Transaction<'_, Postgres>) -> Result<Vec<Epic>, RepoError>;
    async fn stories_in(&self, tx: &mut Transaction<'_, Postgres>)
    -> Result<Vec<Story>, RepoError>;
    async fn decisions_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<RequiredDecision>, RepoError>;
    async fn comments_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError>;
    /// Every claimed attachment's metadata, ordered by upload time then id (kb/ADR-0022 R5: no bytes).
    async fn attachments_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<crate::domain::attachment::Attachment>, RepoError>;
    /// The lineage `urgency` needs: epics whose key is in `epics` or whose initiative is in `initiatives`, and the
    /// stories under `epics` or under those initiatives' epics. Two statements; none when both inputs are empty.
    async fn urgency_lineage_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        epics: &[Key],
        initiatives: &[Key],
    ) -> Result<Lineage, RepoError>;
    /// Promise facts for the listed stories (own promise, epic and its promise, done_at) and epics (own promise), in one
    /// statement; no statement when both lists are empty. A story with no promise is present with an empty row; an epic
    /// without a promise is absent, as is any key with no row.
    async fn promise_facts_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        stories: &[Key],
        epics: &[Key],
    ) -> Result<PromiseFacts, RepoError>;
    /// Stories whose own date or whose epic's date is after `after` (exclusive; None: unbounded) and on or before
    /// `upto`, with title, delivery, resolution and their promise row. Candidates for a sprint's list (kb/ADR-0025
    /// R8): a story whose epic's date is in range is returned even when it does not inherit it (R3), so callers
    /// classify each by its effective date and re-sort; the order here is by key only.
    async fn promised_between_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        after: Option<NaiveDate>,
        upto: NaiveDate,
    ) -> Result<Vec<PromisedStoryRow>, RepoError>;
}
