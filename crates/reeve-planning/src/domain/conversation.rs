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
        if self.answers.is_some() && self.reply_to.is_none() {
            return Err("an answer is a reply in the ask's thread".into());
        }
        let mut seen = std::collections::HashSet::new();
        for p in self.mentions.iter().chain(&self.asks) {
            if !seen.insert(p.as_str()) {
                return Err(format!(
                    "{p} is named twice: a person is mentioned or asked once"
                ));
            }
        }
        if seen.len() > PEOPLE_MAX {
            return Err(format!("at most {PEOPLE_MAX} people per comment"));
        }
        Ok(())
    }
}

/// An ask as it stands, read under its row lock. Emails must already be `reeve_protocol::normalise_email`d by
/// the caller: `check_answer` compares them as bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskFacts {
    pub thread_id: i64,
    pub asker: String,
    pub recipients: Vec<String>,
    pub open: bool,
}

/// Who is answering, and how (kb/ADR-0034 R3). `email` must already be `reeve_protocol::normalise_email`d.
#[derive(Debug, Clone)]
pub struct Answerer {
    pub email: String,
    pub thread_id: Option<i64>,
    pub interactive: bool,
    pub through_mcp: bool,
    pub local_agent_session: bool,
}

/// kb/ADR-0034 R3: answered only by a comment in its thread, from a person asked, through an interactive token,
/// carrying no local agent session and not through MCP, while it is open.
/// Refusals are Validation (exit 1) so the reason reaches the caller; HandlerError::Forbidden carries none.
pub fn check_answer(ask: &AskFacts, by: &Answerer) -> Result<(), String> {
    if !ask.open {
        return Err("this ask is already answered or withdrawn".into());
    }
    if by.thread_id != Some(ask.thread_id) {
        return Err("an answer is a reply in the ask's thread".into());
    }
    if !ask.recipients.iter().any(|r| r == &by.email) {
        return Err("only a person asked can answer".into());
    }
    if !by.interactive || by.through_mcp || by.local_agent_session {
        return Err(
            "an ask is answered by its person, interactively: not by an agent, a token or a connected app"
                .into(),
        );
    }
    Ok(())
}

/// A comment as it stands, read under its row lock, for an edit or a removal (GRA-1054). `author` must already be
/// `reeve_protocol::normalise_email`d; `ask_open` is `None` when the comment is no ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentFacts {
    pub author: String,
    pub body: String,
    pub thread_id: i64,
    pub removed: bool,
    pub ask_open: Option<bool>,
}

/// What the author asks to do to a comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentChange<'a> {
    /// New text, as sent (it is checked and trimmed like a new comment's).
    Edit(&'a str),
    Remove,
}

/// Why a change to a comment is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeRefused {
    /// Only the comment's author may change it; admins included (GRA-1054).
    NotTheAuthor,
    /// The reason, for the caller.
    Invalid(String),
}

