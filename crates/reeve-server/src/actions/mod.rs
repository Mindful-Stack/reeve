//! Actions: everything between the caller check and the response, shared by an API route and its MCP tool, so the
//! two run the same code and the same validation (kb/ADR-0029 R1). Every action has one shape:
//!
//! ```text
//! async fn <name>(state: &AppState, who: &Acting<'_>, <the input its route takes>) -> Result<<Dto>, AppError>
//! ```
//!
//! It answers what its route sends, and beside it what its tool's receipt needs when that is more. A create
//! answers a pair, the DTO and whether this call created it (`create_story`: `(StoryDto, bool)`): the route sends
//! the DTO, and the receipt needs the flag. An edit answers an `Edited` (`edit_story`, `edit_epic`,
//! `edit_initiative`): what its route sends (`answer`) and the item as its write left it (`written`), which its
//! receipt is built from. A comment action answers the comment's id and whether this call wrote
//! it (`Commented`), and for an item what it resolved; its route reads the thread it sends from that. A link
//! action answers a struct (`ItemLinkWritten`, `WebLinkWritten`): the list its route sends, and what a receipt
//! needs beside it (each item as resolved, the web link's id, whether this call changed anything).
//!
//! The input is what the route takes (its path, its query struct or its body), not the tool's type: the route
//! passes what it parsed, and a tool is an adapter that turns its own narrower input into the route's and calls the
//! same action. A check that sits in a route function moves into the action when that route gets a tool.
mod comments;
mod decisions;
mod epics;
mod initiatives;
mod links;
mod search;
mod sprints;
mod stories;
mod templates;

use crate::{error::AppError, state::AppState};
use chrono::{DateTime, Utc};
pub(crate) use comments::{
    add_decision_comment, add_item_comment, add_story_comment, list_comments,
};
pub(crate) use decisions::{
    DecisionQuery, decision_dto, decision_scope, list_decisions, resolve_on,
};
pub(crate) use epics::{EpicQuery, create_epic, edit_epic, get_epic, list_epics};
pub(crate) use initiatives::{
    create_initiative, edit_initiative, get_initiative, list_initiatives,
};
pub(crate) use links::{
    WebLinkWritten, add_item_link, add_web_link, list_item_links, remove_item_link, remove_web_link,
};
use reeve_identity::AccessPolicy;
use reeve_protocol::{RequiredDecisionDto, Via};
pub(crate) use search::{SearchQuery, search};
pub(crate) use sprints::{get_sprint, list_sprints};
pub(crate) use stories::{
    StoryQuery, create_story, edit_story, list_stories, move_story, read_story, story_context,
};

/// What an edit answers. `answer` is what the route sends: every field the aggregate carries as this call's write
/// left it (`written`'s), and what it does not carry (the urgent mark and the promise, on the item's row but in no
/// aggregate, and what other tables hold) read after the commit, so those can be a moment newer than the write
/// (`Handlers::story_dto_as_written`, whose doc lists them and states that accepted limit, and its epic and
/// initiative forms). `written` is the item as this call's write left it, which a tool's receipt is built from
/// alone. Neither reports another caller's title or
/// version as this call's when one lands between the commit and the read: a caller that sent that later version
/// with text it read before would overwrite a change it never saw.
pub(crate) struct Edited<D, I> {
    pub(crate) answer: D,
    pub(crate) written: I,
}

/// What an action may need to know about the caller: planning's context (actor, channel, the request's one
/// timestamp, and the client when the call came through MCP) and the access policy the request was authenticated
/// with, which owner validation needs and which cannot be recovered from an input.
///
/// `policy` is private to `actions`, so an `Acting` is built in one place, `Acting::new`. A caller with no client
/// is an API caller (the API, the CLI, the web client): `write_key` reads it so.
pub(crate) struct Acting<'a> {
    pub(crate) ctx: reeve_planning::Ctx,
    policy: &'a AccessPolicy,
}

impl<'a> Acting<'a> {
    /// The one constructor: `Caller::acting` and `McpCaller::acting` both call it, so the two cannot differ.
    pub(crate) fn new(
        email: &str,
        via: Via,
        now: DateTime<Utc>,
        policy: &'a AccessPolicy,
        client: Option<String>,
    ) -> Self {
        Self {
            ctx: reeve_planning::Ctx {
                actor: email.to_string(),
                via,
                now,
                client,
            },
            policy,
        }
    }
}

