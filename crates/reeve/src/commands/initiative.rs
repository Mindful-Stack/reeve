use super::finish;
use crate::client::Client;
use crate::glyphs::Level;
use clap::Subcommand;
use reeve_protocol::*;

#[derive(Subcommand)]
pub enum Initiative {
    /// Create an initiative. A repeated --idempotency-key returns the same initiative. The brief is --brief or
    /// --brief-file; without one it starts from a brief template: the one --template names, else the level's
    /// default if an admin has marked one; --no-template starts it empty.
    Create {
        /// Caller-chosen key that makes a retried create safe.
        #[arg(long)]
        idempotency_key: String,
        /// Short title.
        #[arg(long)]
        title: String,
        /// Planning horizon, e.g. "H1 2027" or "now".
        #[arg(long)]
        horizon: String,
        /// The brief: why this initiative exists.
        #[arg(long)]
        brief: Option<String>,
        /// Read the brief from this file, unchanged (no shell quoting in between); `-` reads stdin.
        #[arg(long, conflicts_with = "brief", value_name = "PATH")]
        brief_file: Option<std::path::PathBuf>,
        /// Start the brief from the initiative brief template with this name (`reeve template ls --level
        /// initiative`), compared without regard to case. Without it, without a brief and without --no-template,
        /// the brief starts from the default initiative template when an admin has marked one.
        #[arg(long, conflicts_with_all = ["brief", "brief_file", "no_template"], value_name = "NAME")]
        template: Option<String>,
        /// Do not start from the default template (the brief is empty unless one is given). Use it in scripts that
        /// must start empty.
        #[arg(long)]
        no_template: bool,
        /// Target month, e.g. 2027-03.
        #[arg(long)]
        target_month: Option<String>,
        /// Owner (email).
        #[arg(long)]
        owner: Option<String>,
        /// The key this item was migrated from, e.g. JPD-30. A later `reeve import jira` finds this item by it
        /// instead of creating another.
        #[arg(long)]
        external_ref: Option<String>,
    },
    /// Show one initiative, with its advisory findings in text output.
    Show {
        /// Initiative key.
        key: KeyRef,
    },
    /// Advisory findings on one initiative: computed on read, they never block a move.
    Findings {
        /// Initiative key.
        key: KeyRef,
    },
    /// List initiatives.
    Ls,
    /// Edit an initiative; the --version must be the one you last read.
    Edit {
        /// Initiative key.
        key: KeyRef,
        /// The initiative version you are editing (optimistic concurrency).
        #[arg(long)]
        version: i64,
        /// New title.
        #[arg(long)]
        title: Option<String>,
        /// New brief.
        #[arg(long)]
        brief: Option<String>,
        /// Read the brief from this file, unchanged (no shell quoting in between); `-` reads stdin.
        #[arg(long, conflicts_with = "brief", value_name = "PATH")]
        brief_file: Option<std::path::PathBuf>,
        /// Fill a blank brief from the initiative brief template with this name (`reeve template ls --level
        /// initiative`), compared without regard to case. The existing brief must be empty after trimming: a
        /// template never replaces a brief.
        #[arg(long, conflicts_with_all = ["brief", "brief_file"], value_name = "NAME")]
        template: Option<String>,
        /// New horizon.
        #[arg(long)]
        horizon: Option<String>,
        /// New target month, e.g. 2027-03.
        #[arg(long, conflicts_with = "no_target_month")]
        target_month: Option<String>,
        /// Clear the target month.
        #[arg(long)]
        no_target_month: bool,
        /// New owner (email).
        #[arg(long, conflicts_with = "no_owner")]
        owner: Option<String>,
        /// Clear the owner.
        #[arg(long)]
        no_owner: bool,
        /// Record the key this item was migrated from, e.g. JPD-30, on an item that has none. It cannot be changed
        /// once set; a later `reeve import jira` finds this item by it instead of creating another.
        #[arg(long)]
        external_ref: Option<String>,
    },
    /// Mark discovery complete (--complete) or reopen it (--reopen). Stories under it are not ready until discovery is complete.
    Discovery {
        /// Initiative key.
        key: KeyRef,
        /// The initiative version you last read.
        #[arg(long)]
        version: i64,
        /// Mark discovery complete.
        #[arg(long, conflicts_with = "reopen", required_unless_present = "reopen")]
        complete: bool,
        /// Reopen discovery.
        #[arg(long)]
        reopen: bool,
    },
    /// Mark urgent; marking again replaces the mark and restarts its age; --clear removes it (interactive tokens only).
    Urgent {
        /// Initiative key.
        key: KeyRef,
        /// Why it is urgent (at most 200 characters); left out, marking again keeps the current reason; --reason '' clears it.
        #[arg(long, conflicts_with = "clear")]
        reason: Option<String>,
        /// Remove the initiative's urgent mark (clearing one with none changes nothing).
        #[arg(long)]
        clear: bool,
    },
}

