//! The TUI against a scripted server: reconnects, sign-out, malformed frames, the idle watchdog, timeouts,
//! conflicts, urgency writes and quit, each measured at the server where it can be.
mod support;
use crossterm::event::KeyCode;
use reeve::tui::Options;
use reeve_protocol::{DeliveryState::*, ItemType, TokenKind};
use serde_json::json;
use std::time::Duration;
use support::*;

const WAIT: Duration = Duration::from_secs(5);

async fn started(script: std::sync::Arc<Script>) -> Tui {
    started_with(script, quick()).await
}

async fn started_with(script: std::sync::Arc<Script>, options: Options) -> Tui {
    let url = serve(script).await;
    tui(&url, "t", Some(me(TokenKind::Interactive)), options)
}

#[tokio::test]
async fn a_reconnect_sends_the_last_event_id() {
    let s = Script::new();
    s.events.lock().unwrap().extend([
        // Only the cursor: the reconnect resumes from the cursor's id.
        Conn::Frames {
            frames: vec![cursor(5)],
            close: true,
        },
        // Then an activity entry: the reconnect resumes from the entry's id.
        Conn::Frames {
            frames: vec![cursor(5), activity(6, "edited", "ABC-1", json!({}))],
            close: true,
        },
        Conn::Frames {
            frames: vec![cursor(6)],
            close: false,
        },
    ]);
    let mut t = started(s.clone()).await;
    t.until("three stream connections", WAIT, |_| {
        s.seen(|x| x.last_event_ids.len()) >= 3
    })
    .await;
    assert_eq!(
        s.seen(|x| x.last_event_ids[..3].to_vec()),
        [None, Some("5".to_string()), Some("6".to_string())]
    );
}

#[tokio::test]
async fn close_then_401_signs_out_and_stops_reconnecting() {
    let s = Script::new();
    s.events.lock().unwrap().extend([
        Conn::Frames {
            frames: vec![cursor(5)],
            close: true,
        },
        Conn::Status(401),
    ]);
    let mut t = started(s.clone()).await;
    t.until("signed out", WAIT, |d| {
        d.screen().contains("signed out — run reeve auth login")
    })
    .await;
    t.idle_for(Duration::from_millis(500)).await; // ten backoff periods
    assert_eq!(
        s.seen(|x| x.last_event_ids.len()),
        2,
        "no reconnect after a 401"
    );
}

#[tokio::test]
async fn a_malformed_frame_is_skipped_and_the_stream_goes_on() {
    let s = Script::new();
    let bad = "event: activity\nid: 6\ndata: not json\n\n".to_string();
    let good = activity(
        7,
        "moved",
        "ABC-1",
        json!({"from": "todo", "to": "in_review", "resolution": null}),
    );
    s.events.lock().unwrap().push_back(Conn::Frames {
        frames: vec![cursor(5), bad, good],
        close: false,
    });
    let mut t = started(s.clone()).await;
    t.until("the ticker shows the good frame", WAIT, |d| {
        d.screen().contains("ABC-1 → in review · anna")
    })
    .await;
    t.idle_for(Duration::from_millis(200)).await; // a dropped connection would reconnect within this
    assert_eq!(
        s.seen(|x| x.last_event_ids.len()),
        1,
        "a bad frame does not drop the connection"
    );
}

#[tokio::test]
async fn a_silent_stream_trips_the_watchdog_and_reconnects() {
    let s = Script::new();
    s.events.lock().unwrap().push_back(Conn::Frames {
        frames: vec![cursor(5)],
        close: false,
    });
    let url = serve(s.clone()).await;
    let mut t = tui(
        &url,
        "t",
        Some(me(TokenKind::Interactive)),
        Options {
            idle_timeout: Duration::from_millis(400),
            ..quick()
        },
    );
    t.until("a second connection", WAIT, |_| {
        s.seen(|x| x.last_event_ids.len()) >= 2
    })
    .await;
    assert_eq!(
        s.seen(|x| x.last_event_ids[1].clone()),
        Some("5".to_string()),
        "the reconnect resumes from the silent stream's cursor"
    );
    // The client dropped the silent body; the server notices on its side once the connection closes.
    t.until("the silent stream closed by the client", WAIT, |_| {
        s.seen(|x| x.closed_streams) >= 1
    })
    .await;
}