/// What the idempotency key of every MCP caller starts with. Reserved: `write_key` refuses it to an API caller.
const MCP_KEYS: &str = "mcp:";
/// What the idempotency key of every item `reeve apply` creates starts with (`plan_key` in `reeve_planning`). Reserved:
/// `item_key` refuses it to a single create of an initiative, an epic, a story or a required decision, the levels a
/// plan creates (comments, which a plan never creates, are not refused). Only a plan can then store a key of that
/// shape, so a hand-written key cannot put one plan name at two levels (GRA-888, GRA-984).
const PLAN_KEYS: &str = "plan:";

impl Acting<'_> {
    /// Whether the call came through an MCP client: a caller with a client (`McpCaller::acting`). A caller with no
    /// client is an API caller (the API, the CLI, the web client).
    pub(crate) fn through_mcp(&self) -> bool {
        self.ctx.client.is_some()
    }

    /// The key of a create of a level a plan creates (an initiative, an epic, a story, a required decision): refused
    /// when it starts with `plan:`, for an API caller and an MCP caller alike, then stored as `write_key` stores it.
    pub(crate) fn item_key(&self, raw: &str) -> Result<String, AppError> {
        if raw.starts_with(PLAN_KEYS) {
            return Err(AppError::Validation(
                "an idempotency key must not start with plan: (reserved for reeve apply)".into(),
            ));
        }
        self.write_key(raw)
    }

    /// The idempotency key a write is stored under. Keys are unique across the instance and blind to who sent
    /// them, and a chat model invents short ones (`create-story-1`), so an MCP caller's key is stored as
    /// `mcp:<the caller's email>:<key>`: one person's chats share a key space, and no other person's chat can get
    /// their item back. An API caller's key is stored as it is, and may not start with `mcp:`, so that space cannot
    /// be written from the API either. An MCP caller is the one with a client (`McpCaller::acting`); a caller with
    /// no client is an API caller.
    ///
    /// The stored key is unambiguous only while the email has no colon (`a@example.com` with key `x:k` would
    /// otherwise equal `a@example.com:x` with key `k`). Identity does not forbid one in a domain, so no key is
    /// built for such an address; the sign-in providers cannot produce one.
    pub(crate) fn write_key(&self, raw: &str) -> Result<String, AppError> {
        if !self.through_mcp() {
            return if raw.starts_with(MCP_KEYS) {
                Err(AppError::Validation(
                    "an idempotency key must not start with mcp: (reserved for MCP clients)".into(),
                ))
            } else {
                Ok(raw.to_string())
            };
        }
        if !(1..=100).contains(&raw.chars().count()) || raw.chars().any(char::is_control) {
            return Err(AppError::Validation(
                "idempotency_key must be 1 to 100 characters, without control characters".into(),
            ));
        }
        let email = reeve_protocol::normalise_email(&self.ctx.actor);
        if email.contains(':') {
            return Err(AppError::Validation(
                "an idempotency key cannot be kept for an email address that contains a colon: it would not be this person's alone".into(),
            ));
        }
        Ok(format!("{MCP_KEYS}{email}:{raw}"))
    }

    /// kb/ADR-0029 R10, kept at the shared action and not only in the tool's adapter: a caller that came through
    /// an MCP client never overrides the readiness gate, so it may send no override reason at all. (An MCP token
    /// is interactive, so planning's own rule, "only `Via::Interactive` may override", would let it.)
    pub(crate) fn no_override_over_mcp(&self, reason: Option<&str>) -> Result<(), AppError> {
        if self.through_mcp() && reason.is_some() {
            return Err(AppError::Validation(
                "an MCP client cannot override the readiness gate: a person can, in the CLI or the web client".into(),
            ));
        }
        Ok(())
    }
}

/// An owner (a story's, an initiative's) must be an allowed user (allowed by the floor or a database entry): an
/// owner nobody can sign in as would hold work no one can pick up. The refusal repeats the owner bounded
/// (`text::echo`), so however long it is, the words after it are still said.
pub(super) fn allowed_owner(
    policy: &AccessPolicy,
    owner: Option<String>,
) -> Result<Option<String>, AppError> {
    match owner {
        Some(o) if !policy.is_allowed(&o) => {
            Err(reeve_planning::HandlerError::Validation(format!(
                "{} is not an allowed user",
                crate::text::echo(&reeve_protocol::normalise_email(&o))
            ))
            .into())
        }
        other => Ok(other),
    }
}

