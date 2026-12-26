use super::finish;
use crate::client::Client;
use crate::glyphs::Level;
use clap::{Subcommand, ValueEnum};
use reeve_protocol::*;

/// How an epic is closed (`epic close --resolution`).
#[derive(Clone, Copy, ValueEnum)]
pub enum EpicResolutionArg {
    /// Its work is finished.
    Completed,
    /// It was given up.
    Dropped,
    /// Its work went into another epic (--into).
    Merged,
}
impl From<EpicResolutionArg> for EpicResolution {
    fn from(r: EpicResolutionArg) -> Self {
        match r {
            EpicResolutionArg::Completed => EpicResolution::Completed,
            EpicResolutionArg::Dropped => EpicResolution::Dropped,
            EpicResolutionArg::Merged => EpicResolution::Merged,
        }
    }
}

#[derive(Subcommand)]
pub enum Epic {
    /// Create an epic. A repeated --idempotency-key returns the same epic. The brief is --brief or --brief-file;
    /// without one it starts from a brief template: the one --template names, else the level's default if an
    /// admin has marked one; --no-template starts it empty.
    Create {
        /// Caller-chosen key that makes a retried create safe.
        #[arg(long)]
        idempotency_key: String,
        /// Short title.
        #[arg(long)]
        title: String,
        /// Initiative the epic belongs to.
        #[arg(long)]
        initiative: Option<KeyRef>,
        /// The brief: what this epic delivers.
        #[arg(long)]
        brief: Option<String>,
        /// Read the brief from this file, unchanged (no shell quoting in between); `-` reads stdin.
        #[arg(long, conflicts_with = "brief", value_name = "PATH")]
        brief_file: Option<std::path::PathBuf>,
        /// Start the brief from the epic brief template with this name (`reeve template ls --level
        /// epic`), compared without regard to case. Without it, without a brief and without --no-template,
        /// the brief starts from the default epic template when an admin has marked one.
        #[arg(long, conflicts_with_all = ["brief", "brief_file", "no_template"], value_name = "NAME")]
        template: Option<String>,
        /// Do not start from the default template (the brief is empty unless one is given). Use it in scripts that
        /// must start empty.
        #[arg(long)]
        no_template: bool,
        /// The key this item was migrated from, e.g. JPD-30. A later `reeve import jira` finds this item by it
        /// instead of creating another.
        #[arg(long)]
        external_ref: Option<String>,
    },
    /// Show one epic, with its advisory findings in text output.
    Show {
        /// Epic key.
        key: KeyRef,
    },
    /// Advisory findings on one epic: computed on read, they never block a move.
    Findings {
        /// Epic key.
        key: KeyRef,
    },
    /// List open epics; a closed one is left out unless --all.
    Ls {
        /// Only epics in this initiative.
        #[arg(long)]
        initiative: Option<KeyRef>,
        /// Also list closed epics.
        #[arg(long)]
        all: bool,
    },
    /// Close an epic as completed, dropped or merged into another (--into). It leaves the default `epic ls` (`--all`
    /// lists it) and the board's epic picker, and keeps its stories and history; `epic show` and search still find it. Refused (exit 2), naming them, while it has stories
    /// that are not done, unless a merge is given --move-stories. Closing it again the same way changes nothing.
    Close {
        /// Epic key.
        key: KeyRef,
        /// Why it is closed.
        #[arg(long, value_enum)]
        resolution: EpicResolutionArg,
        /// The epic it was merged into (with --resolution merged, and only then).
        #[arg(long, value_name = "EPIC", required_if_eq("resolution", "merged"))]
        into: Option<KeyRef>,
        /// Move its open stories into the --into epic instead of refusing the close (merged only).
        #[arg(long, requires = "into")]
        move_stories: bool,
    },
    /// Reopen a closed epic: it is listed again. Stories a merge moved stay where they went.
    Reopen {
        /// Epic key.
        key: KeyRef,
    },
    /// Edit an epic; the --version must be the one you last read.
    Edit {
        /// Epic key.
        key: KeyRef,
        /// The epic version you are editing (optimistic concurrency).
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
        /// Move the epic to this initiative.
        #[arg(long, conflicts_with = "no_initiative")]
        initiative: Option<KeyRef>,
        /// Detach the epic from its initiative.
        #[arg(long)]
        no_initiative: bool,
        /// Record the key this item was migrated from, e.g. JPD-30, on an item that has none. It cannot be changed
        /// once set; a later `reeve import jira` finds this item by it instead of creating another.
        #[arg(long)]
        external_ref: Option<String>,
    },
    /// Mark discovery complete (--complete) or reopen it (--reopen). Stories in it are not ready until discovery is complete.
    Discovery {
        /// Epic key.
        key: KeyRef,
        /// The epic version you last read.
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
        /// Epic key.
        key: KeyRef,
        /// Why it is urgent (at most 200 characters); left out, marking again keeps the current reason; --reason '' clears it.
        #[arg(long, conflicts_with = "clear")]
        reason: Option<String>,
        /// Remove the epic's urgent mark (clearing one with none changes nothing).
        #[arg(long)]
        clear: bool,
    },
    /// Promise the epic by a date, change the promise or its recipient, or --clear it (interactive tokens only). Each
    /// story not done when it is set gets the date too; a promise gates nothing.
    Promise {
        /// Epic key.
        key: KeyRef,
        #[command(flatten)]
        args: super::PromiseArgs,
    },
}

