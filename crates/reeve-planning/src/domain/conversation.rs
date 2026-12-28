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
    /// An interactive token, not acting through a connected app: the person themself.
    pub in_person: bool,
    pub local_agent_session: bool,
}

const NOT_IN_PERSON: &str =
    "by its person, interactively: not by an agent, a token or a connected app";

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
    if !by.in_person || by.local_agent_session {
        return Err(format!("an ask is answered {NOT_IN_PERSON}"));
    }
    Ok(())
}

/// A comment as it stands, read under its row lock, for an edit or a removal (GRA-1054). `author` must already be
/// `reeve_protocol::normalise_email`d. `ask_open` is `None` when the comment is no ask; `answers` says whether it
/// answered one (a comment can be both).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentFacts {
    pub author: String,
    pub body: String,
    pub thread_id: i64,
    pub removed: bool,
    pub ask_open: Option<bool>,
    pub answers: bool,
    pub version: i64,
}

/// Who asks to change a comment. `email` must already be normalised; `in_person` as for `Answerer`.
#[derive(Debug, Clone, Copy)]
pub struct Changer<'a> {
    pub email: &'a str,
    pub in_person: bool,
}

/// What the author asks to do to a comment: new text (with the version the caller read, if it names one), or remove it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentChange<'a> {
    Edit { body: &'a str, version: Option<i64> },
    Remove,
}

/// What a change writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeOutcome {
    /// A repeat: the same text again, or removing a removed comment.
    Nothing,
    /// The new text, trimmed.
    Edit(String),
    /// Removing an open ask withdraws it first (kb/ADR-0034 R3).
    Remove { withdraw_ask: bool },
}

/// Why a change to a comment is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeRefused {
    NotTheAuthor,
    Invalid(String),
    /// The edit names a version the comment is no longer at.
    Stale {
        current: i64,
    },
}