/// Sets `browse_url` on an already-built decision DTO: `<repo url>/blob/HEAD/<path>`, nothing for a repository
/// without an `https://` URL.
pub(crate) fn browse(s: &AppState, dto: &mut RequiredDecisionDto) {
    if let Some(r) = dto.record.as_mut() {
        r.browse_url = s.repo_urls.get(&r.repo).map(|base| {
            let path = r
                .path
                .trim_start_matches('/')
                .split('/')
                .map(|seg| urlencoding::encode(seg).into_owned())
                .collect::<Vec<_>>()
                .join("/");
            format!("{base}/blob/HEAD/{path}")
        });
    }
}

/// An optional key input (a parent, a filter, `before`) resolved through `Handlers::resolve_ref`.
pub(crate) async fn resolve_opt(
    h: &reeve_planning::Handlers,
    r: Option<&reeve_protocol::KeyRef>,
    item: reeve_protocol::ItemType,
) -> Result<Option<reeve_protocol::Key>, reeve_planning::HandlerError> {
    match r {
        Some(r) => Ok(Some(h.resolve_ref(r.as_str(), item).await?)),
        None => Ok(None),
    }
}

/// An edit's parent: `None` leaves it alone, `Some(None)` clears it, `Some(Some(r))` resolves `r`.
pub(crate) async fn resolve_edit(
    h: &reeve_planning::Handlers,
    r: Option<Option<reeve_protocol::KeyRef>>,
    item: reeve_protocol::ItemType,
) -> Result<Option<Option<reeve_protocol::Key>>, reeve_planning::HandlerError> {
    match r {
        Some(r) => Ok(Some(resolve_opt(h, r.as_ref(), item).await?)),
        None => Ok(None),
    }
}

/// A list filter naming an item. A filter is a query, not an address: a reference that matches nothing (an external
/// reference not imported yet) selects nothing, exactly as an unknown instance key does, so it is `Nothing` (200, empty
/// list) and not `NotFound`. Path parameters and body fields keep 404, where naming a missing item is an error.
pub(crate) enum FilterRef {
    Unset,
    Is(reeve_protocol::Key),
    Nothing,
}

