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

/// A comment's body is at most this many characters (spec §1; there was no cap before).
pub const BODY_MAX_CHARS: usize = 8_000;
/// At most this many people across a comment's mentions and asks together (spec §1).
pub const PEOPLE_MAX: usize = 20;

/// What a new comment says about its conversation, beside its body. The server fills `mentions` and `asks` with
/// normalised emails it has checked against the allowlist (kb/ADR-0034 R2); planning never reads identity.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conversation {
    pub reply_to: Option<i64>,
    pub split_from: Option<i64>,
    pub mentions: Vec<String>,
    pub asks: Vec<String>,
    pub answers: Option<i64>,
    pub local_agent_session: Option<String>,
}

pub fn check_body(body: &str) -> Result<(), String> {
    if body.trim().is_empty() {
        return Err("empty comment".into());
    }
    if body.chars().count() > BODY_MAX_CHARS {
        return Err(format!("a comment is at most {BODY_MAX_CHARS} characters"));
    }
    Ok(())
}

impl Conversation {
    /// The checks that need nothing but the input.
    pub fn check(&self) -> Result<(), String> {
        if self.reply_to.is_some() && self.split_from.is_some() {
            return Err("a split starts a thread: it cannot also be a reply".into());
        }
        if let Some(s) = &self.local_agent_session {
            let s = s.trim();
            if s.is_empty() || s.chars().count() > 200 || s.chars().any(char::is_control) {
                return Err("a local agent session is 1 to 200 characters on one line".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv() -> Conversation {
        Conversation::default()
    }

    /// Catches: a body limit counted in bytes (a Swedish comment of 8 000 characters is over 8 000 bytes).
    #[test]
    fn the_body_limit_counts_characters() {
        let ok = "å".repeat(BODY_MAX_CHARS);
        assert!(check_body(&ok).is_ok());
        assert!(check_body(&format!("{ok}x")).is_err());
        assert!(check_body("  \n").is_err());
    }

    /// Catches: a comment that is both a reply and a split (a split starts a thread, kb/ADR-0034 R1).
    #[test]
    fn a_split_is_never_a_reply() {
        let c = Conversation {
            reply_to: Some(1),
            split_from: Some(2),
            ..conv()
        };
        assert!(c.check().is_err());
        assert!(
            Conversation {
                reply_to: Some(1),
                ..conv()
            }
            .check()
            .is_ok()
        );
        assert!(
            Conversation {
                split_from: Some(2),
                ..conv()
            }
            .check()
            .is_ok()
        );
    }

    /// Catches: a session label that is empty, too long, or carries control characters (it reaches terminals).
    #[test]
    fn a_local_agent_session_is_one_short_line() {
        for bad in ["", "   ", "a\nb", &"x".repeat(201)] {
            let c = Conversation {
                local_agent_session: Some(bad.into()),
                ..conv()
            };
            assert!(c.check().is_err(), "{bad:?}");
        }
        let c = Conversation {
            local_agent_session: Some("2f1c-uuid".into()),
            ..conv()
        };
        assert!(c.check().is_ok());
    }
}
