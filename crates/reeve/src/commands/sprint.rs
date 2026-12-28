use super::finish;
use crate::client::{Client, Outcome};
use clap::Subcommand;
use reeve_protocol::*;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Subcommand)]
pub enum Sprint {
    /// Show a sprint with its goals and counts. Without an id: the active sprint, else the draft. A closed sprint whose
    /// counts changed since its close also shows them at close.
    Show {
        /// Sprint id.
        id: Option<i64>,
    },
    /// List the active sprint, the draft and the closed sprints (newest first) with their goals and verdicts.
    Ls,
    /// Show the goals of the active sprint and the next with the initiatives they reach and what they wait on, then the
    /// first horizon bucket's initiatives with their goals. `!` marks a goal that reaches an initiative outside that
    /// bucket, or none. A next-sprint goal says how many earlier openings left it out. --json prints the planning answer
    /// alone.
    Planning,
    /// Open the draft sprint (interactive tokens only); this creates the next draft.
    Open {
        /// Last day of the sprint (YYYY-MM-DD); defaults to one configured sprint length after today.
        #[arg(long)]
        ends: Option<chrono::NaiveDate>,
    },
    /// Close the active sprint with a verdict for every goal (interactive tokens only).
    Close {
        /// A goal's verdict: `<goal id>=<met|partly_met|missed>[:<note>]`; repeat for every goal.
        #[arg(long = "verdict", value_parser = parse_verdict)]
        verdicts: Vec<VerdictArg>,
    },
}

/// One `--verdict` argument: the goal id, the verdict and an optional note.
#[derive(Debug, Clone, PartialEq)]
pub struct VerdictArg(pub i64, pub Verdict, pub Option<String>);

/// `12=partly_met:one booking` → `(12, PartlyMet, Some("one booking"))`; the note runs to the end and may hold colons.
fn parse_verdict(s: &str) -> Result<VerdictArg, String> {
    let usage = || format!("`{s}`: expected <goal id>=<met|partly_met|missed>[:<note>]");
    let (id, rest) = s.split_once('=').ok_or_else(usage)?;
    let id: i64 = id.trim().parse().map_err(|_| usage())?;
    let (word, note) = match rest.split_once(':') {
        Some((w, n)) => (w, Some(n.to_string()).filter(|n| !n.is_empty())),
        None => (rest, None),
    };
    let verdict = match word.trim() {
        "met" => Verdict::Met,
        "partly_met" => Verdict::PartlyMet,
        "missed" => Verdict::Missed,
        _ => return Err(usage()),
    };
    Ok(VerdictArg(id, verdict, note))
}

/// `sprint show`'s value: the view and, for a closed sprint only, its counts at close (from the `closed` entry, always,
/// so a reader has blocked-by-decisions at close) and whether any window number changed since (kb/ADR-0014 R6).
#[derive(Serialize)]
struct Shown {
    #[serde(flatten)]
    view: SprintViewDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    at_close: Option<SprintCountsDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_since_close: Option<bool>,
}

/// An outcome of another type carried through unchanged (a failed read ends the command with its own answer).
fn carry<A, B>(o: Outcome<A>) -> Outcome<B> {
    match o {
        Outcome::Ok(_) => unreachable!("only failures are carried"),
        Outcome::Refused {
            reasons,
            overridable,
        } => Outcome::Refused {
            reasons,
            overridable,
        },
        Outcome::Error {
            code,
            message,
            envelope,
            retry_after,
            current,
        } => Outcome::Error {
            code,
            message,
            envelope,
            retry_after,
            current,
        },
    }
}

/// A local answer for a command that found nothing to act on; exits 1.
fn missing<T>(message: &str) -> Outcome<T> {
    Outcome::Error {
        code: ErrorCode::NotFound,
        message: message.into(),
        envelope: false,
        retry_after: None,
        current: None,
    }
}

