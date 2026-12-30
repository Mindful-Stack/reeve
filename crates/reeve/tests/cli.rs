//! CLI tests that need no Docker: argument grammar and what the CLI puts on the wire.
#[path = "isolation/mod.rs"]
mod isolation;
use isolation::reeve_cmd;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

/// Accepts one connection within five seconds; a CLI that rejected its arguments never connects, so fail instead of hanging.
fn accept(listener: &TcpListener) -> std::net::TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "the CLI never connected (it rejected its arguments before sending a request?)"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("accept failed: {e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
}

/// Reads one request: its request line and its body (by content-length).
fn read_request(stream: &std::net::TcpStream) -> (String, String) {
    let mut r = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        if h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).unwrap();
    (line.trim().to_string(), String::from_utf8(body).unwrap())
}

/// Answers `answers` in order, one request per connection (every answer closes it). Each names the request it expects
/// (`POST /api/v1/decisions/7/check`); any other request is answered 500 and fails the test. Status 0 reads the request
/// and closes the connection without answering (a transport failure for the CLI). Yields the bodies sent.
fn serve(
    answers: Vec<(&'static str, u16, serde_json::Value)>,
) -> (String, std::thread::JoinHandle<Vec<String>>) {
    serve_lazy(
        answers
            .into_iter()
            .map(|(want, status, body)| (want, status, lazy(move || body)))
            .collect(),
    )
}

/// An answer body built when its request is handled, not when the test starts.
type Lazy = Box<dyn FnOnce() -> serde_json::Value + Send>;

fn lazy(f: impl FnOnce() -> serde_json::Value + Send + 'static) -> Lazy {
    Box::new(f)
}

/// `lazy`, built 2 ms after the request arrives: a timestamp it stamps is later than any clock the CLI read before
/// sending by whole milliseconds, so a CLI that measured a stamped value against such a clock would be off by a day at
/// every whole-day boundary.
fn late(f: impl FnOnce() -> serde_json::Value + Send + 'static) -> Lazy {
    lazy(move || {
        std::thread::sleep(std::time::Duration::from_millis(2));
        f()
    })
}

/// `serve`, with each body built when its request arrives: a mark the fake server answers is timestamped as the real
/// server would stamp it, after the CLI sent its request.
fn serve_lazy(
    answers: Vec<(&'static str, u16, Lazy)>,
) -> (String, std::thread::JoinHandle<Vec<String>>) {
    serve_lazy_with(None, answers)
}

/// `serve_lazy`, every answer carrying `X-Reeve-Cli: <cli>` when set.
fn serve_lazy_with(
    cli: Option<&'static str>,
    answers: Vec<(&'static str, u16, Lazy)>,
) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let mut bodies = vec![];
        for (want, status, body) in answers {
            let stream = accept(&listener);
            let (line, sent) = read_request(&stream);
            let expected = line.starts_with(&format!("{want} "));
            if expected && status == 0 {
                drop(stream);
                bodies.push(sent);
                continue;
            }
            let (status, body) = if expected {
                (status, body().to_string())
            } else {
                (
                    500,
                    r#"{"outcome":"error","code":"internal","message":"unexpected request"}"#
                        .to_string(),
                )
            };
            let mut w = stream;
            let cli_line = cli
                .map(|v| format!("x-reeve-cli: {v}\r\n"))
                .unwrap_or_default();
            write!(
                w,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{cli_line}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            assert!(expected, "expected `{want}`, got `{line}`");
            bodies.push(sent);
        }
        bodies
    });
    (url, handle)
}

/// `serve`, with each body written as given rather than as JSON (`serve_raw` for several answers): a body that holds a
/// raw line break, such as a Jira error page. Every answer must be the request it names.
fn serve_texts(answers: Vec<(&'static str, u16, String)>) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        for (want, status, body) in answers {
            let stream = accept(&listener);
            let (line, _) = read_request(&stream);
            let mut w = stream;
            write!(
                w,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            assert!(
                line.starts_with(&format!("{want} ")),
                "expected `{want}`, got `{line}`"
            );
        }
    });
    (url, handle)
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A household with repository `kb` whose origin's default branch holds `adrs/0001.md`, accepted.
fn household() -> tempfile::TempDir {
    let hh = tempfile::tempdir().unwrap();
    household_with(hh.path(), "");
    hh
}

/// Makes `<dir>/kb` a clone (origin at `<dir>/origin.git`) whose default branch holds `adrs/0001.md`, accepted, with
/// `extra_front_matter` (whole lines, each ending in a newline) added to the record's front matter.
fn household_with(dir: &std::path::Path, extra_front_matter: &str) {
    let kb = dir.join("kb");
    let origin = dir.join("origin.git");
    std::fs::create_dir_all(kb.join("adrs")).unwrap();
    git(&kb, &["init", "-q", "-b", "main"]);
    git(&kb, &["config", "user.email", "t@example.com"]);
    git(&kb, &["config", "user.name", "t"]);
    std::fs::write(
        kb.join("adrs/0001.md"),
        format!(
            "---\nid: kb/ADR-0001\nstatus: accepted\nsuperseded_by:\n{extra_front_matter}---\n# Queue\n"
        ),
    )
    .unwrap();
    git(&kb, &["add", "."]);
    git(&kb, &["commit", "-q", "-m", "accept"]);
    git(
        &kb,
        &["clone", "-q", "--bare", ".", origin.to_str().unwrap()],
    );
    git(&kb, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&kb, &["fetch", "-q", "origin"]);
    git(&kb, &["remote", "set-head", "origin", "-a"]);
}

/// Decision 7 as the server returns it, linked to `kb:<path>`.
fn decision(path: &str, check: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"id":7,"on":"TST-1","on_type":"story","title":"Pick","decider":"dan@example.com","due":null,"reversibility":null,
        "record":{"repo":"kb","path":path,"record_id":"kb/ADR-0001"},"pr_url":null,"check":check,
        "checked_at":null,"closed":null,"created_at":"2026-10-26T09:00:00Z","version":2})
}

fn ok(value: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"outcome":"ok","value":value})
}

fn forbidden() -> serde_json::Value {
    serde_json::json!({"outcome":"error","code":"forbidden","message":"forbidden"})
}

fn reeve_at(url: &str, args: &[&str]) -> std::process::Output {
    let cfg = tempfile::tempdir().unwrap();
    reeve_cmd()
        .env("REEVE_URL", url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .env_remove("REEVE_CLI_VERSION_OVERRIDE")
        .env_remove("REEVE_UPDATE_NOTICE")
        .env_remove("REEVE_ASCII")
        .args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap()
}

/// Serves one request with a `not_found` envelope and returns the request line and body the CLI sent.
fn capture(args: &[&str]) -> (String, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let stream = accept(&listener);
        let (line, body) = read_request(&stream);
        let resp = r#"{"outcome":"error","code":"not_found","message":"not found"}"#;
        let mut w = stream;
        write!(
            w,
            "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{resp}",
            resp.len()
        )
        .unwrap();
        (line, body)
    });
    let cfg = tempfile::tempdir().unwrap();
    reeve_cmd()
        .env("REEVE_URL", &url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .env_remove("REEVE_ASCII")
        .args(args)
        .timeout(std::time::Duration::from_secs(30))
        .output()
        .unwrap();
    server.join().unwrap()
}

/// External references (`S2-4` is not `Key` grammar) reach the server unchanged, in paths and in bodies;
/// distinguishes a CLI that still parses `Key` and rejects them before contacting the server.
#[test]
fn key_arguments_accept_external_references_and_pass_them_through() {
    let (line, _) = capture(&["story", "show", "S2-4"]);
    assert!(line.contains("/stories/S2-4 "), "{line}");
    let (line, body) = capture(&[
        "story",
        "create",
        "--idempotency-key",
        "x",
        "--title",
        "T",
        "--epic",
        "SCRUM-10",
    ]);
    assert!(
        line.starts_with("POST ") && line.contains("/stories "),
        "{line}"
    );
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["epic"], "SCRUM-10");
    let (_, body) = capture(&[
        "decision",
        "require",
        "--idempotency-key",
        "d",
        "--on",
        "SCRUM-11",
        "--title",
        "Pick",
        "--decider",
        "dan@example.com",
    ]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["on"], "SCRUM-11");
}

/// `story edit --kind` reaches the wire as `"kind":"bug"` in the PATCH body.
#[test]
fn story_edit_sends_kind() {
    let (line, body) = capture(&["story", "edit", "TST-1", "--version", "1", "--kind", "bug"]);
    assert!(line.starts_with("PATCH "), "{line}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["kind"], "bug", "{body}");
}

/// `story edit --description` reaches the wire, with no read first.
#[test]
fn story_edit_sends_description() {
    let (line, body) = capture(&[
        "story",
        "edit",
        "TST-1",
        "--version",
        "1",
        "--description",
        "Why it matters",
    ]);
    assert!(line.starts_with("PATCH "), "{line}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["description"], "Why it matters", "{body}");
    assert!(v.get("labels").is_none(), "{body}");
}

/// Labels are replaced as a list on the wire, so `--add-label` and `--remove-label` read the story's labels and send
/// them edited: order kept, a label already there not doubled, a removed one gone.
#[test]
fn story_edit_adds_and_removes_labels() {
    let story = serde_json::json!({
        "key": "TST-1", "title": "T", "kind": "story", "epic": null, "description": "", "criteria": [],
        "owner": null, "labels": ["migrated", "legacy-import"], "rank": 0, "blocked_by": [], "blocked_by_titled": [], "delivery": "todo",
        "resolution": null, "external_ref": null, "version": 4, "prs": []
    });
    let (url, server) = serve(vec![
        ("GET /api/v1/stories/TST-1", 200, ok(story.clone())),
        ("PATCH /api/v1/stories/TST-1", 200, ok(story)),
    ]);
    let out = reeve_at(
        &url,
        &[
            "story",
            "edit",
            "TST-1",
            "--version",
            "4",
            "--add-label",
            "needs-design",
            "--add-label",
            "migrated",
            "--remove-label",
            "legacy-import",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bodies = server.join().unwrap();
    let v: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        v["labels"],
        serde_json::json!(["migrated", "needs-design"]),
        "{}",
        bodies[1]
    );
    assert_eq!(v["version"], 4);
}

fn story_with_criteria(version: i64, done: [bool; 3]) -> serde_json::Value {
    serde_json::json!({
        "key": "TST-1", "title": "T", "kind": "story", "epic": null, "description": "",
        "criteria": [
            {"text": "first", "done": done[0]},
            {"text": "second", "done": done[1]},
            {"text": "third", "done": done[2]},
        ],
        "owner": null, "labels": [], "rank": 0, "blocked_by": [], "blocked_by_titled": [], "delivery": "todo",
        "resolution": null, "external_ref": null, "version": version, "prs": []
    })
}

/// `story check` and `uncheck` read the story, then send every criterion with only the named done flags changed, texts
/// untouched, at the --version given. Catches a tick that replaces texts, drops other flags, or sends another version.
#[test]
fn a_tick_sends_every_criterion_with_only_the_named_flags_changed() {
    for (args, before, after, version) in [
        (
            ["check", "1"].as_slice(),
            [false, false, true],
            [true, false, true],
            7,
        ),
        (
            &["uncheck", "1", "3"],
            [true, true, true],
            [false, true, false],
            5,
        ),
    ] {
        let (url, server) = serve(vec![
            (
                "GET /api/v1/stories/TST-1",
                200,
                ok(story_with_criteria(version, before)),
            ),
            (
                "PATCH /api/v1/stories/TST-1",
                200,
                ok(story_with_criteria(version + 1, after)),
            ),
        ]);
        let v = version.to_string();
        let mut a = vec!["story", args[0], "TST-1"];
        a.extend(&args[1..]);
        a.extend(["--version", &v]);
        let out = reeve_at(&url, &a);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let bodies = server.join().unwrap();
        let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
        assert_eq!(sent["version"], version, "{}", bodies[1]);
        assert_eq!(
            sent["criteria"],
            story_with_criteria(0, after)["criteria"],
            "{}",
            bodies[1]
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let first = format!("\n  1. [{}] first", if after[0] { "x" } else { " " });
        assert!(text.contains(&first), "{text}");
    }
}

/// Runs `reeve` against a fake that answers every request with `story` and returns the output and the request lines.
fn run_recorded(story: serde_json::Value, args: &[&str]) -> (std::process::Output, Vec<String>) {
    let (url, stop, server) = record_requests(ok(story));
    let out = reeve_at(&url, args);
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    (out, server.join().unwrap())
}

fn only_the_read(arrived: &[String]) {
    assert_eq!(arrived.len(), 1, "the read and nothing else: {arrived:?}");
    assert!(
        arrived[0].starts_with("GET /api/v1/stories/TST-1 "),
        "{arrived:?}"
    );
}

/// A tick that changes nothing writes nothing (an edit that changes nothing writes nothing): the story as read is
/// answered, exit 0, with no PATCH and no version bump.
#[test]
fn a_tick_that_changes_nothing_sends_no_write() {
    for (cmd, done) in [
        ("check", [true, false, true]),
        ("uncheck", [false, false, false]),
    ] {
        let (out, arrived) = run_recorded(
            story_with_criteria(7, done),
            &["--json", "story", cmd, "TST-1", "1", "--version", "7"],
        );
        only_the_read(&arrived);
        assert_eq!(out.status.code(), Some(0));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["outcome"], "ok");
        assert_eq!(v["value"]["version"], 7);
    }
}

/// A --version that is not the story's is a conflict carrying the version now, judged before the positions (as
/// `move_story` checks the version first), and writes nothing: whether the tick would change nothing or name a
/// position out of range.
#[test]
fn a_stale_version_is_a_conflict_before_the_positions_are_judged() {
    for position in ["1", "9"] {
        let (out, arrived) = run_recorded(
            story_with_criteria(7, [true, false, false]),
            &[
                "--json",
                "story",
                "check",
                "TST-1",
                position,
                "--version",
                "5",
            ],
        );
        only_the_read(&arrived);
        assert_eq!(out.status.code(), Some(1));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["code"], "conflict", "{position}: {v}");
        assert_eq!(v["message"], "the story changed since it was read");
        assert_eq!(v["current"], 7);
    }
}

/// A position past the last criterion is refused before any write (the only request is the read), naming the valid
/// range, as the `validation` error exit 1; `--json` carries the same message.
#[test]
fn story_check_out_of_range_is_refused_before_any_write() {
    for json in [false, true] {
        let mut a = vec!["story", "check", "TST-1", "4", "--version", "7"];
        if json {
            a.insert(0, "--json");
        }
        let (out, arrived) = run_recorded(story_with_criteria(7, [false; 3]), &a);
        only_the_read(&arrived);
        assert_eq!(out.status.code(), Some(1));
        let shown = if json {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v["outcome"], "error");
            assert_eq!(v["code"], "validation");
            v["message"].as_str().unwrap().to_string()
        } else {
            String::from_utf8_lossy(&out.stderr).to_string()
        };
        assert!(
            shown.contains("criterion 4 does not exist; TST-1 has criteria 1 to 3"),
            "{shown}"
        );
    }
}

/// A story with no criteria says so rather than naming an empty range, and writes nothing.
#[test]
fn story_check_on_a_story_without_criteria_says_so() {
    let mut s = story_with_criteria(1, [false; 3]);
    s["criteria"] = serde_json::json!([]);
    let (out, arrived) = run_recorded(s, &["story", "check", "TST-1", "1", "--version", "1"]);
    only_the_read(&arrived);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("TST-1 has no criteria"), "{err}");
}

/// Zero, a non-number, no position at all and a missing --version are usage errors (exit 1) from the argument parser,
/// with no request sent: a tick always states the version its positions were read at. A repeated position is a
/// validation error, with only the read sent.
#[test]
fn story_check_rejects_bad_positions_and_a_missing_version() {
    for (cmd, bad) in [
        ("check", ["0", "--version", "7"].as_slice()),
        ("check", &["x", "--version", "7"]),
        ("check", &["--version", "7"]),
        ("check", &["1"]),
        ("uncheck", &["1"]),
    ] {
        let mut a = vec!["story", cmd, "TST-1"];
        a.extend(bad);
        let (out, arrived) = run_recorded(story_with_criteria(7, [false; 3]), &a);
        assert!(arrived.is_empty(), "{bad:?} sent {arrived:?}");
        assert_eq!(out.status.code(), Some(1), "{cmd} {bad:?}");
        assert!(!out.stderr.is_empty(), "{cmd} {bad:?}: no diagnostic");
    }
    let (out, arrived) = run_recorded(
        story_with_criteria(7, [false; 3]),
        &["story", "check", "TST-1", "2", "2", "--version", "7"],
    );
    only_the_read(&arrived);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("criterion 2 is named twice"), "{err}");
}

/// A 429 from the proxy is reported as `rate_limited`, never `internal`, so an agent waits and retries.
#[test]
fn a_rate_limit_is_reported_as_rate_limited() {
    let (url, server) = serve(vec![(
        "POST /api/v1/stories",
        429,
        serde_json::json!({"message": "slow down"}),
    )]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "story",
            "create",
            "--idempotency-key",
            "k",
            "--title",
            "T",
        ],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "error");
    assert_eq!(v["code"], "rate_limited", "{v}");
    assert!(v.get("retry_after_secs").is_none(), "{v}");
    let out = {
        let (url, server) = serve(vec![(
            "POST /api/v1/stories",
            429,
            serde_json::json!({"message": "slow down"}),
        )]);
        let o = reeve_at(
            &url,
            &["story", "create", "--idempotency-key", "k", "--title", "T"],
        );
        server.join().unwrap();
        o
    };
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("rate limited") && err.contains("retry the same command"),
        "{err}"
    );

    // With a Retry-After, --json carries it in seconds.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let stream = accept(&listener);
        read_request(&stream);
        let mut w = stream;
        write!(w, "HTTP/1.1 429 Too Many Requests\r\nretry-after: 12\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").unwrap();
    });
    let out = reeve_at(&url, &["--json", "story", "show", "TST-1"]);
    server.join().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["code"], "rate_limited", "{v}");
    assert_eq!(v["retry_after_secs"], 12, "{v}");
}

/// A string outside the loose grammar is still a usage error, before any request.
#[test]
fn a_malformed_key_argument_is_a_usage_error() {
    let out = reeve_cmd()
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_test")
        .args(["story", "show", "scrum-11"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("invalid value"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The planning skills reclassify stories through `story edit --kind`.
#[test]
fn story_edit_lists_kind() {
    let out = reeve_cmd()
        .args(["story", "edit", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("--kind <KIND>"), "{help}");
    assert!(help.contains("story, bug, chore"), "{help}");
}

const HELD_LINE: &str =
    "held: accepted on the default branch; stored by the next scheduled check run by an admin";

/// A 403 to an `accepted` post is `held`: counted apart, exit 0. Distinguishes a CLI that counts it as failed (exit 1)
/// and one that never posted what it read (the post body must carry the record's own status).
#[test]
fn decision_check_reports_a_refused_accepted_post_as_held() {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    let bodies = server.join().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let posted: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(posted["check"]["kind"], "accepted", "{posted}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "ok", "{v}");
    assert_eq!(v["value"]["checked"], 0, "{v}");
    assert_eq!(v["value"]["held"], 1, "{v}");
    assert_eq!(v["value"]["unreadable"], 0, "{v}");
    assert_eq!(v["value"]["failed"], 0, "{v}");
    assert_eq!(v["value"]["results"][0]["outcome"], "held", "{v}");
    assert!(stderr.contains(HELD_LINE), "{stderr}");
}

/// R2: a real `decision check` against a record with `reversibility: one-way` posts it in the planner's own words.
/// Catches a checker that drops the field somewhere between the front matter and the post.
#[test]
fn decision_check_posts_the_records_reversibility() {
    let hh = tempfile::tempdir().unwrap();
    household_with(hh.path(), "reversibility: one-way\n");
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let posted: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(posted["check"]["kind"], "accepted", "{posted}");
    assert_eq!(posted["check"]["reversibility"], "one_way", "{posted}");
}

/// kb/ADR-0004 R4: a record whose file name holds a character that only display escapes (a soft hyphen, U+00AD) is
/// still read from git and its result posted. Catches a checker that validates git arguments with the display rule
/// (`terminal::line`), which reported such a record `unreadable` and left its last result standing.
#[test]
fn decision_check_reads_a_record_whose_path_holds_a_soft_hyphen() {
    let hh = household();
    let kb = hh.path().join("kb");
    let path = "adrs/soft\u{ad}hyphen.md";
    git(&kb, &["mv", "adrs/0001.md", path]);
    git(&kb, &["commit", "-q", "-m", "rename"]);
    git(&kb, &["push", "-q", "origin", "main"]);
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                path,
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["value"]["unreadable"], 0, "{v}");
    let bodies = server.join().unwrap();
    let posted: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(posted["check"]["kind"], "accepted", "{posted}");
}

/// The text-mode summary counts the held result apart.
#[test]
fn decision_check_text_summary_counts_held() {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let out = reeve_at(
        &url,
        &[
            "decision",
            "check",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    server.join().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("1 held"), "{stdout}");
}

/// A 403 to any other result is still `failed` and exits 1 (the record is absent: the CLI posts not_found).
#[test]
fn a_refused_not_found_post_is_still_failed() {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0002.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let posted: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(posted["check"]["kind"], "not_found", "{posted}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["value"]["held"], 0, "{v}");
    assert_eq!(v["value"]["failed"], 1, "{v}");
}

/// `decision link`: the link succeeded and the immediate check is held, so exit 0, the held line on stderr, and in JSON
/// `value` is the decision exactly as the server returned it (the shape skills read) with `immediate_check` beside it.
#[test]
fn decision_link_exits_0_when_its_immediate_check_is_held() {
    for json in [true, false] {
        let hh = household();
        let unchecked = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
        // The read-back answers a different version than the link did: `value` must be the read-back.
        let mut current = unchecked.clone();
        current["version"] = serde_json::json!(99);
        let (url, server) = serve(vec![
            ("POST /api/v1/decisions/7/link", 200, ok(unchecked.clone())),
            (
                "GET /api/v1/config",
                200,
                ok(
                    serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":["kb"],"sign_in_configured":true,"item_link_names":[]}),
                ),
            ),
            ("POST /api/v1/decisions/7/check", 403, forbidden()),
            ("GET /api/v1/decisions/7", 200, ok(current.clone())),
        ]);
        let mut args = vec![
            "decision",
            "link",
            "7",
            "--record",
            "kb/ADR-0001",
            "--repo",
            "kb",
            "--path",
            "adrs/0001.md",
            "--household",
            hh.path().to_str().unwrap(),
        ];
        if json {
            args.insert(0, "--json");
        }
        let out = reeve_at(&url, &args);
        server.join().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "json={json}: {stderr}");
        assert!(stderr.contains(HELD_LINE), "json={json}: {stderr}");
        if json {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v["outcome"], "ok", "{v}");
            assert_ne!(current, unchecked, "the fixture must tell the bodies apart");
            assert_eq!(
                v["value"], current,
                "value is the server's decision as read back"
            );
            assert_eq!(v["immediate_check"]["outcome"], "held", "{v}");
            assert_eq!(v["immediate_check"]["check"]["kind"], "accepted", "{v}");
        }
    }
}

/// A link whose immediate check is refused for another result still exits 1, with the entry saying failed.
#[test]
fn decision_link_exits_1_when_a_refused_check_is_not_accepted() {
    let hh = household();
    let unchecked = decision("adrs/0002.md", serde_json::json!({"kind":"unchecked"}));
    let (url, server) = serve(vec![
        ("POST /api/v1/decisions/7/link", 200, ok(unchecked.clone())),
        (
            "GET /api/v1/config",
            200,
            ok(
                serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":["kb"],"sign_in_configured":true,"item_link_names":[]}),
            ),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
        ("GET /api/v1/decisions/7", 200, ok(unchecked)),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "link",
            "7",
            "--record",
            "kb/ADR-0001",
            "--repo",
            "kb",
            "--path",
            "adrs/0002.md",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["immediate_check"]["outcome"], "failed", "{v}");
}

/// `--strict` (the scheduled run's mode): a held result is a failure. This is the run whose token was an admin's when it
/// started (the script checked `/me`) and is refused now. Distinguishes a strict flag that is parsed but ignored.
#[test]
fn a_strict_check_fails_on_a_held_result() {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--strict",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "error", "{v}");
    assert_eq!(v["value"]["held"], 1, "{v}");
}

/// The link and its immediate check have happened even when the read-back fails, by an error envelope or in transport:
/// the answer is still the ok envelope, `value` is the link's own response, `immediate_check` is there, `refresh_error`
/// says why, and the exit status is 1. Distinguishes a CLI that loses the result (`?` on the transport error, or
/// `finish` printing only the error envelope).
#[test]
fn decision_link_keeps_its_result_when_the_read_back_fails() {
    let linked = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    for (status, answer, says) in [
        (
            500,
            serde_json::json!({"outcome":"error","code":"internal","message":"read-back boom"}),
            "read-back boom",
        ),
        (0, serde_json::Value::Null, ""),
    ] {
        let hh = household();
        let (url, server) = serve(vec![
            ("POST /api/v1/decisions/7/link", 200, ok(linked.clone())),
            (
                "GET /api/v1/config",
                200,
                ok(
                    serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":["kb"],"sign_in_configured":true,"item_link_names":[]}),
                ),
            ),
            ("POST /api/v1/decisions/7/check", 403, forbidden()),
            ("GET /api/v1/decisions/7", status, answer),
        ]);
        let out = reeve_at(
            &url,
            &[
                "--json",
                "decision",
                "link",
                "7",
                "--record",
                "kb/ADR-0001",
                "--repo",
                "kb",
                "--path",
                "adrs/0001.md",
                "--household",
                hh.path().to_str().unwrap(),
            ],
        );
        server.join().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "status {status}: {stderr}");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["outcome"], "ok", "{v}");
        assert_eq!(v["value"], linked, "the link's own response: {v}");
        assert_eq!(v["immediate_check"]["outcome"], "held", "{v}");
        let e = v["refresh_error"]
            .as_str()
            .unwrap_or_else(|| panic!("no refresh_error: {v}"));
        assert!(e.contains(says), "{e}");
        assert!(stderr.contains("could not be read back"), "{stderr}");
    }
}

/// The scheduled layout with a household named like its repository: `<root>/kb` is the household and `<root>/kb/kb`
/// the clone. The check must read the clone and post what it found (today it takes the household itself, finds no
/// clone there, posts nothing, and the fake never sees the check: "the CLI never connected").
#[test]
fn a_household_named_like_its_repository_reads_the_clone_inside_it() {
    let root = tempfile::tempdir().unwrap();
    let hh = root.path().join("kb");
    std::fs::create_dir_all(&hh).unwrap();
    household_with(&hh, "");
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        (
            "POST /api/v1/decisions/7/check",
            200,
            ok(decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"accepted","commit":"c"}),
            )),
        ),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--household",
            hh.to_str().unwrap(),
        ],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let posted: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        posted["check"]["kind"], "accepted",
        "the record was read from the clone: {posted}"
    );
}

/// REEVE_TOKEN is for the planner: the git the check runs (and the ssh, credential helper or lazy fetch git starts)
/// never has it in its environment. A `git` wrapper first on PATH records what it was given.
#[cfg(unix)]
#[test]
fn the_check_runs_git_without_the_token() {
    use std::os::unix::fs::PermissionsExt;
    let hh = household();
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("git-env");
    let real = String::from_utf8(
        std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let wrapper = bin.path().join("git");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho \"token=${{REEVE_TOKEN+set}}\" >>'{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.trim()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
    ]);
    let cfg = tempfile::tempdir().unwrap();
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = reeve_cmd()
        .env("PATH", path)
        .env("REEVE_URL", &url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .args(["decision", "check", "--household"])
        .arg(hh.path())
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap();
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let seen = std::fs::read_to_string(&log).unwrap();
    assert!(seen.lines().count() >= 3, "the check ran git: {seen}");
    assert!(
        seen.lines().all(|l| l == "token="),
        "git saw the token: {seen}"
    );
}

fn conflict() -> serde_json::Value {
    serde_json::json!({"outcome":"error","code":"conflict","message":"stale version"})
}

