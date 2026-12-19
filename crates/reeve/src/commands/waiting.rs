use super::finish;
use crate::client::Client;
use reeve_protocol::WaitingDto;

/// `reeve waiting [--on EMAIL]`: open asks waiting on a person, the caller by default.
pub async fn run(c: &Client, on: Option<String>, json: bool) -> anyhow::Result<i32> {
    let query: Vec<(&str, String)> = on.into_iter().map(|e| ("on", e)).collect();
    Ok(finish(
        c.get_query::<Vec<WaitingDto>>("/waiting", &query).await?,
        json,
        |ws| crate::render::waiting(ws),
    ))
}
