//! What a team's Alerts page and Settings → Server share: adding, testing
//! and removing alert channels, and muting alerts. Callers check who may do
//! it (team admins, or Supernova's admins for the droplet) first.

use std::collections::HashMap;

use laravel::db::{self, FromRow, col};
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::alert_channels;
use crate::alerts::Listed;
use crate::models::{AlertChannel, ChannelKind};

/// More than this is a sign something's wrong, not a need.
pub const MAX_CHANNELS: usize = 10;
/// The longest an alert can be muted for, a week.
pub const MAX_MUTE_HOURS: i64 = 168;

#[laravel::input]
#[validate(authenticated)]
pub struct ChannelForm {
    pub kind: ChannelKind,
    #[validate(required, max_length(64))]
    pub name: String,
    #[validate(required, max_length(2048))]
    pub url: String,
    /// Signs webhook bodies; Slack and Discord channels have none.
    #[validate(max_length(256))]
    pub secret: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct MuteForm {
    /// 0 unmutes.
    #[validate(min_value(0), max_value(168))]
    pub hours: i64,
}

#[derive(Deserialize)]
pub struct ChannelParams {
    pub channel: i64,
}

#[derive(Deserialize)]
pub struct AlertParams {
    pub alert: i64,
}

/// A channel as the browser sees it: never its URL or secret.
pub fn channel_json(channel: &AlertChannel) -> Value {
    json!({
        "id": channel.id,
        "kind": channel.kind,
        "name": channel.name,
        "last_sent_at": channel.last_sent_at,
        "last_error": channel.last_error,
    })
}

pub async fn channels_json(team_id: Option<i64>) -> laravel::Result<Vec<Value>> {
    Ok(AlertChannel::all_for(team_id)
        .await?
        .iter()
        .map(channel_json)
        .collect())
}

/// Checks and saves a new channel for a team (or the droplet).
pub async fn add_channel(team_id: Option<i64>, form: ChannelForm) -> laravel::Result<AlertChannel> {
    let url = form.url.trim().to_string();
    if let Err(message) = alert_channels::check_url(form.kind, &url) {
        invalid!(url => message);
    }
    let secret = match form.kind {
        ChannelKind::Slack | ChannelKind::Discord => String::new(),
        ChannelKind::Webhook => {
            let secret = form.secret.unwrap_or_default().trim().to_string();
            if secret.chars().count() < 16 {
                invalid!(secret => "Use a secret of at least 16 characters, so the receiver can check each message came from Supernova.");
            }
            secret
        }
    };
    if AlertChannel::all_for(team_id).await?.len() >= MAX_CHANNELS {
        invalid!(name => format!("You can have up to {MAX_CHANNELS} channels."));
    }
    create!(AlertChannel {
        team_id: team_id,
        kind: form.kind,
        name: form.name.trim().to_string(),
        url: url,
        secret: secret,
    })
    .await
}

/// The channel with this id, if it belongs to the team (or the droplet).
pub async fn find_channel(team_id: Option<i64>, id: i64) -> laravel::Result<AlertChannel> {
    match AlertChannel::find(id).await? {
        Some(channel) if channel.team_id == team_id => Ok(channel),
        _ => Err(laravel::abort(404)),
    }
}

/// An alert's key and site, for muting.
#[derive(FromRow)]
pub struct AlertRef {
    pub key: String,
    pub site_id: Option<i64>,
    pub title: String,
}

pub async fn find_alert(id: i64) -> laravel::Result<AlertRef> {
    let alert: Option<AlertRef> = db::table("alerts")
        .select(["key", "site_id", "title"])
        .filter(col("id").eq(id))
        .first()
        .await?;
    alert.ok_or_else(|| laravel::abort(404))
}

/// When a mute of `hours` would end, or `None` to unmute.
pub fn mute_end(hours: i64) -> Option<Timestamp> {
    (hours > 0).then(|| {
        laravel::now()
            .plus(hours.min(MAX_MUTE_HOURS).hours())
            .timestamp()
    })
}

/// "for 1 hour", "for 24 hours".
pub fn mute_label(hours: i64) -> String {
    match hours {
        1 => "for an hour".into(),
        24 => "for a day".into(),
        168 => "for a week".into(),
        _ => format!("for {hours} hours"),
    }
}

/// Each listed alert as JSON with when its mute ends, if it's muted.
pub async fn with_mutes(
    alerts: Vec<Listed>,
    extra: impl Fn(&Listed) -> Value,
) -> laravel::Result<Vec<Value>> {
    let keys: Vec<&str> = alerts.iter().map(|alert| alert.key.as_str()).collect();
    let muted: HashMap<String, Timestamp> = crate::alerts::muted_until(&keys).await?;
    Ok(alerts
        .iter()
        .map(|alert| {
            let mut value = json!({
                "id": alert.id,
                "kind": alert.kind,
                "title": alert.title,
                "summary": alert.summary,
                "opened_at": alert.opened_at,
                "resolved_at": alert.resolved_at,
                "muted_until": muted.get(&alert.key),
            });
            if let (Value::Object(value), Value::Object(extra)) = (&mut value, extra(alert)) {
                value.extend(extra);
            }
            value
        })
        .collect())
}