pub(crate) async fn resolve_filter(
    h: &reeve_planning::Handlers,
    r: Option<&reeve_protocol::KeyRef>,
    item: reeve_protocol::ItemType,
) -> Result<FilterRef, reeve_planning::HandlerError> {
    match resolve_opt(h, r, item).await {
        Ok(Some(k)) => Ok(FilterRef::Is(k)),
        Ok(None) => Ok(FilterRef::Unset),
        Err(reeve_planning::HandlerError::NotFound) => Ok(FilterRef::Nothing),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> AccessPolicy {
        AccessPolicy::floor_only(&reeve_identity::IdentityConfig {
            allowed_domains: vec!["example.com".into()],
            allowed_emails: vec![],
            admins: vec![],
        })
    }

    /// The key `email` stores `raw` under, through `client` (none: an API caller).
    fn stored(email: &str, client: Option<&str>, raw: &str) -> Result<String, String> {
        let policy = policy();
        let who = Acting::new(
            email,
            Via::Interactive,
            Utc::now(),
            &policy,
            client.map(str::to_string),
        );
        who.write_key(raw).map_err(|e| match e {
            AppError::Validation(message) => message,
            other => panic!("not a validation error: {other:?}"),
        })
    }

    fn ok(key: &str) -> Result<String, String> {
        Ok(key.to_string())
    }

    fn refused(message: &str) -> Result<String, String> {
        Err(message.to_string())
    }

    #[test]
    fn an_mcp_callers_key_is_stored_under_the_callers_email_and_an_api_callers_as_it_is() {
        assert_eq!(
            stored("Dan@Example.com", Some("claude.ai"), "k1"),
            ok("mcp:dan@example.com:k1")
        );
        assert_eq!(stored("dan@example.com", None, "k1"), ok("k1"));
        // An API caller's key has no length rule of this function's, and may not be in the MCP callers' space.
        assert_eq!(
            stored("dan@example.com", None, ""),
            ok(""),
            "the handler's rule, not this one's"
        );
        assert_eq!(
            stored("dan@example.com", None, "mcp:bob@example.com:k1"),
            refused("an idempotency key must not start with mcp: (reserved for MCP clients)")
        );
        // An MCP caller may send any text of 1 to 100 characters, a leading `mcp:` included: it is stored inside
        // the caller's own space.
        assert_eq!(
            stored(
                "dan@example.com",
                Some("claude.ai"),
                "mcp:bob@example.com:k1"
            ),
            ok("mcp:dan@example.com:mcp:bob@example.com:k1")
        );
        let rule =
            refused("idempotency_key must be 1 to 100 characters, without control characters");
        for bad in [String::new(), "k".repeat(101), "k\n1".to_string()] {
            assert_eq!(stored("dan@example.com", Some("claude.ai"), &bad), rule);
        }
        assert!(stored("dan@example.com", Some("claude.ai"), &"å".repeat(100)).is_ok());
    }

    /// Catches: a hand-written key shaped like a plan's (`plan:<length>:<id>:<name>`) reaching a single create of a
    /// level a plan creates, from the API or over MCP, and so putting one plan name at two levels; and the
    /// reservation spreading to `write_key`, which comments use (a plan never creates a comment). A key that only
    /// contains `plan:` is fine.
    #[test]
    fn a_key_starting_with_plan_is_reserved_for_the_levels_a_plan_creates() {
        let item = |client: Option<&str>, raw: &str| {
            let policy = policy();
            let who = Acting::new(
                "dan@example.com",
                Via::Interactive,
                Utc::now(),
                &policy,
                client.map(str::to_string),
            );
            who.item_key(raw).map_err(|e| match e {
                AppError::Validation(m) => m,
                other => panic!("{other:?}"),
            })
        };
        let rule =
            refused("an idempotency key must not start with plan: (reserved for reeve apply)");
        for client in [None, Some("claude.ai")] {
            assert_eq!(item(client, "plan:1:p:x"), rule);
            assert_eq!(item(client, "plan:"), rule);
            assert!(item(client, "my-plan:1").is_ok());
            assert!(item(client, "Plan:1").is_ok());
            assert!(
                stored("dan@example.com", client, "plan:1:p:x").is_ok(),
                "comments are not refused"
            );
        }
    }

    /// Two people can never produce one stored key. With a colon in an email the format would be ambiguous
    /// (`a@example.com` + `x:k` against `a@example.com:x` + `k`), so no key is built for such an address.
    #[test]
    fn no_key_is_built_for_an_email_with_a_colon_so_two_people_cannot_collide() {
        let one = stored("a@example.com", Some("claude.ai"), "x:k");
        assert_eq!(one, ok("mcp:a@example.com:x:k"));
        let other = stored("a@example.com:x", Some("claude.ai"), "k");
        assert_ne!(other, one, "the collision");
        assert_eq!(
            other,
            refused(
                "an idempotency key cannot be kept for an email address that contains a colon: it would not be this person's alone"
            )
        );
    }

    /// kb/ADR-0029 R10 at the shared action, whatever an adapter passes: a caller that came through an MCP client
    /// may send no override reason, not even an empty one. An API caller may; whether its reason overrides
    /// anything is planning's rule (only `Via::Interactive`).
    #[test]
    fn a_caller_that_came_through_mcp_may_send_no_override_reason() {
        let policy = policy();
        let through = |client: Option<&str>| {
            Acting::new(
                "dan@example.com",
                Via::Interactive,
                Utc::now(),
                &policy,
                client.map(str::to_string),
            )
        };
        let mcp = through(Some("claude.ai"));
        assert!(mcp.no_override_over_mcp(None).is_ok());
        for reason in ["agreed in standup", ""] {
            match mcp.no_override_over_mcp(Some(reason)) {
                Err(AppError::Validation(message)) => assert_eq!(
                    message,
                    "an MCP client cannot override the readiness gate: a person can, in the CLI or the web client"
                ),
                other => panic!("not refused: {other:?}"),
            }
        }
        // The control: the API's caller is not this rule's.
        assert!(
            through(None)
                .no_override_over_mcp(Some("agreed in standup"))
                .is_ok()
        );
    }
}
