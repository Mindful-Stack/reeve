use super::finish;
use crate::client::Client;
use clap::Subcommand;
use reeve_protocol::*;

#[derive(Subcommand)]
pub enum Comment {
    /// Add a comment to an initiative, an epic or a story (--item, its key says which) or a required decision (--decision);
    /// prints the thread. A repeated --idempotency-key adds nothing.
    Add {
        /// Caller-chosen key that makes a retried comment safe.
        #[arg(long)]
        idempotency_key: String,
        /// Initiative, epic or story to comment on (`--story` is an alias).
        #[arg(
            long,
            alias = "story",
            conflicts_with = "decision",
            required_unless_present = "decision"
        )]
        item: Option<KeyRef>,
        /// Decision id to comment on (decisions are numbered, not keyed).
        #[arg(long)]
        decision: Option<i64>,
        /// The comment text.
        #[arg(long, allow_hyphen_values = true)]
        body: String,
        /// Reply to this thread (its first comment's id, as `comment ls` shows it).
        #[arg(long, conflicts_with = "split_from")]
        reply: Option<i64>,
        /// Start a new thread that continues the conversation of this comment (any item's).
        #[arg(long)]
        split_from: Option<i64>,
        /// Mention a person (an allowed user's email); repeat for more.
        #[arg(long)]
        mention: Vec<String>,
        /// Ask a person (they are waited on until one answers); repeat for more.
        #[arg(long)]
        ask: Vec<String>,
        /// This comment answers that ask (its id); use with --reply on the ask's thread. Only a person asked answers,
        /// typing it themselves (kb/ADR-0034 R3): a comment carrying an agent's session is refused; a person typing in
        /// an agent's pane adds --no-agent.
        #[arg(long, requires = "reply")]
        answers: Option<i64>,
        /// Do not mark this comment as the herdr pane's agent's, when a person types it in an agent's pane.
        #[arg(long)]
        no_agent: bool,
    },
    /// Change the text of a comment you wrote (its id, as `comment ls` shows it); prints its thread, marked edited.
    /// Only its author may: anyone else, an admin included, is refused (exit 2). An ask can't be edited (remove it and
    /// ask again); an answer is edited only interactively, not with an automation token. Mentions stay as written, and
    /// nobody is told. The same text again changes nothing.
    Edit {
        /// The comment's id.
        id: i64,
        /// The new text.
        #[arg(long, allow_hyphen_values = true)]
        body: String,
        /// The comment's version as you read it (`version` in `comment ls --json`): if it has changed since, the
        /// edit is refused as a conflict (exit 1) naming the current version, unless the text is already this.
        #[arg(long)]
        version: Option<i64>,
    },
    /// Remove a comment you wrote (its id); prints its thread, where it stays as a marker of who removed it and when,
    /// without its text. Only its author may: anyone else, an admin included, is refused (exit 2). Removing an open ask
    /// withdraws it. Removing it again changes nothing.
    Rm {
        /// The comment's id.
        id: i64,
    },
    /// List the comments on an initiative, an epic or a story (--item) or a required decision (--decision).
    Ls {
        /// Initiative, epic or story to list comments of (`--story` is an alias).
        #[arg(
            long,
            alias = "story",
            conflicts_with = "decision",
            required_unless_present = "decision"
        )]
        item: Option<KeyRef>,
        /// Decision id to list comments of.
        #[arg(long)]
        decision: Option<i64>,
    },
}

fn base(item: Option<KeyRef>, decision: Option<i64>) -> String {
    match (item, decision) {
        (Some(k), _) => format!("/items/{k}/comments"),
        (None, Some(id)) => format!("/decisions/{id}/comments"),
        (None, None) => unreachable!("clap requires one of --item, --decision"),
    }
}

fn render_all(cs: &[CommentDto]) -> String {
    crate::render::thread(cs)
}