fn bad_entry<T>(message: String) -> Outcome<T> {
    Outcome::Error {
        code: ErrorCode::Internal,
        message,
        envelope: false,
        retry_after: None,
        current: None,
    }
}

/// The counts at close, from the sprint's `closed` activity entry (the CLI composes this; planning never reads activity).
/// A closed sprint always has one; a missing entry, or one without counts, is an error.
async fn counts_at_close(c: &Client, id: i64) -> anyhow::Result<Outcome<SprintCountsDto>> {
    let q = [
        ("entity_type", "sprint".to_string()),
        ("entity_key", id.to_string()),
        ("action", "closed".to_string()),
        ("limit", "1".to_string()),
    ];
    Ok(
        match c
            .get_query::<Vec<ActivityEntryDto>>("/activity", &q)
            .await?
        {
            Outcome::Ok(entries) => match entries.into_iter().next() {
                None => bad_entry(format!(
                    "sprint {id} is closed but has no `closed` activity entry"
                )),
                Some(e) => match e.payload.get("counts").cloned().map(serde_json::from_value) {
                    Some(Ok(counts)) => Outcome::Ok(counts),
                    _ => bad_entry(format!(
                        "the `closed` activity entry of sprint {id} carries no readable counts"
                    )),
                },
            },
            other => carry(other),
        },
    )
}

async fn show(c: &Client, id: Option<i64>) -> anyhow::Result<Outcome<Shown>> {
    let view = match id {
        Some(id) => c.get::<SprintViewDto>(&format!("/sprints/{id}")).await?,
        // `GET /sprints` also carries the active sprint's promises (GRA-648); the active sprint, like the draft, is still
        // read again by its id, one path for every sprint.
        None => match c.get::<SprintsDto>("/sprints").await? {
            Outcome::Ok(SprintsDto {
                active: Some(a), ..
            }) => {
                c.get::<SprintViewDto>(&format!("/sprints/{}", a.sprint.id))
                    .await?
            }
            Outcome::Ok(SprintsDto { draft: Some(d), .. }) => {
                c.get::<SprintViewDto>(&format!("/sprints/{}", d.id))
                    .await?
            }
            Outcome::Ok(_) => {
                return Ok(missing(
                    "no sprint yet: `reeve goal add` starts the first draft",
                ));
            }
            other => return Ok(carry(other)),
        },
    };
    let view = match view {
        Outcome::Ok(v) => v,
        other => return Ok(carry(other)),
    };
    let at_close = if view.sprint.state == SprintState::Closed {
        match counts_at_close(c, view.sprint.id).await? {
            Outcome::Ok(a) => Some(a),
            other => return Ok(carry(other)),
        }
    } else {
        None
    };
    let changed_since_close = at_close
        .as_ref()
        .map(|a| crate::render::counts_differ(&view.counts, a));
    Ok(Outcome::Ok(Shown {
        view,
        at_close,
        changed_since_close,
    }))
}

/// Open and close read the sprint's version themselves, so a version the caller never saw is no use to them: in text
/// mode a conflict says to run the command again instead of naming the current version. `--json` keeps the envelope.
fn retry_on_conflict<T>(out: Outcome<T>, json: bool) -> Outcome<T> {
    match out {
        Outcome::Error {
            code: ErrorCode::Conflict,
            envelope,
            retry_after,
            ..
        } if !json => Outcome::Error {
            code: ErrorCode::Conflict,
            message: "the sprint changed; run the command again".into(),
            envelope,
            retry_after,
            current: None,
        },
        other => other,
    }
}