#[tokio::test]
async fn a_stream_that_never_answers_its_headers_is_retried() {
    let s = Script::new();
    s.events.lock().unwrap().extend([
        Conn::NoHeaders,
        Conn::Frames {
            frames: vec![cursor(5)],
            close: false,
        },
    ]);
    let mut t = started(s.clone()).await;
    t.until("a second connection", WAIT, |_| {
        s.seen(|x| x.last_event_ids.len()) >= 2
    })
    .await;
    t.until("live", WAIT, |d| header(d).contains("live")).await;
}

#[tokio::test]
async fn a_stalled_load_marks_the_board_stale() {
    let s = Script::new();
    *s.stories.lock().unwrap() = vec![story("ABC-1", Todo, 1, Some("dan@example.com"))];
    let mut t = started(s.clone()).await;
    t.until("the board", WAIT, |d| d.screen().contains("ABC-1"))
        .await;
    *s.stories_hang.lock().unwrap() = true;
    t.press(KeyCode::Char('r'));
    t.until("stale", WAIT, |d| header(d).contains("stale"))
        .await;
    assert!(t.d.screen().contains("ABC-1"), "the last good board stays");
}

#[tokio::test]
async fn a_conflict_says_so_and_refetches() {
    let s = Script::new();
    *s.stories.lock().unwrap() = vec![story("ABC-1", Todo, 1, Some("dan@example.com"))];
    s.moves
        .lock()
        .unwrap()
        .push_back(Answer::Json(409, conflict(2)));
    let mut t = started(s.clone()).await;
    t.until("the board", WAIT, |d| d.screen().contains("ABC-1"))
        .await;
    t.settled(&s).await;
    let before = s.seen(|x| x.stories_calls);
    t.press(KeyCode::Char('L'));
    t.until("the conflict notice", WAIT, |d| {
        d.screen().contains("ABC-1 changed on the server")
    })
    .await;
    t.until("a refetch caused by the conflict", WAIT, |_| {
        s.seen(|x| x.stories_calls) > before
    })
    .await;
    assert_eq!(s.seen(|x| x.moves[0]["version"].clone()), json!(1));
}

#[tokio::test]
async fn a_lost_write_reply_refreshes_without_resending() {
    let s = Script::new();
    *s.stories.lock().unwrap() = vec![story("ABC-1", Todo, 1, Some("dan@example.com"))];
    s.moves.lock().unwrap().push_back(Answer::Hang);
    let mut t = started(s.clone()).await;
    t.until("the board", WAIT, |d| d.screen().contains("ABC-1"))
        .await;
    t.settled(&s).await;
    let before = s.seen(|x| x.stories_calls);
    t.press(KeyCode::Char('L'));
    t.until("no answer", WAIT, |d| {
        d.screen().contains("ABC-1: no answer — refreshing")
    })
    .await;
    t.until("a refetch caused by the lost reply", WAIT, |_| {
        s.seen(|x| x.stories_calls) > before
    })
    .await;
    t.idle_for(Duration::from_secs(1)).await; // long enough for any retry to show
    assert_eq!(s.seen(|x| x.moves.len()), 1, "the write is not resent");
}

