//! The CLI's door to herdr, the terminal workspace for coding agents (kb/ADR-0034 R5). Ported from
//! Zer0XoL/reeve@e0c0e740773e (Emil Aronsson): the socket request and the calling pane's agent. herdr serves a local
//! socket that speaks newline-delimited JSON: a request `{"id","method","params"}` gets one answer
//! `{"id","result"}` or `{"id","error":{"code","message"}}` and the connection closes. The socket is
//! `HERDR_SOCKET_PATH` inside a herdr pane and `~/.config/herdr/herdr.sock` otherwise. herdr puts the session id in
//! no environment variable, so `here` asks the socket for it.
use std::path::{Path, PathBuf};
use std::time::Duration;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;

/// How long a request may take before herdr is taken to be gone.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest line read from herdr; a pane snapshot is a few kilobytes.
const MAX_LINE: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum HerdrError {
    #[error("herdr is not reachable at {0}: {1}")]
    Unreachable(String, String),
    #[error("herdr refused: {0}")]
    Refused(String),
    #[error("herdr answered something unreadable: {0}")]
    Unreadable(String),
}

/// Where herdr's socket is: the one named, else the pane's, else the default session's.
pub fn socket_path(named: Option<&Path>) -> PathBuf {
    choose_socket(
        named,
        std::env::var_os("HERDR_SOCKET_PATH").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

/// `socket_path`'s choice with its inputs given, so a test needs no environment.
fn choose_socket(named: Option<&Path>, pane: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    if let Some(p) = named {
        return p.to_path_buf();
    }
    if let Some(p) = pane {
        return p;
    }
    home.unwrap_or_default().join(".config/herdr/herdr.sock")
}

/// One answer line read: the result, or herdr's own refusal.
pub fn parse_answer(line: &str) -> Result<serde_json::Value, HerdrError> {
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| HerdrError::Unreadable(e.to_string()))?;
    if let Some(err) = v.get("error") {
        let code = err["code"].as_str().unwrap_or("error");
        let message = err["message"].as_str().unwrap_or("");
        let mut why = format!("{code}: {message}");
        truncate_at_boundary(&mut why, 300);
        return Err(HerdrError::Refused(why));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| HerdrError::Unreadable("no result".into()))
}

/// Cuts `s` to at most `max` bytes without splitting a character: `String::truncate` panics inside one.
fn truncate_at_boundary(s: &mut String, max: usize) {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
}

fn unreachable(socket: &Path, e: impl ToString) -> HerdrError {
    HerdrError::Unreachable(socket.display().to_string(), e.to_string())
}

#[cfg(unix)]
/// Opens the socket and sends one request. The connection stays whole: herdr ends a subscription when the client
/// closes its writing side.
async fn send(socket: &Path, body: serde_json::Value) -> Result<BufReader<UnixStream>, HerdrError> {
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(|e| unreachable(socket, e))?;
    stream
        .write_all(format!("{body}\n").as_bytes())
        .await
        .map_err(|e| unreachable(socket, e))?;
    Ok(BufReader::new(stream))
}

#[cfg(unix)]
async fn read_line(reader: &mut BufReader<UnixStream>) -> Result<Option<String>, HerdrError> {
    let mut line = String::new();
    let n = (&mut *reader)
        .take(MAX_LINE)
        .read_line(&mut line)
        .await
        .map_err(|e| HerdrError::Unreadable(e.to_string()))?;
    Ok((n > 0).then_some(line))
}

#[cfg(unix)]
/// One request, one answer.
pub async fn request(
    socket: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, HerdrError> {
    let call = async {
        let body = serde_json::json!({ "id": "reeve", "method": method, "params": params });
        let mut reader = send(socket, body).await?;
        match read_line(&mut reader).await? {
            Some(line) => parse_answer(&line),
            None => Err(HerdrError::Unreadable("closed without an answer".into())),
        }
    };
    tokio::time::timeout(REQUEST_TIMEOUT, call)
        .await
        .unwrap_or_else(|_| Err(unreachable(socket, "no answer")))
}

/// One agent herdr knows on this machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub pane: String,
    /// Its name in herdr, else its pane id.
    pub label: String,
    /// The kind (`claude`, `codex`, ...).
    pub kind: String,
    pub session: Option<String>,
    /// herdr's lifecycle word: idle, working, blocked, done or unknown.
    pub status: String,
}

/// One agent object as herdr describes it (in `agent.list`, `agent.get` and a `pane_updated` event); `None` for a
/// pane with no agent.
pub fn parse_agent(a: &serde_json::Value) -> Option<Agent> {
    let kind = a["agent"].as_str()?.to_string();
    let pane = a["pane_id"].as_str()?.to_string();
    Some(Agent {
        label: a["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(&pane)
            .to_string(),
        kind,
        session: a["agent_session"]["value"].as_str().map(str::to_string),
        status: a["agent_status"].as_str().unwrap_or("unknown").to_string(),
        pane,
    })
}

/// `agent.list`'s result read; an unreadable entry is left out.
#[cfg(test)]
pub fn parse_agents(result: &serde_json::Value) -> Vec<Agent> {
    result["agents"]
        .as_array()
        .map(|agents| agents.iter().filter_map(parse_agent).collect())
        .unwrap_or_default()
}

#[cfg(unix)]
/// The agent in `pane`, when it holds one.
pub async fn agent(socket: &Path, pane: &str) -> Result<Option<Agent>, HerdrError> {
    let result = request(socket, "agent.get", serde_json::json!({ "target": pane })).await?;
    Ok(parse_agent(&result["agent"]))
}

/// Whether this process runs in a herdr pane, and which: `HERDR_ENV` is `1` and `HERDR_PANE_ID` is set.
pub fn pane_from(lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    (lookup("HERDR_ENV").as_deref() == Some("1"))
        .then(|| lookup("HERDR_PANE_ID"))
        .flatten()
        .filter(|p| !p.trim().is_empty())
}

#[cfg(unix)]
/// The calling pane's agent, when this runs inside herdr and the pane holds one with a session.
pub async fn here() -> Option<Agent> {
    let pane = pane_from(|k| std::env::var(k).ok())?;
    let socket = socket_path(None);
    // A pane moved to another tab or workspace gets a new id; herdr still resolves the old one for panes, not agents.
    let current = request(&socket, "pane.get", serde_json::json!({ "pane_id": pane }))
        .await
        .ok()?;
    let pane = current["pane"]["pane_id"].as_str()?.to_string();
    agent(&socket, &pane)
        .await
        .ok()
        .flatten()
        .filter(|a| a.session.is_some())
}

/// herdr's socket is a Unix one: elsewhere no pane has an agent to ask.
#[cfg(not(unix))]
pub async fn here() -> Option<Agent> {
    None
}

/// The longest session the server takes (reeve_planning's `SESSION_MAX_CHARS`, kb/ADR-0034 R5); the CLI does not
/// depend on that crate.
const SESSION_MAX_CHARS: usize = 200;
/// How long the herdr lookup may take before the comment goes without a session.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

/// The session as the server will take it, trimmed; `None` when it is empty, too long or off one line, so a
/// session herdr hands over can never make the server refuse the comment.
pub fn sendable_session(session: &str) -> Option<String> {
    let s = session.trim();
    let off_the_line = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    (!s.is_empty() && s.chars().count() <= SESSION_MAX_CHARS && !s.chars().any(off_the_line))
        .then(|| s.to_string())
}

/// The calling pane's local agent session (kb/ADR-0034 R5), or `None` outside herdr, with no agent, or when the
/// socket does not answer: a comment then carries none, which is the safe side.
pub async fn local_agent_session() -> Option<String> {
    let agent = tokio::time::timeout(LOOKUP_TIMEOUT, here())
        .await
        .ok()
        .flatten()?;
    agent.session.as_deref().and_then(sendable_session)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Catches: a refusal whose message crosses byte 300 inside a multibyte character panicking the CLI, which
    /// would turn a comment that is only missing its agent mark into a crash.
    #[test]
    fn a_long_multibyte_refusal_is_cut_at_a_character_boundary() {
        // 'å' is 2 bytes, so with the 5-byte prefix "bad: " byte 300 falls inside one.
        let line =
            serde_json::json!({"error": {"code": "bad", "message": "å".repeat(200)}}).to_string();
        let Err(HerdrError::Refused(why)) = parse_answer(&line) else {
            panic!("expected a refusal");
        };
        assert!(why.len() <= 300, "{}", why.len());
        assert!(why.starts_with("bad: å"));
        let mut s = "é".repeat(200);
        truncate_at_boundary(&mut s, 301);
        assert_eq!(s.len(), 300);
    }

    /// Catches: a session looked up outside herdr (`HERDR_ENV` unset or not `1`), or with a blank pane id. Either
    /// would mark a person's comment as an agent's, or query a stranger's socket.
    #[test]
    fn only_a_herdr_pane_is_asked_for_its_agent() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(pane_from(env(&[("HERDR_PANE_ID", "p1")])), None);
        assert_eq!(pane_from(env(&[("HERDR_ENV", "1")])), None);
        assert_eq!(
            pane_from(env(&[("HERDR_ENV", "0"), ("HERDR_PANE_ID", "p1")])),
            None
        );
        assert_eq!(
            pane_from(env(&[("HERDR_ENV", "1"), ("HERDR_PANE_ID", " ")])),
            None
        );
        assert_eq!(
            pane_from(env(&[("HERDR_ENV", "1"), ("HERDR_PANE_ID", "p1")])),
            Some("p1".into())
        );
    }

    /// Catches: a named socket ignored for the pane's, the pane's for the default, or the default misplaced.
    #[test]
    fn the_socket_choice_is_the_named_else_the_panes_else_the_default() {
        let (named, pane, home) = (
            Some(Path::new("/n.sock")),
            Some(PathBuf::from("/p.sock")),
            Some(PathBuf::from("/home/x")),
        );
        assert_eq!(
            choose_socket(named, pane.clone(), home.clone()),
            PathBuf::from("/n.sock")
        );
        assert_eq!(
            choose_socket(None, pane, home.clone()),
            PathBuf::from("/p.sock")
        );
        assert_eq!(
            choose_socket(None, None, home),
            PathBuf::from("/home/x/.config/herdr/herdr.sock")
        );
    }

    /// Catches: a session herdr hands over that the server would refuse, which would fail the whole comment.
    #[test]
    fn only_a_session_the_server_takes_is_sent() {
        assert_eq!(sendable_session("  s1 \n"), Some("s1".into()));
        assert_eq!(sendable_session("   "), None);
        assert_eq!(sendable_session(""), None);
        assert_eq!(sendable_session(&"å".repeat(200)), Some("å".repeat(200)));
        assert_eq!(sendable_session(&"å".repeat(201)), None);
        assert_eq!(sendable_session("a\u{1b}b"), None);
        assert_eq!(sendable_session("a\nb"), None);
        assert_eq!(sendable_session("a\u{2028}b"), None);
        assert_eq!(sendable_session("a\u{2029}b"), None);
    }

    #[test]
    fn an_answer_is_its_result_or_herdrs_refusal() {
        assert_eq!(
            parse_answer(r#"{"id":"1","result":{"type":"pong"}}"#).unwrap()["type"],
            "pong"
        );
        assert_eq!(
            parse_answer(
                r#"{"id":"","error":{"code":"agent_blocked","message":"waiting at a dialog"}}"#
            ),
            Err(HerdrError::Refused(
                "agent_blocked: waiting at a dialog".into()
            ))
        );
        assert!(matches!(
            parse_answer("nope"),
            Err(HerdrError::Unreadable(_))
        ));
    }

    #[test]
    fn agents_are_read_with_their_session_and_status_and_named_by_pane_without_a_name() {
        let result = serde_json::json!({"agents":[
            {"agent":"claude","name":null,"pane_id":"w5:p1","agent_status":"done","agent_session":{"value":"s1"}},
            {"agent":"codex","name":"reviewer","pane_id":"w2:p3","agent_status":"working"},
            {"pane_id":"w9:p9"}
        ],"type":"agent_list"});
        let agents = parse_agents(&result);
        assert_eq!(agents.len(), 2);
        assert_eq!(
            agents[0],
            Agent {
                pane: "w5:p1".into(),
                label: "w5:p1".into(),
                kind: "claude".into(),
                session: Some("s1".into()),
                status: "done".into()
            }
        );
        assert_eq!(
            (agents[1].label.as_str(), agents[1].session.as_deref()),
            ("reviewer", None)
        );
    }
}