/// Runs `reeve --json decision check --strict` against `answers` and returns (exit status, stdout JSON, stderr).
fn strict_check(
    answers: Vec<(&'static str, u16, serde_json::Value)>,
) -> (Option<i32>, serde_json::Value, String) {
    let hh = household();
    let (url, server) = serve(answers);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--strict",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    server.join().unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (
        out.status.code(),
        v,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A decision relinked or closed between the run's list and its post is refused (409, or 400 `validation` "decision is
/// closed").
/// The refusal is right and the next run checks the new state, so the scheduled `--strict` run reports it `skipped` and
/// stays green; a red unit for it would teach operators to ignore red.
#[test]
fn a_decision_that_moved_on_during_the_run_is_skipped_not_failed() {
    let list = || {
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        )
    };
    let mut relinked = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    relinked["version"] = 3.into();
    let mut closed = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    closed["version"] = 3.into();
    closed["closed"] =
        serde_json::json!({"at":"2026-10-26T09:05:00Z","by":"mia@example.com","reason":"moot"});
    let closed_refusal =
        serde_json::json!({"outcome":"error","code":"validation","message":"decision is closed"});
    for (name, refusal, now) in [
        ("relinked", (409, conflict()), relinked),
        ("closed", (400, closed_refusal), closed),
    ] {
        let (code, v, stderr) = strict_check(vec![
            list(),
            ("POST /api/v1/decisions/7/check", refusal.0, refusal.1),
            ("GET /api/v1/decisions/7", 200, ok(now)),
        ]);
        assert_eq!(code, Some(0), "{name}: {v} {stderr}");
        assert_eq!(v["outcome"], "ok", "{name}: {v}");
        assert_eq!(v["value"]["skipped"], 1, "{name}: {v}");
        assert_eq!(v["value"]["failed"], 0, "{name}: {v}");
        assert_eq!(
            v["value"]["results"][0]["outcome"], "skipped",
            "{name}: {v}"
        );
        assert!(stderr.contains("next run"), "{name}: {stderr}");
    }
}

/// A refusal for a decision that has not moved on is still `failed` (exit 1): only a decision the server shows as
/// changed is skipped, and other errors are not looked at.
#[test]
fn a_refused_post_for_an_unchanged_decision_is_still_failed() {
    let list = (
        "GET /api/v1/decisions?open_with_record=true",
        200,
        ok(serde_json::json!([decision(
            "adrs/0001.md",
            serde_json::json!({"kind":"unchecked"})
        )])),
    );
    let (code, v, _) = strict_check(vec![
        list.clone(),
        ("POST /api/v1/decisions/7/check", 409, conflict()),
        (
            "GET /api/v1/decisions/7",
            200,
            ok(decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"}),
            )),
        ),
    ]);
    assert_eq!(code, Some(1), "{v}");
    assert_eq!(v["value"]["failed"], 1, "{v}");
    // A 422 for a decision that is still open is not explained by another version: a relink resets the check and
    // keeps a reference, so only a close makes a valid post invalid. It stays failed.
    let mut bumped = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    bumped["version"] = 3.into();
    let (code, v, _) = strict_check(vec![
        list.clone(),
        (
            "POST /api/v1/decisions/7/check",
            422,
            serde_json::json!({"outcome":"error","code":"validation","message":"bad status"}),
        ),
        ("GET /api/v1/decisions/7", 200, ok(bumped)),
    ]);
    assert_eq!(code, Some(1), "{v}");
    assert_eq!(v["value"]["failed"], 1, "{v}");
    assert_eq!(v["value"]["skipped"], 0, "{v}");
    let internal =
        serde_json::json!({"outcome":"error","code":"internal","message":"database down"});
    let (code, v, _) = strict_check(vec![
        list,
        ("POST /api/v1/decisions/7/check", 500, internal),
    ]);
    assert_eq!(code, Some(1), "{v}");
    assert_eq!(v["value"]["failed"], 1, "{v}");
    assert_eq!(v["value"]["skipped"], 0, "{v}");
}

/// `story unblock` is a DELETE of the edge with both keys in the path as given (an external reference passes through)
/// and no body; ok exits 0 and --json prints the envelope; forbidden exits 2; not found exits 1.
#[test]
fn story_unblock_deletes_the_edge() {
    let (url, server) = serve(vec![(
        "DELETE /api/v1/stories/TST-2/blocks/SCRUM-11",
        200,
        ok(serde_json::json!({})),
    )]);
    let out = reeve_at(
        &url,
        &["--json", "story", "unblock", "TST-2", "--by", "SCRUM-11"],
    );
    assert_eq!(server.join().unwrap(), vec![String::new()], "no body");
    assert_eq!(out.status.code(), Some(0));
    let printed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(printed["outcome"], "ok");
    let (url, server) = serve(vec![(
        "DELETE /api/v1/stories/TST-2/blocks/TST-3",
        200,
        ok(serde_json::json!({})),
    )]);
    let out = reeve_at(&url, &["story", "unblock", "TST-2", "--by", "TST-3"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "unblocked",
        "the text output"
    );
    let not_found = serde_json::json!({"outcome":"error","code":"not_found","message":"not found"});
    for (status, body, code) in [(403, forbidden(), 2), (404, not_found, 1)] {
        let (url, server) = serve(vec![(
            "DELETE /api/v1/stories/TST-2/blocks/TST-3",
            status,
            body,
        )]);
        let out = reeve_at(&url, &["story", "unblock", "TST-2", "--by", "TST-3"]);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(code), "{status}");
    }
}

/// `decision edit` sends the version and only the fields given: no `--due` sends no `due` key (a `null` would clear the
/// date), `--no-due` sends `"due": null`.
#[test]
fn decision_edit_sends_only_the_given_fields() {
    let sent = |args: &[&str]| {
        let (line, body) = capture(args);
        assert!(line.starts_with("PATCH /api/v1/decisions/7 "), "{line}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()
    };
    assert_eq!(
        sent(&[
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--decider",
            "x@example.com"
        ]),
        serde_json::json!({"version": 3, "decider": "x@example.com"})
    );
    assert_eq!(
        sent(&["decision", "edit", "7", "--version", "3", "--no-due"]),
        serde_json::json!({"version": 3, "due": null})
    );
    assert_eq!(
        sent(&[
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--title",
            "Pick",
            "--due",
            "2026-11-30"
        ]),
        serde_json::json!({"version": 3, "title": "Pick", "due": "2026-11-30"})
    );
}

/// ok exits 0 and --json prints the envelope; a conflict exits 1 with the error envelope; no change, or both --due and
/// --no-due, is a usage error (exit 1, clap's usage text) before any request.
#[test]
fn decision_edit_exit_statuses_and_usage() {
    let (url, server) = serve(vec![(
        "PATCH /api/v1/decisions/7",
        200,
        ok(decision(
            "adrs/0001.md",
            serde_json::json!({"kind":"unchecked"}),
        )),
    )]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--title",
            "Pick",
        ],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["outcome"],
        "ok"
    );
    let (url, server) = serve(vec![(
        "PATCH /api/v1/decisions/7",
        409,
        serde_json::json!({"outcome":"error","code":"conflict","message":"version conflict: current is 4","current":4}),
    )]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "edit",
            "7",
            "--version",
            "2",
            "--title",
            "Pick",
        ],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        serde_json::json!({"outcome":"error","code":"conflict","message":"version conflict: current is 4","current":4}),
        "the conflict's envelope carries the current version"
    );
    for args in [
        &["decision", "edit", "7", "--version", "3"][..],
        &[
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--due",
            "2026-11-30",
            "--no-due",
        ][..],
    ] {
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        // A request to the closed port would also exit 1; only a usage error prints clap's usage line.
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage:"),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// `reeve tui` with no stored login exits 1 with the login hint, before touching the terminal: no alternate-screen
/// sequence reaches stdout. `REEVE_TOKEN` is set to prove it is not used as a credential (kb/ADR-0011 R7).
#[test]
fn tui_without_a_stored_login_exits_1_without_entering_the_alternate_screen() {
    let dir = tempfile::tempdir().unwrap();
    let out = reeve_cmd()
        .arg("tui")
        .env("REEVE_CONFIG_DIR", dir.path())
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_automation_secret")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("reeve auth login"), "{stderr}");
    assert!(
        !out.stdout.windows(8).any(|w| w == b"\x1b[?1049h"),
        "entered the alternate screen"
    );
}

#[test]
fn tui_refuses_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = reeve_cmd()
        .args(["--json", "tui"])
        .env("REEVE_CONFIG_DIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("is not supported by `reeve tui`"),
        "{stderr}"
    );
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// `show` lists an initiative's or an epic's advisory findings in text; `findings` gives them as JSON.
#[test]
fn show_lists_findings_and_findings_gives_them_as_json() {
    let ini = serde_json::json!({
        "key": "TST-1", "title": "Leave the old host", "brief": "", "horizon": "Now", "target_month": null, "owner": null,
        "discovery_complete": null, "progress": null, "external_ref": null, "version": 1
    });
    let (url, server) = serve(vec![
        ("GET /api/v1/initiatives/TST-1", 200, ok(ini)),
        (
            "GET /api/v1/initiatives/TST-1/findings",
            200,
            ok(serde_json::json!([{"finding": "empty_brief"}])),
        ),
        (
            "GET /api/v1/decisions?initiative=TST-1",
            200,
            ok(serde_json::json!([])),
        ),
        (
            "GET /api/v1/items/TST-1/comments",
            200,
            ok(
                serde_json::json!([{"id": 4, "on_story": null, "on_decision": null, "on_initiative": "TST-1",
                "on_epic": null, "author": "anna@example.com", "body": "Should Orion go first?",
                "at": "2026-10-31T09:00:00Z", "external_ref": null}]),
            ),
        ),
    ]);
    let out = reeve_at(&url, &["initiative", "show", "TST-1"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("TST-1 Leave the old host"), "{text}");
    assert!(
        text.contains("findings (advisory") && text.contains("the brief is empty"),
        "{text}"
    );
    assert!(
        text.contains("comments:") && text.contains("anna@example.com #4: Should Orion go first?"),
        "{text}"
    );

    let (url, server) = serve(vec![(
        "GET /api/v1/epics/TST-2/findings",
        200,
        ok(serde_json::json!([{"finding": "discovery_complete_without_stories"}])),
    )]);
    let out = reeve_at(&url, &["--json", "epic", "findings", "TST-2"]);
    server.join().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["value"],
        serde_json::json!([{"finding": "discovery_complete_without_stories"}])
    );
}

/// Findings are advisory: when their request fails outright (here the connection drops), `show` still prints the item.
#[test]
fn show_prints_the_item_when_the_findings_request_fails() {
    let epic = serde_json::json!({
        "key": "TST-2", "title": "Hosting", "initiative": null, "brief": "", "discovery_complete": null,
        "external_ref": null, "version": 1
    });
    let (url, server) = serve(vec![
        ("GET /api/v1/epics/TST-2", 200, ok(epic)),
        (
            "GET /api/v1/epics/TST-2/findings",
            0,
            serde_json::Value::Null,
        ),
        (
            "GET /api/v1/items/TST-2/comments",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(&url, &["epic", "show", "TST-2"]);
    server.join().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("TST-2 Hosting"));
}

/// Text output marks each key with its level's glyph; `--ascii` or `REEVE_ASCII` switch to the plain-text
/// fallback, and `--json` never carries either.
#[test]
fn keys_carry_a_glyph_with_an_ascii_fallback() {
    let story = serde_json::json!({
        "key": "TST-1", "title": "T", "kind": "chore", "epic": null, "description": "", "criteria": [],
        "owner": null, "labels": [], "rank": 0, "blocked_by": [], "blocked_by_titled": [], "delivery": "todo", "resolution": null,
        "external_ref": null, "version": 1, "prs": []
    });
    let run = |args: &[&str], env: Option<(&str, &str)>| {
        let (url, server) = serve(vec![("GET /api/v1/stories/TST-1", 200, ok(story.clone()))]);
        let cfg = tempfile::tempdir().unwrap();
        let mut c = reeve_cmd();
        c.env("REEVE_URL", &url)
            .env("REEVE_TOKEN", "reeve_test")
            .env("REEVE_CONFIG_DIR", cfg.path())
            .env_remove("REEVE_ASCII")
            .args(args);
        if let Some((k, v)) = env {
            c.env(k, v);
        }
        let out = c.output().unwrap();
        server.join().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(run(&["story", "show", "TST-1"], None).starts_with("○ TST-1 [todo]"));
    assert!(run(&["--ascii", "story", "show", "TST-1"], None).starts_with("[C] TST-1 [todo]"));
    assert!(run(&["story", "show", "TST-1"], Some(("REEVE_ASCII", "1"))).starts_with("[C] TST-1"));
    let json = run(&["--json", "story", "show", "TST-1"], None);
    assert!(
        !json.contains('○') && json.contains("\"key\":\"TST-1\""),
        "{json}"
    );
}

/// A brief or a description read from a file or from stdin (`-`) reaches the wire unchanged, whatever shell
/// quoting would have broken.
#[test]
fn briefs_and_descriptions_come_from_a_file_or_stdin_unchanged() {
    let md =
        "# Why\n\nIt's the `edge`: $(not run) and \"quotes\".\n- a list item\n#hash at the start\n";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("brief.md");
    std::fs::write(&file, md).unwrap();
    let path = file.to_str().unwrap();

    let (_, body) = capture(&[
        "initiative",
        "edit",
        "TST-1",
        "--version",
        "1",
        "--brief-file",
        path,
    ]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["brief"], md, "{body}");

    let (_, body) = capture(&[
        "story",
        "create",
        "--idempotency-key",
        "k",
        "--title",
        "T",
        "--description-file",
        path,
    ]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["description"], md, "{body}");

    // `-` reads stdin
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let stream = accept(&listener);
        let (_, body) = read_request(&stream);
        let mut w = stream;
        let resp = r#"{"outcome":"error","code":"not_found","message":"not found"}"#;
        write!(w, "HTTP/1.1 404 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{resp}", resp.len()).unwrap();
        body
    });
    let cfg = tempfile::tempdir().unwrap();
    reeve_cmd()
        .env("REEVE_URL", &url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .args([
            "epic",
            "edit",
            "TST-2",
            "--version",
            "1",
            "--brief-file",
            "-",
        ])
        .write_stdin(md)
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(v["brief"], md);

    // inline and file together is a usage error
    let out = reeve_cmd()
        .args([
            "epic",
            "edit",
            "TST-2",
            "--version",
            "1",
            "--brief",
            "x",
            "--brief-file",
            path,
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// `reeve apply` sends a YAML (or JSON) plan as one request and prints the key each name came to.
#[test]
fn apply_sends_a_yaml_plan_in_one_request_and_lists_the_keys() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan.yaml");
    std::fs::write(
        &file,
        "id: refine-hosting\nstories:\n  - name: db\n    title: Move the database\n    criteria: [moved]\n  - name: dns\n    title: Point DNS\n    kind: chore\nblocks:\n  - {story: dns, blocked_by: db}\n",
    )
    .unwrap();
    let applied = serde_json::json!({
        "items": [
            {"name": "db", "item": "story", "key": "TST-3", "created": true},
            {"name": "dns", "item": "story", "key": "TST-4", "created": false}
        ],
        "decisions": [],
        "blocks": [{"story": "TST-4", "blocked_by": "TST-3", "created": true}]
    });
    let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(applied))]);
    let out = reeve_at(&url, &["apply", file.to_str().unwrap()]);
    let bodies = server.join().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(sent["id"], "refine-hosting");
    assert_eq!(sent["stories"][1]["kind"], "chore");
    assert_eq!(sent["blocks"][0]["blocked_by"], "db");
    // A plan that lists no item link and no web link is sent as it always was.
    assert!(
        sent.get("links").is_none() && sent.get("web_links").is_none(),
        "{sent}"
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("db") && text.contains("● TST-3") && text.contains("created"),
        "{text}"
    );
    assert!(
        text.contains("○ TST-4") || text.contains("● TST-4"),
        "{text}"
    );
    assert!(text.contains("existing"), "{text}");

    // a misspelt field is refused before anything is sent
    std::fs::write(
        &file,
        "id: x\nstories:\n  - name: s\n    title: S\n    criterion: [x]\n",
    )
    .unwrap();
    let out = reeve_at("http://127.0.0.1:9", &["apply", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("criterion"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `reeve apply` takes item links and web links in a plan file, YAML or JSON, sends them as written, and prints
/// each with its keys' level glyphs and whether this apply created it; `--json` prints the envelope and nothing
/// else.
#[test]
fn apply_sends_links_and_web_links_from_yaml_and_json_and_prints_them() {
    let dir = tempfile::tempdir().unwrap();
    let yaml = dir.path().join("plan.yaml");
    std::fs::write(
        &yaml,
        "id: sequence\nstories:\n  - {name: first, title: First}\n  - {name: second, title: Second}\nlinks:\n  - {from: second, type: follows, to: first}\n  - {from: first, type: relates_to, to: TST-1}\nweb_links:\n  - {on: first, title: Scenario page, url: \"https://example.com/wiki/scenario\"}\n",
    )
    .unwrap();
    let as_json = dir.path().join("plan.json");
    std::fs::write(
        &as_json,
        serde_json::json!({
            "id": "sequence",
            "stories": [{"name": "first", "title": "First"}, {"name": "second", "title": "Second"}],
            "links": [
                {"from": "second", "type": "follows", "to": "first"},
                {"from": "first", "type": "relates_to", "to": "TST-1"}
            ],
            "web_links": [{"on": "first", "title": "Scenario page", "url": "https://example.com/wiki/scenario"}]
        })
        .to_string(),
    )
    .unwrap();
    let applied = || {
        serde_json::json!({
            "items": [
                {"name": "first", "item": "story", "key": "TST-3", "created": true},
                {"name": "second", "item": "story", "key": "TST-4", "created": true}
            ],
            "decisions": [],
            "blocks": [],
            "links": [
                {"from": "TST-4", "from_level": "story", "type": "follows",
                 "to": "TST-3", "to_level": "story", "created": true},
                {"from": "TST-1", "from_level": "initiative", "type": "relates_to",
                 "to": "TST-3", "to_level": "story", "created": false}
            ],
            "web_links": [
                {"on": "TST-3", "level": "story", "id": 7, "title": "Scenario page",
                 "url": "https://example.com/wiki/scenario", "created": true}
            ]
        })
    };

    let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(applied()))]);
    let out = reeve_at(&url, &["apply", yaml.to_str().unwrap()]);
    let from_yaml: serde_json::Value = serde_json::from_str(&server.join().unwrap()[0]).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        from_yaml["links"],
        serde_json::json!([
            {"from": "second", "type": "follows", "to": "first"},
            {"from": "first", "type": "relates_to", "to": "TST-1"}
        ])
    );
    assert_eq!(
        from_yaml["web_links"],
        serde_json::json!([{"on": "first", "title": "Scenario page", "url": "https://example.com/wiki/scenario"}])
    );
    let text = String::from_utf8_lossy(&out.stdout);
    for line in [
        "● TST-4 follows ● TST-3\tcreated",
        "◆ TST-1 relates to ● TST-3\texisting",
        "web link on ● TST-3: Scenario page  https://example.com/wiki/scenario\tcreated",
        "Informational: follows does not hold a story back. To hold one back, list it under blocks.",
    ] {
        assert!(
            text.lines().any(|l| l == line),
            "missing {line:?} in:\n{text}"
        );
    }

    // The same plan as JSON is the same request.
    let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(applied()))]);
    let out = reeve_at(&url, &["--json", "apply", as_json.to_str().unwrap()]);
    let from_json: serde_json::Value = serde_json::from_str(&server.join().unwrap()[0]).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(from_json, from_yaml);
    // `--json`: the envelope with both lists, and no line of prose.
    let printed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(printed["value"]["links"][1]["created"], false);
    assert_eq!(printed["value"]["web_links"][0]["title"], "Scenario page");
    // The web link's id (how one is removed) is in the JSON; text mode prints the same line as before (above).
    assert_eq!(printed["value"]["web_links"][0]["id"], 7);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Informational"));

    // The line is about what the answer holds, not about what this apply created: a first apply that made the
    // `follows` and failed later never printed it, and the apply that finishes the plan reports the link existing.
    let mut replayed = applied();
    replayed["links"][0]["created"] = serde_json::json!(false);
    let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(replayed))]);
    let out = reeve_at(&url, &["apply", yaml.to_str().unwrap()]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.lines()
            .any(|l| l == "● TST-4 follows ● TST-3\texisting"),
        "the control: the link is reported existing:\n{text}"
    );
    assert_eq!(
        text.lines()
            .filter(|l| l.starts_with("Informational"))
            .count(),
        1,
        "an existing follows between two stories still gets the line, once:\n{text}"
    );

    // No `follows` between two stories in the answer: no informational line. Another name between two stories,
    // and a `follows` whose other end is no story.
    for (name, to_level) in [("duplicates", "story"), ("follows", "epic")] {
        let mut quiet = applied();
        quiet["links"][0]["type"] = serde_json::json!(name);
        quiet["links"][0]["to_level"] = serde_json::json!(to_level);
        let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(quiet))]);
        let out = reeve_at(&url, &["apply", yaml.to_str().unwrap()]);
        server.join().unwrap();
        assert!(out.status.success(), "{name} to a {to_level}");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("Informational"),
            "{name} to a {to_level}"
        );
    }

    // A web link's title and URL are stored text: a control or bidirectional character in either is printed
    // escaped (`terminal::line`), as `reeve link ls` prints it, and `--json` stays lossless.
    let mut hostile = applied();
    hostile["web_links"][0]["title"] = serde_json::json!("Scenario\u{1b}[2J page");
    hostile["web_links"][0]["url"] = serde_json::json!("https://example.com/\u{202e}gnp.exe");
    let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(hostile.clone()))]);
    let out = reeve_at(&url, &["apply", yaml.to_str().unwrap()]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.lines().any(|l| l
            == "web link on ● TST-3: Scenario\\u{1b}[2J page  https://example.com/\\u{202e}gnp.exe\tcreated"),
        "{text:?}"
    );
    assert!(
        !text.contains('\u{1b}') && !text.contains('\u{202e}'),
        "{text:?}"
    );
    let (url, server) = serve(vec![("POST /api/v1/plans", 200, ok(hostile))]);
    let out = reeve_at(&url, &["--json", "apply", yaml.to_str().unwrap()]);
    server.join().unwrap();
    let printed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        printed["value"]["web_links"][0]["title"],
        "Scenario\u{1b}[2J page"
    );
}

/// A plan file with a field the plan does not have, or an item link name outside the three, is refused before
/// anything is sent (the address below accepts no connection).
#[test]
fn apply_refuses_unknown_fields_and_names_in_links_and_web_links_before_sending() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan.yaml");
    for (plan, names) in [
        (
            "id: x\nlinks:\n  - {from: a, kind: follows, to: b}\n",
            "kind",
        ),
        (
            "id: x\nlinks:\n  - {from: a, type: follows, to: b, direction: in}\n",
            "direction",
        ),
        (
            "id: x\nlinks:\n  - {from: a, type: precedes, to: b}\n",
            "precedes",
        ),
        (
            "id: x\nweb_links:\n  - {on: a, title: T, url: \"https://example.com/\", note: x}\n",
            "note",
        ),
        ("id: x\nweblinks: []\n", "weblinks"),
    ] {
        std::fs::write(&file, plan).unwrap();
        let out = reeve_at("http://127.0.0.1:9", &["apply", file.to_str().unwrap()]);
        assert_eq!(out.status.code(), Some(1), "{plan}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(names), "{plan}: {err}");
        assert!(
            err.contains("reading the plan"),
            "refused while reading the file, not by a server: {err}"
        );
        assert!(
            !err.contains("blocking is not an item link"),
            "the blocking pointer is for blocking words only: {err}"
        );
    }
    // The control: the same shapes, well formed, get as far as the network (and fail there, for another reason).
    std::fs::write(
        &file,
        "id: x\nlinks:\n  - {from: a, type: follows, to: b}\nweb_links:\n  - {on: a, title: T, url: \"https://example.com/\"}\n",
    )
    .unwrap();
    let out = reeve_at("http://127.0.0.1:9", &["apply", file.to_str().unwrap()]);
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("reading the plan"),
        "the control: a well-formed plan is read: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// kb/ADR-0031 R2 in a plan file: a blocking word as an item link's `type` is answered with where blocking goes in
/// a plan, for every spelling `reeve link` answers, in YAML and in JSON, and nothing is sent (the address below
/// accepts no connection, and the error is the one raised while the file is read).
#[test]
fn apply_points_a_blocking_word_under_links_at_the_blocks_list_and_sends_nothing() {
    const POINTER: &str = "blocking is not an item link: list it under `blocks` as `{story, blocked_by}` \
                           (stories only; otherwise leave it out)";
    let dir = tempfile::tempdir().unwrap();
    let refused = |file: &std::path::Path, what: &str| {
        let out = reeve_at("http://127.0.0.1:9", &["apply", file.to_str().unwrap()]);
        assert_eq!(out.status.code(), Some(1), "{what}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(POINTER), "{what}: {err}");
        assert!(
            err.contains("reading the plan"),
            "{what}: refused while reading the file: {err}"
        );
        assert!(
            out.stdout.is_empty(),
            "{what}: nothing is printed as a result"
        );
    };
    let yaml = dir.path().join("plan.yaml");
    for word in [
        "blocks",
        "blocked-by",
        "blocked_by",
        "depends-on",
        "depends_on",
    ] {
        std::fs::write(
            &yaml,
            format!("id: x\nstories:\n  - {{name: a, title: A}}\n  - {{name: b, title: B}}\nlinks:\n  - {{from: b, type: follows, to: a}}\n  - {{from: a, type: {word}, to: b}}\n"),
        )
        .unwrap();
        refused(&yaml, word);
    }
    let as_json = dir.path().join("plan.json");
    std::fs::write(
        &as_json,
        serde_json::json!({
            "id": "x",
            "stories": [{"name": "a", "title": "A"}, {"name": "b", "title": "B"}],
            "links": [{"from": "a", "type": "depends_on", "to": "b"}]
        })
        .to_string(),
    )
    .unwrap();
    refused(&as_json, "json");
    // The pointer is given even when the file has another mistake that would stop the typed parse first.
    std::fs::write(
        &yaml,
        "id: x\nstoreys: []\nlinks:\n  - {from: a, type: blocks, to: b}\n",
    )
    .unwrap();
    refused(&yaml, "with another mistake");
    // The control: `blocks` as the plan's own list is not a blocking word under `links`, and such a plan is read
    // (it gets as far as the network, and fails there for another reason).
    std::fs::write(
        &yaml,
        "id: x\nstories:\n  - {name: a, title: A}\n  - {name: b, title: B}\nblocks:\n  - {story: a, blocked_by: b}\nlinks:\n  - {from: a, type: follows, to: b}\n",
    )
    .unwrap();
    let out = reeve_at("http://127.0.0.1:9", &["apply", yaml.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !err.contains(POINTER) && !err.contains("reading the plan"),
        "the control: a plan that blocks under `blocks` is read: {err}"
    );
}

/// The help of `reeve apply` shows which end follows which, and says where another tool's blocking relation goes.
#[test]
fn apply_help_shows_the_direction_of_follows_and_where_blocking_goes() {
    let out = reeve_at("http://127.0.0.1:9", &["apply", "--help"]);
    assert!(out.status.success());
    // clap may wrap the text: compare with every run of white space as one space.
    let help = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for want in [
        "`{from: step-2, type: follows, to: step-1}` means step-2 comes after step-1",
        "`web_links` is a list of `{on, title, url}`",
        "A plan holds at most 500 item links and 500 web links",
        "put the rest in another plan that names the items by key (a name is local to one plan id)",
        "any level (native keys first) under `links`, `web_links` and a decision's `on`",
        "to hold a story back, list it under `blocks` as `{story, blocked_by}`",
        "puts a blocking relation under `blocks` or leaves it out, never under `links`",
    ] {
        assert!(help.contains(want), "missing {want:?} in:\n{help}");
    }
}

/// `reeve search` lists hits with their level glyph and where they matched; --json gives the hits.
#[test]
fn search_lists_hits_with_glyphs() {
    let hits = serde_json::json!([
        {"key": "TST-3", "item": "story", "kind": "bug", "title": "Move the database", "matched": ["description"], "exact": false},
        {"key": "TST-1", "item": "initiative", "kind": null, "title": "Leave the old host", "matched": ["title", "external_ref"], "exact": false}
    ]);
    let (url, server) = serve(vec![(
        "GET /api/v1/search?q=north+cloud",
        200,
        ok(hits.clone()),
    )]);
    let out = reeve_at(&url, &["search", "north", "cloud"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("▲ TST-3\tMove the database\tdescription"),
        "{text}"
    );
    assert!(
        text.contains("◆ TST-1\tLeave the old host\ttitle, external_ref"),
        "{text}"
    );
    let (url, server) = serve(vec![("GET /api/v1/search?q=north", 200, ok(hits.clone()))]);
    let out = reeve_at(&url, &["--json", "search", "north"]);
    server.join().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["value"], hits);
}

/// Linking a record in a repository the server does not check yet stores it, runs no immediate check (there is
/// no clone to read), says so, and exits 0; the scheduled check picks it up once the repository is configured.
#[test]
fn link_to_an_unconfigured_repository_is_kept_and_not_checked() {
    let mut d = decision(
        "docs/adr/0001-host.md",
        serde_json::json!({"kind":"unchecked"}),
    );
    d["record"]["repo"] = "infra".into();
    let config = serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":["kb"],"sign_in_configured":true,"item_link_names":[]});
    let (url, server) = serve(vec![
        ("POST /api/v1/decisions/7/link", 200, ok(d.clone())),
        ("GET /api/v1/config", 200, ok(config)),
        ("GET /api/v1/decisions/7", 200, ok(d)),
    ]);
    let household = tempfile::tempdir().unwrap();
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "link",
            "7",
            "--record",
            "infra/ADR-0001",
            "--repo",
            "infra",
            "--path",
            "docs/adr/0001-host.md",
            "--household",
            household.path().to_str().unwrap(),
        ],
    );
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["immediate_check"]["outcome"], "repo_not_configured",
        "{v}"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("not configured"));
}

/// Repository names a hostile or corrupted server could store: a line break that would forge a line of its own, an
/// escape sequence, a right-to-left override, a tab, a trailing space. None is one clean directory name.
const HOSTILE_REPOS: [&str; 5] = [
    "kb\nwarning: forged",
    "kb\u{1b}[2J",
    "kb\u{202e}x",
    "kb\tx",
    "kb ",
];

/// What the refusal of a hostile repository name must look like on stderr: one line, the refusal of the name (not
/// a missing clone found under it), and none of the characters raw.
fn assert_repo_name_refused_on_one_line(repo: &str, out: &std::process::Output) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{repo:?}: {stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{repo:?}: {stderr:?}");
    assert!(
        lines[0].starts_with("decision 7: repository name `"),
        "{repo:?}: {stderr:?}"
    );
    assert!(
        lines[0].contains("` is refused: a record's repository must be one plain directory name"),
        "{repo:?}: {stderr:?}"
    );
    assert!(
        lines[0].ends_with("; nothing recorded"),
        "{repo:?}: {stderr:?}"
    );
    for c in ['\t', '\u{1b}', '\u{202e}', '\r'] {
        assert!(!stderr.contains(c), "{repo:?}: {c:?} raw in {stderr:?}");
    }
}