pub async fn run(c: &Client, s: Sprint, json: bool) -> anyhow::Result<i32> {
    Ok(match s {
        Sprint::Show { id } => finish(show(c, id).await?, json, |s| {
            crate::render::sprint_view(&s.view, s.at_close.as_ref())
        }),
        Sprint::Ls => finish(
            c.get::<SprintsDto>("/sprints").await?,
            json,
            crate::render::sprint_list,
        ),
        // `--json` makes one read, `GET /sprints/planning`, so a failure of `GET /sprints` cannot fail a call that never
        // needed it; the text also reads `GET /sprints` for the goals' wording and counts, and the `opened` entries for
        // how often a draft goal was left out.
        Sprint::Planning if json => finish(
            c.get::<SprintPlanningDto>("/sprints/planning").await?,
            json,
            |_| String::new(),
        ),
        Sprint::Planning => match c.get::<SprintsDto>("/sprints").await? {
            Outcome::Ok(sprints) => {
                let planning = c.get::<SprintPlanningDto>("/sprints/planning").await?;
                // Only after the planning answer: a failed planning read makes no third request.
                let left_out = match planning {
                    Outcome::Ok(_) => times_left_out(c, &sprints).await,
                    _ => BTreeMap::new(),
                };
                finish(planning, json, |p| {
                    crate::render::sprint_planning(&sprints, p, &left_out)
                })
            }
            other => finish(carry::<_, SprintPlanningDto>(other), json, |_| {
                String::new()
            }),
        },
        Sprint::Open { ends } => {
            let draft = match c.get::<SprintsDto>("/sprints").await? {
                Outcome::Ok(SprintsDto { draft: Some(d), .. }) => d,
                Outcome::Ok(_) => {
                    return Ok(finish(
                        missing::<SprintDto>(
                            "no draft sprint: `reeve goal add` starts the first draft",
                        ),
                        json,
                        crate::render::sprint,
                    ));
                }
                other => {
                    return Ok(finish(
                        carry::<_, SprintDto>(other),
                        json,
                        crate::render::sprint,
                    ));
                }
            };
            let out = c
                .post::<SprintDto>(
                    &format!("/sprints/{}/open", draft.id),
                    serde_json::to_value(OpenSprint {
                        version: draft.version,
                        ends_on: ends,
                        leave_out: Vec::new(),
                    })?,
                )
                .await?;
            finish(retry_on_conflict(out, json), json, crate::render::sprint)
        }
        Sprint::Close { verdicts } => {
            let active = match c.get::<SprintsDto>("/sprints").await? {
                Outcome::Ok(SprintsDto {
                    active: Some(a), ..
                }) => a.sprint,
                Outcome::Ok(_) => {
                    return Ok(finish(
                        missing::<SprintDto>("no active sprint to close"),
                        json,
                        crate::render::sprint,
                    ));
                }
                other => {
                    return Ok(finish(
                        carry::<_, SprintDto>(other),
                        json,
                        crate::render::sprint,
                    ));
                }
            };
            let out = c
                .post::<SprintDto>(
                    &format!("/sprints/{}/close", active.id),
                    serde_json::to_value(CloseSprint {
                        version: active.version,
                        verdicts: verdicts
                            .into_iter()
                            .map(|VerdictArg(goal_id, verdict, note)| VerdictInput {
                                goal_id,
                                verdict,
                                note,
                            })
                            .collect(),
                    })?,
                )
                .await?;
            finish(retry_on_conflict(out, json), json, crate::render::sprint)
        }
    })
}

/// The most entries `GET /activity` answers; a full answer may miss older openings, so it gives no counts.
const ACTIVITY_CAP: usize = 500;

/// How many `opened` entries name each goal in `left_out` (GRA-645). Planning never reads the activity log
/// (kb/ADR-0010's observation of 2026-11-04); the CLI counts, as kb/ADR-0026's consequences allow. None when `entries`
/// is a full answer.
fn left_out_counts(goals: &[GoalDto], entries: &[ActivityEntryDto]) -> Option<BTreeMap<i64, u32>> {
    if entries.len() >= ACTIVITY_CAP {
        return None;
    }
    let mut out = BTreeMap::new();
    for g in goals {
        let n = entries
            .iter()
            .filter(|e| {
                e.payload
                    .get("left_out")
                    .and_then(|v| v.as_array())
                    .is_some_and(|ids| ids.iter().any(|id| id.as_i64() == Some(g.id)))
            })
            .count() as u32;
        if n > 0 {
            out.insert(g.id, n);
        }
    }
    Some(out)
}

