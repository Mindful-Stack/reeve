//! The conversation on an item (kb/ADR-0034): what a comment is on, and what a new one carries.
use reeve_protocol::{ItemType, Key};

/// What a comment is on: an initiative, an epic or a story by its key, or a required decision by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentTarget {
    Item(ItemType, Key),
    Decision(i64),
}

/// One comment to insert. `thread` is the thread a reply joins; `None` starts a thread of its own.
#[derive(Debug, Clone)]
pub struct NewComment<'a> {
    pub author: &'a str,
    pub body: &'a str,
    pub at: chrono::DateTime<chrono::Utc>,
    pub thread: Option<i64>,
    pub split_from: Option<i64>,
    pub local_agent_session: Option<&'a str>,
    pub external_ref: Option<&'a str>,
    pub idempotency_key: Option<&'a str>,
}