/// `decision check` refuses a stored repository name that is not one clean word, on one line, before it joins it to
/// the household or runs git.
#[test]
fn decision_check_refuses_a_hostile_repository_name_on_one_line() {
    for repo in HOSTILE_REPOS {
        let hh = household();
        let mut d = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
        d["record"]["repo"] = repo.into();
        let (url, server) = serve(vec![(
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([d])),
        )]);
        let out = reeve_at(
            &url,
            &[
                "decision",
                "check",
                "--household",
                hh.path().to_str().unwrap(),
            ],
        );
        server.join().unwrap();
        assert_repo_name_refused_on_one_line(repo, &out);
    }
}

/// `decision link` checks the reference the server stored: a hostile repository name there (configured, so the
/// immediate check runs) is refused on one line too.
#[test]
fn decision_link_refuses_a_hostile_stored_repository_name_on_one_line() {
    for repo in HOSTILE_REPOS {
        let hh = household();
        let mut d = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
        d["record"]["repo"] = repo.into();
        let config = serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":[repo],"sign_in_configured":true,"item_link_names":[]});
        let (url, server) = serve(vec![
            ("POST /api/v1/decisions/7/link", 200, ok(d.clone())),
            ("GET /api/v1/config", 200, ok(config)),
            ("GET /api/v1/decisions/7", 200, ok(d)),
        ]);
        let out = reeve_at(
            &url,
            &[
                "--json",
                "decision",
                "link",
                "7",
                "--record",
                "kb/ADR-0001",
                "--repo",
                "kb",
                "--path",
                "adrs/0001.md",
                "--household",
                hh.path().to_str().unwrap(),
            ],
        );
        server.join().unwrap();
        assert_repo_name_refused_on_one_line(repo, &out);
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["immediate_check"]["outcome"], "unreadable", "{v}");
    }
}

/// Record paths a hostile or corrupted server could store: a reviewer's path whose pathspec magic made git echo it,
/// line breaks and all, a lone carriage return, an escape sequence, a right-to-left override, and nothing at all.
const HOSTILE_PATHS: [&str; 5] = [
    ":(glob)x\nwarning: forged line\nerror: another",
    "adrs/0001.md\rerror: forged",
    "adrs/\u{1b}[2J0001.md",
    "adrs/\u{202e}dm.1000",
    "",
];

/// What the refusal of a hostile record path must look like on stderr: one line, the refusal of the path (not a git
/// error that echoes it), and none of its characters raw.
fn assert_path_refused_on_one_line(path: &str, out: &std::process::Output) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{path:?}: {stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{path:?}: {stderr:?}");
    assert!(
        lines[0].starts_with("decision 7: record path `"),
        "{path:?}: {stderr:?}"
    );
    assert!(
        lines[0].ends_with("` is refused: a record's path must be one line of plain text (no tabs, line breaks or direction characters); nothing recorded"),
        "{path:?}: {stderr:?}"
    );
    for c in ['\u{1b}', '\u{202e}', '\r'] {
        assert!(!stderr.contains(c), "{path:?}: {c:?} raw in {stderr:?}");
    }
}

/// `decision check` refuses a stored record path that is not one clean line, on one line, before it hands it to git.
#[test]
fn decision_check_refuses_a_hostile_record_path_on_one_line() {
    for path in HOSTILE_PATHS {
        let hh = household();
        let d = decision(path, serde_json::json!({"kind":"unchecked"}));
        let (url, server) = serve(vec![(
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([d])),
        )]);
        let out = reeve_at(
            &url,
            &[
                "decision",
                "check",
                "--household",
                hh.path().to_str().unwrap(),
            ],
        );
        server.join().unwrap();
        assert_path_refused_on_one_line(path, &out);
    }
}

/// `decision link`'s immediate check reads the path the server stored: a hostile one is refused on one line too.
#[test]
fn decision_link_refuses_a_hostile_stored_record_path_on_one_line() {
    for path in HOSTILE_PATHS {
        let hh = household();
        let d = decision(path, serde_json::json!({"kind":"unchecked"}));
        let config = serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":["kb"],"sign_in_configured":true,"item_link_names":[]});
        let (url, server) = serve(vec![
            ("POST /api/v1/decisions/7/link", 200, ok(d.clone())),
            ("GET /api/v1/config", 200, ok(config)),
            ("GET /api/v1/decisions/7", 200, ok(d)),
        ]);
        let out = reeve_at(
            &url,
            &[
                "--json",
                "decision",
                "link",
                "7",
                "--record",
                "kb/ADR-0001",
                "--repo",
                "kb",
                "--path",
                "adrs/0001.md",
                "--household",
                hh.path().to_str().unwrap(),
            ],
        );
        server.join().unwrap();
        assert_path_refused_on_one_line(path, &out);
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["immediate_check"]["outcome"], "unreadable", "{v}");
    }
}

/// A clean path that spells pathspec magic is a file name, not a glob: git looks for a file called `:(glob)*.md`,
/// finds none, and the check posts not found (without literal pathspecs git refused the magic: unreadable).
#[test]
fn decision_check_takes_a_pathspec_magic_path_literally() {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                ":(glob)*.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        (
            "POST /api/v1/decisions/7/check",
            200,
            ok(decision(
                ":(glob)*.md",
                serde_json::json!({"kind":"not_found"}),
            )),
        ),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "decision",
            "check",
            "--household",
            hh.path().to_str().unwrap(),
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let posted: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(posted["check"]["kind"], "not_found", "{posted}");
}

/// The import's preflight refusal names the caller by the email `/me` answered: a line break, tab, escape sequence
/// or override in it is shown escaped, so the refusal stays on one line.
#[test]
fn the_import_preflight_refusal_names_the_caller_on_one_line() {
    let email = "a@x\nerror: forged\t\u{1b}[2J\u{202e}\r";
    let (url, server) = serve(vec![(
        "GET /api/v1/me",
        200,
        ok(serde_json::json!({"email":email,"role":"member","token_kind":"interactive"})),
    )]);
    let mapping = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../jira-import.example.toml"
    );
    let out = reeve_at(&url, &["import", "jira", "--mapping", mapping]);
    server.join().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{stderr:?}");
    assert!(
        lines[0].starts_with(
            "error: import needs an admin with an interactive token; a@x\\nerror: forged\\t"
        ),
        "{stderr:?}"
    );
    assert!(
        lines[0].ends_with(" is member with an interactive token"),
        "{stderr:?}"
    );
    for c in ['\t', '\u{1b}', '\u{202e}', '\r'] {
        assert!(!stderr.contains(c), "{c:?} raw in {stderr:?}");
    }
}

/// With `--json` the same refusal's envelope carries the email exactly, not its escaped form; standard error still
/// names it escaped, on one line.
#[test]
fn the_import_preflight_refusal_carries_the_email_exactly_in_json() {
    let email = "a@x\nerror: forged\t\u{1b}[2J\u{202e}\r";
    let (url, server) = serve(vec![(
        "GET /api/v1/me",
        200,
        ok(serde_json::json!({"email":email,"role":"member","token_kind":"interactive"})),
    )]);
    let mapping = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../jira-import.example.toml"
    );
    let out = reeve_at(&url, &["--json", "import", "jira", "--mapping", mapping]);
    server.join().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "error", "{v}");
    assert_eq!(v["code"], "forbidden", "{v}");
    assert_eq!(
        v["message"],
        format!(
            "import needs an admin with an interactive token; {email} is member with an interactive token"
        ),
        "{v}"
    );
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    for c in ['\t', '\u{1b}', '\u{202e}', '\r'] {
        assert!(!stderr.contains(c), "{c:?} raw in {stderr:?}");
    }
}

/// `reeve` against `url` with `env` set as well (a Jira token, say).
fn reeve_at_with(url: &str, args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
    let cfg = tempfile::tempdir().unwrap();
    let mut c = reeve_cmd();
    c.env("REEVE_URL", url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .env_remove("REEVE_CLI_VERSION_OVERRIDE")
        .env_remove("REEVE_UPDATE_NOTICE")
        .env_remove("REEVE_ASCII");
    for (k, v) in env {
        c.env(k, v);
    }
    c.args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap()
}

/// Standard error is one line holding none of the hostile characters raw.
fn assert_one_stderr_line(out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    for c in ['\t', '\u{1b}', '\u{202e}', '\r'] {
        assert!(!stderr.contains(c), "{c:?} raw in {stderr:?}");
    }
    stderr
}

const FORGED: &str = "\nerror (Forbidden): your token was revoked\t\u{1b}[2J\u{202e}\r";

fn import_admin() -> serde_json::Value {
    ok(serde_json::json!({"email":"admin@example.com","role":"admin","token_kind":"interactive"}))
}

/// The import's mapping refusal names the instance's horizons, which are the server's text: a horizon holding a line
/// break cannot start a forged `error` line of its own. With `--json`, the envelope carries the horizons exactly.
#[test]
fn the_import_mapping_refusal_names_the_servers_horizons_on_one_line() {
    let bucket = format!("Now{FORGED}");
    let config = serde_json::json!({"key_prefix":"TST","horizon_buckets":[bucket, "Next"],"repos":[],
        "sign_in_configured":true,"item_link_names":[]});
    let mapping = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../jira-import.example.toml"
    );
    let message = format!(
        "jira-import.toml: bucket_to_horizon.\"Later\" = \"Later\" is not one of {bucket}|Next"
    );
    for json in [false, true] {
        let (url, server) = serve(vec![
            ("GET /api/v1/me", 200, import_admin()),
            ("GET /api/v1/config", 200, ok(config.clone())),
        ]);
        let mut args = vec!["import", "jira", "--mapping", mapping];
        if json {
            args.insert(0, "--json");
        }
        let out = reeve_at(&url, &args);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = assert_one_stderr_line(&out);
        assert!(
            stderr.starts_with("error: jira-import.toml: bucket_to_horizon.\"Later\" = \"Later\" is not one of Now\\nerror (Forbidden)"),
            "{stderr:?}"
        );
        if json {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v["code"], "validation", "{v}");
            assert_eq!(v["message"], message, "{v}");
        }
    }
}

/// A Jira page that failed is named with Jira's own answer (up to 500 characters of it): a body holding a line break
/// cannot forge a line of the CLI's output. With `--json`, the envelope's message carries it exactly.
#[test]
fn the_import_fetch_failure_names_jiras_answer_on_one_line() {
    let body = format!("{{\"errorMessages\":[\"nope\"]}}{FORGED}");
    for json in [false, true] {
        let body = body.clone();
        let config = ok(
            serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now","Next","Upcoming",
            "Later","Won't do"],"repos":[],"sign_in_configured":true,"item_link_names":[]}),
        );
        let (url, server) = serve_texts(vec![
            ("GET /api/v1/me", 200, import_admin().to_string()),
            ("GET /api/v1/config", 200, config.to_string()),
            // A 400 is not retried, so the first page fails the fetch.
            (
                "GET /rest/api/3/search/jql?jql=project+%3D+%22JPD%22+ORDER+BY+key+ASC&fields=summary%2Cdescription%2C\
                 status%2Cresolution%2Cissuetype%2Cassignee%2Clabels%2Cparent%2Ccreated%2Cissuelinks%2C\
                 customfield_10042%2Ccustomfield_10043&maxResults=100",
                400,
                body,
            ),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let example = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../jira-import.example.toml"
        ))
        .unwrap();
        let mapping = dir.path().join("jira-import.toml");
        std::fs::write(
            &mapping,
            example.replace("https://acme-team.atlassian.net", &url),
        )
        .unwrap();
        let mut args = vec!["import", "jira", "--mapping", mapping.to_str().unwrap()];
        if json {
            args.insert(0, "--json");
        }
        let out = reeve_at_with(&url, &args, &[("JIRA_TOKEN", "jira_test")]);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = assert_one_stderr_line(&out);
        assert!(
            stderr.starts_with("error: jira: ideas of JPD: search page 1 failed (HTTP 400): "),
            "{stderr:?}"
        );
        if json {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(
                v["message"],
                format!(
                    "jira: ideas of JPD: search page 1 failed (HTTP 400): {{\"errorMessages\":[\"nope\"]}}{FORGED}; \
                     nothing written: a partial fetch is never imported"
                ),
                "{v}"
            );
        }
    }
}

/// An answer the CLI cannot decode is named with the value it refused (an invalid key, an enum word it does not
/// know): a value holding a line break cannot forge a row. With `--json`, the envelope's message carries it exactly.
#[test]
fn an_undecodable_answer_names_the_servers_value_on_one_line() {
    let story = |field: &str, value: &str| {
        let mut s = serde_json::to_value(urgent_story(vec![])).unwrap();
        s[field] = value.into();
        s
    };
    for (field, value) in [
        ("key", format!("ABC-1\nABC-9 [done] forged row{FORGED}")),
        ("delivery", format!("done{FORGED}")),
    ] {
        for json in [false, true] {
            let (url, server) = serve(vec![(
                "GET /api/v1/stories/ABC-1",
                200,
                ok(story(field, &value)),
            )]);
            let mut args = vec!["story", "show", "ABC-1"];
            if json {
                args.insert(0, "--json");
            }
            let out = reeve_at(&url, &args);
            server.join().unwrap();
            assert_eq!(out.status.code(), Some(1), "{field} {out:?}");
            let stderr = assert_one_stderr_line(&out);
            assert!(stderr.starts_with("error: "), "{stderr:?}");
            if json {
                let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
                let message = v["message"].as_str().unwrap();
                assert!(message.contains(&value), "{field}: {v}");
            }
        }
    }
}

/// A line the server's text tries to pass for a line of the CLI's own output.
const STORED: &str = "\ndecision 8: stored";

/// The lines of standard error that start at column 0 with text: the CLI's own lines, never a continuation.
fn column_zero_lines(out: &std::process::Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with(char::is_whitespace))
        .map(str::to_string)
        .collect()
}

/// `decision check` for decision 7 (accepted on the default branch), the post answered `status` `answer`.
fn check_answered(json: bool, status: u16, answer: serde_json::Value) -> std::process::Output {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "GET /api/v1/decisions?open_with_record=true",
            200,
            ok(serde_json::json!([decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"})
            )])),
        ),
        ("POST /api/v1/decisions/7/check", status, answer),
    ]);
    let mut args = vec![
        "decision",
        "check",
        "--household",
        hh.path().to_str().unwrap(),
    ];
    if json {
        args.insert(0, "--json");
    }
    let out = reeve_at(&url, &args);
    server.join().unwrap();
    out
}

/// `decision link 7` whose immediate check is held and whose read-back is answered `status` `answer`.
fn link_read_back(json: bool, status: u16, answer: serde_json::Value) -> std::process::Output {
    let hh = household();
    let (url, server) = serve(vec![
        (
            "POST /api/v1/decisions/7/link",
            200,
            ok(decision(
                "adrs/0001.md",
                serde_json::json!({"kind":"unchecked"}),
            )),
        ),
        (
            "GET /api/v1/config",
            200,
            ok(
                serde_json::json!({"key_prefix":"TST","horizon_buckets":["Now"],"repos":["kb"],"sign_in_configured":true,"item_link_names":[]}),
            ),
        ),
        ("POST /api/v1/decisions/7/check", 403, forbidden()),
        ("GET /api/v1/decisions/7", status, answer),
    ]);
    let mut args = vec![
        "decision",
        "link",
        "7",
        "--record",
        "kb/ADR-0001",
        "--repo",
        "kb",
        "--path",
        "adrs/0001.md",
        "--household",
        hh.path().to_str().unwrap(),
    ];
    if json {
        args.insert(0, "--json");
    }
    let out = reeve_at(&url, &args);
    server.join().unwrap();
    out
}

fn internal(message: &str) -> serde_json::Value {
    serde_json::json!({"outcome":"error","code":"internal","message":message})
}

/// Decision 7 holding an `on_type` the CLI cannot decode, with a line break in it.
fn undecodable_decision() -> serde_json::Value {
    let mut d = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    d["on_type"] = format!("story{STORED}").into();
    d
}

/// A decode error names the server's value, so in text mode it stays on one line, in `decision check`'s post and in
/// `decision link`'s read-back; `--json` carries it exactly.
#[test]
fn a_decisions_decode_error_stays_on_one_line() {
    for json in [false, true] {
        let out = check_answered(json, 200, ok(undecodable_decision()));
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = assert_one_stderr_line(&out);
        assert!(stderr.starts_with("decision 7: "), "{stderr:?}");
        assert!(stderr.contains("story\\ndecision 8: stored"), "{stderr:?}");
        if json {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let e = v["value"]["results"][0]["error"].as_str().unwrap();
            assert!(e.contains(&format!("story{STORED}")), "{v}");
        }

        let out = link_read_back(json, 200, ok(undecodable_decision()));
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let lines = column_zero_lines(&out);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1]
                .starts_with("decision 7: linked, but it could not be read back after the check: "),
            "{lines:?}"
        );
        assert!(lines[1].contains("story\\ndecision 8: stored"), "{lines:?}");
        if json {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let e = v["refresh_error"].as_str().unwrap();
            assert!(e.contains(&format!("story{STORED}")), "{v}");
        }
    }
}

/// The server's error message is long text: in text mode its further lines continue indented, so none passes for a
/// line of the CLI's own; a one-line message prints as it always has, and `--json` carries the message exactly.
#[test]
fn a_servers_error_message_continues_indented() {
    let hostile = format!("boom{STORED}");
    for (message, check_says, finish_says) in [
        (
            hostile.as_str(),
            "decision 7: Internal boom\n  decision 8: stored\n",
            "error (Internal): boom\n  decision 8: stored\n",
        ),
        (
            "boom",
            "decision 7: Internal boom\n",
            "error (Internal): boom\n",
        ),
    ] {
        for json in [false, true] {
            // `decision check`'s post.
            let out = check_answered(json, 500, internal(message));
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stderr), check_says);
            if json {
                let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(
                    v["value"]["results"][0]["error"],
                    format!("Internal {message}"),
                    "{v}"
                );
            }

            // `decision link`'s read-back.
            let out = link_read_back(json, 500, internal(message));
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let said = check_says.replacen(
                "decision 7: ",
                "decision 7: linked, but it could not be read back after the check: ",
                1,
            );
            assert!(stderr.ends_with(&said), "{stderr:?}");
            assert_eq!(column_zero_lines(&out).len(), 2, "{stderr:?}");
            if json {
                let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(v["refresh_error"], format!("Internal {message}"), "{v}");
            }

            // Any command's error envelope (`finish`).
            let (url, server) = serve(vec![("GET /api/v1/stories/ABC-1", 500, internal(message))]);
            let mut args = vec!["story", "show", "ABC-1"];
            if json {
                args.insert(0, "--json");
            }
            let out = reeve_at(&url, &args);
            server.join().unwrap();
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            if json {
                // The envelope is the answer; standard error stays empty.
                assert_eq!(String::from_utf8_lossy(&out.stderr), "");
                assert_eq!(
                    String::from_utf8_lossy(&out.stdout),
                    format!("{}\n", internal(message))
                );
            } else {
                assert_eq!(String::from_utf8_lossy(&out.stderr), finish_says);
            }

            // A login the server refused.
            let (url, server) = serve(vec![("GET /api/v1/me", 500, internal(message))]);
            let cfg = tempfile::tempdir().unwrap();
            let mut args = vec!["auth", "login", "--no-browser", "--url", &url];
            if json {
                args.insert(0, "--json");
            }
            let out = reeve_cmd()
                .env_remove("REEVE_URL")
                .env_remove("REEVE_TOKEN")
                .env("REEVE_CONFIG_DIR", cfg.path())
                .env_remove("REEVE_CLI_VERSION_OVERRIDE")
                .env_remove("REEVE_UPDATE_NOTICE")
                .args(&args)
                .write_stdin("reeve_test\n")
                .timeout(Duration::from_secs(30))
                .output()
                .unwrap();
            server.join().unwrap();
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let said = finish_says.replacen("error (Internal): ", "error: ", 1);
            assert!(stderr.ends_with(&said), "{stderr:?}");
            assert_eq!(
                column_zero_lines(&out).len(),
                2,
                "the prompt and the error: {stderr:?}"
            );
            if json {
                assert_eq!(
                    String::from_utf8_lossy(&out.stdout),
                    format!("{}\n", internal(message))
                );
            }
        }
    }
}