#[tokio::test]
async fn quit_closes_the_stream() {
    let s = Script::new();
    let mut t = started(s.clone()).await;
    t.until("connected", WAIT, |d| header(d).contains("live"))
        .await;
    assert_eq!(s.seen(|x| x.closed_streams), 0, "open before quit");
    t.press(KeyCode::Char('q'));
    let code = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(c) = t.d.step().await {
                break c;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(code, 0);
    // No driver is left to step: a bounded poll of an observable fact at the server.
    let deadline = std::time::Instant::now() + WAIT;
    while s.seen(|x| x.closed_streams) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the stream was not closed after quit"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn yank_and_open_reach_the_io_sink() {
    let s = Script::new();
    *s.stories.lock().unwrap() = vec![story("ABC-1", Todo, 1, Some("dan@example.com"))];
    let url = serve(s.clone()).await;
    let mut t = tui(&url, "t", Some(me(TokenKind::Interactive)), quick());
    t.until("the board", WAIT, |d| d.screen().contains("ABC-1"))
        .await;
    t.press(KeyCode::Char('y'));
    t.press(KeyCode::Char('o'));
    t.until("copied", WAIT, |d| d.screen().contains("copied ABC-1"))
        .await;
    // Opening runs off the loop (spawn_blocking): wait for the sink, bounded.
    let io = t.io.clone();
    t.until("opened", WAIT, |_| !io.opened.lock().unwrap().is_empty())
        .await;
    assert_eq!(*t.io.copied.lock().unwrap(), ["ABC-1"]);
    assert_eq!(
        *t.io.opened.lock().unwrap(),
        [format!("{url}/board?story=ABC-1")]
    );
}

/// Urgency writes wait for their reply: a request timeout far beyond any hold, so a held reply cannot end as "no answer".
async fn started_patient(script: std::sync::Arc<Script>) -> Tui {
    started_with(
        script,
        Options {
            request_timeout: Duration::from_secs(30),
            ..quick()
        },
    )
    .await
}

const TITLE: &str = "Title of ABC-1";

/// ABC-1's card: its title line and the status line under it (the pending mark `…`, or readiness).
fn card(d: &reeve::tui::Driver<ratatui::backend::TestBackend>) -> String {
    let screen = d.screen();
    let lines: Vec<&str> = screen.lines().collect();
    let i = lines
        .iter()
        .position(|l| l.contains(TITLE))
        .unwrap_or_else(|| panic!("no card for ABC-1; screen:\n{screen}"));
    lines[i..(i + 3).min(lines.len())].join("\n")
}

fn marked(d: &reeve::tui::Driver<ratatui::backend::TestBackend>) -> bool {
    d.screen().contains(&format!("! {TITLE}"))
}

fn dan_story() -> reeve_protocol::StoryWithReadiness {
    story("ABC-1", Todo, 1, Some("dan@example.com"))
}

/// The rest of a held urgency write on ABC-1, from the request reaching the server:
/// - while held, and still after a pause: the card shows the pending `…`, the mark is as it was (`marked_before`, nothing
///   optimistic), there is no completion status and no refetch;
/// - then the server's rows become `now` and the reply is released with `reply`;
/// - the reply causes exactly one refetch. The reply is applied at once (same version), so the `!` alone does not show the
///   refetch landed; readiness stays pending (`…`) until it has. After it, the wait outlasts live's 500 ms debounce, so a
///   second load scheduled through it would be counted.
#[expect(
    clippy::too_many_arguments,
    reason = "one scenario's facts, named at each call; a struct would only rename them"
)]
async fn held_write_then_one_refetch(
    t: &mut Tui,
    s: &Script,
    held: Held,
    before: usize,
    marked_before: bool,
    now: reeve_protocol::StoryWithReadiness,
    reply: serde_json::Value,
    status: &str,
) {
    t.until("the pending mark", WAIT, |d| card(d).contains('…'))
        .await;
    t.idle_for(Duration::from_millis(300)).await;
    assert!(card(&t.d).contains('…'), "still pending:\n{}", t.d.screen());
    assert_eq!(
        marked(&t.d),
        marked_before,
        "the mark is as it was until the reply:\n{}",
        t.d.screen()
    );
    assert!(!t.d.screen().contains(status), "{}", t.d.screen());
    assert_eq!(s.seen(|x| x.stories_calls), before, "no refetch while held");

    let marked_after = !now.story.urgent_sources.is_empty();
    s.set_stories(vec![now.clone()]);
    held.release(200, reply);

    t.until("the refetch the reply causes", WAIT, |_| {
        s.seen(|x| x.stories_calls) > before
    })
    .await;
    t.until(
        "the refetch landed (readiness no longer pending)",
        WAIT,
        |d| !card(d).contains('…'),
    )
    .await;
    t.idle_for(Duration::from_secs(1)).await;
    assert_eq!(
        s.seen(|x| x.stories_calls),
        before + 1,
        "exactly one refetch"
    );
    assert_eq!(
        marked(&t.d),
        marked_after,
        "the refetched board:\n{}",
        t.d.screen()
    );
    assert!(t.d.screen().contains(status), "{}", t.d.screen());
}

