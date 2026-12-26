use super::*;

/// The comment rows.
#[async_trait]
pub trait CommentRepo: Send + Sync {
    /// Inserts one comment on `on`. `new.thread` names the thread a reply joins. `None` starts a thread whose id
    /// is the comment's own. A repeated idempotency key or external reference answers the id of the comment that
    /// key or reference already made, and false, and writes nothing.
    /// A reply (`new.thread` is `Some`) locks its thread itself and is refused with `NotFound`, writing nothing, when
    /// that thread does not exist or is on another target (kb/ADR-0034 R1).
    async fn insert_comment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        on: &crate::CommentTarget,
        new: &crate::NewComment<'_>,
    ) -> Result<(i64, bool), RepoError>;
    /// Locks a thread's first comment (`FOR UPDATE`) and answers what it is on; `None` when `thread` is no
    /// thread's first comment. Replies to one thread therefore commit in id order (kb/ADR-0034 R1).
    async fn lock_thread(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        thread: i64,
    ) -> Result<Option<crate::CommentTarget>, RepoError>;
    /// The comment an idempotency key already made, if any.
    async fn comment_by_key(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &str,
    ) -> Result<Option<i64>, RepoError>;
    /// What a comment is on, or `None` when there is no such comment.
    async fn comment_target(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
    ) -> Result<Option<crate::CommentTarget>, RepoError>;
    async fn insert_mentions(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        comment: i64,
        emails: &[String],
    ) -> Result<(), RepoError>;
    /// Precondition: `recipients` is never empty; the caller only creates an ask that names someone.
    async fn insert_ask(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        comment: i64,
        recipients: &[String],
    ) -> Result<(), RepoError>;
    /// The ask on `ask` (a comment id), locked `FOR UPDATE`, with what it is on; `None` when that comment is no ask.
    async fn lock_ask(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ask: i64,
    ) -> Result<Option<(crate::AskFacts, crate::CommentTarget)>, RepoError>;
    /// Marks an open ask answered by comment `by`; `NotFound` when it is not open.
    async fn set_answered(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ask: i64,
        by: i64,
    ) -> Result<(), RepoError>;
    /// Marks an open ask withdrawn; `NotFound` when it is not open.
    async fn set_withdrawn(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ask: i64,
        by: &str,
        at: DateTime<Utc>,
    ) -> Result<(), RepoError>;
    /// A comment as it stands, for an edit or a removal (GRA-1054), with what it is on; `None` when there is no such
    /// comment. Locks its thread's first comment, then the comment, then its ask when it is one, in that order, the
    /// order `comment_on` takes the thread and the ask in, so an edit or removal and an answer cannot deadlock.
    async fn lock_comment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
    ) -> Result<Option<(crate::CommentFacts, crate::CommentTarget)>, RepoError>;
    /// Replaces a comment's text and marks it edited at `at`.
    async fn edit_comment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
        body: &str,
        at: DateTime<Utc>,
    ) -> Result<(), RepoError>;
    /// Empties a comment's text and marks it removed at `at`; the row stays as the thread's marker.
    async fn remove_comment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
        at: DateTime<Utc>,
    ) -> Result<(), RepoError>;
    /// Open asks that wait on `email` (already normalised), oldest first.
    async fn waiting_on(&self, email: &str) -> Result<Vec<reeve_protocol::WaitingDto>, RepoError>;
    async fn list_comments_for_story(
        &self,
        story: &Key,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError>;
    /// `list_comments_for_story` on the caller's transaction.
    async fn list_comments_for_story_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        story: &Key,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError>;
    async fn list_comments_for_decision(
        &self,
        id: i64,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError>;
    async fn list_comments_for_item(
        &self,
        item: ItemType,
        on: &Key,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError>;
}
