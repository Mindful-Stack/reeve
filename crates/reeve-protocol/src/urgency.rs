use crate::{ItemType, Key};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// An item named with its type: keys share one sequence (kb/ADR-0002 R5), so a key alone does not say what it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ItemRefDto {
    pub key: Key,
    pub item: ItemType,
}

/// The urgent mark stored on an item (kb/ADR-0024). `stale_since` (one sprint length after `at`), `stale` and
/// `age_days` (whole days since `at`) are computed by the server on read; clients never derive them from their own
/// clock. `done`: the marked item is a done story, so the mark makes nothing urgent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UrgentMarkDto {
    pub at: DateTime<Utc>,
    pub by: String,
    pub reason: Option<String>,
    pub stale_since: DateTime<Utc>,
    pub stale: bool,
    pub age_days: u32,
    pub done: bool,
}

/// The initiative a war room row belongs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct WarRoomInitiativeDto {
    pub key: Key,
    pub title: String,
    pub horizon: String,
}

/// One row of the war room: a stored mark, fresh, stale or on a done story.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct WarRoomEntryDto {
    pub item: ItemRefDto,
    pub title: String,
    pub initiative: Option<WarRoomInitiativeDto>,
    pub mark: UrgentMarkDto,
}

/// Mark an item urgent, replacing any mark it had (its age restarts); the reason is optional, at most 200 characters.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MarkUrgent {
    #[serde(default)]
    pub reason: Option<String>,
}

/// The war-room rows the caller saw; bulk clear and renew act on exactly these.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WarRoomItems {
    pub items: Vec<ItemRefDto>,
}

/// `POST /war-room/promise`: turn the urgent mark on a story or an epic into a promise in one action (kb/ADR-0024 R4):
/// the promise is set as `SetPromise` sets it, then the mark is cleared. A date or a sprint shortcut, exactly one;
/// `to` left out keeps the current recipient, `""` clears it. Any other field is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PromiseMark {
    pub item: ItemRefDto,
    #[serde(default)]
    pub on: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub shortcut: Option<crate::PromiseShortcut>,
    #[serde(default)]
    pub to: Option<String>,
    /// The `at` of the mark the caller showed (`UrgentMarkDto.at`, sent back as it was read). When sent, the
    /// conversion is refused, and nothing is saved, unless the item's mark still has that `at` when its row is locked:
    /// a mark renewed, replaced or cleared meanwhile is not converted. Left out, any mark is converted (the CLI's
    /// explicit `war-room promise`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_at: Option<chrono::DateTime<chrono::Utc>>,
}