#[tokio::test]
async fn marking_waits_for_the_reply_then_refetches_once() {
    let s = Script::new();
    s.set_stories(vec![dan_story()]);
    let held = s.hold_urgent();
    let mut t = started_patient(s.clone()).await;
    t.until("the board", WAIT, |d| d.screen().contains(TITLE))
        .await;
    t.settled(&s).await;
    let before = s.seen(|x| x.stories_calls);

    t.press(KeyCode::Char('u'));
    t.until("the reason prompt", WAIT, |d| {
        d.screen().contains("reason (optional):")
    })
    .await;
    t.press(KeyCode::Enter);
    t.until("the mark at the server", WAIT, |_| {
        s.seen(|x| !x.urgent.is_empty())
    })
    .await;
    let sent = s.seen(|x| x.urgent.clone());
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].method, "POST");
    assert_eq!(sent[0].path, "/api/v1/stories/ABC-1/urgent");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent[0].body).unwrap(),
        json!({"reason": null})
    );

    let now = marked_urgent(dan_story(), None);
    let reply = ok(now.story.clone());
    held_write_then_one_refetch(
        &mut t,
        &s,
        held,
        before,
        false,
        now,
        reply,
        "ABC-1 marked urgent",
    )
    .await;
}

#[tokio::test]
async fn clearing_sends_delete_and_refetches() {
    let s = Script::new();
    s.set_stories(vec![marked_urgent(dan_story(), None)]);
    let held = s.hold_urgent();
    let mut t = started_patient(s.clone()).await;
    t.until("the marked board", WAIT, marked).await;
    t.settled(&s).await;
    let before = s.seen(|x| x.stories_calls);

    t.press(KeyCode::Char('U'));
    t.until("the clear at the server", WAIT, |_| {
        s.seen(|x| !x.urgent.is_empty())
    })
    .await;
    assert_eq!(
        s.seen(|x| x.urgent.clone()),
        [Sent {
            method: "DELETE".into(),
            path: "/api/v1/stories/ABC-1/urgent".into(),
            body: String::new(),
        }]
    );

    held_write_then_one_refetch(
        &mut t,
        &s,
        held,
        before,
        true,
        dan_story(),
        ok(dan_story().story),
        "ABC-1 urgent mark cleared",
    )
    .await;
}

/// ABC-1, dan's, with its own mark sixteen days old: the server's stale answer.
fn stale_dan_story() -> reeve_protocol::StoryWithReadiness {
    let mut x = marked_urgent(dan_story(), None);
    let m = x.story.urgent_mark.as_mut().unwrap();
    m.stale = true;
    m.age_days = 16;
    x
}

#[tokio::test]
async fn u_on_a_stale_mark_renews_without_a_prompt_and_refetches() {
    let s = Script::new();
    s.set_stories(vec![stale_dan_story()]);
    let held = s.hold_urgent();
    let mut t = started_patient(s.clone()).await;
    t.until("the marked board", WAIT, marked).await;
    t.settled(&s).await;
    let before = s.seen(|x| x.stories_calls);

    t.press(KeyCode::Char('u'));
    t.until("the renewal at the server", WAIT, |_| {
        s.seen(|x| !x.urgent.is_empty())
    })
    .await;
    let sent = s.seen(|x| x.urgent.clone());
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].method, "POST");
    assert_eq!(sent[0].path, "/api/v1/war-room/renew");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent[0].body).unwrap(),
        json!({"items": [{"key": "ABC-1", "item": "story"}]})
    );
    assert!(!t.d.screen().contains("reason (optional):"), "no prompt");

    // The war room's answer holds no story, so only the refetch tells the board what is now true.
    let now = marked_urgent(dan_story(), None);
    held_write_then_one_refetch(
        &mut t,
        &s,
        held,
        before,
        true,
        now,
        ok(json!([])),
        "ABC-1 urgent mark renewed",
    )
    .await;
}