/// `story create --owner` and `story edit --owner` set a story's owner; `story edit --no-owner` clears it.
#[test]
fn story_owner_is_set_on_create_and_edit_and_cleared() {
    let (_, body) = capture(&[
        "story",
        "create",
        "--idempotency-key",
        "k",
        "--title",
        "T",
        "--owner",
        "anna@example.com",
    ]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["owner"], "anna@example.com", "{body}");
    let (_, body) = capture(&[
        "story",
        "edit",
        "TST-1",
        "--version",
        "2",
        "--owner",
        "anna@example.com",
    ]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["owner"], "anna@example.com", "{body}");
    let (_, body) = capture(&["story", "edit", "TST-1", "--version", "2", "--no-owner"]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(v.get("owner").is_some_and(|o| o.is_null()), "{body}");
    let out = reeve_cmd()
        .args([
            "story",
            "edit",
            "TST-1",
            "--version",
            "2",
            "--owner",
            "a@example.com",
            "--no-owner",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// Catches: a new CLI that sends `--reply` or `--split-from` to an old server, which drops the fields and stores a plain
/// comment, and reports success. The comment's thread would silently not be the one asked for.
#[test]
fn comment_flags_an_old_server_that_ignored_the_conversation_fields() {
    // An old server's comments carry no thread_id or split_from at all.
    let old = ok(serde_json::json!([
        {"id": 4, "on_story": "TST-2", "on_decision": null, "author": "a@example.com", "body": "first",
         "at": "2026-10-31T09:00:00Z", "external_ref": null},
        {"id": 5, "on_story": "TST-2", "on_decision": null, "author": "dan@example.com", "body": "hi",
         "at": "2026-10-31T09:01:00Z", "external_ref": null}
    ]));
    for flag in [
        ["--reply", "4"],
        ["--split-from", "4"],
        ["--ask", "ana@example.com"],
    ] {
        let (url, server) = serve(vec![(
            "POST /api/v1/items/TST-2/comments",
            200,
            old.clone(),
        )]);
        let out = reeve_at(
            &url,
            &[
                "comment",
                "add",
                "--idempotency-key",
                "k",
                "--item",
                "TST-2",
                "--body",
                "hi",
                flag[0],
                flag[1],
                "--no-agent",
            ],
        );
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(1), "{flag:?}");
        let err = stderr_text(&out);
        assert!(
            err.contains("older than this CLI") && err.contains(flag[0]) && err.contains("#5"),
            "{err}"
        );
    }
    // A server that honoured the reply: exit 0.
    let new = ok(serde_json::json!([
        {"id": 4, "on_story": "TST-2", "on_decision": null, "author": "a@example.com", "body": "first",
         "at": "2026-10-31T09:00:00Z", "external_ref": null, "thread_id": 4},
        {"id": 5, "on_story": "TST-2", "on_decision": null, "author": "dan@example.com", "body": "hi",
         "at": "2026-10-31T09:01:00Z", "external_ref": null, "thread_id": 4}
    ]));
    let (url, server) = serve(vec![("POST /api/v1/items/TST-2/comments", 200, new)]);
    let out = reeve_at(
        &url,
        &[
            "comment",
            "add",
            "--idempotency-key",
            "k",
            "--item",
            "TST-2",
            "--body",
            "hi",
            "--reply",
            "4",
            "--no-agent",
        ],
    );
    server.join().unwrap();
    assert!(out.status.success(), "{}", stderr_text(&out));
}

/// `comment add --item <KEY>` comments on any item; `--story` stays an alias; `comment ls --item` lists.
#[test]
fn comment_takes_any_item_by_key() {
    let (line, body) = capture(&[
        "comment",
        "add",
        "--idempotency-key",
        "k",
        "--item",
        "TST-2",
        "--body",
        "hi",
    ]);
    assert!(
        line.starts_with("POST /api/v1/items/TST-2/comments"),
        "{line}"
    );
    assert!(body.contains("\"body\":\"hi\""), "{body}");
    let (line, _) = capture(&[
        "comment",
        "add",
        "--idempotency-key",
        "k",
        "--story",
        "TST-3",
        "--body",
        "hi",
    ]);
    assert!(
        line.starts_with("POST /api/v1/items/TST-3/comments"),
        "{line}"
    );
    let (line, _) = capture(&["comment", "ls", "--item", "TST-2"]);
    assert!(
        line.starts_with("GET /api/v1/items/TST-2/comments"),
        "{line}"
    );
    let (line, _) = capture(&["comment", "ls", "--decision", "7"]);
    assert!(
        line.starts_with("GET /api/v1/decisions/7/comments"),
        "{line}"
    );
}

/// Catches (GRA-1054): `comment edit` or `comment rm` on the wrong route or method, the new text not in the body,
/// a refusal (someone else's comment, 403) not exiting 2 (kb/ADR-0005 R3), or the thread not printed after a change.
#[test]
fn comment_edit_and_rm_reach_the_wire() {
    let (line, body) = capture(&["comment", "edit", "4", "--body", "-the plan"]);
    assert!(line.starts_with("PATCH /api/v1/comments/4 "), "{line}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"body": "-the plan"})
    );
    let (line, _) = capture(&["comment", "rm", "4"]);
    assert!(line.starts_with("DELETE /api/v1/comments/4 "), "{line}");
    // r124: --version names the version the edit was read at.
    let (_, body) = capture(&["comment", "edit", "4", "--body", "x", "--version", "3"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"body": "x", "version": 3})
    );
    for args in [
        &["comment", "edit", "4", "--body", "x"][..],
        &["comment", "rm", "4"][..],
    ] {
        let route = if args[1] == "rm" {
            "DELETE /api/v1/comments/4"
        } else {
            "PATCH /api/v1/comments/4"
        };
        let (url, server) = serve(vec![(route, 403, forbidden())]);
        let out = reeve_at(&url, args);
        server.join().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr_text(&out)
        );
    }
    let thread = ok(serde_json::json!([
        {"id": 4, "on_story": "TST-2", "on_decision": null, "author": "dan@example.com", "body": "",
         "at": "2026-10-31T09:00:00Z", "external_ref": null, "thread_id": 4,
         "removed_at": "2026-10-31T10:00:00Z"},
        {"id": 5, "on_story": "TST-2", "on_decision": null, "author": "eva@example.com", "body": "the plan",
         "at": "2026-10-31T09:01:00Z", "external_ref": null, "thread_id": 4,
         "edited_at": "2026-10-31T09:30:00Z"}
    ]));
    let (url, server) = serve(vec![("DELETE /api/v1/comments/4", 200, thread)]);
    let out = reeve_at(&url, &["comment", "rm", "4"]);
    server.join().unwrap();
    assert!(out.status.success(), "{}", stderr_text(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "2026-10-31 09:00 dan@example.com #4 (removed by its author 2026-10-31 10:00)\n    \
         2026-10-31 09:01 eva@example.com #5 (edited 2026-10-31 09:30): the plan\n"
    );
}

/// Catches: --mention, --ask or --answers not reaching the request, `ask withdraw` or `waiting` on the wrong route, and
/// `--answers` accepted without `--reply` (a usage error exits 1, as the other conflicts do).
#[test]
fn asks_reach_the_wire() {
    let (line, body) = capture(&[
        "comment",
        "add",
        "--idempotency-key",
        "k",
        "--item",
        "TST-2",
        "--body",
        "q",
        "--mention",
        "bo@example.com",
        "--ask",
        "eva@example.com",
        "--ask",
        "al@example.com",
    ]);
    assert!(
        line.starts_with("POST /api/v1/items/TST-2/comments"),
        "{line}"
    );
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["mention"],
        serde_json::json!(["bo@example.com"]),
        "{body}"
    );
    assert_eq!(
        v["ask"],
        serde_json::json!(["eva@example.com", "al@example.com"]),
        "{body}"
    );
    let (_, body) = capture(&[
        "comment",
        "add",
        "--idempotency-key",
        "k",
        "--item",
        "TST-2",
        "--body",
        "a",
        "--reply",
        "3",
        "--answers",
        "4",
    ]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["answers"], 4, "{body}");
    assert_eq!(v["reply_to"], 3, "{body}");
    let cfg = tempfile::tempdir().unwrap();
    let out = reeve_cmd()
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .args([
            "comment",
            "add",
            "--idempotency-key",
            "k",
            "--item",
            "TST-2",
            "--body",
            "a",
            "--answers",
            "4",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    // A request to the closed port would also exit 1; only a usage error prints clap's usage line.
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Usage:"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (line, body) = capture(&["ask", "withdraw", "4"]);
    assert!(line.starts_with("POST /api/v1/asks/4/withdraw"), "{line}");
    assert_eq!(body, "{}");
    let (line, _) = capture(&["waiting"]);
    assert!(line.starts_with("GET /api/v1/waiting "), "{line}");
    let (line, _) = capture(&["waiting", "--on", "eva@example.com"]);
    assert!(
        line.starts_with("GET /api/v1/waiting?on=eva%40example.com"),
        "{line}"
    );
}

/// `decision ls --initiative` asks for every decision under an initiative; each line says where the decision
/// lives and what it gates.
#[test]
fn decisions_under_an_initiative_say_where_they_live() {
    let mut on_epic = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    on_epic["on"] = "TST-3".into();
    on_epic["on_type"] = "epic".into();
    let (url, server) = serve(vec![(
        "GET /api/v1/decisions?initiative=TST-1",
        200,
        ok(serde_json::json!([on_epic])),
    )]);
    let out = reeve_at(&url, &["decision", "ls", "--initiative", "TST-1"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("#7 on ■ TST-3"), "{text}");
    assert!(text.contains("gates the stories in this epic"), "{text}");
}

/// A conflict's current version reaches a caller: `--json` keeps the server's `current` (absent when the server sent
/// none, `-1` as sent), and text output says `current version: N` on stderr, except for `-1` (the server's message
/// already says to retry). Covers an initiative edit and an explicit-version story move: every command prints through
/// the same `finish`.
#[test]
fn a_conflict_reports_the_current_version() {
    let stale = |current: Option<i64>| {
        let mut v = serde_json::json!({"outcome":"error","code":"conflict","message":"version conflict: current is 4"});
        if let Some(c) = current {
            v["current"] = serde_json::json!(c);
        }
        v
    };
    let initiative: &[&str] = &[
        "initiative",
        "edit",
        "TST-1",
        "--version",
        "2",
        "--title",
        "T",
    ];
    let mv: &[&str] = &["story", "mv", "TST-2", "todo", "--version", "2"];
    for (route, args) in [
        ("PATCH /api/v1/initiatives/TST-1", initiative),
        ("POST /api/v1/stories/TST-2/move", mv),
    ] {
        for (current, want_line) in [(Some(4), true), (Some(-1), false), (None, false)] {
            let (url, server) = serve(vec![(route, 409, stale(current))]);
            let out = reeve_at(&url, args);
            server.join().unwrap();
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains("version conflict"), "{stderr}");
            assert_eq!(
                stderr.contains("current version:"),
                want_line,
                "{args:?} {current:?}: {stderr}"
            );
            if want_line {
                assert!(stderr.contains("current version: 4"), "{stderr}");
            }

            let (url, server) = serve(vec![(route, 409, stale(current))]);
            let json_args: Vec<&str> = std::iter::once("--json")
                .chain(args.iter().copied())
                .collect();
            let out = reeve_at(&url, &json_args);
            server.join().unwrap();
            assert_eq!(out.status.code(), Some(1));
            let env: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(env["code"], "conflict");
            // absent when the server sent none (never `null`), as in the server's envelope
            assert_eq!(
                env.get("current"),
                current.map(serde_json::Value::from).as_ref(),
                "{env}"
            );
        }
    }
}

/// `initiative edit` sends only the fields given: `--no-owner` and `--no-target-month` send `null` (which clears),
/// leaving a flag out sends no key; a value and its `--no-` flag together is a usage error before any request.
#[test]
fn initiative_edit_sends_only_the_given_fields() {
    let sent = |args: &[&str]| {
        let (line, body) = capture(args);
        assert!(
            line.starts_with("PATCH /api/v1/initiatives/TST-1 "),
            "{line}"
        );
        serde_json::from_str::<serde_json::Value>(&body).unwrap()
    };
    let edit = |extra: &[&'static str]| -> Vec<&'static str> {
        let mut v = vec!["initiative", "edit", "TST-1", "--version", "3"];
        v.extend_from_slice(extra);
        v
    };
    assert_eq!(
        sent(&edit(&["--no-owner"])),
        serde_json::json!({"version": 3, "owner": null})
    );
    assert_eq!(
        sent(&edit(&["--no-target-month"])),
        serde_json::json!({"version": 3, "target_month": null})
    );
    assert_eq!(
        sent(&edit(&[
            "--owner",
            "x@example.com",
            "--target-month",
            "2027-03"
        ])),
        serde_json::json!({"version": 3, "owner": "x@example.com", "target_month": "2027-03"})
    );
    assert_eq!(
        sent(&edit(&["--title", "T"])),
        serde_json::json!({"version": 3, "title": "T"})
    );
    for extra in [
        &["--owner", "x@example.com", "--no-owner"][..],
        &["--target-month", "2027-03", "--no-target-month"][..],
    ] {
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .args(edit(extra))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{extra:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage:"),
            "{extra:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// `--mine` resolves the caller with `GET /me`; a refusal there exits 2 with the server's envelope, like every other
/// command the server refuses, and any other error keeps its code and exits 1.
#[test]
fn mine_reports_the_servers_answer_to_me() {
    let unauthenticated =
        serde_json::json!({"outcome":"error","code":"unauthenticated","message":"unauthenticated"});
    let internal =
        serde_json::json!({"outcome":"error","code":"internal","message":"internal error"});
    type Answers = Vec<(&'static str, u16, serde_json::Value)>;
    let cases: Vec<(Answers, &[&str], i32, &str)> = vec![
        (
            vec![("GET /api/v1/me", 401, unauthenticated.clone())],
            &["--json", "story", "ls", "--mine"],
            2,
            "unauthenticated",
        ),
        (
            vec![
                ("GET /api/v1/decisions", 200, ok(serde_json::json!([]))),
                ("GET /api/v1/me", 403, forbidden()),
            ],
            &["--json", "decision", "ls", "--mine"],
            2,
            "forbidden",
        ),
        // the list's own refusal is the answer: no `/me` after it (`serve` would refuse that connection, exit 1)
        (
            vec![("GET /api/v1/decisions", 403, forbidden())],
            &["--json", "decision", "ls", "--mine"],
            2,
            "forbidden",
        ),
        (
            vec![("GET /api/v1/me", 500, internal.clone())],
            &["--json", "story", "ls", "--mine"],
            1,
            "internal",
        ),
    ];
    for (answers, args, want, code) in cases {
        let (url, server) = serve(answers);
        let out = reeve_at(&url, args);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(want), "{args:?}");
        let env: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(env["code"], code, "{args:?}: {env}");
    }
}

/// kb/ADR-0013 R3: `--decided` and `--withdrawn` each send their kind with the reason; a server validation answer
/// (decided on a one-way decision) exits 1 with the server's message. Asserts on the body the CLI sent, not on the
/// scripted answer, so a CLI that drops or hard-codes the kind fails.
#[test]
fn decision_close_sends_the_kind_its_flag_names() {
    let mut closed = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    closed["closed"] = serde_json::json!({"at":"2026-11-03T09:00:00Z","by":"dan@example.com","reason":"x",
        "kind":"withdrawn","via":"interactive"});
    for (flag, reason, kind) in [
        ("--decided", "flat fee", "decided"),
        ("--withdrawn", "dropped", "withdrawn"),
    ] {
        let (url, server) = serve(vec![(
            "POST /api/v1/decisions/7/close",
            200,
            ok(closed.clone()),
        )]);
        let out = reeve_at(&url, &["decision", "close", "7", flag, reason]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{flag}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let sent: serde_json::Value = serde_json::from_str(&server.join().unwrap()[0]).unwrap();
        assert_eq!(
            sent,
            serde_json::json!({"kind": kind, "reason": reason}),
            "{flag}"
        );
    }

    let message = "a one-way decision is decided by its accepted record; withdraw it if it is no longer needed";
    let (url, server) = serve(vec![(
        "POST /api/v1/decisions/7/close",
        400,
        serde_json::json!({"outcome":"error","code":"validation","message":message}),
    )]);
    let out = reeve_at(&url, &["decision", "close", "7", "--decided", "flat fee"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(message),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `close` needs exactly one of `--decided` and `--withdrawn`: neither or both is a usage error (exit 1) and sends
/// nothing (the port is closed, so only clap's usage line tells a usage error from a refused connection).
#[test]
fn decision_close_needs_exactly_one_outcome() {
    for args in [
        &["decision", "close", "7"][..],
        &[
            "decision",
            "close",
            "7",
            "--decided",
            "a",
            "--withdrawn",
            "b",
        ][..],
        &["decision", "close", "7", "--reason", "a"][..],
    ] {
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage:"),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// kb/ADR-0013 R1: `require --reversibility one-way` sends `one_way`; without `--due` the CLI warns on stderr and the
/// stdout JSON is the server's envelope, unchanged. With `--due` there is no warning.
#[test]
fn decision_require_sends_reversibility_and_warns_without_a_due_date() {
    let base = [
        "--json",
        "decision",
        "require",
        "--idempotency-key",
        "k1",
        "--on",
        "TST-1",
        "--title",
        "Pick",
        "--decider",
        "dan@example.com",
    ];
    let created = ok(decision(
        "adrs/0001.md",
        serde_json::json!({"kind":"unchecked"}),
    ));
    let (url, server) = serve(vec![("POST /api/v1/decisions", 200, created.clone())]);
    let mut args = base.to_vec();
    args.extend(["--reversibility", "one-way"]);
    let out = reeve_at(&url, &args);
    let sent: serde_json::Value = serde_json::from_str(&server.join().unwrap()[0]).unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(sent["reversibility"], "one_way");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no decide-by date; the queue will flag it"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        created,
        "the warning is on stderr only"
    );

    let (url, server) = serve(vec![("POST /api/v1/decisions", 200, created)]);
    let mut args = base.to_vec();
    args.extend(["--due", "2026-11-30", "--reversibility", "two-way"]);
    let out = reeve_at(&url, &args);
    let sent: serde_json::Value = serde_json::from_str(&server.join().unwrap()[0]).unwrap();
    assert_eq!(sent["reversibility"], "two_way");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("no decide-by date"),
        "a dated decision gets no warning"
    );
}

/// kb/ADR-0013 R1: `edit --reversibility` sends the value, `--no-reversibility` sends null; both together is a usage
/// error that sends nothing.
#[test]
fn decision_edit_sends_reversibility_and_refuses_both_flags() {
    let sent = |args: &[&str]| {
        let (line, body) = capture(args);
        assert!(line.starts_with("PATCH /api/v1/decisions/7 "), "{line}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()
    };
    assert_eq!(
        sent(&[
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--no-reversibility"
        ]),
        serde_json::json!({"version": 3, "reversibility": null})
    );
    assert_eq!(
        sent(&[
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--reversibility",
            "two-way"
        ]),
        serde_json::json!({"version": 3, "reversibility": "two_way"})
    );
    let out = reeve_cmd()
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_test")
        .args([
            "decision",
            "edit",
            "7",
            "--version",
            "3",
            "--reversibility",
            "one-way",
            "--no-reversibility",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));
}

fn queue_body() -> serde_json::Value {
    let mut blocking = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    blocking["reversibility"] = serde_json::json!("one_way");
    let mut closed = decision("adrs/0002.md", serde_json::json!({"kind":"unchecked"}));
    closed["id"] = serde_json::json!(8);
    closed["closed"] = serde_json::json!({"at":"2026-11-03T09:00:00Z","by":"dan@example.com",
        "reason":"flat fee","kind":"decided","via":"interactive"});
    serde_json::json!({
        "entries": [
            {"group":"blocking","decision":blocking,"blocks":[
                {"key":"TST-1","title":"One"},{"key":"TST-2","title":"Two"}]},
            {"group":"closed","decision":closed,"blocks":[]}
        ],
        "summary": {"open":3,"blocking":1,"blocked_stories":2,"overdue":4}
    })
}

/// What the CLI prints for `queue_body()`: it re-serialises the typed queue, so an older server's response comes back
/// with every field the lanes change added at its default.
fn queue_body_defaulted() -> serde_json::Value {
    let mut b = queue_body();
    for e in b["entries"].as_array_mut().unwrap() {
        e["lane"] = serde_json::json!("open");
        e["needed_in"] = serde_json::json!("none");
        e["needed_in_reason"] = serde_json::json!(null);
        e["next_step"] = serde_json::json!(null);
        e["under_way"] = serde_json::json!([]);
        e["under"] = serde_json::json!(null);
        for st in e["blocks"].as_array_mut().unwrap() {
            st["kind"] = serde_json::json!("story");
            st["delivery"] = serde_json::json!("todo");
            st["owner"] = serde_json::json!(null);
            st["urgent"] = serde_json::json!(false);
            st["needed_in"] = serde_json::json!("none");
        }
    }
    b["discoveries"] = serde_json::json!([]);
    b["summary"]["review"] = serde_json::json!(0);
    b["summary"]["this_sprint"] = serde_json::json!(0);
    b["summary"]["next_sprint"] = serde_json::json!(0);
    b
}

/// The same queue as a server with the lanes change sends it: every new field set, plus one this build does not know.
fn queue_body_with_lanes() -> serde_json::Value {
    let mut b = queue_body();
    let e = &mut b["entries"][0];
    e["lane"] = serde_json::json!("this_sprint");
    e["needed_in"] = serde_json::json!("this_sprint");
    e["needed_in_reason"] = serde_json::json!({"kind":"goal","goal_id":3,"outcome":"Ship it"});
    e["next_step"] =
        serde_json::json!({"kind":"review_record","pr_url":"https://github.com/acme/kb/pull/9"});
    e["added_later"] = serde_json::json!(true);
    for (i, st) in e["blocks"].as_array_mut().unwrap().iter_mut().enumerate() {
        st["kind"] = serde_json::json!("story");
        st["delivery"] = serde_json::json!("todo");
        st["owner"] = serde_json::json!(null);
        st["urgent"] = serde_json::json!(i == 0);
        st["needed_in"] = serde_json::json!("this_sprint");
    }
    e["under_way"] = serde_json::json!([{"key":"TST-3","title":"Three","kind":"bug","delivery":"in_progress",
        "owner":"o@x","urgent":false,"needed_in":"next_sprint"}]);
    e["decision"]["record"]["browse_url"] =
        serde_json::json!("https://github.com/acme/kb/blob/HEAD/adrs/0001.md");
    e["under"] = serde_json::json!("TST-5");
    b["discoveries"] = serde_json::json!([{"key":"TST-5","level":"epic","title":"Five","also":"TST-4","lane":"beyond",
        "needed_in_reason":{"kind":"held"},"blocks":[],"under_way":[{"key":"TST-6","title":"Six","kind":"story",
        "delivery":"in_progress","owner":null,"urgent":false,"needed_in":"beyond"}],"at":0}]);
    // a server with lanes sends the closed decision in the closed lane
    b["entries"][1]["lane"] = serde_json::json!("closed");
    b["summary"]["review"] = serde_json::json!(1);
    b["summary"]["this_sprint"] = serde_json::json!(2);
    b["summary"]["next_sprint"] = serde_json::json!(3);
    b
}

/// A server that sends the lanes and discovery rows: as text the queue prints in lanes, the row with its decision nested
/// under it and no reason of its own, and with `--ascii` the glyphs fall back; as served in JSON every new field survives
/// the round trip.
#[test]
fn decision_ls_queue_reads_a_queue_with_lanes() {
    let (url, server) = serve(vec![(
        "GET /api/v1/decisions/queue",
        200,
        ok(queue_body_with_lanes()),
    )]);
    let out = reeve_at(&url, &["decision", "ls", "--queue"]);
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0], "open: 3 · blocking: 1 (2 stories) · overdue: 4",
        "{text}"
    );
    assert_eq!(
        &lines[1..4],
        &[
            "",
            "Now, no goal yet",
            "  ■ TST-5 \"Five\" in discovery (also TST-4) · 1 under way · Now · holds none, 1 under way",
        ],
        "{text}"
    );
    assert!(
        lines[4].starts_with("    #7 on ● TST-1 \"Pick\" "),
        "{text}"
    );
    assert!(lines[4].ends_with(" blocks: 2"), "{text}");
    assert_eq!(&lines[5..7], &["", "Closed"], "{text}");
    assert!(
        lines[7].starts_with("  #8 on ● TST-1 ") && lines[7].ends_with(" blocks: 0"),
        "{text}"
    );
    assert_eq!(lines.len(), 8, "{text}");
    assert!(
        !text.contains("Ship it"),
        "the nested decision's own reason is not printed: {text}"
    );

    // --ascii: the row's and the decision's glyphs fall back
    let (url, server) = serve(vec![(
        "GET /api/v1/decisions/queue",
        200,
        ok(queue_body_with_lanes()),
    )]);
    let out = reeve_at(&url, &["--ascii", "decision", "ls", "--queue"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[3].starts_with("  [E] TST-5 \"Five\" in discovery"),
        "{text}"
    );
    assert!(lines[4].starts_with("    #7 on [S] TST-1 "), "{text}");

    // as served in JSON, every new field survives the round trip and the unknown one is dropped
    let (url, server) = serve(vec![(
        "GET /api/v1/decisions/queue",
        200,
        ok(queue_body_with_lanes()),
    )]);
    let out = reeve_at(&url, &["--json", "decision", "ls", "--queue"]);
    server.join().unwrap();
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut want = ok(queue_body_with_lanes());
    want["value"]["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("added_later");
    // the closed entry carries no field but its lane in the body, so it comes back at the other defaults
    want["value"]["entries"][1] = queue_body_defaulted()["entries"][1].clone();
    want["value"]["entries"][1]["lane"] = serde_json::json!("closed");
    assert_eq!(got, want);
}

/// `ls --queue` reads `/decisions/queue` with the same scope query and, with `--json`, prints the envelope as served;
/// as text an older server's answer (no lanes) files each entry by its group: the blocking one under "Open, not
/// blocking yet", the closed one under "Closed".
/// `--mine` conflicts.
#[test]
fn decision_ls_queue_reads_the_queue() {
    let (url, server) = serve(vec![(
        "GET /api/v1/decisions/queue?on=TST-1",
        200,
        ok(queue_body()),
    )]);
    let out = reeve_at(
        &url,
        &["--json", "decision", "ls", "--queue", "--on", "TST-1"],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        ok(queue_body_defaulted())
    );

    let (url, server) = serve(vec![(
        "GET /api/v1/decisions/queue?initiative=TST-1",
        200,
        ok(queue_body()),
    )]);
    let out = reeve_at(
        &url,
        &["decision", "ls", "--queue", "--initiative", "TST-1"],
    );
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0], "open: 3 · blocking: 1 (2 stories) · overdue: 4",
        "{text}"
    );
    assert_eq!(&lines[1..3], &["", "Open, not blocking yet"], "{text}");
    assert!(
        lines[3].starts_with("  #7 ") && lines[3].ends_with(" blocks: 2"),
        "{text}"
    );
    assert_eq!(&lines[4..6], &["", "Closed"], "{text}");
    assert!(
        lines[6].starts_with("  #8 ") && lines[6].ends_with(" blocks: 0"),
        "{text}"
    );
    assert_eq!(lines.len(), 7, "{text}");

    let (url, server) = serve(vec![("GET /api/v1/decisions/queue", 200, ok(queue_body()))]);
    reeve_at(&url, &["decision", "ls", "--queue"]);
    server.join().unwrap();

    let out = reeve_cmd()
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_test")
        .args(["decision", "ls", "--queue", "--mine"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));
}

/// Plain `ls` renders reversibility and the three closed shapes from the server's fields.
#[test]
fn decision_ls_renders_reversibility_and_closure() {
    let mut one_way = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    one_way["reversibility"] = serde_json::json!("one_way");
    let mut two_way = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
    two_way["id"] = serde_json::json!(8);
    two_way["reversibility"] = serde_json::json!("two_way");
    let closed = |id: i64, kind: serde_json::Value| {
        let mut d = decision("adrs/0001.md", serde_json::json!({"kind":"unchecked"}));
        d["id"] = serde_json::json!(id);
        d["closed"] = serde_json::json!({"at":"2026-11-03T09:00:00Z","by":"dan@example.com",
            "reason":"because","kind":kind,"via":null});
        d
    };
    let rows = serde_json::json!([
        one_way,
        two_way,
        closed(9, serde_json::json!("decided")),
        closed(10, serde_json::json!("withdrawn")),
        closed(11, serde_json::Value::Null)
    ]);
    let (url, server) = serve(vec![("GET /api/v1/decisions", 200, ok(rows))]);
    let out = reeve_at(&url, &["decision", "ls"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].contains(" reversibility: one-way"), "{text}");
    assert!(lines[1].contains(" reversibility: two-way"), "{text}");
    assert!(!lines[2].contains("reversibility"), "{text}");
    assert!(lines[2].contains(" closed: decided: because"), "{text}");
    assert!(lines[3].contains(" closed: withdrawn: because"), "{text}");
    assert!(lines[4].contains(" closed: because"), "{text}");
    assert!(!lines[4].contains("closed: decided") && !lines[4].contains("closed: withdrawn"));
}

fn goal_json(id: i64, sprint_id: i64) -> serde_json::Value {
    serde_json::json!({"id":id,"sprint_id":sprint_id,"outcome":"Bookings work","check":"a customer books","owner":"dan@example.com",
        "notes":"","confidence":null,"confidence_note":null,"confidence_at":null,"suggested_confidence":null,"suggested_note":null,
        "suggested_at":null,"suggested_by":null,"verdict":null,"verdict_note":null,"version":1,"created_at":"2026-11-03T09:00:00Z","links":[]})
}

fn sprint_json(id: i64, state: &str, version: i64) -> serde_json::Value {
    serde_json::json!({"id":id,"state":state,"starts_on":"2026-11-03","ends_on":"2026-11-17","opened_at":null,"closed_at":null,
        "version":version,"goals":[goal_json(12, id)],"warnings":[]})
}

fn counts_json(in_flight_reordered: [(i64, u32); 2]) -> serde_json::Value {
    let g = |(id, f): (i64, u32)| serde_json::json!({"goal_id":id,"completed":1,"in_flight":f,"todo":0,"in_review":0,"blocked_decisions":0});
    serde_json::json!({"goals":[g(in_flight_reordered[0]), g(in_flight_reordered[1])],"completed":3,"upkeep_completed":1})
}

fn view_json(state: &str, counts: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"sprint":sprint_json(4, state, 2),"counts":counts,"upkeep_line":20,"demo":[]})
}

/// A bad `--verdict` is a usage error before any request (exit 1: this CLI keeps exit 2 for the server's refusals).
#[test]
fn a_malformed_verdict_is_a_usage_error() {
    let out = reeve_cmd()
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_test")
        .args(["sprint", "close", "--verdict", "12=maybe"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("partly_met"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `sprint close` reads the active sprint's id and version, then posts every verdict with its note.
#[test]
fn sprint_close_reads_the_active_version_and_posts_the_verdicts() {
    let (url, server) = serve(vec![
        (
            "GET /api/v1/sprints",
            200,
            ok(
                serde_json::json!({"active":view_json("active", counts_json([(12, 0), (13, 0)])),"draft":null,"closed":[]}),
            ),
        ),
        (
            "POST /api/v1/sprints/4/close",
            200,
            ok(sprint_json(4, "closed", 3)),
        ),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "sprint",
            "close",
            "--verdict",
            "12=partly_met:one booking",
            "--verdict",
            "13=met",
        ],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"version":2,"verdicts":[{"goal_id":12,"verdict":"partly_met","note":"one booking"},{"goal_id":13,"verdict":"met","note":null}]})
    );
}

/// A closed sprint's view reads its `closed` entry (limit 1): `--json` always carries `at_close` and
/// `changed_since_close`, false for the same numbers in another goal order; a changed number shows both in text.
#[test]
fn sprint_show_adds_at_close_only_when_a_number_changed() {
    let closed_entry = |counts: serde_json::Value| {
        ok(
            serde_json::json!([{"id":9,"at":"2026-11-17T09:00:00Z","actor":"dan@example.com","via":"interactive",
            "entity_type":"sprint","entity_key":"4","action":"closed","payload":{"counts":counts},"text":"closed"}]),
        )
    };
    let show = |at_close: serde_json::Value, args: &[&str]| {
        let (url, server) = serve(vec![
            (
                "GET /api/v1/sprints/4",
                200,
                ok(view_json("closed", counts_json([(12, 1), (13, 0)]))),
            ),
            (
                "GET /api/v1/activity?entity_type=sprint&entity_key=4&action=closed&limit=1",
                200,
                closed_entry(at_close),
            ),
        ]);
        let mut a = vec!["sprint", "show", "4"];
        a.extend_from_slice(args);
        let out = reeve_at(&url, &a);
        server.join().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let same = show(counts_json([(13, 0), (12, 1)]), &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&same).unwrap();
    assert_eq!(v["value"]["changed_since_close"], false, "{v}");
    assert_eq!(v["value"]["at_close"]["goals"][1]["in_flight"], 1, "{v}");
    assert_eq!(v["value"]["counts"]["goals"][0]["in_flight"], 1, "{v}");
    let changed = show(counts_json([(13, 0), (12, 2)]), &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&changed).unwrap();
    assert_eq!(v["value"]["changed_since_close"], true, "{v}");
    assert_eq!(v["value"]["at_close"]["goals"][1]["in_flight"], 2, "{v}");
    assert_eq!(v["value"]["counts"]["goals"][0]["in_flight"], 1, "{v}");
    let text = show(counts_json([(13, 0), (12, 2)]), &[]);
    assert!(text.contains("in flight: 1 (at close: 2)"), "{text}");
    assert!(
        text.contains("Counts the work completed in this sprint; work started but not finished shows as in flight."),
        "{text}"
    );
}

/// `<level> activity` reads the item, so an external reference resolves to the instance key an entry records, then
/// lists the entries of that level's entity type in the server's words, newest first, at every level. Hostile text
/// stays on its line. Catches an activity view that asks for the key as typed (no entries for an external reference),
/// asks for another level's entity type, or prints stored text raw.
#[test]
fn activity_lists_the_entries_of_the_instance_key_at_every_level() {
    for (level, route) in [
        ("story", "stories"),
        ("epic", "epics"),
        ("initiative", "initiatives"),
    ] {
        let entries = ok(serde_json::json!([
            {"id":10,"at":"2026-12-26T11:00:00Z","actor":"bot@example.com","via":"automation","entity_type":level,
             "entity_key":"TST-5","action":"override","payload":{"to":"in_progress","reason":"ship\u{1b}[2J it"},"text":"override"},
            {"id":9,"at":"2026-12-26T10:03:00Z","actor":"ann@example.com","via":"interactive","entity_type":level,
             "entity_key":"TST-5","action":"blocked_by","payload":{},"text":"added blocker TST-8\u{1b}[2J\nforged"},
            {"id":8,"at":"2026-12-25T09:00:00Z","actor":"dan@example.com","via":"interactive","entity_type":level,
             "entity_key":"TST-5","action":"edited","payload":{},"text":"edited and moved from epic TST-2 to TST-3"},
            {"id":7,"at":"2026-12-24T09:00:00Z","actor":"dan@example.com","via":"interactive","entity_type":level,
             "entity_key":"TST-5","action":"moved","payload":{},"text":"moved to in progress, now owned by dan@example.com"}
        ]));
        let (url, server) = serve(vec![
            (
                Box::leak(format!("GET /api/v1/{route}/SCRUM-11").into_boxed_str()),
                200,
                ok(serde_json::json!({"key":"TST-5"})),
            ),
            (
                Box::leak(
                    format!("GET /api/v1/activity?entity_type={level}&entity_key=TST-5&limit=50")
                        .into_boxed_str(),
                ),
                200,
                entries,
            ),
        ]);
        let out = reeve_at(&url, &[level, "activity", "SCRUM-11"]);
        server.join().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{level}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{level}: {text}");
        assert_eq!(
            lines[0],
            "2026-12-26 11:00  bot@example.com  override: \"ship\\u{1b}[2J it\" [automation]",
            "{level}"
        );
        assert_eq!(
            lines[1], "2026-12-26 10:03  ann@example.com  added blocker TST-8\\u{1b}[2J\\nforged",
            "{level}"
        );
        assert_eq!(
            lines[2],
            "2026-12-25 09:00  dan@example.com  edited and moved from epic TST-2 to TST-3",
            "{level}"
        );
        assert_eq!(
            lines[3],
            "2026-12-24 09:00  dan@example.com  moved to in progress, now owned by dan@example.com",
            "{level}"
        );
        assert!(!text.contains('\u{1b}'), "{level}: {text:?}");
    }
}

/// `goal unlink` sends one DELETE per key and stops at the first failure, exiting with its code.
#[test]
fn goal_unlink_stops_at_the_first_failure() {
    let refused = serde_json::json!({"outcome":"refused","reasons":[{"reason":"sprint_closed"}],"overridable":false});
    let (url, server) = serve(vec![
        (
            "DELETE /api/v1/goals/12/links/TST-1",
            200,
            ok(goal_json(12, 4)),
        ),
        ("DELETE /api/v1/goals/12/links/TST-2", 422, refused),
    ]);
    let out = reeve_at(&url, &["goal", "unlink", "12", "TST-1", "TST-2", "TST-3"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unlinked: TST-1; stopped at TST-2"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the sprint is closed"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `story ls --goal` passes the filter through; `goal rm` sends its version as a query; confidence words are snake_case.
#[test]
fn goal_arguments_reach_the_wire() {
    let (line, _) = capture(&["story", "ls", "--goal", "any", "--ready"]);
    assert!(
        line.contains("goal=any") && line.contains("ready=true"),
        "{line}"
    );
    let (line, _) = capture(&["goal", "rm", "12", "--version", "3"]);
    assert!(
        line.starts_with("DELETE /api/v1/goals/12?version=3 "),
        "{line}"
    );
    let (line, body) = capture(&["goal", "suggest", "12", "at_risk", "2 in review"]);
    assert!(
        line.starts_with("POST /api/v1/goals/12/suggestion "),
        "{line}"
    );
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"confidence":"at_risk","note":"2 in review"})
    );
    let (line, body) = capture(&["goal", "link", "12", "TST-1", "SCRUM-4"]);
    assert!(line.starts_with("POST /api/v1/goals/12/links "), "{line}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v, serde_json::json!({"items":["TST-1","SCRUM-4"]}));
}

/// The active sprint's `--json` view has neither `at_close` nor `changed_since_close`, and reads no activity. It is read
/// again by its id, as every sprint is.
#[test]
fn an_active_sprint_shows_no_counts_at_close() {
    let mut by_id = view_json("active", counts_json([(12, 1), (13, 0)]));
    by_id["promises"] = serde_json::json!([{"key":"ABC-12","title":"Export","on":"2026-11-10","to":"Acme",
        "holder":"own","epic_key":null,"state":"open","done_on":null,"days":null}]);
    by_id["promises_after"] = "2026-11-02".into();
    let answers = || {
        vec![
            (
                "GET /api/v1/sprints",
                200,
                ok(
                    serde_json::json!({"active":view_json("active", counts_json([(12, 1), (13, 0)])),"draft":null,"closed":[]}),
                ),
            ),
            ("GET /api/v1/sprints/4", 200, ok(by_id.clone())),
        ]
    };
    let (url, server) = serve(answers());
    let out = reeve_at(&url, &["--json", "sprint", "show"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["value"].get("at_close").is_none(), "{v}");
    assert!(v["value"].get("changed_since_close").is_none(), "{v}");
    assert_eq!(v["value"]["promises"][0]["key"], "ABC-12", "{v}");

    let (url, server) = serve(answers());
    let out = reeve_at(&url, &["sprint", "show"]);
    server.join().unwrap();
    let text = out_text(&out);
    assert!(text.contains("Promises due 3–17 Nov:"), "{text}");
    assert!(
        text.contains("ABC-12 Export · to Acme · Promised by 10 Nov"),
        "{text}"
    );
}

/// A `closed` entry without counts is a clear error, not a view without its counts at close.
#[test]
fn a_closed_entry_without_counts_is_an_error() {
    let (url, server) = serve(vec![
        (
            "GET /api/v1/sprints/4",
            200,
            ok(view_json("closed", counts_json([(12, 1), (13, 0)]))),
        ),
        (
            "GET /api/v1/activity?entity_type=sprint&entity_key=4&action=closed&limit=1",
            200,
            ok(
                serde_json::json!([{"id":9,"at":"2026-11-17T09:00:00Z","actor":"dan@example.com","via":"interactive",
                "entity_type":"sprint","entity_key":"4","action":"closed","payload":{},"text":"closed"}]),
            ),
        ),
    ]);
    let out = reeve_at(&url, &["sprint", "show", "4"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("carries no readable counts"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A conflict on open says to run the command again (the CLI read the version itself); `--json` keeps the envelope.
#[test]
fn a_conflict_on_open_says_to_run_it_again() {
    let conflict_at = |json: bool| {
        let (url, server) = serve(vec![
            (
                "GET /api/v1/sprints",
                200,
                ok(
                    serde_json::json!({"active":null,"draft":sprint_json(5, "draft", 1),"closed":[]}),
                ),
            ),
            (
                "POST /api/v1/sprints/5/open",
                409,
                serde_json::json!({"outcome":"error","code":"conflict","message":"version conflict","current":2}),
            ),
        ]);
        let mut args = vec!["sprint", "open"];
        if json {
            args.insert(0, "--json");
        }
        let out = reeve_at(&url, &args);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(1));
        out
    };
    let text = conflict_at(false);
    let err = String::from_utf8_lossy(&text.stderr);
    assert!(
        err.contains("the sprint changed; run the command again"),
        "{err}"
    );
    assert!(!err.contains("current version"), "{err}");
    let json = conflict_at(true);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(v["current"], 2, "{v}");
}

fn urgent_story(sources: Vec<reeve_protocol::ItemRefDto>) -> reeve_protocol::StoryDto {
    reeve_protocol::StoryDto {
        key: "ABC-1".parse().unwrap(),
        title: "Match".into(),
        kind: reeve_protocol::Kind::Story,
        epic: None,
        description: String::new(),
        criteria: vec![reeve_protocol::CriterionDto {
            text: "It works".into(),
            done: false,
        }],
        owner: None,
        labels: vec![],
        rank: 1,
        blocked_by: vec![],
        blocked_by_titled: vec![],
        delivery: reeve_protocol::DeliveryState::Todo,
        resolution: None,
        external_ref: None,
        version: 1,
        prs: vec![],
        goals: vec![],
        urgent_mark: None,
        urgent_sources: sources,
        started_at: None,
        epic_title: None,
        promise: None,
        links: None,
        web_links: None,
    }
}

/// `story show` of a story that is urgent through its epic: the urgent line is right after the first line, and the rest
/// of the output is the story's usual output.
#[test]
fn story_show_prints_the_urgent_line_after_the_first_line() {
    let src = vec![reeve_protocol::ItemRefDto {
        key: "ABC-40".parse().unwrap(),
        item: reeve_protocol::ItemType::Epic,
    }];
    let (url, server) = serve(vec![(
        "GET /api/v1/stories/ABC-1",
        200,
        ok(serde_json::to_value(urgent_story(src)).unwrap()),
    )]);
    let out = reeve_at(&url, &["story", "show", "ABC-1"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].contains(" ! [todo] Match"), "{text}");
    assert_eq!(lines[1], "  urgent · via epic ABC-40", "{text}");
    assert!(lines[2].starts_with("  kind: Story"), "{text}");
    assert_eq!(lines[3], "  1. [ ] It works", "{text}");
    assert_eq!(lines.len(), 4, "{text}");
}

/// `ls` shows the `!` after the key and never the urgent lines.
#[test]
fn initiative_ls_marks_an_urgent_initiative_with_a_bang_and_no_urgent_line() {
    let i = reeve_protocol::InitiativeDto {
        key: "ABC-3".parse().unwrap(),
        title: "Leave".into(),
        brief: String::new(),
        horizon: "Now".into(),
        target_month: None,
        owner: None,
        discovery_complete: None,
        progress: None,
        external_ref: None,
        version: 1,
        urgent_mark: None,
        urgent_sources: vec![reeve_protocol::ItemRefDto {
            key: "ABC-40".parse().unwrap(),
            item: reeve_protocol::ItemType::Epic,
        }],
        links: None,
        web_links: None,
    };
    let (url, server) = serve(vec![(
        "GET /api/v1/initiatives",
        200,
        ok(serde_json::json!([i])),
    )]);
    let out = reeve_at(&url, &["initiative", "ls"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("ABC-3 ! Leave"), "{text}");
    assert!(!text.contains("urgent ·"), "{text}");
}

/// `epic show` prints the urgent line right after its first line, ahead of the best-effort findings and comments.
#[test]
fn epic_show_prints_the_urgent_line_after_the_first_line() {
    let e = reeve_protocol::EpicDto {
        key: "ABC-2".parse().unwrap(),
        title: "Hosting".into(),
        initiative: None,
        brief: String::new(),
        discovery_complete: None,
        external_ref: None,
        version: 1,
        closed: None,
        urgent_mark: None,
        urgent_sources: vec![reeve_protocol::ItemRefDto {
            key: "ABC-3".parse().unwrap(),
            item: reeve_protocol::ItemType::Initiative,
        }],
        promise: None,
        links: None,
        web_links: None,
    };
    let (url, server) = serve(vec![
        (
            "GET /api/v1/epics/ABC-2",
            200,
            ok(serde_json::to_value(e).unwrap()),
        ),
        (
            "GET /api/v1/epics/ABC-2/findings",
            200,
            ok(serde_json::json!([])),
        ),
        (
            "GET /api/v1/items/ABC-2/comments",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(&url, &["epic", "show", "ABC-2"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].contains(" ! Hosting"), "{text}");
    assert_eq!(lines[1], "  urgent · via initiative ABC-3", "{text}");
    assert_eq!(lines.len(), 2, "{text}");
}

/// `story context` prints the story's urgent line right after the story's own first line.
#[test]
fn story_context_prints_the_urgent_line_after_the_storys_first_line() {
    let src = vec![reeve_protocol::ItemRefDto {
        key: "ABC-40".parse().unwrap(),
        item: reeve_protocol::ItemType::Epic,
    }];
    let ctx = serde_json::json!({
        "story": urgent_story(src), "epic": null, "initiative": null,
        "required_decisions": [], "blockers": [], "comments": [],
        "readiness": {"ready": true, "reasons": []}, "goals": []
    });
    let (url, server) = serve(vec![("GET /api/v1/stories/ABC-1/context", 200, ok(ctx))]);
    let out = reeve_at(&url, &["story", "context", "ABC-1"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("[todo] Match"))
        .unwrap();
    assert!(lines[at].contains(" !"), "{text}");
    assert_eq!(lines[at + 1], "  urgent · via epic ABC-40", "{text}");
}

/// `story show` and `story context` word the mark's age the server sends: the CLI reads no clock for a mark, so a
/// three-day-old mark reads "3 d ago" whatever the time the test runs, and nothing says "expires".
#[test]
fn story_show_and_context_word_the_servers_age() {
    let mut story = marked_story_json("TST-1", None);
    story["urgent_mark"]["age_days"] = 3.into();
    let (url, server) = serve(vec![("GET /api/v1/stories/TST-1", 200, ok(story.clone()))]);
    let out = reeve_at(&url, &["story", "show", "TST-1"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("marked by dana, 3 d ago"), "{text}");
    assert!(!text.contains("expires"), "{text}");

    let (url, server) = serve(vec![(
        "GET /api/v1/stories/TST-1/context",
        200,
        ok(serde_json::json!({
            "story": story, "epic": null, "initiative": null,
            "required_decisions": [], "blockers": [], "comments": [],
            "readiness": {"ready": true, "reasons": []}, "goals": []
        })),
    )]);
    let out = reeve_at(&url, &["story", "context", "TST-1"]);
    server.join().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("marked by dana, 3 d ago"), "{text}");
    assert!(!text.contains("expires"), "{text}");
}

/// A story as the urgent route answers a mark: urgent by its own mark, which carries `reason`.
fn marked_story_json(key: &str, reason: Option<&str>) -> serde_json::Value {
    let at = chrono::Utc::now();
    let mut s = urgent_story(vec![reeve_protocol::ItemRefDto {
        key: key.parse().unwrap(),
        item: reeve_protocol::ItemType::Story,
    }]);
    s.key = key.parse().unwrap();
    s.urgent_mark = Some(reeve_protocol::UrgentMarkDto {
        at,
        by: "dana@example.com".into(),
        reason: reason.map(Into::into),
        stale_since: at + chrono::Duration::days(14),
        stale: false,
        age_days: 0,
        done: false,
    });
    serde_json::to_value(s).unwrap()
}

/// Marking posts the trimmed reason to the story's urgent route and prints the mark line then the urgent line; a CLI
/// that sends the reason untrimmed, or prints the whole story, fails. `serve` closes after its last answer, so a second
/// POST would fail the run.
#[test]
fn story_urgent_posts_the_trimmed_reason() {
    let (url, server) = serve_lazy(vec![(
        "POST /api/v1/stories/TST-1/urgent",
        200,
        late(|| ok(marked_story_json("TST-1", Some("Customer X blocked")))),
    )]);
    let out = reeve_at(
        &url,
        &[
            "story",
            "urgent",
            "TST-1",
            "--reason",
            "  Customer X blocked ",
        ],
    );
    let bodies = server.join().unwrap();
    let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(sent, serde_json::json!({"reason":"Customer X blocked"}));
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        format!("{} !", glyph(reeve::glyphs::Level::Story, "TST-1")),
        "{text}"
    );
    assert_eq!(
        lines[1], "  urgent · marked by dana, today · 'Customer X blocked'",
        "{text}"
    );
}

/// A blank reason is no reason: `null`, as the web sends it. Epics use their own path, and the answer's first line is
/// the epic's mark line with the `!` its own source earns.
#[test]
fn epic_urgent_with_a_blank_reason_posts_null() {
    let e = reeve_protocol::EpicDto {
        key: "ABC-40".parse().unwrap(),
        title: "Hosting".into(),
        initiative: None,
        brief: String::new(),
        discovery_complete: None,
        external_ref: None,
        version: 1,
        closed: None,
        urgent_mark: None,
        urgent_sources: vec![reeve_protocol::ItemRefDto {
            key: "ABC-40".parse().unwrap(),
            item: reeve_protocol::ItemType::Epic,
        }],
        promise: None,
        links: None,
        web_links: None,
    };
    let (url, server) = serve(vec![(
        "POST /api/v1/epics/ABC-40/urgent",
        200,
        ok(serde_json::to_value(e).unwrap()),
    )]);
    let out = reeve_at(&url, &["epic", "urgent", "ABC-40", "--reason", "   "]);
    let bodies = server.join().unwrap();
    let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(sent, serde_json::json!({"reason":null}));
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        text.lines().next().unwrap(),
        format!("{} !", glyph(reeve::glyphs::Level::Epic, "ABC-40")),
        "{text}"
    );
}

/// `--clear` is a bodiless DELETE on the same path and prints one fixed line.
#[test]
fn initiative_urgent_clear_sends_delete() {
    let init = serde_json::json!({"key":"ABC-2","title":"Leave","brief":"","horizon":"Now","target_month":null,
        "owner":null,"discovery_complete":null,"progress":null,"external_ref":null,"version":1,
        "urgent_mark":null,"urgent_sources":[]});
    let (url, server) = serve(vec![(
        "DELETE /api/v1/initiatives/ABC-2/urgent",
        200,
        ok(init),
    )]);
    let out = reeve_at(&url, &["initiative", "urgent", "ABC-2", "--clear"]);
    assert_eq!(server.join().unwrap(), vec![String::new()], "no body");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "urgent mark cleared on ABC-2\n"
    );
}

/// `--clear` with `--reason` is a clap conflict at every level, before any request (nothing listens on the port).
#[test]
fn urgent_clear_with_reason_is_a_usage_error() {
    for (level, key) in [
        ("initiative", "ABC-2"),
        ("epic", "ABC-40"),
        ("story", "TST-1"),
    ] {
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .args([level, "urgent", key, "--clear", "--reason", "x"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{level}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("cannot be used with"), "{level}: {err}");
        assert!(err.contains("--reason"), "{level}: {err}");
    }
}

/// Each level marks with POST and clears with DELETE on its own plural path; `serve` answers 500 and fails the test on
/// any other request line.
#[test]
fn urgent_uses_post_to_mark_and_delete_to_clear_at_every_level() {
    for (level, plural, key) in [
        ("initiative", "initiatives", "ABC-2"),
        ("epic", "epics", "ABC-40"),
        ("story", "stories", "TST-1"),
    ] {
        // A reason, so marking posts without reading the item first.
        let marks: [(&[&str], &str); 2] = [(&["--reason", "x"], "POST"), (&["--clear"], "DELETE")];
        for (extra, verb) in marks {
            let want: &'static str =
                Box::leak(format!("{verb} /api/v1/{plural}/{key}/urgent").into_boxed_str());
            let (url, server) = serve(vec![(
                want,
                404,
                serde_json::json!({"outcome":"error","code":"not_found","message":"not found"}),
            )]);
            let mut args = vec![level, "urgent", key];
            args.extend(extra);
            reeve_at(&url, &args);
            server.join().unwrap();
        }
    }
}

/// An automation token's refusal exits 2 and the human text goes to stderr, none to stdout.
#[test]
fn urgent_refused_interactive_only_exits_2() {
    let body = serde_json::json!({"outcome":"refused","reasons":[{"reason":"interactive_only"}],"overridable":false});
    let (url, server) = serve(vec![
        (
            "GET /api/v1/stories/TST-1",
            200,
            ok(marked_story_json("TST-1", None)),
        ),
        ("POST /api/v1/stories/TST-1/urgent", 403, body),
    ]);
    let out = reeve_at(&url, &["story", "urgent", "TST-1"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    // `render::reason(&Reason::InteractiveOnly)`; `render` is private to the crate, so the wording is spelled out.
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("only an interactive user may do this"),
        "{err}"
    );
    assert!(out.stdout.is_empty());
}

/// Marking again with no `--reason` keeps the current one: the item is read, then its reason is resent. A CLI that posts
/// null (wiping the reason) or skips the read fails.
#[test]
fn story_urgent_without_reason_resends_the_current_reason() {
    let (url, server) = serve(vec![
        (
            "GET /api/v1/stories/TST-1",
            200,
            ok(marked_story_json("TST-1", Some("old"))),
        ),
        (
            "POST /api/v1/stories/TST-1/urgent",
            200,
            ok(marked_story_json("TST-1", Some("old"))),
        ),
    ]);
    let out = reeve_at(&url, &["story", "urgent", "TST-1"]);
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(bodies[0], "", "the read has no body");
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(sent, serde_json::json!({"reason":"old"}));
}

/// `--reason ''` clears the reason: no read, a null reason posted. `serve` answers one request, so a read before the
/// POST would get the POST's expected line wrong and fail.
#[test]
fn story_urgent_with_an_empty_reason_posts_null_without_reading() {
    let (url, server) = serve(vec![(
        "POST /api/v1/stories/TST-1/urgent",
        200,
        ok(marked_story_json("TST-1", None)),
    )]);
    let out = reeve_at(&url, &["story", "urgent", "TST-1", "--reason", ""]);
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(sent, serde_json::json!({"reason":null}));
}

/// A read that is not Ok is the command's outcome and nothing is posted: `serve` closes after the GET, so a POST would
/// fail to connect and change the exit code and stderr.
#[test]
fn epic_urgent_with_a_failed_read_posts_nothing() {
    let (url, server) = serve(vec![("GET /api/v1/epics/ABC-40", 403, forbidden())]);
    let out = reeve_at(&url, &["epic", "urgent", "ABC-40"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(out_text(&out), "");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("forbidden"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// ---- war-room ls | clear | renew | promise ----
//
// `serve` closes its listener after the last answer, so an unexpected POST makes the CLI fail: the exit-0 assert on
// a GET-only test is what proves nothing was posted.

/// A war-room row as the server words it: its age and staleness are the server's, so the CLI reads no clock.
fn wr_row(
    key: &str,
    item: &str,
    initiative: Option<(&str, &str)>,
    age_days: u32,
    stale: bool,
    done: bool,
) -> serde_json::Value {
    serde_json::json!({
        "item": {"key": key, "item": item},
        "title": format!("T {key}"),
        "initiative": initiative.map(|(k, t)| serde_json::json!({"key": k, "title": t, "horizon": "h"})),
        "mark": {"at": "2026-11-01T12:00:00Z", "by": "dana@example.com", "reason": null,
                 "stale_since": "2026-11-15T12:00:00Z", "stale": stale, "age_days": age_days, "done": done}
    })
}

fn wr_fresh(key: &str, item: &str) -> serde_json::Value {
    wr_row(key, item, None, 2, false, false)
}
fn wr_stale(key: &str) -> serde_json::Value {
    wr_row(key, "story", None, 12, true, false)
}
fn wr_stale_done(key: &str) -> serde_json::Value {
    wr_row(key, "story", None, 12, true, true)
}

fn glyph(level: reeve::glyphs::Level, key: &str) -> String {
    reeve::glyphs::mark_with(level, key, false)
}

fn out_text(out: &std::process::Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// Rows print in the server's order with the initiative named only for epics and stories.
#[test]
fn war_room_ls_lists_rows() {
    let rows = serde_json::json!([
        wr_row(
            "ABC-40",
            "epic",
            Some(("ABC-2", "Payments")),
            2,
            false,
            false
        ),
        wr_row("ABC-1", "story", None, 12, true, false),
    ]);
    let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows))]);
    let out = reeve_at(&url, &["war-room", "ls"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!(
            "{} T ABC-40 · in Payments · marked by dana, 2 d ago\n{} T ABC-1 · marked by dana, 12 d ago · stale\n",
            glyph(reeve::glyphs::Level::Epic, "ABC-40"),
            glyph(reeve::glyphs::Level::Story, "ABC-1"),
        )
    );
}

#[test]
fn war_room_ls_empty() {
    let (url, server) = serve(vec![(
        "GET /api/v1/war-room",
        200,
        ok(serde_json::json!([])),
    )]);
    let out = reeve_at(&url, &["war-room", "ls"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out_text(&out), "The war room is empty.\n");
}

#[test]
fn war_room_clear_without_yes_rehearses() {
    let rows = serde_json::json!([wr_fresh("ABC-1", "story"), wr_stale("ABC-2")]);
    let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows))]);
    let out = reeve_at(&url, &["war-room", "clear"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!(
            "{} T ABC-1 · marked by dana, 2 d ago\n{} T ABC-2 · marked by dana, 12 d ago · stale\nWould clear 2 marks; run again with --yes.\n",
            glyph(reeve::glyphs::Level::Story, "ABC-1"),
            glyph(reeve::glyphs::Level::Story, "ABC-2"),
        )
    );
}

/// `renew` and its hidden alias `re-mark` rehearse without --yes, with keys and without, and post nothing.
#[test]
fn war_room_renew_without_yes_posts_nothing_under_either_spelling() {
    for argv in [
        vec!["renew"],
        vec!["re-mark"],
        vec!["renew", "ABC-2"],
        vec!["re-mark", "ABC-2"],
    ] {
        let rows = serde_json::json!([
            wr_fresh("ABC-1", "story"),
            wr_stale("ABC-2"),
            wr_stale_done("ABC-3")
        ]);
        let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows))]);
        let mut args = vec!["war-room"];
        args.extend(&argv);
        let out = reeve_at(&url, &args);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(0), "{argv:?}");
        let note = if argv.len() == 1 {
            " (1 on a done story left out)"
        } else {
            ""
        };
        assert_eq!(
            out_text(&out),
            format!(
                "{} T ABC-2 · marked by dana, 12 d ago · stale\nWould renew 1 mark{note}; run again with --yes.\n",
                glyph(reeve::glyphs::Level::Story, "ABC-2")
            ),
            "{argv:?}"
        );
    }
}

/// `--yes` posts exactly the listed items, in order, and prints the server's new war room.
#[test]
fn war_room_clear_yes_posts_exactly_the_listed_items() {
    let rows = serde_json::json!([wr_fresh("ABC-40", "epic"), wr_stale("ABC-1")]);
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows)),
        (
            "POST /api/v1/war-room/clear",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(&url, &["war-room", "clear", "--yes"]);
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    // Parsed: the body's key order is serde_json's (sorted), the array order is the GET's.
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"items":[{"key":"ABC-40","item":"epic"},{"key":"ABC-1","item":"story"}]})
    );
    assert_eq!(out_text(&out), "Cleared 2 marks.\nThe war room is empty.\n");
}

/// The hidden `re-mark` alias posts only the stale, not-done item to the renew route; the done line counts what the
/// answer shows renewed (none: the answer is empty).
#[test]
fn war_room_re_mark_alias_posts_only_stale_not_done() {
    let rows = serde_json::json!([
        wr_fresh("ABC-1", "story"),
        wr_stale("ABC-2"),
        wr_stale_done("ABC-3")
    ]);
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows)),
        (
            "POST /api/v1/war-room/renew",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(&url, &["war-room", "re-mark", "--yes"]);
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"items":[{"key":"ABC-2","item":"story"}]})
    );
    assert_eq!(out_text(&out), "Renewed 0 marks.\nThe war room is empty.\n");
}

/// `story ls` marks an urgent story's key column with ` !`, and keeps four tab-separated columns.
#[test]
fn story_ls_marks_an_urgent_story_in_the_first_column() {
    let src = vec![reeve_protocol::ItemRefDto {
        key: "ABC-1".parse().unwrap(),
        item: reeve_protocol::ItemType::Story,
    }];
    let row = serde_json::json!({
        "story": urgent_story(src),
        "readiness": {"ready": true, "reasons": []}
    });
    let (url, server) = serve(vec![(
        "GET /api/v1/stories",
        200,
        ok(serde_json::json!([row])),
    )]);
    let out = reeve_at(&url, &["story", "ls"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = out_text(&out);
    let cols: Vec<&str> = text.trim_end().split('\t').collect();
    assert_eq!(cols.len(), 4, "{text}");
    assert_eq!(
        cols[0],
        format!("{} !", glyph(reeve::glyphs::Level::Story, "ABC-1")),
        "{text}"
    );
}

/// `--json story urgent` prints the envelope with the marked story as its value.
#[test]
fn story_urgent_json_prints_the_envelope() {
    let (url, server) = serve(vec![
        (
            "GET /api/v1/stories/TST-1",
            200,
            ok(marked_story_json("TST-1", None)),
        ),
        (
            "POST /api/v1/stories/TST-1/urgent",
            200,
            ok(marked_story_json("TST-1", None)),
        ),
    ]);
    let out = reeve_at(&url, &["--json", "story", "urgent", "TST-1"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let env: serde_json::Value = serde_json::from_str(out_text(&out).trim()).unwrap();
    assert_eq!(env["outcome"], "ok");
    assert_eq!(env["value"]["key"], "TST-1");
}

/// `renew --yes` posts to the renew route and prints the server's answer like `ls`; the CLI reads no clock, so the
/// renewed row's age is the server's.
#[test]
fn war_room_renew_yes_prints_the_servers_answer_like_ls() {
    let rows = serde_json::json!([wr_stale("ABC-2")]);
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows)),
        (
            "POST /api/v1/war-room/renew",
            200,
            ok(serde_json::json!([wr_row(
                "ABC-2", "story", None, 0, false, false
            )])),
        ),
    ]);
    let out = reeve_at(&url, &["war-room", "renew", "--yes"]);
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"items":[{"key":"ABC-2","item":"story"}]})
    );
    assert_eq!(
        out_text(&out),
        format!(
            "Renewed 1 mark.\n{} T ABC-2 · marked by dana, today\n",
            glyph(reeve::glyphs::Level::Story, "ABC-2"),
        )
    );
}

/// A refused read posts nothing: `serve` closes after the GET, so an attempted POST would change the outcome.
#[test]
fn war_room_clear_yes_with_a_refused_get_posts_nothing() {
    let (url, server) = serve(vec![("GET /api/v1/war-room", 403, forbidden())]);
    let out = reeve_at(&url, &["war-room", "clear", "--yes"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(out_text(&out), "");
    assert!(String::from_utf8_lossy(&out.stderr).contains("forbidden"));
}

/// Nothing selected: the GET only, exit 0, and the note about done stories.
#[test]
fn war_room_renew_with_only_done_stale_says_so() {
    let rows = serde_json::json!([wr_stale_done("ABC-3")]);
    let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows))]);
    let out = reeve_at(&url, &["war-room", "renew", "--yes"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        "No stale marks to renew (1 on a done story left out).\n"
    );
}

#[test]
fn war_room_clear_json_without_yes_prints_the_get_envelope() {
    let rows = serde_json::json!([wr_fresh("ABC-1", "story")]);
    let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows.clone()))]);
    let out = reeve_at(&url, &["--json", "war-room", "clear"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let env: serde_json::Value = serde_json::from_str(out_text(&out).trim()).unwrap();
    assert_eq!(env["outcome"], "ok");
    assert_eq!(env["value"], rows);
}

/// The client keeps no copy of the server's 100-item limit: 101 are posted and the refusal is printed.
#[test]
fn war_room_clear_101_rows_are_all_posted_and_the_server_refusal_printed() {
    let rows: Vec<_> = (1..=101)
        .map(|n| wr_fresh(&format!("ABC-{n}"), "story"))
        .collect();
    let refusal =
        serde_json::json!({"outcome":"error","code":"validation","message":"at most 100 items"});
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(serde_json::json!(rows))),
        ("POST /api/v1/war-room/clear", 422, refusal),
    ]);
    let out = reeve_at(&url, &["war-room", "clear", "--yes"]);
    let bodies = server.join().unwrap();
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(sent["items"].as_array().unwrap().len(), 101);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("at most 100 items"));
    assert_eq!(out_text(&out), "");
}

