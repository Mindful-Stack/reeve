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
/// A local agent session label is at most this many characters, after trimming.
pub const SESSION_MAX_CHARS: usize = 200;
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

/// A handler calls this and `Conversation::check` before any write. Counts the trimmed body, in characters.
pub fn check_body(body: &str) -> Result<(), String> {
    if body.trim().is_empty() {
        return Err("empty comment".into());
    }
    if body.trim().chars().count() > BODY_MAX_CHARS {
        return Err(format!("a comment is at most {BODY_MAX_CHARS} characters"));
    }
    Ok(())
}

impl Conversation {
    /// The checks that need nothing but the input. A handler calls this and `check_body` before any write.
    pub fn check(&self) -> Result<(), String> {
        if self.reply_to.is_some() && self.split_from.is_some() {
            return Err("a split starts a thread: it cannot also be a reply".into());
        }
        if let Some(s) = &self.local_agent_session {
            let s = s.trim();
            let off_the_line = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
            if s.is_empty() || s.chars().count() > SESSION_MAX_CHARS || s.chars().any(off_the_line)
            {
                return Err(format!(
                    "a local agent session is 1 to {SESSION_MAX_CHARS} characters on one line"
                ));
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
        for bad in [
            "".to_string(),
            "   ".into(),
            "a\nb".into(),
            "å".repeat(SESSION_MAX_CHARS + 1),
            "a\u{2028}b".into(),
        ] {
            let c = Conversation {
                local_agent_session: Some(bad.clone()),
                ..conv()
            };
            assert!(c.check().is_err(), "{bad:?}");
        }
        for good in [
            "2f1c-uuid".to_string(),
            "å".repeat(SESSION_MAX_CHARS),
            format!(" {} ", "å".repeat(SESSION_MAX_CHARS)),
        ] {
            let c = Conversation {
                local_agent_session: Some(good),
                ..conv()
            };
            assert!(c.check().is_ok());
        }
    }

    /// Catches: counting the untrimmed body, when the trimmed one is stored.
    #[test]
    fn the_trimmed_body_is_what_is_counted() {
        assert!(check_body(&format!("{}\n", "å".repeat(BODY_MAX_CHARS))).is_ok());
    }
}