#[tokio::test]
async fn an_epic_mark_elsewhere_refetches_and_marks_the_descendant() {
    let s = Script::new();
    s.set_stories(vec![dan_story()]);
    let mut t = started_patient(s.clone()).await;
    t.until("the board", WAIT, |d| d.screen().contains(TITLE))
        .await;
    t.settled(&s).await;
    assert!(!marked(&t.d));
    assert_eq!(s.seen(|x| x.last_event_ids.len()), 1);

    s.set_stories(vec![urgent_via(dan_story(), &[("ABC-40", ItemType::Epic)])]);
    s.push_live(activity_on(1, "epic", "urgent_marked", "ABC-40", json!({})));

    t.until("the descendant marked and the ticker", WAIT, |d| {
        marked(d) && d.screen().contains("epic ABC-40 marked urgent")
    })
    .await;
    assert_eq!(
        s.seen(|x| x.last_event_ids.len()),
        1,
        "the frame came on the open connection, not through a reconnect"
    );
}

/// How many characters `escaped_by_line` yields and the sum of their code points; a change to the copy below changes
/// one or both (the sum tells one character swapped for another). `terminal.rs`'s
/// `line_escapes_465_characters_as_the_tui_pins_copy_says` pins the same two numbers on the 79 characters of the
/// original that are not among the invisible ones added for GRA-993.
const COUNT: usize = 79;
const SUM: u32 = 114_019;