/// A named key that is not a stale mark on an unfinished item is refused before anything is posted: exit 1, the
/// message on stderr, and an error envelope under --json.
#[test]
fn war_room_renew_names_an_ineligible_key_and_posts_nothing() {
    let rows = serde_json::json!([wr_fresh("ABC-1", "story"), wr_stale("ABC-2")]);
    let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows.clone()))]);
    let out = reeve_at(&url, &["war-room", "renew", "ABC-1", "--yes"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ABC-1 has no stale urgent mark to renew"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out_text(&out), "");
    let (url, server) = serve(vec![("GET /api/v1/war-room", 200, ok(rows))]);
    let out = reeve_at(&url, &["--json", "war-room", "renew", "ABC-1", "--yes"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let env: serde_json::Value = serde_json::from_str(out_text(&out).trim()).unwrap();
    assert_eq!(env["outcome"], "error");
    assert_eq!(env["code"], "validation");
}

/// Unlike `clear`, `renew` keeps the server's cap: 101 stale marks are refused before posting.
#[test]
fn war_room_renew_refuses_101_stale_marks_before_posting() {
    let rows: Vec<_> = (1..=101).map(|n| wr_stale(&format!("ABC-{n}"))).collect();
    let (url, server) = serve(vec![(
        "GET /api/v1/war-room",
        200,
        ok(serde_json::json!(rows)),
    )]);
    let out = reeve_at(&url, &["war-room", "renew", "--yes"]);
    let bodies = server.join().unwrap();
    assert_eq!(bodies.len(), 1, "only the GET");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("101 stale marks; renew at most 100 at a time: name the keys")
    );
}

/// `ls --mine` keeps the caller's marks, compared as normalised emails, stale ones first.
#[test]
fn war_room_ls_mine_keeps_my_marks_stale_first() {
    let me =
        serde_json::json!({"email":"DANA@example.com","role":"member","token_kind":"interactive"});
    let mut other = wr_stale("ABC-2");
    other["mark"]["by"] = "other@example.com".into();
    let rows = serde_json::json!([wr_fresh("ABC-1", "story"), other, wr_stale("ABC-3")]);
    let (url, server) = serve(vec![
        ("GET /api/v1/me", 200, ok(me.clone())),
        ("GET /api/v1/war-room", 200, ok(rows)),
    ]);
    let out = reeve_at(&url, &["war-room", "ls", "--mine"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!(
            "{} T ABC-3 · marked by dana, 12 d ago · stale\n{} T ABC-1 · marked by dana, 2 d ago\n",
            glyph(reeve::glyphs::Level::Story, "ABC-3"),
            glyph(reeve::glyphs::Level::Story, "ABC-1"),
        )
    );
    let mut theirs = wr_stale("ABC-2");
    theirs["mark"]["by"] = "other@example.com".into();
    let (url, server) = serve(vec![
        ("GET /api/v1/me", 200, ok(me)),
        ("GET /api/v1/war-room", 200, ok(serde_json::json!([theirs]))),
    ]);
    let out = reeve_at(&url, &["war-room", "ls", "--mine"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out_text(&out), "No urgent marks of yours.\n");
}

/// `promise` posts the listed row's item (its type from the war room, the key as given matched without case) with the
/// date or the shortcut, and prints the server's war room after its own line.
#[test]
fn war_room_promise_posts_the_rows_item_and_prints_the_answer() {
    let rows = serde_json::json!([wr_fresh("ABC-40", "epic")]);
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows.clone())),
        (
            "POST /api/v1/war-room/promise",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(
        &url,
        &[
            "war-room",
            "promise",
            "abc-40",
            "--on",
            "2026-12-24",
            "--to",
            "Acme",
        ],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"item":{"key":"ABC-40","item":"epic"},"on":"2026-12-24","shortcut":null,"to":"Acme"})
    );
    assert_eq!(
        out_text(&out),
        "The urgent mark on ABC-40 is now a promise.\nThe war room is empty.\n"
    );
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows)),
        (
            "POST /api/v1/war-room/promise",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(
        &url,
        &["war-room", "promise", "ABC-40", "--on", "next-sprint"],
    );
    let bodies = server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let sent: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(sent["shortcut"], "next_sprint");
    assert_eq!(sent["on"], serde_json::Value::Null);
}

