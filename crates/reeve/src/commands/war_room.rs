use super::{PromiseOn, finish, parse_promise_on, whoami};
use crate::client::{Client, Outcome};
use crate::render;
use crate::urgency::marks;
use clap::Subcommand;
use reeve_protocol::{ErrorCode, PromiseMark, WarRoomEntryDto, WarRoomItems, normalise_email};

/// The server's cap on one bulk request (`MAX_BULK` in the planning handlers).
const MAX_BULK: usize = 100;

#[derive(Subcommand)]
pub enum WarRoom {
    /// List every urgent mark: fresh, then stale (with its age), then marks on done stories.
    Ls {
        /// Only the marks you set, stale ones first.
        #[arg(long)]
        mine: bool,
    },
    /// Clear every listed mark; rehearses unless --yes (interactive tokens only).
    Clear {
        /// Clear the listed marks; without it the run only rehearses (with --json, a rehearsal prints the war room as listed).
        #[arg(long)]
        yes: bool,
    },
    /// Renew stale marks (all of them, or the KEYs named; done stories left out), keeping each reason; rehearses
    /// unless --yes (interactive tokens only).
    #[command(alias = "re-mark")]
    Renew {
        /// Only these marks; each must be a listed stale mark on an unfinished item.
        keys: Vec<String>,
        /// Renew them; without it the run only rehearses (with --json, a rehearsal prints the war room as listed).
        #[arg(long)]
        yes: bool,
    },
    /// Turn the urgent mark on a story or an epic into a promise: set the date and clear the mark in one action
    /// (interactive tokens only).
    Promise {
        key: String,
        /// The date: `this-sprint` or `next-sprint` (the sprint's planned end, kept as it is when saved) or YYYY-MM-DD.
        #[arg(long, value_parser = parse_promise_on, value_name = "this-sprint|next-sprint|YYYY-MM-DD")]
        on: PromiseOn,
        /// Who it is promised to; left out, the current recipient is kept; --to '' clears it.
        #[arg(long)]
        to: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Verb {
    Clear,
    Renew,
}

/// A refusal made here, before anything is posted: exit 1, and an error envelope under --json.
fn refuse<T>(message: String) -> Outcome<T> {
    Outcome::Error {
        code: ErrorCode::Validation,
        message,
        envelope: false,
        retry_after: None,
        current: None,
    }
}

/// `renew`'s rows in the server's order and how many stale marks on done stories it leaves out. Without keys: every
/// stale row that is not a done story's. With keys: exactly those rows, each of which must be such a row. More than the
/// server's cap is refused here rather than sent.
fn renew_selection<'a>(
    rows: &'a [WarRoomEntryDto],
    keys: &[String],
) -> Result<(Vec<&'a WarRoomEntryDto>, usize), String> {
    let eligible = |r: &&WarRoomEntryDto| r.mark.stale && !r.mark.done;
    let (sel, left): (Vec<_>, usize) = if keys.is_empty() {
        (
            rows.iter().filter(eligible).collect(),
            rows.iter().filter(|r| r.mark.stale && r.mark.done).count(),
        )
    } else {
        let mut sel: Vec<&WarRoomEntryDto> = Vec::new();
        for k in keys {
            match rows
                .iter()
                .filter(eligible)
                .find(|r| r.item.key.to_string().eq_ignore_ascii_case(k.trim()))
            {
                Some(r) if !sel.iter().any(|s| s.item == r.item) => sel.push(r),
                Some(_) => {}
                None => return Err(format!("{k} has no stale urgent mark to renew")),
            }
        }
        (sel, 0)
    };
    if sel.len() > MAX_BULK {
        return Err(format!(
            "{} stale marks; renew at most {MAX_BULK} at a time: name the keys",
            sel.len()
        ));
    }
    Ok((sel, left))
}

/// How many posted rows the answer lists and no longer calls stale.
fn renewed(posted: &[&WarRoomEntryDto], answer: &[WarRoomEntryDto]) -> usize {
    posted
        .iter()
        .filter(|p| answer.iter().any(|a| a.item == p.item && !a.mark.stale))
        .count()
}

/// The caller's marks: the stale ones on unfinished items first (spec §4), then the rest, the server's order kept
/// within each group.
fn mine<'a>(rows: &'a [WarRoomEntryDto], me: &str) -> Vec<&'a WarRoomEntryDto> {
    let me = normalise_email(me);
    let mut v: Vec<_> = rows
        .iter()
        .filter(|r| normalise_email(&r.mark.by) == me)
        .collect();
    v.sort_by_key(|r| !(r.mark.stale && !r.mark.done));
    v
}

