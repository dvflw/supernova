use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// How a channel is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    /// A Slack incoming webhook, which posts to the channel picked when it
    /// was made.
    Slack,
    /// A Discord channel's webhook, which posts to that channel (or to a
    /// thread in it, with `?thread_id=` on the URL).
    Discord,
    /// Any HTTPS endpoint, sent signed JSON.
    Webhook,
}

/// Where a team's alerts (or, with no team, the droplet's) go besides email.
/// The URL and secret are stored encrypted and never sent to the browser.
#[model]
pub struct AlertChannel {
    pub id: i64,
    pub team_id: Option<i64>,
    pub kind: ChannelKind,
    pub name: String,
    #[serde(skip)]
    pub url: Encrypted<String>,
    #[serde(skip)]
    pub secret: Encrypted<String>,
    pub last_sent_at: Option<Timestamp>,
    pub last_error: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AlertChannel {
    /// A team's channels, or with `None` the droplet's, oldest first.
    pub async fn all_for(team_id: Option<i64>) -> laravel::Result<Vec<AlertChannel>> {
        let query = AlertChannel::query();
        let query = match team_id {
            Some(id) => query.filter(AlertChannel::team_id.eq(id)),
            None => query.filter(AlertChannel::team_id.is_null()),
        };
        query.order_by(AlertChannel::id.asc()).get().await
    }
}