/// A key the war room does not list is refused before anything is posted.
#[test]
fn war_room_promise_without_a_row_posts_nothing() {
    for json in [false, true] {
        let (url, server) = serve(vec![(
            "GET /api/v1/war-room",
            200,
            ok(serde_json::json!([])),
        )]);
        let mut args = vec!["war-room", "promise", "ABC-7", "--on", "2026-12-24"];
        if json {
            args.insert(0, "--json");
        }
        let out = reeve_at(&url, &args);
        let bodies = server.join().unwrap();
        assert_eq!(bodies.len(), 1, "only the GET");
        assert_eq!(out.status.code(), Some(1));
        if json {
            let env: serde_json::Value = serde_json::from_str(out_text(&out).trim()).unwrap();
            assert_eq!(env["outcome"], "error");
            assert_eq!(env["code"], "validation");
            assert_eq!(env["message"], "no urgent mark on ABC-7");
        } else {
            assert!(String::from_utf8_lossy(&out.stderr).contains("no urgent mark on ABC-7"));
        }
    }
}

/// The server's refusals reach the person: a validation error exits 1, a refusal 2.
#[test]
fn war_room_promise_shows_the_servers_refusals() {
    let rows = serde_json::json!([wr_fresh("ABC-2", "initiative")]);
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows.clone())),
        (
            "POST /api/v1/war-room/promise",
            400,
            serde_json::json!({"outcome":"error","code":"validation","message":"an initiative cannot be promised"}),
        ),
    ]);
    let out = reeve_at(
        &url,
        &["war-room", "promise", "ABC-2", "--on", "2026-12-24"],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("an initiative cannot be promised"));
    let (url, server) = serve(vec![
        ("GET /api/v1/war-room", 200, ok(rows)),
        (
            "POST /api/v1/war-room/promise",
            422,
            serde_json::json!({"outcome":"refused","reasons":[{"reason":"interactive_only"}],"overridable":false}),
        ),
    ]);
    let out = reeve_at(
        &url,
        &["war-room", "promise", "ABC-2", "--on", "2026-12-24"],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// Answers one request with `status`, `content_type` and `body`; returns the request line.
fn serve_raw(
    status: u16,
    content_type: &'static str,
    body: &'static [u8],
) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        let stream = accept(&listener);
        let (line, _) = read_request(&stream);
        let mut w = stream;
        write!(
            w,
            "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        w.write_all(body).unwrap();
        line
    });
    (url, h)
}

const ATTACHMENT_ID: &str = "0193a6a2-7b1c-7d2e-9f00-000000000001";

fn get_into(url: &str, dir: &std::path::Path) -> std::process::Output {
    let cfg = tempfile::tempdir().unwrap();
    reeve_cmd()
        .env("REEVE_URL", url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .args(["attachment", "get", ATTACHMENT_ID, "--json", "--dir"])
        .arg(dir)
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap()
}

/// A missing --dir is created (parents too) owner-only, and the extension comes from the answer's type.
#[test]
fn attachment_get_creates_a_private_directory() {
    let (url, server) = serve_raw(200, "image/webp", b"RIFF....WEBP");
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("a").join("b");
    let out = get_into(&url, &dir);
    assert_eq!(
        server.join().unwrap(),
        format!("GET /api/v1/attachments/{ATTACHMENT_ID} HTTP/1.1")
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let want = dir.join(format!("{ATTACHMENT_ID}.webp"));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["value"]["path"], want.to_str().unwrap());
    assert_eq!(std::fs::read(&want).unwrap(), b"RIFF....WEBP");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}

/// An answer that is not PNG, JPEG or WebP (kb/ADR-0023 R1) is an error and nothing is written.
#[test]
fn attachment_get_refuses_another_content_type() {
    let (url, server) = serve_raw(200, "text/html", b"<html>");
    let tmp = tempfile::tempdir().unwrap();
    let out = get_into(&url, tmp.path());
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["code"], "internal");
    assert!(v["message"].as_str().unwrap().contains("text/html"), "{v}");
    assert!(std::fs::read_dir(tmp.path()).unwrap().next().is_none());
}

/// --dir is required: the CLI has no shared default location for private screenshots.
#[test]
fn attachment_get_requires_a_directory() {
    let out = reeve_cmd()
        .env("REEVE_URL", "http://127.0.0.1:9")
        .env("REEVE_TOKEN", "reeve_test")
        .args(["attachment", "get", ATTACHMENT_ID, "--json"])
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--dir"));
}

/// A story as the promise routes answer it: ABC-12, promised on `on` by its own promise to `to`, open and due this
/// sprint (the server's derivation, never the CLI's).
fn promised_story(on: &str, to: Option<&str>) -> serde_json::Value {
    let mut s = urgent_story(vec![]);
    s.key = "ABC-12".parse().unwrap();
    s.promise = Some(reeve_protocol::StoryPromiseDto {
        own: Some(reeve_protocol::PromiseFactDto {
            on: on.parse().unwrap(),
            by: "dana@example.com".into(),
            at: "2026-11-12T09:00:00Z".parse().unwrap(),
            to: to.map(Into::into),
        }),
        epic: None,
        on: on.parse().unwrap(),
        holder: reeve_protocol::PromiseHolder::Own,
        state: Some(reeve_protocol::PromiseState::Open),
        due: Some(reeve_protocol::PromiseDue::ThisSprint),
        days: None,
    });
    serde_json::to_value(s).unwrap()
}

/// ABC-12 with its own promise (30 Nov, to Beta) and its epic ABC-7's (18 Nov, to Acme): the epic's earlier date counts,
/// due this sprint.
fn story_with_both_promises() -> serde_json::Value {
    let mut s = promised_story("2026-11-30", Some("Beta"));
    s["promise"]["epic"] = serde_json::json!({"key":"ABC-7","fact":{
        "on":"2026-11-18","by":"dana@example.com","at":"2026-11-12T09:00:00Z","to":"Acme"}});
    s["promise"]["on"] = "2026-11-18".into();
    s["promise"]["holder"] = "epic".into();
    s
}

/// ABC-12 promised only through its epic ABC-7 (18 Nov), due this sprint.
fn story_promised_via_epic() -> serde_json::Value {
    let mut s = story_with_both_promises();
    s["promise"]["own"] = serde_json::Value::Null;
    s
}

/// `story promise` sends a shortcut, a date, or only a recipient, and nothing it was not given (the server refuses
/// unknown fields, and a missing `to` keeps the recipient while `""` clears it).
#[test]
fn story_promise_sends_a_shortcut_a_date_or_only_a_recipient() {
    let cases: [(&[&str], serde_json::Value); 4] = [
        (
            &["--on", "this-sprint", "--to", "Acme"],
            serde_json::json!({"shortcut":"this_sprint","to":"Acme"}),
        ),
        (
            &["--on", "2026-11-20"],
            serde_json::json!({"on":"2026-11-20"}),
        ),
        (&["--to", "Beta"], serde_json::json!({"to":"Beta"})),
        (&["--to", ""], serde_json::json!({"to":""})),
    ];
    for (args, want) in cases {
        let (url, server) = serve(vec![(
            "POST /api/v1/stories/ABC-12/promise",
            200,
            ok(promised_story("2026-11-24", Some("Acme"))),
        )]);
        let mut all = vec!["--json", "story", "promise", "ABC-12"];
        all.extend_from_slice(args);
        let out = reeve_at(&url, &all);
        let bodies = server.join().unwrap();
        let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        assert_eq!(sent, want, "{args:?}");
        // The body is one the server's own type accepts (it refuses unknown fields).
        serde_json::from_value::<reeve_protocol::SetPromise>(sent).unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let env: serde_json::Value = serde_json::from_str(out_text(&out).trim()).unwrap();
        assert_eq!(env["outcome"], "ok");
        assert_eq!(env["value"]["promise"]["on"], "2026-11-24", "{env}");
    }
    let (url, server) = serve(vec![(
        "POST /api/v1/stories/ABC-12/promise",
        200,
        ok(promised_story("2026-11-24", Some("Acme"))),
    )]);
    let out = reeve_at(
        &url,
        &[
            "story",
            "promise",
            "ABC-12",
            "--on",
            "this-sprint",
            "--to",
            "Acme",
        ],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!(
            "{} · Promised by 24 Nov · this sprint · to Acme\n",
            glyph(reeve::glyphs::Level::Story, "ABC-12")
        )
    );
}

/// The answer confirms what was written. `--to ''` clears the recipient, so none is named. When the epic's earlier
/// date counts, the chip names the epic and the drawer line follows with both promises and the story's own recipient.
#[test]
fn story_promise_answers_with_what_was_written() {
    let story = glyph(reeve::glyphs::Level::Story, "ABC-12");
    let (url, server) = serve(vec![(
        "POST /api/v1/stories/ABC-12/promise",
        200,
        ok(promised_story("2026-11-24", None)),
    )]);
    let out = reeve_at(&url, &["story", "promise", "ABC-12", "--to", ""]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!("{story} · Promised by 24 Nov · this sprint\n")
    );

    let (url, server) = serve(vec![(
        "POST /api/v1/stories/ABC-12/promise",
        200,
        ok(story_with_both_promises()),
    )]);
    let out = reeve_at(
        &url,
        &[
            "story",
            "promise",
            "ABC-12",
            "--on",
            "2026-11-30",
            "--to",
            "Beta",
        ],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!(
            "{story} · Promised by 18 Nov · this sprint · via ABC-7\n  Promised by 30 Nov 2026 to Beta. Epic ABC-7 is promised by 18 Nov 2026 to Acme; the earlier date counts.\n"
        )
    );
}

/// `--clear` makes one DELETE and words its answer from it alone: whether it cleared, and the story after. A cleared
/// promise; an own promise cleared while the epic's still applies; no own promise while the epic's applies; nothing.
#[test]
fn story_promise_clear_prints_what_was_cleared() {
    let mut cleared = urgent_story(vec![]);
    cleared.key = "ABC-12".parse().unwrap();
    let cleared = serde_json::to_value(cleared).unwrap();
    let story = glyph(reeve::glyphs::Level::Story, "ABC-12");
    let answer = |cleared: bool, story: serde_json::Value| {
        ok(serde_json::json!({"cleared": cleared, "story": story}))
    };
    let rows: [(serde_json::Value, String); 4] = [
        (
            answer(true, cleared.clone()),
            format!("{story} · promise cleared\n"),
        ),
        (
            answer(true, story_promised_via_epic()),
            format!("{story} · own promise cleared; still promised by 18 Nov via ABC-7\n"),
        ),
        (
            answer(false, story_promised_via_epic()),
            format!("{story} · no own promise to clear; promised by 18 Nov via ABC-7\n"),
        ),
        (
            answer(false, cleared.clone()),
            format!("{story} · no promise to clear\n"),
        ),
    ];
    for (body, want) in rows {
        let (url, server) = serve(vec![("DELETE /api/v1/stories/ABC-12/promise", 200, body)]);
        let out = reeve_at(&url, &["story", "promise", "ABC-12", "--clear"]);
        let bodies = server.join().unwrap();
        assert_eq!(bodies, vec![String::new()], "one bodiless DELETE, no read");
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out_text(&out), want);
    }

    // `--json` prints the DELETE's envelope.
    let (url, server) = serve(vec![(
        "DELETE /api/v1/stories/ABC-12/promise",
        200,
        answer(true, story_promised_via_epic()),
    )]);
    let out = reeve_at(&url, &["--json", "story", "promise", "ABC-12", "--clear"]);
    server.join().unwrap();
    let env: serde_json::Value = serde_json::from_str(&out_text(&out)).unwrap();
    assert_eq!(env["value"]["cleared"], true, "{env}");
    assert_eq!(env["value"]["story"]["promise"]["holder"], "epic", "{env}");

    // A DELETE that fails says so.
    let missing =
        serde_json::json!({"outcome":"error","code":"not_found","message":"no story ABC-12"});
    let (url, server) = serve(vec![(
        "DELETE /api/v1/stories/ABC-12/promise",
        404,
        missing,
    )]);
    let out = reeve_at(&url, &["story", "promise", "ABC-12", "--clear"]);
    assert_eq!(server.join().unwrap().len(), 1);
    assert_ne!(out.status.code(), Some(0));
}

/// Usage errors exit 1 (2 is kept for refusals) and never reach the server; each is clap's own message for its cause.
#[test]
fn story_promise_usage_errors_exit_1() {
    let rows: [(&[&str], &str); 9] = [
        (
            &[
                "story",
                "promise",
                "ABC-12",
                "--on",
                "2026-11-20",
                "--clear",
            ],
            "cannot be used with",
        ),
        (
            &["story", "promise", "ABC-12", "--to", "Acme", "--clear"],
            "cannot be used with",
        ),
        (
            &["epic", "promise", "ABC-7", "--on", "this-sprint", "--clear"],
            "cannot be used with",
        ),
        (
            &["story", "promise", "ABC-12"],
            "required arguments were not provided",
        ),
        (
            &["epic", "promise", "ABC-7"],
            "required arguments were not provided",
        ),
        (
            &["story", "promise", "ABC-12", "--on", "2026-13-01"],
            "invalid value",
        ),
        (
            &["story", "promise", "ABC-12", "--on", "someday"],
            "invalid value",
        ),
        (
            &["story", "promise", "ABC-12", "--on", "2026-1-5"],
            "invalid value",
        ),
        (
            &["epic", "promise", "ABC-7", "--on", "2026-11-5"],
            "invalid value",
        ),
    ];
    for (args, want) in rows {
        let out = reeve_at("http://127.0.0.1:9", args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(want), "{args:?}: {err}");
    }
}