/// What `terminal::line` escaped before the invisible characters of GRA-993 were added (controls, the two separators and
/// the bidirectional controls). This mirrors that part of `escaped_in_line` in `crates/reeve/src/terminal.rs` (a
/// private module, so it is copied); the invisible ones are not drawn-or-dropped by the TUI the same way (GRA-1481).
fn escaped_in_line(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// Every character `terminal::line` escapes: all of Unicode `Cc` (C0, DEL, C1), the bidirectional controls and the
/// line and paragraph separators.
fn escaped_by_line() -> Vec<char> {
    (0..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|c| escaped_in_line(*c))
        .collect()
}

/// The screen's rows. `screen()` joins them with `\n`, so a raw line break drawn into a cell would show as a row too
/// many.
fn rows(screen: &str) -> Vec<&str> {
    screen.split('\n').collect()
}

/// Stored text cannot drive the terminal through the TUI: every Paragraph the TUI draws stored text in drops control
/// characters and zero-width characters (the bidirectional controls included) when ratatui writes a cell, so none of
/// them, in a title or a description, reaches the board or the drawer, and the text around it is drawn. The line and
/// paragraph separators (U+2028, U+2029) are the exception, observed in a run: they are drawn as ordinary one-column
/// characters in a cell, on the row of the text around them, so they cannot start a line or move the cursor. The TUI
/// applies no rule of its own; this pins ratatui's behaviour (GRA-882), so an upgrade that changed it fails here.
/// Block titles in the TUI carry only item keys (typed, ASCII) and fixed words, and a free-text title placed there
/// would let bidirectional controls through, which this test would catch only for the story title.
#[tokio::test]
async fn no_control_character_or_bidirectional_control_reaches_the_screen() {
    let chars = escaped_by_line();
    assert_eq!(chars.len(), COUNT, "the copy of `escaped_in_line` changed");
    assert_eq!(
        chars.iter().map(|c| u32::from(*c)).sum::<u32>(),
        SUM,
        "the copy of `escaped_in_line` changed"
    );
    for c in chars {
        let s = Script::new();
        let mut item = story("ABC-1", Todo, 1, Some("dan@example.com"));
        item.story.title = format!("Alpha{c}Omega");
        item.story.description = format!("Gamma{c}Delta");
        *s.stories.lock().unwrap() = vec![item];
        let mut t = started(s.clone()).await;
        t.until("the board", WAIT, |d| d.screen().contains("ABC-1"))
            .await;
        let board = t.d.screen();
        // The card shows the title on the board, with the character dropped (or, for a separator, drawn).
        let title = if matches!(c, '\u{2028}' | '\u{2029}') {
            format!("Alpha{c}Omega")
        } else {
            "AlphaOmega".to_string()
        };
        assert!(board.contains(&title), "{c:?} on the board:\n{board:?}");
        t.press(KeyCode::Enter);
        t.until("the drawer", WAIT, |d| d.screen().contains("readiness"))
            .await;
        let drawer = t.d.screen();
        for (screen, what) in [(&board, "board"), (&drawer, "drawer")] {
            let shown = rows(screen);
            // The test terminal is 140 by 40 (`support/mod.rs:511`): a line break in a cell would make a 41st row.
            assert_eq!(shown.len(), 40, "{c:?} on the {what}:\n{screen:?}");
            if !matches!(c, '\u{2028}' | '\u{2029}') {
                assert!(
                    !shown.iter().any(|r| r.contains(c)),
                    "{c:?} reached the {what}:\n{screen:?}"
                );
            }
        }
        if matches!(c, '\u{2028}' | '\u{2029}') {
            // Observed (see the run): a separator is not dropped and does not split a row; it is drawn in one cell
            // like a letter, so the text around it stays on one row, and the row count above is still 40.
            assert_eq!(
                drawer.matches(&title).count(),
                2,
                "{c:?}: the title on the card and in the drawer:\n{drawer:?}"
            );
            assert!(
                drawer.contains(&format!("Gamma{c}Delta")),
                "{c:?}:\n{drawer:?}"
            );
            continue;
        }
        // The text around the character is drawn, not dropped with it. The drawer prints the title with `Line::raw`,
        // which turns a `\n` into two spans on one line, so the title is always one word; it prints the description
        // a line at a time (`str::lines`), so a `\n` there is the description's own line break, and the words land on
        // two rows.
        assert_eq!(
            drawer.matches(&title).count(),
            2,
            "{c:?}: the title on the card and in the drawer:\n{drawer:?}"
        );
        if c == '\n' {
            assert!(
                drawer.contains("Gamma")
                    && drawer.contains("Delta")
                    && !drawer.contains("GammaDelta"),
                "{drawer:?}"
            );
        } else {
            assert!(drawer.contains("GammaDelta"), "{c:?}:\n{drawer:?}");
        }
    }
}

#[tokio::test]
async fn p_turns_a_stale_mark_into_a_promise_and_refetches() {
    let s = Script::new();
    s.set_stories(vec![stale_dan_story()]);
    let held = s.hold_urgent();
    let mut t = started_patient(s.clone()).await;
    t.until("the marked board", WAIT, marked).await;
    t.settled(&s).await;
    let before = s.seen(|x| x.stories_calls);

    t.press(KeyCode::Char('p'));
    t.until("the promise prompt", WAIT, |d| {
        d.screen().contains("promise by")
    })
    .await;
    assert!(s.seen(|x| x.urgent.is_empty()), "opening sends nothing");
    t.type_text("2026-12-24");
    t.press(KeyCode::Enter);
    t.until("the conversion at the server", WAIT, |_| {
        s.seen(|x| !x.urgent.is_empty())
    })
    .await;
    let sent = s.seen(|x| x.urgent.clone());
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].method, "POST");
    assert_eq!(sent[0].path, "/api/v1/war-room/promise");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent[0].body).unwrap(),
        json!({
            "item": {"key": "ABC-1", "item": "story"},
            "on": "2026-12-24",
            "shortcut": null,
            "to": null,
            // The mark the prompt was opened on: a mark renewed meanwhile is refused, not converted.
            "mark_at": stale_dan_story().story.urgent_mark.unwrap().at,
        })
    );

    // The card keeps its `!` until the refetch shows the mark gone (no optimistic write, kb/ADR-0011 R5).
    held_write_then_one_refetch(
        &mut t,
        &s,
        held,
        before,
        true,
        dan_story(),
        ok(json!([])),
        "ABC-1: urgent mark turned into a promise",
    )
    .await;
}