/// The left-out read for the draft's goals: the `opened` entries since the oldest draft goal was created. Empty without
/// draft goals (nothing is read), and on a failed or saturated read: no count prints and the command still succeeds.
async fn times_left_out(c: &Client, sprints: &SprintsDto) -> BTreeMap<i64, u32> {
    let goals = sprints
        .draft
        .as_ref()
        .map(|d| d.goals.as_slice())
        .unwrap_or_default();
    let Some(since) = goals.iter().map(|g| g.created_at).min() else {
        return BTreeMap::new();
    };
    let q = [
        ("entity_type", "sprint".to_string()),
        ("action", "opened".to_string()),
        (
            "since",
            since.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
        ),
        ("limit", ACTIVITY_CAP.to_string()),
    ];
    match c.get_query::<Vec<ActivityEntryDto>>("/activity", &q).await {
        Ok(Outcome::Ok(entries)) => left_out_counts(goals, &entries).unwrap_or_default(),
        _ => BTreeMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goal(id: i64) -> GoalDto {
        serde_json::from_value(serde_json::json!({"id":id,"sprint_id":5,"outcome":"o","check":"c","owner":"dan@example.com",
            "notes":"","confidence":null,"confidence_note":null,"confidence_at":null,"suggested_confidence":null,
            "suggested_note":null,"suggested_at":null,"suggested_by":null,"verdict":null,"verdict_note":null,"version":1,
            "created_at":"2026-11-03T09:00:00Z","links":[]}))
        .unwrap()
    }
    fn opened(id: i64, left_out: serde_json::Value) -> ActivityEntryDto {
        serde_json::from_value(serde_json::json!({"id":id,"at":"2026-11-04T09:00:00Z","actor":"dan@example.com",
            "via":"interactive","entity_type":"sprint","entity_key":"4","action":"opened","payload":{"left_out":left_out},"text":"opened"}))
        .unwrap()
    }

    /// Counts ids, not entries: 3 for goal 12, 1 for 13, none for 14, which an opening that left others out never
    /// named; a payload without a list counts for nobody; a saturated answer gives no counts at all.
    #[test]
    fn left_out_counts_count_each_goals_openings() {
        use serde_json::json;
        let goals = [goal(12), goal(13), goal(14)];
        let entries = [
            opened(30, json!([12])),
            opened(31, json!([12, 13])),
            opened(32, json!([12, 99])),
            opened(33, json!("x")),
        ];
        assert_eq!(
            left_out_counts(&goals, &entries),
            Some(BTreeMap::from([(12, 3), (13, 1)]))
        );
        assert_eq!(left_out_counts(&goals, &[]), Some(BTreeMap::new()));
        let full: Vec<ActivityEntryDto> = (0..500).map(|i| opened(i, json!([12]))).collect();
        assert_eq!(left_out_counts(&goals, &full), None);
        assert_eq!(
            left_out_counts(&goals, &full[1..]),
            Some(BTreeMap::from([(12, 499)]))
        );
    }

    #[test]
    fn a_verdict_argument_parses_its_goal_verdict_and_note() {
        assert_eq!(
            parse_verdict("12=partly_met:one booking"),
            Ok(VerdictArg(
                12,
                Verdict::PartlyMet,
                Some("one booking".into())
            ))
        );
        assert_eq!(
            parse_verdict("3=met"),
            Ok(VerdictArg(3, Verdict::Met, None))
        );
        assert_eq!(
            parse_verdict("3=missed:a: b"),
            Ok(VerdictArg(3, Verdict::Missed, Some("a: b".into())))
        );
        for bad in ["12=maybe", "12", "x=met", "=met", "12=Met"] {
            assert!(parse_verdict(bad).is_err(), "{bad}");
        }
    }
}