/// " (1 on a done story left out)", " (N on done stories left out)", or nothing.
fn note(left: usize) -> String {
    match left {
        0 => String::new(),
        1 => " (1 on a done story left out)".into(),
        n => format!(" ({n} on done stories left out)"),
    }
}

fn empty_text(verb: Verb, left: usize) -> String {
    match verb {
        Verb::Clear => "Nothing to clear.".into(),
        Verb::Renew => format!("No stale marks to renew{}.", note(left)),
    }
}

fn rehearsal_line(verb: Verb, n: usize, left: usize) -> String {
    match verb {
        Verb::Clear => format!("Would clear {}; run again with --yes.", marks(n)),
        Verb::Renew => format!(
            "Would renew {}{}; run again with --yes.",
            marks(n),
            note(left)
        ),
    }
}

/// The first line after a successful post: what was done (`renew` counts what the answer shows renewed).
fn done_line(verb: Verb, n: usize) -> String {
    match verb {
        Verb::Clear => format!("Cleared {}.", marks(n)),
        Verb::Renew => format!("Renewed {}.", marks(n)),
    }
}

pub async fn run(c: &Client, cmd: WarRoom, json: bool) -> anyhow::Result<i32> {
    if let WarRoom::Ls { mine: true } = cmd {
        let me = match whoami(c).await? {
            Ok(e) => e,
            Err(o) => return Ok(finish(o, json, |_| String::new())),
        };
        let listed = c.get::<Vec<WarRoomEntryDto>>("/war-room").await?;
        let listed = match listed {
            Outcome::Ok(rows) => {
                Outcome::Ok(mine(&rows, &me).into_iter().cloned().collect::<Vec<_>>())
            }
            other => other,
        };
        return Ok(finish(listed, json, |rows| {
            if rows.is_empty() {
                "No urgent marks of yours.".into()
            } else {
                render::war_room_rows(rows)
            }
        }));
    }
    let listed = c.get::<Vec<WarRoomEntryDto>>("/war-room").await?;
    let Outcome::Ok(rows) = &listed else {
        return Ok(finish(listed, json, |_| String::new()));
    };
    match cmd {
        WarRoom::Ls { .. } => Ok(finish(listed, json, |rows| render::war_room_rows(rows))),
        WarRoom::Clear { yes } => {
            bulk(c, rows, rows.iter().collect(), 0, Verb::Clear, yes, json).await
        }
        WarRoom::Renew { keys, yes } => match renew_selection(rows, &keys) {
            Ok((sel, left)) => bulk(c, rows, sel, left, Verb::Renew, yes, json).await,
            Err(m) => Ok(finish(refuse::<()>(m), json, |_| String::new())),
        },
        WarRoom::Promise { key, on, to } => {
            let Some(row) = rows
                .iter()
                .find(|r| r.item.key.to_string().eq_ignore_ascii_case(key.trim()))
            else {
                return Ok(finish(
                    refuse::<()>(format!("no urgent mark on {key}")),
                    json,
                    |_| String::new(),
                ));
            };
            let (on, shortcut) = match on {
                PromiseOn::Date(d) => (Some(d), None),
                PromiseOn::Shortcut(s) => (None, Some(s)),
            };
            let body = PromiseMark {
                item: row.item.clone(),
                on,
                shortcut,
                to,
            };
            let answer = c
                .post::<Vec<WarRoomEntryDto>>("/war-room/promise", serde_json::to_value(body)?)
                .await?;
            let done = format!("The urgent mark on {} is now a promise.", row.item.key);
            Ok(finish(answer, json, |rows| {
                format!("{done}\n{}", render::war_room_rows(rows))
            }))
        }
    }
}