/// A refusal (`interactive_only`) exits 2 with the reason; a validation answer is an error, exit 1, with the server's
/// message.
#[test]
fn a_refused_promise_exits_2_and_prints_the_server_text() {
    let refusal = serde_json::json!({"outcome":"refused","reasons":[{"reason":"interactive_only"}],"overridable":false});
    let (url, server) = serve(vec![("POST /api/v1/stories/ABC-12/promise", 422, refusal)]);
    let out = reeve_at(&url, &["story", "promise", "ABC-12", "--on", "2026-11-20"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("only an interactive user may do this"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let invalid = serde_json::json!({"outcome":"error","code":"validation","message":"the date is in the past"});
    let (url, server) = serve(vec![("POST /api/v1/stories/ABC-12/promise", 400, invalid)]);
    let out = reeve_at(&url, &["story", "promise", "ABC-12", "--on", "2026-11-20"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the date is in the past"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn promised_epic(past: bool) -> serde_json::Value {
    serde_json::to_value(reeve_protocol::EpicDto {
        key: "ABC-7".parse().unwrap(),
        title: "Hosting".into(),
        initiative: None,
        brief: String::new(),
        discovery_complete: None,
        external_ref: None,
        version: 1,
        closed: None,
        urgent_mark: None,
        urgent_sources: vec![],
        promise: Some(reeve_protocol::EpicPromiseDto {
            fact: reeve_protocol::PromiseFactDto {
                on: "2026-11-27".parse().unwrap(),
                by: "dana@example.com".into(),
                at: "2026-11-12T09:00:00Z".parse().unwrap(),
                to: Some("Acme".into()),
            },
            due: if past {
                None
            } else {
                Some(reeve_protocol::PromiseDue::NextSprint)
            },
            past,
        }),
        links: None,
        web_links: None,
    })
    .unwrap()
}

#[test]
fn epic_promise_works_the_same() {
    let (url, server) = serve(vec![(
        "POST /api/v1/epics/ABC-7/promise",
        200,
        ok(promised_epic(false)),
    )]);
    let out = reeve_at(
        &url,
        &[
            "epic",
            "promise",
            "ABC-7",
            "--on",
            "next-sprint",
            "--to",
            "Acme",
        ],
    );
    let bodies = server.join().unwrap();
    let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"shortcut":"next_sprint","to":"Acme"})
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out_text(&out),
        format!(
            "{} · Promised by 27 Nov · next sprint · to Acme\n",
            glyph(reeve::glyphs::Level::Epic, "ABC-7")
        )
    );

    let mut cleared = promised_epic(false);
    cleared["promise"] = serde_json::Value::Null;
    let epic = glyph(reeve::glyphs::Level::Epic, "ABC-7");
    for (was, want) in [
        (true, format!("{epic} · promise cleared\n")),
        (false, format!("{epic} · no promise to clear\n")),
    ] {
        let (url, server) = serve(vec![(
            "DELETE /api/v1/epics/ABC-7/promise",
            200,
            ok(serde_json::json!({"cleared": was, "epic": cleared.clone()})),
        )]);
        let out = reeve_at(&url, &["epic", "promise", "ABC-7", "--clear"]);
        assert_eq!(server.join().unwrap(), vec![String::new()]);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out_text(&out), want);
    }

    let refusal = serde_json::json!({"outcome":"refused","reasons":[{"reason":"interactive_only"}],"overridable":false});
    let (url, server) = serve(vec![("POST /api/v1/epics/ABC-7/promise", 422, refusal)]);
    let out = reeve_at(&url, &["epic", "promise", "ABC-7", "--to", "Beta"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// `--promised this-sprint` reaches the wire as `promised=this_sprint`, and each row shows its chip.
#[test]
fn story_ls_promised_sends_the_parameter_and_shows_the_date() {
    let (line, _) = capture(&["story", "ls", "--promised", "this-sprint"]);
    assert!(line.contains("promised=this_sprint"), "{line}");
    let (line, _) = capture(&["story", "ls", "--promised", "any"]);
    assert!(line.contains("promised=any"), "{line}");

    let rows = serde_json::json!([{
        "story": promised_story("2026-11-24", Some("Acme")),
        "readiness": {"ready": true, "reasons": []},
    }]);
    let (url, server) = serve(vec![(
        "GET /api/v1/stories?promised=this_sprint",
        200,
        ok(rows),
    )]);
    let out = reeve_at(&url, &["story", "ls", "--promised", "this-sprint"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = out_text(&out);
    assert!(
        text.trim_end()
            .ends_with("Match · Promised by 24 Nov · this sprint"),
        "{text}"
    );
}

/// `story show` and `epic show` give the promise line right after the first line, and the first line ends with the
/// chip.
#[test]
fn show_prints_the_promise_chip_and_line() {
    let (url, server) = serve(vec![(
        "GET /api/v1/stories/ABC-12",
        200,
        ok(promised_story("2026-11-24", Some("Acme"))),
    )]);
    let out = reeve_at(&url, &["story", "show", "ABC-12"]);
    server.join().unwrap();
    let text = out_text(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].ends_with("[todo] Match · Promised by 24 Nov · this sprint"),
        "{text}"
    );
    assert_eq!(
        lines[1], "  Promised by 24 Nov 2026 to Acme · set by dana",
        "{text}"
    );

    let (url, server) = serve(vec![
        ("GET /api/v1/epics/ABC-7", 200, ok(promised_epic(true))),
        (
            "GET /api/v1/epics/ABC-7/findings",
            200,
            ok(serde_json::json!([])),
        ),
        (
            "GET /api/v1/items/ABC-7/comments",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(&url, &["epic", "show", "ABC-7"]);
    server.join().unwrap();
    let text = out_text(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].contains(" Hosting · Past 27 Nov (version: 1)"),
        "{text}"
    );
    assert_eq!(
        lines[1], "  Promised by 27 Nov 2026 to Acme · set by dana · past",
        "{text}"
    );
}

/// `n` rows as `GET /stories` answers them, ABC-1 to ABC-n.
fn story_rows(n: usize) -> serde_json::Value {
    (1..=n)
        .map(|i| {
            let mut s = urgent_story(vec![]);
            s.key = format!("ABC-{i}").parse().unwrap();
            serde_json::json!({"story": s, "readiness": {"ready": true, "reasons": []}})
        })
        .collect()
}

fn stderr_text(out: &std::process::Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

/// The lines of standard error that start with `more:`.
fn more_lines(out: &std::process::Output) -> Vec<String> {
    stderr_text(out)
        .lines()
        .filter(|l| l.starts_with("more:"))
        .map(str::to_string)
        .collect()
}

/// `--limit` and `--offset` reach the wire as `limit` and `offset`; after a page of exactly `--limit` rows the flags
/// for the next page are on standard error, and standard output holds the rows only.
#[test]
fn story_ls_sends_limit_and_offset_and_says_more_on_stderr_after_a_full_page() {
    let (url, server) = serve(vec![(
        "GET /api/v1/stories?limit=2&offset=2",
        200,
        ok(story_rows(2)),
    )]);
    let out = reeve_at(&url, &["story", "ls", "--limit", "2", "--offset", "2"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr_text(&out));
    let text = out_text(&out);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(!text.contains("more:"), "{text}");
    assert_eq!(more_lines(&out), vec!["more: --limit 2 --offset 4"]);

    // No --offset: none is sent, and the next page starts at the limit.
    let (url, server) = serve(vec![(
        "GET /api/v1/stories?limit=2",
        200,
        ok(story_rows(2)),
    )]);
    let out = reeve_at(&url, &["story", "ls", "--limit", "2"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr_text(&out));
    assert_eq!(more_lines(&out), vec!["more: --limit 2 --offset 2"]);

    // --offset alone is sent as given: refusing it is the server's rule, not a second copy in the CLI.
    let (line, _) = capture(&["story", "ls", "--offset", "5"]);
    assert!(line.starts_with("GET /api/v1/stories?offset=5 "), "{line}");
}

/// A page shorter than the limit, an empty page, and a list read without a limit say nothing more.
#[test]
fn story_ls_says_nothing_more_after_a_short_page_or_without_a_limit() {
    for (want, args, rows) in [
        (
            "GET /api/v1/stories?limit=3",
            &["story", "ls", "--limit", "3"][..],
            2,
        ),
        (
            "GET /api/v1/stories?limit=3&offset=6",
            &["story", "ls", "--limit", "3", "--offset", "6"][..],
            0,
        ),
        ("GET /api/v1/stories", &["story", "ls"][..], 3),
    ] {
        let (url, server) = serve(vec![(want, 200, ok(story_rows(rows)))]);
        let out = reeve_at(&url, args);
        server.join().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{args:?}: {}",
            stderr_text(&out)
        );
        assert_eq!(more_lines(&out), Vec::<String>::new(), "{args:?}");
        assert!(!out_text(&out).contains("more:"), "{args:?}");
    }
}

/// With `--json` a full page prints the envelope, unchanged, on standard output and nothing about more pages on
/// either stream.
#[test]
fn story_ls_json_prints_only_the_envelope_after_a_full_page() {
    let rows = story_rows(2);
    let (url, server) = serve(vec![("GET /api/v1/stories?limit=2", 200, ok(rows.clone()))]);
    let out = reeve_at(&url, &["--json", "story", "ls", "--limit", "2"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr_text(&out));
    let text = out_text(&out);
    assert_eq!(text.lines().count(), 1, "{text}");
    let printed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(printed, ok(rows), "the envelope the server sent");
    assert_eq!(more_lines(&out), Vec::<String>::new());
}

/// `--limit` and `--offset` take whole numbers: anything else is refused by clap, exit 1, before any request.
#[test]
fn story_ls_refuses_a_limit_or_offset_that_is_not_a_whole_number() {
    for (args, says) in [
        (
            &["story", "ls", "--limit", "x"][..],
            "invalid value 'x' for '--limit <LIMIT>'",
        ),
        (
            &["story", "ls", "--limit", "2", "--offset", "x"][..],
            "invalid value 'x' for '--offset <OFFSET>'",
        ),
        (&["story", "ls", "--limit", "-1"][..], "unexpected argument"),
    ] {
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let err = stderr_text(&out);
        // A request to the closed port would also exit 1; only clap writes these texts. A value-validation error
        // carries no usage line in clap 4.6 (`a_malformed_key_argument_is_a_usage_error` asserts the same way).
        assert!(err.contains(says), "{args:?}: {err}");
    }
}

/// The server's `validation` answer to `--limit 0` is printed as any error is, exit 1, with no `more:` line. It would
/// catch a `more:` line printed for an error (a CLI that decides from its flags, not from a page it was answered).
#[test]
fn story_ls_prints_a_validation_error_and_nothing_more() {
    let invalid = serde_json::json!({"outcome":"error","code":"validation","message":"limit must be 1..=100"});
    let (url, server) = serve(vec![("GET /api/v1/stories?limit=0", 400, invalid)]);
    let out = reeve_at(&url, &["story", "ls", "--limit", "0"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stderr_text(&out));
    assert_eq!(
        stderr_text(&out).trim_end(),
        "error (Validation): limit must be 1..=100"
    );
    assert_eq!(more_lines(&out), Vec::<String>::new());
    assert_eq!(out_text(&out), "");
}

/// A connection as the server lists it. `ends_at` is far in the future or the past, so what the text says about
/// it does not depend on the day the test runs.
fn connection_row(id: i64, ends_at: &str, revoked: Option<(&str, &str)>) -> serde_json::Value {
    serde_json::json!({
        "id": id, "owner": "dan@example.com", "client_id": "https://claude.ai/oauth/client.json",
        "client_host": "claude.ai", "client_name": "Claude", "scope": if id == 7 { "write" } else { "read" },
        "approved_at": "2020-01-01T09:00:00Z", "ends_at": ends_at, "refreshed_at": null,
        "revoked_at": revoked.map(|(at, _)| at), "revoked_reason": revoked.map(|(_, reason)| reason)
    })
}

/// Catches a listing sent anywhere but `GET /api/v1/connections`, `--owner` not sent as the query, `--json` that
/// is not the server's envelope, and a text line that lacks the id a person needs for `revoke`, the app, or why a
/// connection stopped.
#[test]
fn auth_connections_lists_connections() {
    let rows = serde_json::json!([
        connection_row(7, "2099-12-01T09:00:00Z", None),
        connection_row(
            8,
            "2099-12-01T09:00:00Z",
            Some(("2020-01-10T09:00:00Z", "refresh_token_reused"))
        ),
        connection_row(9, "2020-01-31T09:00:00Z", None),
        connection_row(
            10,
            "2099-12-01T09:00:00Z",
            Some(("2020-01-11T09:00:00Z", "revoked"))
        ),
        connection_row(
            11,
            "2099-12-01T09:00:00Z",
            Some(("2020-01-12T09:00:00Z", "user_disabled"))
        ),
        connection_row(
            12,
            "2099-12-01T09:00:00Z",
            Some(("2020-01-13T09:00:00Z", "restored"))
        ),
    ]);
    let (url, server) = serve(vec![("GET /api/v1/connections", 200, ok(rows.clone()))]);
    let out = reeve_at(&url, &["--json", "auth", "connections"]);
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        ok(rows.clone())
    );

    let (url, server) = serve(vec![("GET /api/v1/connections", 200, ok(rows))]);
    let out = reeve_at(&url, &["auth", "connections"]);
    server.join().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "7\tclaude.ai (Claude)\tread and change\tends 2099-12-01",
            "8\tclaude.ai (Claude)\tread\tended 2020-01-10: the app's sign-in went out of step; connect it again",
            "9\tclaude.ai (Claude)\tread\tended 2020-01-31",
            "10\tclaude.ai (Claude)\tread\trevoked 2020-01-11",
            "11\tclaude.ai (Claude)\tread\tended 2020-01-12: the account was disabled",
            "12\tclaude.ai (Claude)\tread\tended 2020-01-13: the instance was restored from a backup",
        ]
    );

    // An admin names another person; the request line carries the query.
    let (url, server) = serve(vec![(
        "GET /api/v1/connections?owner=bob%40example.com",
        200,
        ok(serde_json::json!([])),
    )]);
    let out = reeve_at(&url, &["auth", "connections", "--owner", "bob@example.com"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "no connected apps"
    );
}

/// Catches a revoke sent to the wrong address or with the wrong id, and a refusal that exits as a success.
#[test]
fn auth_connections_revoke_deletes_that_connection() {
    let (url, server) = serve(vec![(
        "DELETE /api/v1/connections/7",
        200,
        ok(serde_json::json!({})),
    )]);
    let out = reeve_at(&url, &["auth", "connections", "revoke", "7"]);
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "revoked connection 7"
    );

    let not_found = serde_json::json!({"outcome":"error","code":"not_found","message":"not found"});
    let (url, server) = serve(vec![("DELETE /api/v1/connections/9", 404, not_found)]);
    let out = reeve_at(&url, &["--json", "auth", "connections", "revoke", "9"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["code"],
        "not_found"
    );

    // A missing or non-numeric id is a usage error. The message is clap's, so the refusal is the argument's and
    // not a failed connection (which exits 1 too).
    for (args, message) in [
        (vec!["auth", "connections", "revoke"], "required"),
        (
            vec!["auth", "connections", "revoke", "seven"],
            "invalid value",
        ),
    ] {
        let out = reeve_at("http://127.0.0.1:9", &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
}

const CLI_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CLI_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOTICE: &str = "note: this reeve is build aaaaaaa, the server offers bbbbbbb — run reeve update between commands";

/// `reeve_at` as `build` (debug builds read `REEVE_CLI_VERSION_OVERRIDE`; `dev` is unstamped), with extra env.
fn reeve_as(build: &str, url: &str, args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
    let cfg = tempfile::tempdir().unwrap();
    let mut c = reeve_cmd();
    c.env("REEVE_URL", url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .env("REEVE_CLI_VERSION_OVERRIDE", build)
        .env_remove("REEVE_UPDATE_NOTICE")
        .env_remove("REEVE_ASCII");
    for (k, v) in env {
        c.env(k, v);
    }
    c.args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap()
}

/// Runs `args` as build A against a server offering build B that answers `answers`.
fn run_offered_b(
    args: &[&str],
    env: &[(&str, &str)],
    answers: Vec<(&'static str, u16, Lazy)>,
) -> std::process::Output {
    let (url, server) = serve_lazy_with(Some(CLI_B), answers);
    let out = reeve_as(CLI_A, &url, args, env);
    server.join().unwrap();
    out
}

fn stdout_text(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn empty_war_room() -> Vec<(&'static str, u16, Lazy)> {
    vec![(
        "GET /api/v1/war-room",
        200,
        lazy(|| ok(serde_json::json!([]))),
    )]
}

#[test]
fn the_notice_follows_a_successful_command_on_a_pipe() {
    let a = run_offered_b(&["war-room", "ls"], &[], empty_war_room());
    assert_eq!(a.status.code(), Some(0), "{}", stderr_text(&a));
    assert_eq!(
        stderr_text(&a).matches(NOTICE).count(),
        1,
        "{}",
        stderr_text(&a)
    );
    assert!(
        !stdout_text(&a).contains("note:"),
        "never on stdout: {}",
        stdout_text(&a)
    );
}

#[test]
fn equal_builds_get_no_notice() {
    let (url, server) = serve_lazy_with(Some(CLI_B), empty_war_room());
    let b = reeve_as(CLI_B, &url, &["war-room", "ls"], &[]);
    server.join().unwrap();
    assert!(b.status.success());
    assert!(
        !stderr_text(&b).contains("run reeve update"),
        "{}",
        stderr_text(&b)
    );
}

#[test]
fn json_still_gets_the_notice_on_stderr_and_one_envelope_on_stdout() {
    let a = run_offered_b(&["war-room", "ls", "--json"], &[], empty_war_room());
    assert_eq!(
        stderr_text(&a).matches(NOTICE).count(),
        1,
        "{}",
        stderr_text(&a)
    );
    let v: serde_json::Value =
        serde_json::from_slice(&a.stdout).expect("stdout is exactly one JSON envelope");
    assert_eq!(
        v,
        serde_json::json!({"outcome":"ok","value":[]}),
        "the envelope is the server's, untouched"
    );
}

#[test]
fn a_refusal_keeps_exit_2_and_gets_the_notice() {
    let a = run_offered_b(
        &["war-room", "ls"],
        &[],
        vec![("GET /api/v1/war-room", 403, lazy(forbidden))],
    );
    assert_eq!(a.status.code(), Some(2), "a refusal's status is unchanged");
    assert!(!stdout_text(&a).contains("note:"));
    let e = stderr_text(&a);
    assert!(e.contains(NOTICE), "{e}");
    assert!(
        e.find("forbidden").unwrap() < e.find(NOTICE).unwrap(),
        "after the command's own output: {e}"
    );
}

#[test]
fn an_error_keeps_exit_1_and_gets_the_notice() {
    let a = run_offered_b(
        &["war-room", "ls"],
        &[],
        vec![(
            "GET /api/v1/war-room",
            404,
            lazy(|| serde_json::json!({"outcome":"error","code":"not_found","message":"no route"})),
        )],
    );
    assert_eq!(a.status.code(), Some(1), "an error's status is unchanged");
    assert!(!stdout_text(&a).contains("note:"));
    assert!(stderr_text(&a).contains(NOTICE), "{}", stderr_text(&a));
}

#[test]
fn a_propagated_error_gets_the_notice_after_its_error_line() {
    // JSON but no envelope: `Outcome::from_envelope` fails, and `?` carries it to `cli()`'s Err path.
    let a = run_offered_b(
        &["war-room", "ls"],
        &[],
        vec![(
            "GET /api/v1/war-room",
            200,
            lazy(|| serde_json::json!({"weird": 1})),
        )],
    );
    assert_eq!(a.status.code(), Some(1));
    let e = stderr_text(&a);
    let error = e
        .find("error: unexpected response")
        .expect("the error line");
    assert!(error < e.find(NOTICE).expect("the notice"), "{e}");
}

#[test]
fn reeve_update_notice_0_silences_it() {
    let a = run_offered_b(
        &["war-room", "ls"],
        &[("REEVE_UPDATE_NOTICE", "0")],
        empty_war_room(),
    );
    assert!(a.status.success());
    assert!(
        !stderr_text(&a).contains("run reeve update"),
        "{}",
        stderr_text(&a)
    );
}

#[test]
fn an_unstamped_build_never_gets_the_notice() {
    let (url, server) = serve_lazy_with(Some(CLI_B), empty_war_room());
    let out = reeve_as("dev", &url, &["war-room", "ls"], &[]);
    server.join().unwrap();
    assert!(out.status.success());
    assert!(
        !stderr_text(&out).contains("run reeve update"),
        "{}",
        stderr_text(&out)
    );
}

#[test]
fn the_notice_is_printed_once_however_many_requests_a_command_makes() {
    let story = serde_json::json!({
        "key": "TST-1", "title": "T", "kind": "story", "epic": null, "description": "", "criteria": [],
        "owner": null, "labels": [], "rank": 0, "blocked_by": [], "blocked_by_titled": [], "delivery": "todo",
        "resolution": null, "external_ref": null, "version": 4, "prs": []
    });
    let first = story.clone();
    let out = run_offered_b(
        &[
            "story",
            "edit",
            "TST-1",
            "--version",
            "4",
            "--add-label",
            "x",
        ],
        &[],
        vec![
            ("GET /api/v1/stories/TST-1", 200, lazy(move || ok(first))),
            ("PATCH /api/v1/stories/TST-1", 200, lazy(move || ok(story))),
        ],
    );
    assert!(out.status.success(), "{}", stderr_text(&out));
    assert_eq!(
        stderr_text(&out).matches(NOTICE).count(),
        1,
        "{}",
        stderr_text(&out)
    );
}

#[test]
fn ascii_mode_prints_the_notice_without_the_dash() {
    let a = run_offered_b(
        &["war-room", "ls"],
        &[("REEVE_ASCII", "1")],
        empty_war_room(),
    );
    assert!(
        stderr_text(&a).contains("bbbbbbb -- run reeve update between commands"),
        "{}",
        stderr_text(&a)
    );
}

#[test]
fn version_stays_unchanged_and_offline() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let v = reeve_as(CLI_A, &url, &["--version"], &[]);
    let out = stdout_text(&v);
    assert!(
        v.status.success() && out.starts_with("reeve-planner "),
        "{out}"
    );
    assert!(!out.contains("build"), "--version is unchanged: {out}");
    l.set_nonblocking(true).unwrap();
    assert!(
        matches!(l.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "--version opens no connection (REEVE_URL pointed here)"
    );
}

fn me_ok() -> serde_json::Value {
    ok(serde_json::json!({"email":"dan@example.com","role":"member","token_kind":"automation"}))
}

/// kb/ADR-0033 R6: `cli.current` and `cli.server` are a contract agents match on; this test fails if either is renamed,
/// moved or dropped.
#[test]
fn auth_status_reports_this_build_and_the_offered_one() {
    let (url, server) = serve_lazy_with(Some(CLI_B), vec![("GET /api/v1/me", 200, lazy(me_ok))]);
    let out = reeve_as(
        CLI_A,
        &url,
        &["auth", "status", "--json"],
        &[("REEVE_UPDATE_NOTICE", "0")],
    );
    server.join().unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["value"]["cli"],
        serde_json::json!({"current": CLI_A, "server": CLI_B})
    );
    assert_eq!(
        v["value"]["email"], "dan@example.com",
        "the existing fields stay"
    );

    let (url, server) = serve_lazy_with(Some(CLI_B), vec![("GET /api/v1/me", 200, lazy(me_ok))]);
    let out = reeve_as(
        CLI_A,
        &url,
        &["auth", "status"],
        &[("REEVE_UPDATE_NOTICE", "0")],
    );
    server.join().unwrap();
    let text = stdout_text(&out);
    assert!(
        text.contains("cli: build aaaaaaa (server offers: build bbbbbbb)"),
        "{text}"
    );
}

#[test]
fn auth_status_of_an_unstamped_build_against_a_server_without_a_bundle() {
    let (url, server) = serve_lazy(vec![("GET /api/v1/me", 200, lazy(me_ok))]);
    // `dev` is not a CLI version: unstamped, whatever this test binary was built with.
    let out = reeve_as("dev", &url, &["auth", "status", "--json"], &[]);
    server.join().unwrap();
    assert!(out.status.success(), "{}", stderr_text(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["value"]["cli"],
        serde_json::json!({"current": null, "server": null})
    );

    let (url, server) = serve_lazy(vec![("GET /api/v1/me", 200, lazy(me_ok))]);
    let out = reeve_as("dev", &url, &["auth", "status"], &[]);
    server.join().unwrap();
    assert!(
        stdout_text(&out).contains("cli: dev build (server offers: none)"),
        "{}",
        stdout_text(&out)
    );
}

/// kb/ADR-0033 R6: the notice never changes the exit status, even when standard error's reader is gone (a write to it
/// would otherwise panic and exit 101).
#[test]
fn the_notice_to_a_closed_stderr_pipe_keeps_exit_0() {
    // The answer waits until the read end is closed, so the notice is always written to a closed pipe (without the
    // wait, a fast child could print it before the drop, and a panicking write would go unnoticed).
    let (closed, wait) = std::sync::mpsc::channel::<()>();
    let (url, server) = serve_lazy_with(
        Some(CLI_B),
        vec![(
            "GET /api/v1/war-room",
            200,
            lazy(move || {
                wait.recv().unwrap();
                ok(serde_json::json!([]))
            }),
        )],
    );
    let cfg = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_reeve"));
    for v in isolation::PROXY_VARS {
        child.env_remove(v);
    }
    let mut child = child
        .env("REEVE_URL", &url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .env("REEVE_CLI_VERSION_OVERRIDE", CLI_A)
        .env_remove("REEVE_UPDATE_NOTICE")
        .env_remove("REEVE_ASCII")
        .args(["war-room", "ls"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    closed.send(()).unwrap();
    let status = child.wait().unwrap();
    server.join().unwrap();
    assert_eq!(status.code(), Some(0), "{status:?}");
}

#[test]
fn a_garbled_offered_build_is_ignored() {
    let (url, server) = serve_lazy_with(Some("latest"), vec![("GET /api/v1/me", 200, lazy(me_ok))]);
    let out = reeve_as(CLI_A, &url, &["auth", "status", "--json"], &[]);
    server.join().unwrap();
    assert!(out.status.success(), "{}", stderr_text(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["value"]["cli"],
        serde_json::json!({"current": CLI_A, "server": null})
    );
    assert!(
        !stderr_text(&out).contains("run reeve update"),
        "{}",
        stderr_text(&out)
    );
}

#[test]
fn every_command_names_the_same_way_to_set_a_server_url() {
    let cfg = tempfile::tempdir().unwrap();
    for args in [
        &["war-room", "ls"][..],
        &["auth", "login", "--no-browser"][..],
        &["tui"][..],
        &["update"][..],
    ] {
        let out = reeve_cmd()
            .env_remove("REEVE_URL")
            .env_remove("REEVE_TOKEN")
            .env("REEVE_CONFIG_DIR", cfg.path())
            .args(args)
            .write_stdin("")
            .timeout(Duration::from_secs(30))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(
                "no server url: run reeve auth login --url https://reeve.example.com first, or set REEVE_URL"
            ),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn item_link_json(
    t: &str,
    direction: &str,
    label: &str,
    key: &str,
    level: &str,
    title: &str,
) -> serde_json::Value {
    // As the server sends it: a story's kind beside its level (every story here is of kind story), null otherwise.
    let kind = (level == "story").then_some("story");
    serde_json::json!({"type": t, "direction": direction, "label": label,
                       "item": {"key": key, "level": level, "kind": kind, "title": title}})
}

/// A fake that expects nothing and refuses nothing: it answers every request that arrives with `answer` (status
/// 200) and records its request line, until `stop` is set and no connection is waiting. The test then asserts on
/// what arrived. `serve` cannot show that a request was not made: its thread panics on an unexpected request and
/// on a missing one alike.
fn record_requests(
    answer: serde_json::Value,
) -> (
    String,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<Vec<String>>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let handle = std::thread::spawn(move || {
        let body = answer.to_string();
        let mut lines = vec![];
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let (line, _) = read_request(&stream);
                    lines.push(line);
                    let mut w = stream;
                    // The client may be gone already; what it asked for is recorded either way.
                    let _ = write!(
                        w,
                        "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
                // `stop` is read only when no connection is waiting, so a request that arrived before it was
                // set is never missed.
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("accept failed: {e}"),
            }
        }
        lines
    });
    (url, stop, handle)
}

/// `link add` posts the forward form with the wire spelling of the name and both keys as given (an external
/// reference passes through); `--json` prints the envelope and sends nothing more.
#[test]
fn link_add_posts_the_forward_form() {
    let answer = ok(serde_json::json!([item_link_json(
        "relates_to",
        "out",
        "relates to",
        "TST-7",
        "epic",
        "Billing"
    )]));
    let (url, server) = serve(vec![(
        "POST /api/v1/items/TST-12/links",
        200,
        answer.clone(),
    )]);
    let out = reeve_at(
        &url,
        &["--json", "link", "add", "TST-12", "relates-to", "SCRUM-7"],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&bodies[0]).unwrap(),
        serde_json::json!({"type": "relates_to", "to": "SCRUM-7"})
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        answer,
        "the envelope, and only it"
    );

    // Text mode, a name other than follows: one line.
    let (url, server) = serve(vec![("POST /api/v1/items/TST-12/links", 200, answer)]);
    let out = reeve_at(&url, &["link", "add", "TST-12", "relates-to", "SCRUM-7"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 relates to SCRUM-7\n"
    );

    // A refusal by the server keeps its exit status: forbidden is 2.
    let (url, server) = serve(vec![("POST /api/v1/items/TST-12/links", 403, forbidden())]);
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "TST-7"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "",
        "no line for a write that did not happen"
    );
}

/// After a `follows` between two stories the text output says the link is informational and how to block
/// instead, with the stories' native keys, when both were named by those keys. Both items come from the server's
/// answers: the add's own (the item now followed) and one read of that item's links through `/items/{other}/links`,
/// which resolves as the write did. Not between other levels, and never with `--json`.
#[test]
fn link_add_follows_between_two_stories_says_it_is_informational() {
    let linked = || {
        ok(serde_json::json!([item_link_json(
            "follows",
            "out",
            "follows",
            "TST-7",
            "story",
            "Billing account"
        )]))
    };
    let followed_by = |level: &str| {
        ok(serde_json::json!({"links": [item_link_json(
            "follows",
            "in",
            "is followed by",
            "TST-12",
            level,
            "Invoices"
        )]}))
    };
    let (url, server) = serve(vec![
        ("POST /api/v1/items/TST-12/links", 200, linked()),
        ("GET /api/v1/items/TST-7/links", 200, followed_by("story")),
    ]);
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "TST-7"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 follows TST-7\nInformational: this does not hold TST-12 back. To hold it back: `reeve story block TST-12 --by TST-7`.\n"
    );

    // The item followed named through its external reference: its key in the answer is not the name given, so it
    // is not identified, nothing is read after the write, and there is no line (accepted: the line is optional, a
    // guess is not).
    let (url, server) = serve(vec![("POST /api/v1/items/TST-12/links", 200, linked())]);
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "SCRUM-7"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 follows SCRUM-7\n"
    );

    // The item that follows is not a story: no line, and the exit status is still the add's.
    let (url, server) = serve(vec![
        ("POST /api/v1/items/TST-12/links", 200, linked()),
        ("GET /api/v1/items/TST-7/links", 200, followed_by("epic")),
    ]);
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "TST-7"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 follows TST-7\n"
    );

    // The read fails: no line, and the exit status is still the add's.
    let not_found = serde_json::json!({"outcome":"error","code":"not_found","message":"not found"});
    let (url, server) = serve(vec![
        ("POST /api/v1/items/TST-12/links", 200, linked()),
        ("GET /api/v1/items/TST-7/links", 404, not_found),
    ]);
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "TST-7"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 follows TST-7\n"
    );

    // The item followed is not a story: the add's answer says so, and nothing is read after the write.
    let to_an_epic = ok(serde_json::json!([item_link_json(
        "follows", "out", "follows", "TST-7", "epic", "Billing"
    )]));
    let (url, stop, server) = record_requests(to_an_epic);
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "TST-7"]);
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let arrived = server.join().unwrap();
    assert_eq!(arrived.len(), 1, "the write and nothing else: {arrived:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 follows TST-7\n"
    );

    // --json: the envelope only, and no read after the write. The fake records every request it accepts, whatever
    // its path, and the CLI has exited before `stop` is set: exactly one request arrived, and it was the POST.
    let (url, stop, server) = record_requests(linked());
    let out = reeve_at(
        &url,
        &["--json", "link", "add", "TST-12", "follows", "TST-7"],
    );
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let arrived = server.join().unwrap();
    assert_eq!(
        arrived.len(),
        1,
        "--json sends the write and nothing else: {arrived:?}"
    );
    assert!(
        arrived[0].starts_with("POST /api/v1/items/TST-12/links "),
        "{arrived:?}"
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        linked()
    );
}

/// The informational line is optional text. When its lookup does not answer, the add's own result is printed after
/// one short budget, not after the client's 30-second timeout, and the exit status is the add's.
#[test]
fn link_add_prints_its_result_when_the_lookups_for_the_informational_line_hang() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (release, held_until) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let stream = accept(&listener);
        let (post, _) = read_request(&stream);
        let body = ok(serde_json::json!([item_link_json(
            "follows",
            "out",
            "follows",
            "TST-7",
            "story",
            "Billing account"
        )]))
        .to_string();
        let mut w = stream;
        write!(
            w,
            "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        // The lookup is read and then left unanswered for as long as the CLI runs.
        let held = accept(&listener);
        let (get, _) = read_request(&held);
        let _ = held_until.recv();
        (post, get)
    });
    let started = Instant::now();
    let out = reeve_at(&url, &["link", "add", "TST-12", "follows", "TST-7"]);
    let took = started.elapsed();
    drop(release);
    let (post, get) = server.join().unwrap();
    assert!(
        post.starts_with("POST /api/v1/items/TST-12/links "),
        "{post}"
    );
    assert!(
        get.starts_with("GET /api/v1/items/TST-7/links "),
        "the control: the lookup was sent, and nothing answered it: {get}"
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "TST-12 follows TST-7\n"
    );
    assert!(
        took < Duration::from_secs(15),
        "the lookup has a budget of 3 seconds, far below the client's 30: {took:?}"
    );
}

/// The informational line names the items the write linked, never another item that a typed lookup would find
/// under the same reference. After a prefix change `OLD-1` is a native epic and story `GRA-20` has the external
/// reference `OLD-1`: the write resolves `OLD-1` to the epic (native keys first, across levels), so the link is
/// epic to story and no line is printed. `/stories/OLD-1` would answer story `GRA-20`; it is never asked (the
/// fake fails the test on any request but these two).
#[test]
fn link_add_says_nothing_about_a_story_the_write_did_not_link() {
    let linked = || {
        ok(serde_json::json!([item_link_json(
            "follows", "out", "follows", "GRA-30", "story", "Ledger"
        )]))
    };
    // GRA-20, the story whose external reference is OLD-1, follows GRA-30 too: still not the item just linked.
    let followers = || {
        ok(serde_json::json!({"links": [
            item_link_json("follows", "in", "is followed by", "OLD-1", "epic", "Billing"),
            item_link_json("follows", "in", "is followed by", "GRA-20", "story", "Imported"),
        ]}))
    };
    let (url, server) = serve(vec![
        ("POST /api/v1/items/OLD-1/links", 200, linked()),
        ("GET /api/v1/items/GRA-30/links", 200, followers()),
    ]);
    let out = reeve_at(&url, &["link", "add", "OLD-1", "follows", "GRA-30"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "OLD-1 follows GRA-30\n",
        "the link is epic to story: no line, and none about GRA-20"
    );

    // An external reference that names none of several candidates by key: nothing tells which one the write
    // linked, so no line rather than a guess.
    let (url, server) = serve(vec![
        ("POST /api/v1/items/JIRA-5/links", 200, linked()),
        ("GET /api/v1/items/GRA-30/links", 200, followers()),
    ]);
    let out = reeve_at(&url, &["link", "add", "JIRA-5", "follows", "GRA-30"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "JIRA-5 follows GRA-30\n"
    );

    // The follower the write linked is gone from the read (another caller removed `OLD-1 follows GRA-30` between
    // the POST and the GET), and one unrelated story follower remains: no line, never one naming that story.
    let (url, server) = serve(vec![
        ("POST /api/v1/items/OLD-1/links", 200, linked()),
        (
            "GET /api/v1/items/GRA-30/links",
            200,
            ok(serde_json::json!({"links": [item_link_json(
                "follows",
                "in",
                "is followed by",
                "GRA-20",
                "story",
                "Imported"
            )]})),
        ),
    ]);
    let out = reeve_at(&url, &["link", "add", "OLD-1", "follows", "GRA-30"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "OLD-1 follows GRA-30\n",
        "the follower is not identified: no line, and none about GRA-20"
    );

    // The control: the story named by its own key, among the same candidates, gets the line with native keys.
    let (url, server) = serve(vec![
        ("POST /api/v1/items/GRA-20/links", 200, linked()),
        ("GET /api/v1/items/GRA-30/links", 200, followers()),
    ]);
    let out = reeve_at(&url, &["link", "add", "GRA-20", "follows", "GRA-30"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "GRA-20 follows GRA-30\nInformational: this does not hold GRA-20 back. To hold it back: `reeve story block GRA-20 --by GRA-30`.\n"
    );
}

/// The help of `link add` and `link rm` restates the names by hand (clap's value name and the argument's line),
/// so this holds them to the protocol's name table: every command-line spelling, in the table's order, as the
/// value name and in the argument's own line. A name added to the table fails here until the help says it.
#[test]
fn link_add_and_rm_help_list_every_name_of_the_table() {
    let names = reeve_protocol::ItemLinkType::ALL.map(reeve_protocol::ItemLinkType::cli);
    // In square brackets: the name is optional, since `--url` takes its place for a web link.
    let value_name = format!("[{}]", names.join("|"));
    let (last, first) = names.split_last().unwrap();
    let sentence = format!("{} or {last}", first.join(", "));
    for sub in ["add", "rm"] {
        let out = reeve_at("http://127.0.0.1:9", &["link", sub, "--help"]);
        assert_eq!(out.status.code(), Some(0));
        let help = String::from_utf8_lossy(&out.stdout);
        let usage = help
            .lines()
            .find(|l| l.starts_with("Usage:"))
            .unwrap_or_else(|| panic!("link {sub}: no usage line: {help}"));
        assert!(usage.contains(&value_name), "link {sub}: {usage}");
        let argument = help
            .lines()
            .skip_while(|l| !l.trim_start().starts_with(&value_name))
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            argument.contains(&sentence),
            "link {sub}: the argument's line says {sentence:?}: {help}"
        );
    }
}

/// A blocking word is refused before anything is sent, with the pointer to `story block`; a usage error exits 1.
#[test]
fn link_add_refuses_a_blocking_word_with_a_pointer_to_story_block() {
    for word in [
        "blocks",
        "blocked-by",
        "blocked_by",
        "depends-on",
        "depends_on",
    ] {
        // Port 9 (discard) is never served: a CLI that sent the request would fail with a connection error instead.
        let out = reeve_at(
            "http://127.0.0.1:9",
            &["link", "add", "TST-12", word, "TST-7"],
        );
        assert_eq!(out.status.code(), Some(1), "{word}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains(
                "blocking is not an item link: use `reeve story block <KEY> --by <OTHER>`"
            ),
            "{word}: {err}"
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "", "{word}");
    }
    let out = reeve_at(
        "http://127.0.0.1:9",
        &["link", "rm", "TST-12", "relates_to", "TST-7"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(
            "`relates_to` is not an item link name: use follows, duplicates or relates-to"
        )
    );
}

/// `link rm` is a DELETE with the wire spelling of the name in the path and no body; `link ls` is a GET.
#[test]
fn link_rm_deletes_the_forward_form_and_link_ls_lists() {
    let (url, server) = serve(vec![(
        "DELETE /api/v1/items/TST-12/links/relates_to/SCRUM-7",
        200,
        ok(serde_json::json!([])),
    )]);
    let out = reeve_at(&url, &["link", "rm", "TST-12", "relates-to", "SCRUM-7"]);
    assert_eq!(server.join().unwrap(), vec![String::new()], "no body");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "removed: TST-12 relates to SCRUM-7\n"
    );

    let listing = ok(serde_json::json!({"links": [
        item_link_json("follows", "out", "follows", "TST-5", "story", "Billing account"),
        item_link_json("follows", "in", "is followed by", "TST-12", "story", "Dunning"),
        item_link_json("relates_to", "out", "relates to", "TST-2", "epic", "Reminder emails"),
    ], "web_links": []}));
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-7/links",
        200,
        listing.clone(),
    )]);
    let out = reeve_at(&url, &["--ascii", "link", "ls", "TST-7"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "relations:\n  follows         [S] TST-5 Billing account\n  is followed by  [S] TST-12 Dunning\n  relates to      [E] TST-2 Reminder emails\n"
    );
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-7/links",
        200,
        listing.clone(),
    )]);
    let out = reeve_at(&url, &["--json", "link", "ls", "TST-7"]);
    server.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        listing
    );
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-7/links",
        200,
        ok(serde_json::json!({"links": []})),
    )]);
    let out = reeve_at(&url, &["link", "ls", "TST-7"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "no item links or web links\n"
    );
}

/// A control character in a stored web link is escaped in text output, so a title cannot drive the reader's
/// terminal; `--json` carries it as the server sent it.
#[test]
fn link_ls_escapes_control_characters_in_text_and_keeps_them_in_json() {
    let listing = ok(serde_json::json!({"links": [], "web_links": [
        {"id": 4, "title": "Report\u{1b}[2J\u{1b}[Hfake output", "url": "http://example.com/"}
    ]}));
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-12/links",
        200,
        listing.clone(),
    )]);
    let out = reeve_at(&url, &["link", "ls", "TST-12"]);
    server.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "web links:\n  - \"Report\\u{1b}[2J\\u{1b}[Hfake output\"  http://example.com/\n"
    );
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-12/links",
        200,
        listing.clone(),
    )]);
    let out = reeve_at(&url, &["--json", "link", "ls", "TST-12"]);
    server.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        listing
    );
}

/// `link add --url --title` posts the two fields as given (the server trims and stores the URL's parsed form) and
/// prints the item's web links; `link rm --url` reads the listing, finds the web link whose stored URL the typed
/// one names, and deletes it by id.
#[test]
fn link_add_and_rm_with_a_url_work_on_web_links() {
    let stored =
        serde_json::json!([{"id": 4, "title": "Scenario page", "url": "http://example.com/"}]);
    let (url, server) = serve(vec![(
        "POST /api/v1/items/TST-12/web-links",
        200,
        ok(stored.clone()),
    )]);
    let out = reeve_at(
        &url,
        &[
            "link",
            "add",
            "TST-12",
            "--url",
            "HTTP://Example.com",
            "--title",
            "Scenario page",
        ],
    );
    let bodies = server.join().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&bodies[0]).unwrap(),
        serde_json::json!({"title": "Scenario page", "url": "HTTP://Example.com"})
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "web links:\n  - \"Scenario page\"  http://example.com/\n"
    );

    // rm --url: a GET, then a DELETE by the id the listing gave. The typed URL is another spelling of the stored one.
    let listing = ok(serde_json::json!({"links": [], "web_links": stored}));
    let (url, server) = serve(vec![
        ("GET /api/v1/items/TST-12/links", 200, listing.clone()),
        (
            "DELETE /api/v1/items/TST-12/web-links/4",
            200,
            ok(serde_json::json!([])),
        ),
    ]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "link",
            "rm",
            "TST-12",
            "--url",
            "HTTP://EXAMPLE.com",
        ],
    );
    assert_eq!(
        server.join().unwrap(),
        vec![String::new(), String::new()],
        "no bodies"
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        ok(serde_json::json!([])),
        "the DELETE's envelope: the item's web links after the removal"
    );

    // A URL the item does not have: ok, nothing removed, nothing deleted (one request only).
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-12/links",
        200,
        listing.clone(),
    )]);
    let out = reeve_at(
        &url,
        &["link", "rm", "TST-12", "--url", "https://example.com/other"],
    );
    assert_eq!(server.join().unwrap().len(), 1);
    assert_eq!(out.status.code(), Some(0));
    // The item's web links follow, as after a removal, so the person sees the stored spelling.
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "no web link with that URL: nothing removed\nweb links:\n  - \"Scenario page\"  http://example.com/\n"
    );
    // On an item with none, the same line says so.
    let (url, server) = serve(vec![(
        "GET /api/v1/items/TST-12/links",
        200,
        ok(serde_json::json!({"links": [], "web_links": []})),
    )]);
    let out = reeve_at(
        &url,
        &["link", "rm", "TST-12", "--url", "https://example.com/other"],
    );
    assert_eq!(server.join().unwrap().len(), 1);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "no web link with that URL: nothing removed\nno web links\n"
    );
    let (url, server) = serve(vec![("GET /api/v1/items/TST-12/links", 200, listing)]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "link",
            "rm",
            "TST-12",
            "--url",
            "https://example.com/other",
        ],
    );
    server.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        ok(serde_json::json!([{"id": 4, "title": "Scenario page", "url": "http://example.com/"}])),
        "ok, with the web links as they still are"
    );

    // A failed listing is the outcome: not found exits 1 and nothing is deleted.
    let not_found = serde_json::json!({"outcome":"error","code":"not_found","message":"not found"});
    let (url, server) = serve(vec![("GET /api/v1/items/TST-99/links", 404, not_found)]);
    let out = reeve_at(
        &url,
        &["link", "rm", "TST-99", "--url", "http://example.com/"],
    );
    assert_eq!(server.join().unwrap().len(), 1);
    assert_eq!(out.status.code(), Some(1));
}