/// What `comment add` asked the server to do beyond a plain comment. One field per conversation flag, so a later flag
/// adds a field here and a line in `ignored_by_server`.
#[derive(Default)]
struct Asked {
    reply: bool,
    split_from: bool,
    mention: bool,
    ask: bool,
    answers: bool,
}

impl Asked {
    fn any(&self) -> bool {
        self.reply || self.split_from || self.mention || self.ask || self.answers
    }
}

/// The flags an older server dropped without a word: it stored a plain comment, so the comment it returns lacks
/// what the flag would have set. Empty when the server honoured everything asked (or nothing was asked).
fn ignored_by_server(asked: &Asked, cs: &[CommentDto]) -> Vec<&'static str> {
    let Some(new) = cs.iter().max_by_key(|c| c.id) else {
        return vec![];
    };
    // A server before conversations sends no thread_id on any comment; one that has them sets it on every comment.
    let old_server = cs.iter().all(|c| c.thread_id.is_none());
    let mut ignored = vec![];
    if asked.reply && (old_server || new.thread_id.is_none()) {
        ignored.push("--reply");
    }
    if asked.split_from && (old_server || new.split_from.is_none()) {
        ignored.push("--split-from");
    }
    if asked.mention && new.mentions.is_empty() {
        ignored.push("--mention");
    }
    if asked.ask && new.ask.is_none() {
        ignored.push("--ask");
    }
    if asked.answers && new.answers.is_none() {
        ignored.push("--answers");
    }
    ignored
}

/// Exit 1 and say so when the server ignored a conversation flag: the comment exists, as a plain one.
fn check_honoured(asked: &Asked, cs: &[CommentDto]) -> Option<i32> {
    let ignored = ignored_by_server(asked, cs);
    if ignored.is_empty() {
        return None;
    }
    let id = cs.iter().map(|c| c.id).max().unwrap_or_default();
    crate::terminal::err(&format!(
        "error: this server is older than this CLI and ignored {}: it stored comment #{id} as a plain comment, without them. \
         Ask the operator to upgrade the server.\n",
        ignored.join(", ")
    ));
    Some(1)
}

pub async fn run(c: &Client, cmd: Comment, json: bool) -> anyhow::Result<i32> {
    Ok(match cmd {
        Comment::Add {
            idempotency_key,
            item,
            decision,
            body,
            reply,
            split_from,
            mention,
            ask,
            answers,
            no_agent,
        } => {
            let asked = Asked {
                reply: reply.is_some(),
                split_from: split_from.is_some(),
                mention: !mention.is_empty(),
                ask: !ask.is_empty(),
                answers: answers.is_some(),
            };
            let out = c
                .post::<Vec<CommentDto>>(
                    &base(item, decision),
                    serde_json::to_value(AddComment {
                        body,
                        idempotency_key: Some(idempotency_key),
                        attachments: vec![],
                        reply_to: reply,
                        split_from,
                        mention,
                        ask,
                        answers,
                        local_agent_session: if no_agent {
                            None
                        } else {
                            crate::herdr::local_agent_session().await
                        },
                    })?,
                )
                .await?;
            if asked.any()
                && let crate::client::Outcome::Ok(cs) = &out
                && let Some(code) = check_honoured(&asked, cs)
            {
                return Ok(code);
            }
            finish(out, json, |cs| render_all(cs))
        }
        Comment::Edit { id, body, version } => finish(
            c.patch::<Vec<CommentDto>>(
                &format!("/comments/{id}"),
                serde_json::to_value(EditComment { body, version })?,
            )
            .await?,
            json,
            |cs| render_all(cs),
        ),
        Comment::Rm { id } => finish(
            c.delete::<Vec<CommentDto>>(&format!("/comments/{id}"))
                .await?,
            json,
            |cs| render_all(cs),
        ),
        Comment::Ls { item, decision } => finish(
            c.get::<Vec<CommentDto>>(&base(item, decision)).await?,
            json,
            |cs| render_all(cs),
        ),
    })
}