/// Posts `selected` to the verb's route, or (without --yes, or with nothing selected) only says what it would do.
/// `all` is the war room as listed; under --json the rehearsal and the empty selection print it whole, as before.
async fn bulk(
    c: &Client,
    all: &[WarRoomEntryDto],
    selected: Vec<&WarRoomEntryDto>,
    left: usize,
    verb: Verb,
    yes: bool,
    json: bool,
) -> anyhow::Result<i32> {
    if selected.is_empty() {
        let text = empty_text(verb, left);
        return Ok(finish(Outcome::Ok(all.to_vec()), json, |_| text.clone()));
    }
    if !yes {
        let text = format!(
            "{}\n{}",
            render::war_room_rows(selected.iter().copied()),
            rehearsal_line(verb, selected.len(), left)
        );
        return Ok(finish(Outcome::Ok(all.to_vec()), json, |_| text.clone()));
    }
    let items = selected.iter().map(|r| r.item.clone()).collect();
    let path = match verb {
        Verb::Clear => "/war-room/clear",
        Verb::Renew => "/war-room/renew",
    };
    let answer = c
        .post::<Vec<WarRoomEntryDto>>(path, serde_json::to_value(WarRoomItems { items })?)
        .await?;
    Ok(finish(answer, json, |rows| {
        let n = match verb {
            Verb::Clear => selected.len(),
            Verb::Renew => renewed(&selected, rows),
        };
        format!("{}\n{}", done_line(verb, n), render::war_room_rows(rows))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reeve_protocol::{ItemRefDto, ItemType, UrgentMarkDto};

    fn row(key: &str, item: ItemType, stale: bool, done: bool) -> WarRoomEntryDto {
        WarRoomEntryDto {
            item: ItemRefDto {
                key: key.parse().unwrap(),
                item,
            },
            title: format!("t-{key}"),
            initiative: None,
            mark: UrgentMarkDto {
                at: "2026-11-01T12:00:00Z".parse().unwrap(),
                by: "dana@example.com".into(),
                reason: None,
                stale_since: "2026-11-15T12:00:00Z".parse().unwrap(),
                stale,
                age_days: if stale { 16 } else { 2 },
                done,
            },
        }
    }

    fn four() -> Vec<WarRoomEntryDto> {
        vec![
            row("ABC-1", ItemType::Story, false, false),
            row("ABC-2", ItemType::Story, true, false),
            row("ABC-3", ItemType::Story, true, true),
            row("ABC-4", ItemType::Epic, true, false),
        ]
    }

    fn keys(v: &[&WarRoomEntryDto]) -> Vec<String> {
        v.iter().map(|r| r.item.key.to_string()).collect()
    }

    #[test]
    fn clear_selects_every_row_and_leaves_none_out() {
        // `clear` posts every listed row: `run` hands `bulk` all of them and leaves none out.
        let rows = four();
        let sel: Vec<&WarRoomEntryDto> = rows.iter().collect();
        assert_eq!(keys(&sel), ["ABC-1", "ABC-2", "ABC-3", "ABC-4"]);
        assert_eq!(empty_text(Verb::Clear, 0), "Nothing to clear.");
    }

    #[test]
    fn renew_without_keys_selects_every_stale_not_done_row() {
        let rows = four();
        let (sel, left) = renew_selection(&rows, &[]).unwrap();
        assert_eq!(keys(&sel), ["ABC-2", "ABC-4"]);
        assert_eq!(left, 1, "the done story's stale mark is left out");
    }

    #[test]
    fn renew_with_keys_selects_only_those_and_refuses_an_ineligible_key() {
        let rows = four();
        let (sel, left) = renew_selection(&rows, &["abc-4".into()]).unwrap();
        assert_eq!((keys(&sel), left), (vec!["ABC-4".to_string()], 0));
        for bad in ["ABC-1", "ABC-3", "ABC-9"] {
            assert_eq!(
                renew_selection(&rows, &[bad.into()]).unwrap_err(),
                format!("{bad} has no stale urgent mark to renew")
            );
        }
    }

    #[test]
    fn renew_refuses_more_than_100_rows_before_posting() {
        let rows: Vec<_> = (1..=101)
            .map(|n| row(&format!("ABC-{n}"), ItemType::Story, true, false))
            .collect();
        assert_eq!(
            renew_selection(&rows, &[]).unwrap_err(),
            "101 stale marks; renew at most 100 at a time: name the keys"
        );
        assert!(renew_selection(&rows[..100], &[]).is_ok());
    }

    #[test]
    fn renewed_counts_the_posted_rows_the_answer_no_longer_calls_stale() {
        let posted = four();
        let posted: Vec<&WarRoomEntryDto> = posted
            .iter()
            .filter(|r| r.mark.stale && !r.mark.done)
            .collect();
        let answer = vec![
            row("ABC-2", ItemType::Story, false, false),
            row("ABC-4", ItemType::Epic, true, false),
        ];
        assert_eq!(
            renewed(&posted, &answer),
            1,
            "ABC-4 was cleared or re-staled meanwhile: not counted"
        );
    }

    #[test]
    fn mine_keeps_the_callers_marks_stale_first() {
        let mut rows = four();
        rows[1].mark.by = "Other@Example.com".into();
        let got = mine(&rows, " DANA@example.com ");
        assert_eq!(
            keys(&got),
            ["ABC-4", "ABC-1", "ABC-3"],
            "stale and not done first (spec §4: by == me && stale && !done); the rest, the done story's stale mark included, in server order"
        );
    }

    #[test]
    fn rehearsal_lines_count_marks_and_word_the_note() {
        assert_eq!(
            rehearsal_line(Verb::Clear, 1, 0),
            "Would clear 1 mark; run again with --yes."
        );
        assert_eq!(
            rehearsal_line(Verb::Clear, 2, 0),
            "Would clear 2 marks; run again with --yes."
        );
        assert_eq!(
            rehearsal_line(Verb::Renew, 2, 0),
            "Would renew 2 marks; run again with --yes."
        );
        assert_eq!(
            rehearsal_line(Verb::Renew, 2, 1),
            "Would renew 2 marks (1 on a done story left out); run again with --yes."
        );
        assert_eq!(
            rehearsal_line(Verb::Renew, 2, 2),
            "Would renew 2 marks (2 on done stories left out); run again with --yes."
        );
    }

    #[test]
    fn done_lines_count_what_was_done() {
        assert_eq!(done_line(Verb::Clear, 1), "Cleared 1 mark.");
        assert_eq!(done_line(Verb::Clear, 3), "Cleared 3 marks.");
        assert_eq!(done_line(Verb::Renew, 1), "Renewed 1 mark.");
    }

    #[test]
    fn empty_texts() {
        assert_eq!(empty_text(Verb::Clear, 0), "Nothing to clear.");
        assert_eq!(empty_text(Verb::Renew, 0), "No stale marks to renew.");
        assert_eq!(
            empty_text(Verb::Renew, 1),
            "No stale marks to renew (1 on a done story left out)."
        );
        assert_eq!(
            empty_text(Verb::Renew, 3),
            "No stale marks to renew (3 on done stories left out)."
        );
    }
}
