use super::finish;
use crate::client::Client;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum Ask {
    /// Withdraw an open ask (yours, or any as an admin). Withdrawing an ask that is already answered or withdrawn is
    /// refused with the server's message, as a retry whose first response was lost is.
    Withdraw {
        /// The ask's comment id, as `comment ls` shows it.
        id: i64,
    },
}

pub async fn run(c: &Client, cmd: Ask, json: bool) -> anyhow::Result<i32> {
    Ok(match cmd {
        Ask::Withdraw { id } => finish(
            c.post::<reeve_protocol::Empty>(&format!("/asks/{id}/withdraw"), serde_json::json!({}))
                .await?,
            json,
            |_| format!("withdrew ask #{id}"),
        ),
    })
}