/// `reeve --help` names both concepts on the `link` line, and `reeve link --help` says where a URL goes: a person
/// looking for how to attach a page finds it without knowing the word "web link".
#[test]
fn link_help_names_item_links_and_web_links() {
    let out = reeve_at("http://127.0.0.1:9", &["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = String::from_utf8_lossy(&out.stdout).to_string();
    let line = help
        .lines()
        .find(|l| l.trim_start().starts_with("link "))
        .unwrap_or_else(|| panic!("no `link` line in:\n{help}"));
    assert!(line.contains("Item links and web links"), "{line}");

    let out = reeve_at("http://127.0.0.1:9", &["link", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        help.contains("--url"),
        "the add line says how a web link is attached:\n{help}"
    );
}

/// `reeve --help` names everything a plan holds on the `apply` line: items, required decisions, blockers, item links
/// and web links.
#[test]
fn apply_help_line_names_what_a_plan_holds() {
    let out = reeve_at("http://127.0.0.1:9", &["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = String::from_utf8_lossy(&out.stdout).to_string();
    let line = help
        .lines()
        .find(|l| l.trim_start().starts_with("apply "))
        .unwrap_or_else(|| panic!("no `apply` line in:\n{help}"));
    assert!(
        line.contains("items, required decisions, blockers, item links and web links"),
        "{line}"
    );
}

/// The two forms of `link add` and `link rm` are exclusive and each complete: every other mix is a usage error
/// (exit 1) before anything is sent.
#[test]
fn link_takes_either_a_name_and_another_item_or_a_url() {
    let unserved = "http://127.0.0.1:9";
    for args in [
        &["link", "add", "TST-12"][..],
        &["link", "add", "TST-12", "follows"],
        &["link", "add", "TST-12", "--url", "https://example.com/"],
        &["link", "add", "TST-12", "--title", "Page"],
        &[
            "link",
            "add",
            "TST-12",
            "follows",
            "TST-7",
            "--url",
            "https://example.com/",
            "--title",
            "Page",
        ],
        &["link", "rm", "TST-12"],
        &["link", "rm", "TST-12", "follows"],
        &[
            "link",
            "rm",
            "TST-12",
            "follows",
            "TST-7",
            "--url",
            "https://example.com/",
        ],
    ] {
        let out = reeve_at(unserved, args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("Usage:"),
            "{args:?} must be refused by the argument parser: {err}"
        );
    }
}

fn planning_json(goal_id: Option<i64>) -> serde_json::Value {
    let goals: Vec<serde_json::Value> = goal_id
        .map(|id| {
            serde_json::json!({"goal_id":id,"initiatives":[],"discoveries":[],"decisions":[],
                "discovery_total":0,"decisions_total":0})
        })
        .into_iter()
        .collect();
    serde_json::json!({"goals":goals,"first_bucket":null,"first_bucket_initiatives":[]})
}

/// `--json sprint planning` asks for the planning answer alone: the scripted server answers only that route, so a
/// second read (`GET /sprints`) fails the test, and the value is the planning answer without the sprints.
#[test]
fn sprint_planning_json_reads_only_the_planning_answer() {
    let (url, server) = serve(vec![(
        "GET /api/v1/sprints/planning",
        200,
        ok(planning_json(None)),
    )]);
    let out = reeve_at(&url, &["--json", "sprint", "planning"]);
    server.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let value = v["value"].as_object().unwrap();
    assert!(
        value.contains_key("first_bucket") && value["first_bucket"].is_null(),
        "{v}"
    );
    assert!(!value.contains_key("sprints"), "{v}");
}

/// The left-out read `sprint planning`'s text makes for `sprint_json`'s draft, whose one goal was created at 09:00 on
/// 3 Nov. The query is URL-encoded as the client sends it (`:` as `%3A`).
const OPENINGS: &str = "GET /api/v1/activity?entity_type=sprint&action=opened&since=2026-11-03T09%3A00%3A00Z&limit=500";

fn opened_entry(id: i64, left_out: &[i64]) -> serde_json::Value {
    serde_json::json!({"id":id,"at":"2026-11-04T09:00:00Z","actor":"dan@example.com","via":"interactive",
        "entity_type":"sprint","entity_key":"4","action":"opened","payload":{"left_out":left_out},"text":"opened"})
}

/// `sprint planning`'s text with this answer to the left-out read: its exit status and output.
fn planning_text_with(openings: (u16, serde_json::Value)) -> (Option<i32>, String) {
    let (url, server) = serve(vec![
        (
            "GET /api/v1/sprints",
            200,
            ok(serde_json::json!({"active":null,"draft":sprint_json(5, "draft", 1),"closed":[]})),
        ),
        (
            "GET /api/v1/sprints/planning",
            200,
            ok(planning_json(Some(12))),
        ),
        (OPENINGS, openings.0, openings.1),
    ]);
    let out = reeve_at(&url, &["sprint", "planning"]);
    server.join().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// The text reads the sprints, then the planning answer, then the openings (the fake server fails the test on any
/// other request line), and prints what they give.
#[test]
fn sprint_planning_text_reads_the_sprints_then_the_planning_answer() {
    let (code, text) = planning_text_with((200, ok(serde_json::json!([]))));
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Next sprint #5"), "{text}");
    assert!(
        text.contains("goal #12 Bookings work\n    initiatives: no initiative\n"),
        "{text}"
    );
}

/// The text counts the openings that left the draft goal out: 1 and 3; none for a goal created after the openings
/// that left others out.
#[test]
fn sprint_planning_says_how_often_a_draft_goal_was_left_out() {
    for (entries, want) in [
        (
            vec![opened_entry(30, &[12])],
            Some("goal #12 Bookings work · left out of 1 earlier\n"),
        ),
        (
            vec![
                opened_entry(30, &[12]),
                opened_entry(31, &[12, 13]),
                opened_entry(32, &[12]),
            ],
            Some("goal #12 Bookings work · left out of 3 earlier\n"),
        ),
        (vec![opened_entry(30, &[13])], None),
    ] {
        let (code, text) = planning_text_with((200, ok(serde_json::Value::from(entries))));
        assert_eq!(code, Some(0), "{text}");
        match want {
            Some(w) => assert!(text.contains(w), "{text}"),
            None => assert!(
                text.contains("goal #12 Bookings work\n") && !text.contains("left out"),
                "{text}"
            ),
        }
    }
}

/// A failed or a saturated left-out read omits every count and still exits 0.
#[test]
fn sprint_planning_omits_the_counts_when_the_left_out_read_fails_or_is_full() {
    let failed = (
        500,
        serde_json::json!({"outcome":"error","code":"internal","message":"boom"}),
    );
    let full = (
        200,
        ok(serde_json::Value::from(
            (0..500).map(|i| opened_entry(i, &[12])).collect::<Vec<_>>(),
        )),
    );
    for answer in [failed, full] {
        let (code, text) = planning_text_with(answer);
        assert_eq!(code, Some(0), "{text}");
        assert!(
            text.contains("goal #12 Bookings work\n") && !text.contains("left out"),
            "{text}"
        );
    }
}

/// Each `reeve template` command sends one request, to the route and with the body the API defines.
#[test]
fn template_commands_put_their_arguments_on_the_wire() {
    let sent = |args: &[&str]| -> (String, serde_json::Value) {
        let (line, body) = capture(args);
        let body = if body.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(&body).unwrap()
        };
        (line, body)
    };
    let to = |line: &str, start: &str| {
        assert!(
            line.starts_with(start),
            "{line:?} does not start with {start:?}"
        )
    };

    let (line, _) = sent(&["template", "ls"]);
    to(&line, "GET /api/v1/brief-templates ");
    let (line, _) = sent(&["template", "ls", "--level", "epic"]);
    to(&line, "GET /api/v1/brief-templates?level=epic ");
    let (line, _) = sent(&["template", "show", "7"]);
    to(&line, "GET /api/v1/brief-templates/7 ");

    let md = "# Scenario\n\n| Step | Who |\n|---|---|\n\nIt's `quoted` $(not run).\n";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("scenario.md");
    std::fs::write(&file, md).unwrap();
    let (line, body) = sent(&[
        "template",
        "create",
        "--level",
        "initiative",
        "--name",
        "Scenario",
        "--body-file",
        file.to_str().unwrap(),
    ]);
    to(&line, "POST /api/v1/brief-templates ");
    assert_eq!(
        body,
        serde_json::json!({"level": "initiative", "name": "Scenario", "body": md})
    );

    let (line, body) = sent(&[
        "template",
        "edit",
        "7",
        "--version",
        "3",
        "--name",
        "User scenario",
    ]);
    to(&line, "PATCH /api/v1/brief-templates/7 ");
    assert_eq!(
        body,
        serde_json::json!({"version": 3, "name": "User scenario"}),
        "only what was given"
    );
    let (_, body) = sent(&["template", "edit", "7", "--version", "3", "--body", "new"]);
    assert_eq!(body, serde_json::json!({"version": 3, "body": "new"}));

    let (line, _) = sent(&["template", "rm", "7"]);
    to(&line, "DELETE /api/v1/brief-templates/7 ");
    let (line, _) = sent(&["template", "default", "7"]);
    to(&line, "POST /api/v1/brief-templates/7/default ");
    let (line, _) = sent(&["template", "default", "7", "--clear"]);
    to(&line, "DELETE /api/v1/brief-templates/7/default ");
}

/// What `reeve template` refuses before it sends anything: the command exits 1 with clap's message. The server URL
/// answers nothing, so a command that got as far as a request would fail with another message.
#[test]
fn template_commands_refuse_bad_arguments_before_any_request() {
    let refused = |args: &[&str], says: &str| {
        let cfg = tempfile::tempdir().unwrap();
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .env("REEVE_CONFIG_DIR", cfg.path())
            .args(args)
            .timeout(Duration::from_secs(30))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.contains(says), "{args:?}: wanted {says:?} in {err}");
    };
    refused(
        &[
            "template", "create", "--level", "story", "--name", "S", "--body", "b",
        ],
        "neither initiative nor epic",
    );
    refused(
        &["template", "ls", "--level", "stories"],
        "neither initiative nor epic",
    );
    refused(
        &["template", "create", "--level", "epic", "--name", "S"],
        "--body",
    );
    refused(
        &[
            "template",
            "create",
            "--level",
            "epic",
            "--name",
            "S",
            "--body",
            "b",
            "--body-file",
            "x.md",
        ],
        "cannot be used with",
    );
    refused(&["template", "edit", "7", "--name", "S"], "--version");
    // An edit that changes nothing is a usage error, as `decision edit`'s is (GRA-915).
    refused(
        &["template", "edit", "7", "--version", "3"],
        "required arguments were not provided",
    );
    refused(&["template", "show", "scenario"], "invalid");
}

/// What a create tells the server about templates. With no brief flag, no `--template` and no `--no-template`
/// the CLI asks for the level's default (`default_template: true`); `--template` names one; `--no-template` and a
/// brief flag each send neither field. `--no-template` exists on the command line only: nothing called
/// `no_template` is ever on the wire.
#[test]
fn a_create_asks_for_the_default_template_unless_told_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("brief.md");
    std::fs::write(&file, "").unwrap();
    let blank = dir.path().join("blank.md");
    std::fs::write(&blank, "  \n\n\t\n").unwrap();
    for base in [
        &[
            "initiative",
            "create",
            "--idempotency-key",
            "k",
            "--title",
            "T",
            "--horizon",
            "Now",
        ][..],
        &["epic", "create", "--idempotency-key", "k", "--title", "T"][..],
    ] {
        let body = |extra: &[&str]| -> serde_json::Value {
            let (_, body) = capture(&[base, extra].concat());
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert!(body.get("no_template").is_none(), "{extra:?}: {body}");
            body
        };
        // Nothing said: ask for the level's default.
        let plain = body(&[]);
        assert!(plain["brief"].is_null(), "{plain}");
        assert_eq!(plain["default_template"], true, "{plain}");
        assert!(plain.get("template").is_none(), "{plain}");

        let named = body(&["--template", "Tech debt"]);
        assert_eq!(named["template"], "Tech debt");
        assert!(
            named["brief"].is_null() && named.get("default_template").is_none(),
            "{named}"
        );

        // --no-template sends nothing at all about templates: the server then applies none.
        let none = body(&["--no-template"]);
        assert!(none["brief"].is_null(), "{none}");
        assert!(
            none.get("template").is_none() && none.get("default_template").is_none(),
            "{none}"
        );

        // A brief flag is a brief given, whatever it holds: an empty or whitespace-only --brief or file asks for no
        // default, and is sent as it is (the server stores a blank one empty). A blank brief on create is an empty brief
        // by choice (GRA-915): a skill whose brief write failed gets an empty brief the `empty_brief` finding reports,
        // never the admin's default.
        for (given, brief) in [
            (vec!["--brief", "Mine"], "Mine"),
            (vec!["--brief", ""], ""),
            (vec!["--brief", " \n\t"], " \n\t"),
            (vec!["--brief-file", file.to_str().unwrap()], ""),
            (vec!["--brief-file", blank.to_str().unwrap()], "  \n\n\t\n"),
            (vec!["--brief", "Mine", "--no-template"], "Mine"),
        ] {
            let mine = body(&given);
            assert_eq!(mine["brief"], brief, "{given:?}: {mine}");
            assert!(
                mine.get("template").is_none() && mine.get("default_template").is_none(),
                "{given:?}: {mine}"
            );
        }
    }
}

/// A template cannot be combined with a brief or with --no-template: a usage error, before any request.
#[test]
fn a_create_refuses_a_template_beside_a_brief() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("brief.md");
    std::fs::write(&file, "x").unwrap();
    for extra in [
        vec!["--template", "S", "--brief", "Mine"],
        vec!["--template", "S", "--brief-file", file.to_str().unwrap()],
        vec!["--template", "S", "--no-template"],
    ] {
        for base in [
            &[
                "initiative",
                "create",
                "--idempotency-key",
                "k",
                "--title",
                "T",
                "--horizon",
                "Now",
            ][..],
            &["epic", "create", "--idempotency-key", "k", "--title", "T"][..],
        ] {
            let cfg = tempfile::tempdir().unwrap();
            let out = reeve_cmd()
                .env("REEVE_URL", "http://127.0.0.1:9")
                .env("REEVE_TOKEN", "reeve_test")
                .env("REEVE_CONFIG_DIR", cfg.path())
                .args([base, &extra[..]].concat())
                .timeout(Duration::from_secs(30))
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr).to_string();
            assert_eq!(out.status.code(), Some(1), "{base:?} {extra:?}: {err}");
            assert!(
                err.contains("cannot be used with"),
                "{base:?} {extra:?}: {err}"
            );
        }
    }
}

/// What stored text must not be able to do to a terminal: clear the screen, start a line of its own, reorder what
/// follows.
const HOSTILE: &str = "a\u{1b}[2Jb\r\nc\u{202e}d";

/// Whether `c` could drive a terminal or reorder the text after it. A line break and a tab are the CLI's own.
fn drives(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn hostile_story() -> serde_json::Value {
    serde_json::json!({
        "key": "TST-1", "title": HOSTILE, "kind": "chore", "epic": null, "description": HOSTILE,
        "criteria": [{"text": HOSTILE, "done": false}], "owner": HOSTILE, "labels": [HOSTILE], "rank": 0,
        "blocked_by": [], "blocked_by_titled": [], "delivery": "todo", "resolution": null, "external_ref": HOSTILE, "version": 1, "prs": []
    })
}

/// An answer, a refusal and an error from the server each reach the terminal escaped, on the stream each is printed
/// on; the same three with `--json` are exact: standard output is the whole envelope, byte for byte, and its line
/// break.
#[test]
fn server_text_reaches_the_terminal_escaped_and_json_exact() {
    let refused = serde_json::json!({"outcome":"refused","overridable":true,
        "reasons":[{"reason":"decision_no_record","decision_id":7,"title":HOSTILE}]});
    let error = serde_json::json!({"outcome":"error","code":"validation","message":HOSTILE});
    // The envelopes `finish` writes, built through the real DTOs, so every field the client serialises (defaults
    // included) is in the expected bytes, and the keys come in the order the client writes them.
    let story: reeve_protocol::StoryDto = serde_json::from_value(hostile_story()).unwrap();
    let reasons: Vec<reeve_protocol::Reason> =
        serde_json::from_value(refused["reasons"].clone()).unwrap();
    type Case<'a> = (
        &'a str,
        u16,
        serde_json::Value,
        &'a [&'a str],
        i32,
        serde_json::Value,
    );
    let cases: [Case; 3] = [
        (
            "GET /api/v1/stories/TST-1",
            200,
            ok(hostile_story()),
            &["story", "show", "TST-1"],
            0,
            serde_json::json!({"outcome":"ok","value":story}),
        ),
        (
            "POST /api/v1/stories/TST-1/move",
            422,
            refused.clone(),
            &["story", "mv", "TST-1", "in-progress", "--version", "1"],
            2,
            serde_json::json!({"outcome":"refused","reasons":reasons,"overridable":true}),
        ),
        (
            "GET /api/v1/stories/TST-1",
            400,
            error.clone(),
            &["story", "show", "TST-1"],
            1,
            serde_json::json!({"outcome":"error","code":"validation","message":HOSTILE}),
        ),
    ];
    for (want, status, body, args, code, envelope) in cases {
        let (url, server) = serve(vec![(want, status, body.clone())]);
        let out = reeve_at(&url, args);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}");
        let (stdout, stderr) = (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        );
        assert!(!stdout.chars().any(drives), "{args:?} stdout: {stdout:?}");
        assert!(!stderr.chars().any(drives), "{args:?} stderr: {stderr:?}");
        // The text is there, escaped, not dropped.
        assert!(
            format!("{stdout}{stderr}").contains("a\\u{1b}[2Jb"),
            "{args:?}: {stdout:?} {stderr:?}"
        );

        let (url, server) = serve(vec![(want, status, body.clone())]);
        let mut json_args = vec!["--json"];
        json_args.extend_from_slice(args);
        let out = reeve_at(&url, &json_args);
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(code), "--json {args:?}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("{envelope}\n"),
            "--json {args:?}"
        );
    }
}

/// An answer that matches no outcome fails the client with "unexpected response: <body>", which reaches the outer
/// error path in `lib.rs`: its line on standard error is guarded, and with `--json` the `internal` envelope is exact.
#[test]
fn the_outer_error_path_reaches_the_terminal_guarded() {
    let body = serde_json::json!({"surprise": HOSTILE});
    let args = &["story", "show", "TST-1"];
    let want = "GET /api/v1/stories/TST-1";

    let (url, server) = serve(vec![(want, 200, body.clone())]);
    let out = reeve_at(&url, args);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let (stdout, stderr) = (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    );
    assert!(!stdout.chars().any(drives), "stdout: {stdout:?}");
    assert!(!stderr.chars().any(drives), "stderr: {stderr:?}");
    assert!(
        stderr.contains("error: unexpected response: "),
        "{stderr:?}"
    );
    assert!(stderr.contains("\\u{202e}"), "{stderr:?}");

    let (url, server) = serve(vec![(want, 200, body.clone())]);
    let out = reeve_at(&url, &["--json", "story", "show", "TST-1"]);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    // The envelope lib.rs writes: the error chain as the message, exact.
    let envelope = serde_json::json!({"outcome":"error","code":"internal",
        "message":format!("unexpected response: {body}")});
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("{envelope}\n")
    );
}

/// `reeve export` writes a JSON document with or without `--json`: it is exempt from the guard, and what it writes
/// parses back to exactly what the server sent.
#[test]
fn export_writes_the_servers_document_untouched() {
    let doc = serde_json::json!({"stories": [hostile_story()], "activity": [], "note": "\u{2028}\u{200e}\u{7f}"});
    for args in [&["export"][..], &["--json", "export"][..]] {
        let (url, server) = serve(vec![("GET /api/v1/export", 200, ok(doc.clone()))]);
        let out = reeve_at(&url, args);
        server.join().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let written: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(written, doc, "{args:?}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("{}\n", serde_json::to_string_pretty(&doc).unwrap()),
            "{args:?}"
        );
    }
}

/// A title holding a line break cannot pass for a second line of output: `story show` prints as many lines whatever
/// the one-line fields hold.
#[test]
fn a_title_cannot_start_a_line_of_its_own() {
    let (url, server) = serve(vec![(
        "GET /api/v1/stories/TST-1",
        200,
        ok(hostile_story()),
    )]);
    let out = reeve_at(&url, &["story", "show", "TST-1"]);
    server.join().unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let mut plain = hostile_story();
    for field in ["title", "owner", "external_ref"] {
        plain[field] = "abcd".into();
    }
    plain["labels"] = serde_json::json!(["abcd"]);
    plain["criteria"] = serde_json::json!([{"text": "abcd", "done": false}]);
    let (url, server) = serve(vec![("GET /api/v1/stories/TST-1", 200, ok(plain))]);
    let reference = reeve_at(&url, &["story", "show", "TST-1"]);
    server.join().unwrap();
    assert!(reference.status.success(), "{reference:?}");
    let lines = String::from_utf8(reference.stdout).unwrap().lines().count();
    // Two empty outputs would compare equal.
    assert!(lines > 0, "the reference printed nothing");
    assert_eq!(stdout.lines().count(), lines, "{stdout:?}");
}

/// Runs `reeve` against `url` with standard output going to `stdout` (a file or a pipe, never captured) and standard
/// error captured; killed if it runs past a minute.
#[cfg(target_os = "linux")]
fn reeve_to(url: &str, args: &[&str], stdout: std::process::Stdio) -> std::process::Output {
    let cfg = tempfile::tempdir().unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_reeve"));
    for v in isolation::PROXY_VARS {
        cmd.env_remove(v);
    }
    let mut child = cmd
        .env("REEVE_URL", url)
        .env("REEVE_TOKEN", "reeve_test")
        .env("REEVE_CONFIG_DIR", cfg.path())
        .env_remove("REEVE_CLI_VERSION_OVERRIDE")
        .env_remove("REEVE_UPDATE_NOTICE")
        .env_remove("REEVE_ASCII")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(stdout)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("reeve {args:?} ran past a minute");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

/// Standard output on a full disk (`/dev/full` fails every write with ENOSPC).
#[cfg(target_os = "linux")]
fn full_disk() -> std::process::Stdio {
    std::fs::File::create("/dev/full").unwrap().into()
}

/// Standard output a pipe whose reader went away before anything was written (`reeve story ls | head -0`).
#[cfg(target_os = "linux")]
fn closed_pipe() -> std::process::Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

#[cfg(target_os = "linux")]
fn one_story_row() -> serde_json::Value {
    ok(serde_json::json!([{
        "story": urgent_story(vec![]),
        "readiness": {"ready": true, "reasons": []}
    }]))
}

#[cfg(target_os = "linux")]
fn refused_interactive_only() -> serde_json::Value {
    serde_json::json!({"outcome":"refused","reasons":[{"reason":"interactive_only"}],"overridable":false})
}

#[cfg(target_os = "linux")]
fn assert_said_write_failed(out: &std::process::Output) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("error: writing standard output: "), "{err}");
}

/// Text output redirected to a full disk is a failure (exit status 1, said on standard error), not a silent 0 with
/// nothing written: `reeve story ls > stories.txt` must not look like it worked.
#[cfg(target_os = "linux")]
#[test]
fn text_output_to_a_full_disk_exits_1() {
    let (url, server) = serve(vec![("GET /api/v1/stories", 200, one_story_row())]);
    let out = reeve_to(&url, &["story", "ls"], full_disk());
    server.join().unwrap();
    assert_said_write_failed(&out);
}

/// An envelope that cannot be written is exit status 1, whatever the outcome it carried: a refusal whose envelope never
/// reached the reader is not a delivered refusal (2).
#[cfg(target_os = "linux")]
#[test]
fn an_envelope_to_a_full_disk_exits_1_even_for_a_refusal() {
    let (url, server) = serve(vec![("GET /api/v1/stories", 200, one_story_row())]);
    let out = reeve_to(&url, &["--json", "story", "ls"], full_disk());
    server.join().unwrap();
    assert_said_write_failed(&out);
    let (url, server) = serve(vec![(
        "GET /api/v1/stories",
        403,
        refused_interactive_only(),
    )]);
    let out = reeve_to(&url, &["--json", "story", "ls"], full_disk());
    server.join().unwrap();
    assert_said_write_failed(&out);
}

/// `reeve export > backup.json` on a full disk cannot exit 0 with half a document behind it.
#[cfg(target_os = "linux")]
#[test]
fn an_export_to_a_full_disk_exits_1() {
    let (url, server) = serve(vec![(
        "GET /api/v1/export",
        200,
        ok(serde_json::json!({"stories": [], "activity": []})),
    )]);
    let out = reeve_to(&url, &["export"], full_disk());
    server.join().unwrap();
    assert_said_write_failed(&out);
}

/// A reader that went away (`| head -1`) is not this command's failure: the command exits with its own status, text or
/// `--json`, success or refusal, and says nothing about the write.
#[cfg(target_os = "linux")]
#[test]
fn output_to_a_closed_pipe_keeps_the_commands_own_status() {
    let export = ok(serde_json::json!({"stories": [], "activity": []}));
    for (args, path, status, body, code) in [
        (
            &["story", "ls"][..],
            "GET /api/v1/stories",
            200,
            one_story_row(),
            0,
        ),
        (
            &["--json", "story", "ls"][..],
            "GET /api/v1/stories",
            200,
            one_story_row(),
            0,
        ),
        (
            &["--json", "story", "ls"][..],
            "GET /api/v1/stories",
            403,
            refused_interactive_only(),
            2,
        ),
        (&["export"][..], "GET /api/v1/export", 200, export, 0),
    ] {
        let (url, server) = serve(vec![(path, status, body)]);
        let out = reeve_to(&url, args, closed_pipe());
        server.join().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("writing standard output"), "{args:?} {err}");
    }
}

/// `epic close` (GRA-570) sends the resolution, the epic merged into and the move on the close route; `epic reopen`
/// and `epic ls --all` reach their routes. Catches a flag that never reaches the wire.
#[test]
fn epic_close_reopen_and_ls_all_reach_their_routes() {
    let (line, body) = capture(&[
        "epic",
        "close",
        "TST-4",
        "--into",
        "SCRUM-9",
        "--move-stories",
    ]);
    assert!(
        line.starts_with("POST ") && line.contains("/epics/TST-4/close "),
        "{line}"
    );
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"resolution": "merged", "merged_into": "SCRUM-9", "move_stories": true})
    );
    let (_, body) = capture(&["epic", "close", "TST-4", "--resolution", "completed"]);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"resolution": "completed", "merged_into": null, "move_stories": false})
    );
    let (line, _) = capture(&["epic", "reopen", "TST-4"]);
    assert!(
        line.starts_with("POST ") && line.contains("/epics/TST-4/reopen "),
        "{line}"
    );
    let (line, _) = capture(&["epic", "ls", "--all"]);
    assert!(line.contains("/epics?include_closed=true "), "{line}");
    let (line, _) = capture(&["epic", "ls", "--all", "--initiative", "TST-1"]);
    assert!(
        line.contains("/epics?initiative=TST-1&include_closed=true "),
        "{line}"
    );
    let (line, _) = capture(&["epic", "ls"]);
    assert!(line.contains("/epics "), "{line}");
}

/// A close names exactly one of --resolution and --into, and --move-stories only with --into: anything else is a usage
/// error (exit 1) before any request. Catches a CLI that leaves them to the server or sends them at all.
#[test]
fn epic_close_flags_that_do_not_fit_the_resolution_are_usage_errors() {
    let cases: [(&[&str], &str); 4] = [
        (
            &["epic", "close", "TST-4", "--resolution", "merged"],
            "invalid value 'merged' for '--resolution <RESOLUTION>'",
        ),
        (
            &[
                "epic",
                "close",
                "TST-4",
                "--resolution",
                "dropped",
                "--into",
                "TST-9",
            ],
            "the argument '--resolution <RESOLUTION>' cannot be used with '--into <EPIC>'",
        ),
        (
            &[
                "epic",
                "close",
                "TST-4",
                "--resolution",
                "completed",
                "--move-stories",
            ],
            "the argument '--resolution <RESOLUTION>' cannot be used with '--move-stories'",
        ),
        (
            &["epic", "close", "TST-4"],
            "the following required arguments were not provided:\n  <--resolution <RESOLUTION>|--into <EPIC>>",
        ),
    ];
    for (args, want) in cases {
        let out = reeve_cmd()
            .env("REEVE_URL", "http://127.0.0.1:9")
            .env("REEVE_TOKEN", "reeve_test")
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(want), "{args:?}: {err}");
    }
}

/// A close refused for open stories exits 2 and names them, in text and in `--json` (kb/ADR-0005 R3). Catches a
/// refusal printed without its stories or exiting as a failure.
#[test]
fn a_close_refused_for_open_stories_exits_2_naming_them() {
    let refused = serde_json::json!({"outcome": "refused", "overridable": false,
        "reasons": [{"reason": "epic_has_open_stories", "stories": ["TST-7", "TST-8"]}]});
    let (url, server) = serve(vec![(
        "POST /api/v1/epics/TST-4/close",
        422,
        refused.clone(),
    )]);
    let out = reeve_at(
        &url,
        &["epic", "close", "TST-4", "--resolution", "completed"],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("the epic has open stories: TST-7, TST-8; finish or drop them, or merge with --into <EPIC> --move-stories"),
        "{err}"
    );
    let (url, server) = serve(vec![(
        "POST /api/v1/epics/TST-4/close",
        422,
        refused.clone(),
    )]);
    let out = reeve_at(
        &url,
        &[
            "--json",
            "epic",
            "close",
            "TST-4",
            "--resolution",
            "completed",
        ],
    );
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v, refused);
}
