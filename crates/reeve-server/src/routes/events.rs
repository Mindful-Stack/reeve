//! `GET /api/v1/events`: server-sent activity, by polling the committed activity log every `[events] poll_ms`
//! (default two seconds). No in-process bus, so publishing after commit (kb/ADR-0010 R5) holds trivially and a second
//! instance would also work.
//! Ids become visible in id order because the activity writer holds an advisory lock from the insert to commit.
use crate::{auth::Caller, error::AppError, extract::ApiQuery, state::AppState};
use axum::{
    extract::State,
    http::HeaderMap,
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
};
use chrono::Utc;
use futures_util::StreamExt;
use reeve_activity::{AccountEntries, ActivityFilter};
use serde::Deserialize;
use std::{convert::Infallible, time::Duration};
use utoipa_axum::{router::OpenApiRouter, routes};

const KEEP_ALIVE: Duration = Duration::from_secs(15);
const BATCH: i64 = 500;

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EventsQuery {
    /// Resume after this entry id; `Last-Event-ID` is also honoured and wins when both are present.
    pub after: Option<i64>,
}

#[utoipa::path(get, path = "/events", params(EventsQuery),
    responses((status = 200, description = "text/event-stream: first an `event: cursor` frame carrying the start id, then `event: activity` frames whose `id` is the entry id and whose data is ActivityEntryDto JSON. Account entries (entity type `user`) reach only admins and the account the entry is about.", content_type = "text/event-stream")))]
async fn events(
    State(s): State<AppState>,
    c: Caller,
    headers: HeaderMap,
    ApiQuery(q): ApiQuery<EventsQuery>,
) -> Result<impl IntoResponse, AppError> {
    let resume = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .or(q.after);
    // A resume point above the newest committed entry (a stale client after a restore, or a forged id) would otherwise
    // make the stream silently miss every later write; clamp it. No resume point: start after the newest entry.
    // A database error here is an ordinary 500.
    let newest = s
        .activity
        .max_id()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let start = resume.map_or(newest, |id| id.min(newest));
    // Re-checked every tick (kb/ADR-0015 R5): a revoked, expired or disabled session ends the stream.
    let secret = c.secret().to_string();
    let poll = Duration::from_millis(s.config.events.poll_ms);
    let polls = futures_util::stream::unfold(
        (Position::new(start), s, secret, true),
        move |(mut pos, s, secret, catch_up)| async move {
            // Sleep between polls, except for the first and after a full batch: more rows are probably waiting.
            if !catch_up {
                tokio::time::sleep(poll).await;
            }
            // The browser's EventSource reconnects, gets 401 and goes to sign-in.
            // Every batch re-reads the policy (kb/ADR-0015 R5) and is bounded by the newest id read before it, so an
            // entry written after a demotion never reaches the demoted reader. A removal or a load failure ends it.
            let viewer = match super::activity::Viewer::now(&s, &secret, Utc::now()).await {
                Ok(Some(viewer)) => viewer,
                Ok(None) => return None,
                Err(e) => {
                    tracing::warn!(error = ?e, "event stream ended: the reader could not be checked");
                    return None;
                }
            };
            let after = pos.scan_from(&viewer.accounts);
            // Any read error ends the stream too; the client reconnects with Last-Event-ID and misses nothing.
            let rows = s
                .activity
                .list(ActivityFilter {
                    after_id: Some(after),
                    up_to_id: Some(viewer.ceiling),
                    limit: Some(BATCH),
                    accounts: viewer.accounts,
                    ..Default::default()
                })
                .await
                .ok()?;
            let full = rows.len() as i64 >= BATCH;
            let ids: Vec<i64> = rows.iter().filter_map(|r| r.id).collect();
            pos.scanned(&ids, full, viewer.ceiling);
            let events: Vec<Result<Event, Infallible>> = rows
                .into_iter()
                .map(|r| {
                    let dto = super::activity::to_dto(r);
                    Ok(Event::default()
                        .event("activity")
                        .id(dto.id.to_string())
                        .json_data(&dto)
                        .expect("ActivityEntryDto serialises"))
                })
                .collect();
            Some((futures_util::stream::iter(events), (pos, s, secret, full)))
        },
    )
    .flatten();
    // The first frame is always the cursor, so a client that disconnects before any activity still reconnects with a
    // Last-Event-ID; the client also refetches its views on every (re)connect.
    let cursor = futures_util::stream::once(async move {
        Ok(Event::default()
            .event("cursor")
            .id(start.to_string())
            .data(start.to_string()))
    });
    let sse = Sse::new(cursor.chain(polls))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE).text("keep-alive"));
    // Tell reverse proxies (nginx and friends) not to buffer the stream.
    Ok(([("x-accel-buffering", "no")], sse))
}

/// Where a stream stands. `sent` is the last entry id delivered, the only id the client sees; `scan` is how far the
/// log has been read for this reader, hidden rows included, so an idle member does not read the same hidden tail on
/// every poll. Moving `sent` over hidden rows would show when account entries were written; `scan` never leaves here.
struct Position {
    sent: i64,
    scan: i64,
    accounts: Option<AccountEntries>,
}

impl Position {
    fn new(start: i64) -> Self {
        Self {
            sent: start,
            scan: start,
            accounts: None,
        }
    }

    /// The lower bound of the next batch. A reader whose access changed starts again after the last entry it was
    /// sent: rows it skipped as hidden may be its to see now.
    fn scan_from(&mut self, accounts: &AccountEntries) -> i64 {
        if self.accounts.as_ref() != Some(accounts) {
            self.scan = self.sent;
            self.accounts = Some(accounts.clone());
        }
        self.scan
    }

    /// Records a batch: `ids` were sent, and the log was read up to the last of them when the batch was full (more
    /// may follow), else up to `ceiling`.
    fn scanned(&mut self, ids: &[i64], full: bool, ceiling: i64) {
        if let Some(&last) = ids.last() {
            self.sent = self.sent.max(last);
        }
        self.scan = if full {
            self.sent
        } else {
            self.scan.max(ceiling)
        };
    }
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(events))
}