/// GRA-1054: only the author changes a comment, admins included. A removed comment cannot be edited; an ask is never
/// edited, because an answer names the ask, not the words its person read; an answer is changed only in person, as it
/// is written (kb/ADR-0034 R3). A stale version is refused unless the text is already the one sent.
pub fn check_change(
    facts: &CommentFacts,
    by: Changer<'_>,
    change: CommentChange<'_>,
) -> Result<ChangeOutcome, ChangeRefused> {
    if facts.author != by.email {
        return Err(ChangeRefused::NotTheAuthor);
    }
    if facts.removed {
        return match change {
            CommentChange::Remove => Ok(ChangeOutcome::Nothing),
            CommentChange::Edit { .. } => Err(ChangeRefused::Invalid(
                "this comment was removed: it can't be edited".into(),
            )),
        };
    }
    if facts.answers && !by.in_person {
        return Err(ChangeRefused::Invalid(format!(
            "an answer is changed {NOT_IN_PERSON}"
        )));
    }
    let (body, version) = match change {
        CommentChange::Remove => {
            return Ok(ChangeOutcome::Remove {
                withdraw_ask: facts.ask_open == Some(true),
            });
        }
        CommentChange::Edit { body, version } => (body, version),
    };
    check_body(body).map_err(ChangeRefused::Invalid)?;
    if facts.ask_open.is_some() {
        return Err(ChangeRefused::Invalid(
            "an ask can't be edited: remove it (an open ask is withdrawn) and ask again".into(),
        ));
    }
    let body = body.trim();
    if body == facts.body {
        return Ok(ChangeOutcome::Nothing);
    }
    match version {
        Some(v) if v != facts.version => Err(ChangeRefused::Stale {
            current: facts.version,
        }),
        _ => Ok(ChangeOutcome::Edit(body.into())),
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
            in_person: true,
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
                    in_person: false,
                    ..by(eva)
                }
            )
            .is_err(),
            "an automation token or a connected app"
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
            answers: false,
            version: 3,
        }
    }

    const DAN: Changer<'static> = Changer {
        email: "dan@example.com",
        in_person: true,
    };

    fn edit(body: &str) -> CommentChange<'_> {
        CommentChange::Edit {
            body,
            version: None,
        }
    }

    fn edited(body: &str) -> Result<ChangeOutcome, ChangeRefused> {
        Ok(ChangeOutcome::Edit(body.into()))
    }

    const REMOVED: Result<ChangeOutcome, ChangeRefused> = Ok(ChangeOutcome::Remove {
        withdraw_ask: false,
    });

    /// Catches: a change by anyone but the author accepted, whatever it is (admins have no flag here at all), and an
    /// imported comment (its author is the Jira display text, not an email) taken as its person's.
    #[test]
    fn only_the_author_changes_a_comment() {
        let eva = Changer {
            email: "eva@example.com",
            in_person: true,
        };
        let removed = CommentFacts {
            removed: true,
            ..comment_facts()
        };
        for (facts, change) in [
            (&comment_facts(), edit("hi")),
            (&comment_facts(), CommentChange::Remove),
            (&removed, CommentChange::Remove),
        ] {
            assert_eq!(
                check_change(facts, eva, change),
                Err(ChangeRefused::NotTheAuthor)
            );
        }
        let imported = CommentFacts {
            author: "dan example (dan@example.com)".into(),
            ..comment_facts()
        };
        assert_eq!(
            check_change(&imported, DAN, CommentChange::Remove),
            Err(ChangeRefused::NotTheAuthor)
        );
    }

    /// Catches: a repeat (same text, second removal) treated as a change, so a retry would log twice; an edit not
    /// trimmed; a removed comment edited.
    #[test]
    fn a_repeat_changes_nothing() {
        assert_eq!(
            check_change(&comment_facts(), DAN, edit(" hello ")),
            Ok(ChangeOutcome::Nothing)
        );
        assert_eq!(
            check_change(&comment_facts(), DAN, edit(" bye ")),
            edited("bye")
        );
        assert_eq!(
            check_change(&comment_facts(), DAN, CommentChange::Remove),
            REMOVED
        );
        let removed = CommentFacts {
            removed: true,
            ..comment_facts()
        };
        assert_eq!(
            check_change(&removed, DAN, CommentChange::Remove),
            Ok(ChangeOutcome::Nothing)
        );
        assert!(matches!(
            check_change(&removed, DAN, edit("again")),
            Err(ChangeRefused::Invalid(m)) if m.contains("removed")
        ));
    }

    /// Catches: an ask edited in any state, removing an open ask without withdrawing it (or a closed one withdrawn), or
    /// an edit that skips the body checks.
    #[test]
    fn an_ask_is_never_edited_and_removing_an_open_one_withdraws_it() {
        for open in [true, false] {
            let ask = CommentFacts {
                ask_open: Some(open),
                ..comment_facts()
            };
            assert!(matches!(
                check_change(&ask, DAN, edit("q?")),
                Err(ChangeRefused::Invalid(m)) if m.contains("an ask can't be edited")
            ));
            assert_eq!(
                check_change(&ask, DAN, CommentChange::Remove),
                Ok(ChangeOutcome::Remove { withdraw_ask: open })
            );
        }
        for bad in ["  ".to_string(), "x".repeat(BODY_MAX_CHARS + 1)] {
            assert!(matches!(
                check_change(&comment_facts(), DAN, edit(&bad)),
                Err(ChangeRefused::Invalid(_))
            ));
        }
    }

    /// Catches (r124): an answer changed by a token or an app; another comment by one is fine.
    #[test]
    fn an_answer_is_changed_only_in_person() {
        let token = Changer {
            in_person: false,
            ..DAN
        };
        let answer = CommentFacts {
            answers: true,
            ..comment_facts()
        };
        assert!(matches!(
            check_change(&answer, token, CommentChange::Remove),
            Err(ChangeRefused::Invalid(m)) if m.contains("interactively")
        ));
        assert!(check_change(&answer, token, edit("x")).is_err());
        assert_eq!(check_change(&answer, DAN, edit("x")), edited("x"));
        assert_eq!(check_change(&answer, DAN, CommentChange::Remove), REMOVED);
        assert_eq!(
            check_change(&comment_facts(), token, CommentChange::Remove),
            REMOVED
        );
    }

    /// Catches (r124): a stale version accepted, or a retry of the edit that made the text refused.
    #[test]
    fn a_stale_version_is_refused_unless_the_text_is_already_sent() {
        let at = |version| CommentChange::Edit {
            body: "bye",
            version: Some(version),
        };
        assert_eq!(check_change(&comment_facts(), DAN, at(3)), edited("bye"));
        assert_eq!(
            check_change(&comment_facts(), DAN, at(2)),
            Err(ChangeRefused::Stale { current: 3 })
        );
        let made = CommentFacts {
            body: "bye".into(),
            ..comment_facts()
        };
        assert_eq!(check_change(&made, DAN, at(2)), Ok(ChangeOutcome::Nothing));
    }
}