pub async fn run(c: &Client, i: Initiative, json: bool) -> anyhow::Result<i32> {
    Ok(match i {
        Initiative::Create {
            idempotency_key,
            title,
            horizon,
            brief,
            brief_file,
            target_month,
            owner,
            external_ref,
            template,
            no_template,
        } => {
            let brief = super::text_arg(brief, brief_file)?;
            let default_template = super::asks_for_default(&brief, &template, no_template);
            finish(
                c.post::<InitiativeDto>(
                    "/initiatives",
                    serde_json::to_value(CreateInitiative {
                        idempotency_key,
                        title,
                        brief,
                        horizon,
                        target_month,
                        owner,
                        external_ref,
                        template,
                        default_template,
                        attachments: vec![],
                    })?,
                )
                .await?,
                json,
                crate::render::initiative,
            )
        }
        Initiative::Urgent { key, reason, clear } => {
            super::urgent::<InitiativeDto>(
                c,
                format!("/initiatives/{key}"),
                reason,
                clear,
                json,
                |s| super::UrgentView {
                    level: Level::Initiative,
                    key: &s.key,
                    own: s.urgent_mark.as_ref(),
                    sources: &s.urgent_sources,
                },
            )
            .await?
        }
        Initiative::Show { key } => {
            let out = c
                .get::<InitiativeDto>(&format!("/initiatives/{key}"))
                .await?;
            if json || !matches!(out, crate::client::Outcome::Ok(_)) {
                finish(out, json, crate::render::initiative_show)
            } else {
                // Advisory and best effort: a failed findings read (an older server, a dropped connection) still shows the
                // initiative.
                let fs = match c
                    .get::<Vec<Finding>>(&format!("/initiatives/{key}/findings"))
                    .await
                {
                    Ok(crate::client::Outcome::Ok(fs)) => fs,
                    _ => vec![],
                };
                // Every decision under it, best effort like the findings.
                let ds = match c
                    .get::<Vec<RequiredDecisionDto>>(&format!("/decisions?initiative={key}"))
                    .await
                {
                    Ok(crate::client::Outcome::Ok(ds)) => ds,
                    _ => vec![],
                };
                // Its comments, best effort like the findings.
                let cs = match c
                    .get::<Vec<CommentDto>>(&format!("/items/{key}/comments"))
                    .await
                {
                    Ok(crate::client::Outcome::Ok(cs)) => cs,
                    _ => vec![],
                };
                finish(out, false, |v| {
                    let f = [
                        crate::render::findings(&fs),
                        crate::render::decisions_block(&ds),
                        crate::render::comments(&cs),
                    ]
                    .into_iter()
                    .filter(|b| !b.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                    let s = crate::render::initiative_show(v);
                    if f.is_empty() { s } else { format!("{s}\n{f}") }
                })
            }
        }
        Initiative::Findings { key } => finish(
            c.get::<Vec<Finding>>(&format!("/initiatives/{key}/findings"))
                .await?,
            json,
            |fs| {
                if fs.is_empty() {
                    "no findings".to_string()
                } else {
                    crate::render::findings(fs)
                }
            },
        ),
        Initiative::Ls => finish(
            c.get::<Vec<InitiativeDto>>("/initiatives").await?,
            json,
            |xs| {
                xs.iter()
                    .map(crate::render::initiative)
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        ),
        Initiative::Edit {
            key,
            version,
            title,
            brief,
            brief_file,
            template,
            horizon,
            target_month,
            no_target_month,
            owner,
            no_owner,
            external_ref,
        } => {
            let edit = EditItem {
                version,
                title,
                brief: super::text_arg(brief, brief_file)?,
                template,
                horizon,
                target_month: if no_target_month {
                    Some(None)
                } else {
                    target_month.map(Some)
                },
                owner: if no_owner {
                    Some(None)
                } else {
                    owner.map(Some)
                },
                external_ref,
                ..Default::default()
            };
            let asked = edit.template.is_some();
            let out = c
                .patch::<InitiativeDto>(&format!("/initiatives/{key}"), serde_json::to_value(edit)?)
                .await?;
            if asked
                && let crate::client::Outcome::Ok(i) = &out
                && let Some(code) = super::template_ignored(&i.key, i.version, &i.brief)
            {
                return Ok(code);
            }
            finish(out, json, crate::render::initiative)
        }
        Initiative::Discovery {
            key,
            version,
            complete,
            reopen: _,
        } => finish(
            c.post::<InitiativeDto>(
                &format!("/initiatives/{key}/discovery"),
                serde_json::to_value(DiscoveryMark { version, complete })?,
            )
            .await?,
            json,
            crate::render::initiative,
        ),
    })
}
