use chrono::{DateTime, Utc};

pub use reeve_protocol::Via;

pub trait ViaStr {
    fn as_str(&self) -> &'static str;
    fn parse(s: &str) -> Option<Via>;
}
impl ViaStr for Via {
    fn as_str(&self) -> &'static str {
        match *self {
            Via::Interactive => "interactive",
            Via::Automation => "automation",
            Via::System => "system",
        }
    }
    fn parse(s: &str) -> Option<Via> {
        match s {
            "interactive" => Some(Via::Interactive),
            "automation" => Some(Via::Automation),
            "system" => Some(Via::System),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivityEntry {
    pub id: Option<i64>, // converted to reeve_protocol::ActivityEntryDto by the server; the crate owns no wire type
    pub at: DateTime<Utc>,
    pub actor: String,
    pub via: Via,
    pub entity_type: String,
    pub entity_key: String,
    pub action: String,
    pub payload: serde_json::Value,
}

impl ActivityEntry {
    pub fn new(
        at: DateTime<Utc>,
        actor: &str,
        via: Via,
        entity_type: &str,
        entity_key: &str,
        action: &str,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            id: None,
            at,
            actor: actor.into(),
            via,
            entity_type: entity_type.into(),
            entity_key: entity_key.into(),
            action: action.into(),
            payload,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ActivityFilter {
    pub entity_type: Option<String>,
    pub entity_key: Option<String>,
    pub action: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub limit: Option<i64>,
    /// Only entries with a greater id, oldest first (a stream replays in order); `None` lists newest first.
    pub after_id: Option<i64>,
    /// Only entries with an id at most this (a stream's batch stops at the newest id it read before the policy).
    pub up_to_id: Option<i64>,
    /// Which account entries the reader may see (kb/ADR-0019 R6); the default is none.
    pub accounts: AccountEntries,
}

/// The entity type of every entry the identity context writes: the activity store stamps it on each `IdentityEvent`,
/// whatever its action, so a new identity action is an account entry without anyone listing it. Its key is the
/// entry's subject (the account, or an access entry's email or domain), never the actor.
pub const ACCOUNT_ENTITY_TYPE: &str = "user";

/// Who may read account entries, applied in the query so a capped page is filled from what the reader may see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AccountEntries {
    /// None at all: the default, so a reader that names no viewer fails closed.
    #[default]
    Hidden,
    /// Only those about this account (an email, matched literally against the stored, normalised subject).
    About(String),
    /// Every one: an admin.
    All,
}

impl AccountEntries {
    /// The visibility policy (kb/ADR-0019 R6): an admin reads every account entry, anyone else those about itself.
    pub fn for_reader(role: reeve_protocol::Role, email: &str) -> Self {
        match role {
            reeve_protocol::Role::Admin => Self::All,
            reeve_protocol::Role::Member => Self::About(email.to_owned()),
        }
    }
}