/// GRA-1054: only the author edits or removes a comment, admins included. A removed comment cannot be edited; an ask
/// can be edited only while it is open, and only its text. Answers whether the change changes anything: the same
/// text again, or removing a removed comment, is a repeat that writes nothing. `by` must already be normalised.
pub fn check_change(
    facts: &CommentFacts,
    by: &str,
    change: CommentChange<'_>,
) -> Result<bool, ChangeRefused> {
    if facts.author != by {
        return Err(ChangeRefused::NotTheAuthor);
    }
    match change {
        CommentChange::Remove => Ok(!facts.removed),
        CommentChange::Edit(body) => {
            if facts.removed {
                return Err(ChangeRefused::Invalid(
                    "this comment was removed: it can't be edited".into(),
                ));
            }
            check_body(body).map_err(ChangeRefused::Invalid)?;
            if facts.ask_open == Some(false) {
                return Err(ChangeRefused::Invalid(
                    "an ask can be edited only while it is open: this one is answered or withdrawn"
                        .into(),
                ));
            }
            Ok(body.trim() != facts.body)
        }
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

    fn facts() -> AskFacts {
        AskFacts {
            thread_id: 10,
            asker: "dan@example.com".into(),
            recipients: vec!["eva@example.com".into()],
            open: true,
        }
    }
    fn by(email: &str) -> Answerer {
        Answerer {
            email: email.into(),
            thread_id: Some(10),
            interactive: true,
            through_mcp: false,
            local_agent_session: false,
        }
    }

    /// Catches each path to an answer kb/ADR-0034 R3 forbids; every line breaks one condition only.
    #[test]
    fn only_a_person_asked_answers_interactively_in_the_thread() {
        let eva = "eva@example.com";
        assert!(check_answer(&facts(), &by(eva)).is_ok());
        assert!(
            check_answer(&facts(), &by("bo@example.com")).is_err(),
            "not asked"
        );
        assert!(
            check_answer(
                &facts(),
                &Answerer {
                    thread_id: Some(11),
                    ..by(eva)
                }
            )
            .is_err(),
            "other thread"
        );
        assert!(
            check_answer(
                &facts(),
                &Answerer {
                    thread_id: None,
                    ..by(eva)
                }
            )
            .is_err(),
            "not a reply"
        );
        assert!(
            check_answer(
                &facts(),
                &Answerer {
                    interactive: false,
                    ..by(eva)
                }
            )
            .is_err(),
            "automation token"
        );
        assert!(
            check_answer(
                &facts(),
                &Answerer {
                    through_mcp: true,
                    ..by(eva)
                }
            )
            .is_err(),
            "MCP"
        );
        assert!(
            check_answer(
                &facts(),
                &Answerer {
                    local_agent_session: true,
                    ..by(eva)
                }
            )
            .is_err(),
            "agent"
        );
        assert!(
            check_answer(
                &AskFacts {
                    open: false,
                    ..facts()
                },
                &by(eva)
            )
            .is_err(),
            "closed"
        );
    }

    /// Catches: duplicates or over 20 people, which would inflate notifications later.
    #[test]
    fn people_are_unique_and_at_most_twenty() {
        let people = |r: std::ops::Range<usize>| -> Vec<String> {
            r.map(|i| format!("p{i}@example.com")).collect()
        };
        let split = |m: usize, a: usize| Conversation {
            mentions: people(0..m),
            asks: people(m..m + a),
            ..conv()
        };
        assert!(split(10, 11).check().is_err(), "21 across both lists");
        assert!(split(10, 10).check().is_ok(), "20 across both lists");
        let c = Conversation {
            mentions: vec!["a@example.com".into(), "a@example.com".into()],
            ..conv()
        };
        assert!(c.check().is_err());
        let both = Conversation {
            mentions: vec!["a@example.com".into()],
            asks: vec!["a@example.com".into()],
            ..conv()
        };
        assert!(
            both.check().is_err(),
            "a person is mentioned or asked, not both"
        );
    }

    /// Catches: an answer accepted without naming its thread (R3: in its thread).
    #[test]
    fn an_answer_is_a_reply() {
        assert!(
            Conversation {
                answers: Some(1),
                ..conv()
            }
            .check()
            .is_err()
        );
        assert!(
            Conversation {
                answers: Some(1),
                reply_to: Some(1),
                ..conv()
            }
            .check()
            .is_ok()
        );
    }

    fn comment_facts() -> CommentFacts {
        CommentFacts {
            author: "dan@example.com".into(),
            body: "hello".into(),
            thread_id: 1,
            removed: false,
            ask_open: None,
        }
    }

    /// Catches: a change by anyone but the author accepted, whatever it is (admins have no flag here at all).
    #[test]
    fn only_the_author_changes_a_comment() {
        for change in [CommentChange::Edit("hi"), CommentChange::Remove] {
            assert_eq!(
                check_change(&comment_facts(), "eva@example.com", change),
                Err(ChangeRefused::NotTheAuthor)
            );
        }
        let removed = CommentFacts {
            removed: true,
            ..comment_facts()
        };
        assert_eq!(
            check_change(&removed, "eva@example.com", CommentChange::Remove),
            Err(ChangeRefused::NotTheAuthor),
            "a removed comment is still not someone else's to remove"
        );
    }

    /// Catches: a repeat (same text, second removal) treated as a change, so a retry would log twice.
    #[test]
    fn a_repeat_changes_nothing() {
        let me = "dan@example.com";
        assert_eq!(
            check_change(&comment_facts(), me, CommentChange::Edit(" hello ")),
            Ok(false)
        );
        assert_eq!(
            check_change(&comment_facts(), me, CommentChange::Edit("bye")),
            Ok(true)
        );
        assert_eq!(
            check_change(&comment_facts(), me, CommentChange::Remove),
            Ok(true)
        );
        let removed = CommentFacts {
            removed: true,
            ..comment_facts()
        };
        assert_eq!(check_change(&removed, me, CommentChange::Remove), Ok(false));
        assert!(matches!(
            check_change(&removed, me, CommentChange::Edit("again")),
            Err(ChangeRefused::Invalid(m)) if m.contains("removed")
        ));
    }

    /// Catches: an answered or withdrawn ask edited, or an edit that skips the body checks.
    #[test]
    fn an_ask_is_edited_only_while_open_and_text_is_checked() {
        let me = "dan@example.com";
        let open = CommentFacts {
            ask_open: Some(true),
            ..comment_facts()
        };
        let closed = CommentFacts {
            ask_open: Some(false),
            ..comment_facts()
        };
        assert_eq!(check_change(&open, me, CommentChange::Edit("q?")), Ok(true));
        assert!(matches!(
            check_change(&closed, me, CommentChange::Edit("q?")),
            Err(ChangeRefused::Invalid(m)) if m.contains("only while it is open")
        ));
        assert_eq!(check_change(&closed, me, CommentChange::Remove), Ok(true));
        assert!(matches!(
            check_change(&comment_facts(), me, CommentChange::Edit("  ")),
            Err(ChangeRefused::Invalid(_))
        ));
    }
}