pub async fn run(c: &Client, e: Epic, json: bool) -> anyhow::Result<i32> {
    Ok(match e {
        Epic::Create {
            idempotency_key,
            title,
            initiative,
            brief,
            brief_file,
            external_ref,
            template,
            no_template,
        } => {
            let brief = super::text_arg(brief, brief_file)?;
            let default_template = super::asks_for_default(&brief, &template, no_template);
            finish(
                c.post::<EpicDto>(
                    "/epics",
                    serde_json::to_value(CreateEpic {
                        idempotency_key,
                        title,
                        initiative,
                        brief,
                        external_ref,
                        template,
                        default_template,
                        attachments: vec![],
                    })?,
                )
                .await?,
                json,
                crate::render::epic,
            )
        }
        Epic::Urgent { key, reason, clear } => {
            super::urgent::<EpicDto>(c, format!("/epics/{key}"), reason, clear, json, |s| {
                super::UrgentView {
                    level: Level::Epic,
                    key: &s.key,
                    own: s.urgent_mark.as_ref(),
                    sources: &s.urgent_sources,
                }
            })
            .await?
        }
        Epic::Promise { key, args } => {
            super::promise::<EpicDto, EpicPromiseCleared>(
                c,
                format!("/epics/{key}"),
                args,
                json,
                crate::render::epic_promise_cleared,
                crate::render::epic_promise_answer,
            )
            .await?
        }
        Epic::Show { key } => {
            let out = c.get::<EpicDto>(&format!("/epics/{key}")).await?;
            if json || !matches!(out, crate::client::Outcome::Ok(_)) {
                finish(out, json, crate::render::epic_show)
            } else {
                // Advisory and best effort: a failed findings read (an older server, a dropped connection) still shows the
                // epic.
                let fs = match c
                    .get::<Vec<Finding>>(&format!("/epics/{key}/findings"))
                    .await
                {
                    Ok(crate::client::Outcome::Ok(fs)) => fs,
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
                    let f = [crate::render::findings(&fs), crate::render::comments(&cs)]
                        .into_iter()
                        .filter(|b| !b.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let s = crate::render::epic_show(v);
                    if f.is_empty() { s } else { format!("{s}\n{f}") }
                })
            }
        }
        Epic::Findings { key } => finish(
            c.get::<Vec<Finding>>(&format!("/epics/{key}/findings"))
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
        Epic::Ls { initiative, all } => {
            let mut query: Vec<String> = initiative
                .map(|i| format!("initiative={i}"))
                .into_iter()
                .collect();
            if all {
                query.push("include_closed=true".into());
            }
            let path = if query.is_empty() {
                "/epics".to_string()
            } else {
                format!("/epics?{}", query.join("&"))
            };
            finish(c.get::<Vec<EpicDto>>(&path).await?, json, |xs| {
                xs.iter()
                    .map(crate::render::epic)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        Epic::Edit {
            key,
            version,
            title,
            brief,
            brief_file,
            initiative,
            no_initiative,
            external_ref,
        } => {
            let edit = EditItem {
                version,
                title,
                brief: super::text_arg(brief, brief_file)?,
                initiative: if no_initiative {
                    Some(None)
                } else {
                    initiative.map(Some)
                },
                external_ref,
                ..Default::default()
            };
            finish(
                c.patch::<EpicDto>(&format!("/epics/{key}"), serde_json::to_value(edit)?)
                    .await?,
                json,
                crate::render::epic,
            )
        }
        Epic::Close {
            key,
            resolution,
            into,
            move_stories,
        } => {
            let resolution = EpicResolution::from(resolution);
            // A target or a move given without a merge is a usage error here, before any request, as clap makes a
            // merge without a target one.
            if resolution != EpicResolution::Merged && into.is_some() {
                anyhow::bail!(
                    "--into names the epic a merged epic went into: use it with --resolution merged"
                );
            }
            finish(
                c.post::<EpicClosed>(
                    &format!("/epics/{key}/close"),
                    serde_json::to_value(CloseEpic {
                        resolution,
                        merged_into: into,
                        move_stories,
                    })?,
                )
                .await?,
                json,
                crate::render::epic_closed,
            )
        }
        Epic::Reopen { key } => finish(
            c.post::<EpicDto>(&format!("/epics/{key}/reopen"), serde_json::json!({}))
                .await?,
            json,
            crate::render::epic,
        ),
        Epic::Discovery {
            key,
            version,
            complete,
            reopen: _,
        } => finish(
            c.post::<EpicDto>(
                &format!("/epics/{key}/discovery"),
                serde_json::to_value(DiscoveryMark { version, complete })?,
            )
            .await?,
            json,
            crate::render::epic,
        ),
    })
}
