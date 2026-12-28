use super::*;

/// The epic rows.
#[async_trait]
pub trait EpicRepo: Send + Sync {
    async fn insert_epic(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        e: &Epic,
        idem: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, RepoError>;
    async fn get_epic(&self, key: &Key) -> Result<Epic, RepoError>;
    /// `get_epic` on the caller's transaction.
    async fn get_epic_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
    ) -> Result<Epic, RepoError>;
    /// Every epic (of one initiative when given), oldest first (ties by key number), on the caller's transaction;
    /// a closed one only when `include_closed`.
    async fn list_epics_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        initiative: Option<&Key>,
        include_closed: bool,
    ) -> Result<Vec<Epic>, RepoError>;
    /// The epics `keys` names that exist, each locked FOR NO KEY UPDATE, in byte key order so that two closes naming the
    /// same two epics queue instead of deadlocking.
    async fn lock_epics_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        keys: &[Key],
    ) -> Result<Vec<Epic>, RepoError>;
    /// Writes the epic's closing (`None`: reopens it) and raises its version by one; answers the epic as written. Only
    /// this statement names the closing columns.
    async fn set_closing(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
        closing: Option<&EpicClosing>,
        now: DateTime<Utc>,
    ) -> Result<Epic, RepoError>;
    /// The keys of one initiative's epics, in no particular order, on the caller's transaction (the story list's
    /// `initiative` filter reads keys only).
    async fn epic_keys_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        initiative: &Key,
    ) -> Result<Vec<Key>, RepoError>;
    async fn update_epic(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        e: &Epic,
        expected_version: i64,
        now: DateTime<Utc>,
    ) -> Result<(), RepoError>;
}
