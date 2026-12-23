//! Sending alerts to Discord, Slack and webhooks, besides email.
//!
//! A channel belongs to a team (its sites' alerts) or to no team (the
//! droplet's own alerts). Each check sends every channel one message with
//! everything that opened or cleared since the last, so a bad minute is one
//! post rather than ten. Sends are attempted once: a failure is recorded on
//! the channel and shown where it's set up, and never holds up the emails.
//! Webhooks connect only to the public addresses their host resolved to
//! when checked, so DNS rebinding can't point them at the droplet.
//!
//! Webhook bodies are JSON, signed like this:
//!
//! ```text
//! X-Supernova-Signature: t=1797465600,v1=<hex HMAC-SHA256 of "1797465600.<body>">
//! ```

use std::net::{IpAddr, SocketAddr};

use hmac::{Hmac, KeyInit, Mac};
use laravel::http::client::{self, reqwest};
use laravel::model::update;
use laravel::prelude::*;
use laravel::slack::{self, Button, Message, Section};
use laravel::time::Timestamp;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::models::{AlertChannel, ChannelKind};

/// Discord refuses more than 10 embeds and Slack more than 50 blocks; a long
/// list links to the dashboard.
pub const MAX_LISTED: usize = 10;
/// Discord's limit on the text of all of a message's embeds together.
const DISCORD_EMBED_TEXT: usize = 6_000;
/// Red for an open alert, green for a cleared one.
const DISCORD_OPEN: u32 = 0xDC2626;
const DISCORD_CLEARED: u32 = 0x16A34A;

/// An alert that opened or cleared, as channels tell it.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub id: i64,
    pub key: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    /// The site's page, or Settings → Server.
    pub url: String,
    pub opened_at: Timestamp,
    pub resolved_at: Option<Timestamp>,
    /// How long a cleared alert lasted, such as "25 minutes".
    pub lasted: Option<String>,
}

impl Notice {
    pub fn opened(&self) -> bool {
        self.resolved_at.is_none()
    }
}

/// One message's worth: a heading, what changed, and where to see it all.
#[derive(Clone, Debug)]
pub struct Batch<'a> {
    pub heading: &'a str,
    pub notices: &'a [Notice],
    /// The team's Alerts page or Settings → Server.
    pub link: &'a str,
}

/// Why a URL can't be a channel's, or `Ok`.
pub fn check_url(kind: ChannelKind, url: &str) -> Result<(), String> {
    let parsed =
        reqwest::Url::parse(url.trim()).map_err(|_| "That isn't a full URL.".to_string())?;
    if parsed.scheme() != "https" {
        return Err("Use an https:// URL.".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Put credentials in the secret, not the URL.".into());
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    match kind {
        ChannelKind::Slack => {
            if host != "hooks.slack.com" {
                return Err(
                    "Paste the incoming webhook URL Slack gave you (https://hooks.slack.com/…)."
                        .into(),
                );
            }
        }
        ChannelKind::Discord => {
            if !is_discord_webhook(&host, parsed.path()) {
                return Err(
                    "Paste the webhook URL Discord gave you (https://discord.com/api/webhooks/…)."
                        .into(),
                );
            }
        }
        ChannelKind::Webhook => {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = host.parse::<IpAddr>() {
                if !is_public(ip) {
                    return Err("That address isn't on the public internet.".into());
                }
            } else if !host.contains('.')
                || host == "localhost"
                || [".localhost", ".local", ".internal", ".lan", ".home.arpa"]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
            {
                return Err("Use a public hostname.".into());
            }
        }
    }
    Ok(())
}

/// Whether a URL is a Discord webhook's own address:
/// `/api/webhooks/<id>/<token>`, perhaps with an API version. Its `/slack`
/// and `/github` variants take other bodies, so they're refused.
fn is_discord_webhook(host: &str, path: &str) -> bool {
    if ![
        "discord.com",
        "discordapp.com",
        "ptb.discord.com",
        "canary.discord.com",
    ]
    .contains(&host)
    {
        return false;
    }
    let Some(rest) = path.strip_prefix("/api/") else {
        return false;
    };
    let mut parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    if parts[0]
        .strip_prefix('v')
        .is_some_and(|version| version.parse::<u8>().is_ok())
    {
        parts.remove(0);
    }
    matches!(parts[..], ["webhooks", id, token]
        if id.parse::<u64>().is_ok() && !token.is_empty())
}

/// Whether an address is reachable from the internet at large, so a webhook
/// can't be pointed at the droplet's own services.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_documentation()
                // Shared address space (carrier-grade NAT).
                || (a == 100 && (64..128).contains(&b))
                || a == 0)
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = ip.segments()[0];
            !(ip.is_loopback()
                || ip.is_unspecified()
                // Unique local (fc00::/7) and link-local (fe80::/10).
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80)
        }
    }
}

/// Where a webhook may connect: its host and the public addresses it
/// resolves to now. The request is pinned to these, so a name that answers
/// with a public address here and a private one a moment later (DNS
/// rebinding) can't reach the droplet. An IP literal needs no pinning.
async fn pinned_addresses(url: &str) -> Result<Option<(String, Vec<SocketAddr>)>, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "That isn't a full URL.".to_string())?;
    let Some(host) = parsed.host_str() else {
        return Err("That URL has no host.".into());
    };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<IpAddr>().is_ok() {
        // check_url already refused private literals.
        return Ok(None);
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((bare, port))
        .await
        .map_err(|_| format!("Couldn't look up {bare}."))?
        .collect();
    if addresses.is_empty() {
        return Err(format!("Couldn't look up {bare}."));
    }
    if addresses.iter().any(|address| !is_public(address.ip())) {
        return Err("That host points at a private address.".into());
    }
    Ok(Some((bare.to_string(), addresses)))
}

/// The Slack message for a batch.
pub fn slack_message(batch: &Batch<'_>) -> Message {
    let mut message = Message::new(batch.heading).header(truncate(batch.heading, 150));
    for notice in batch.notices.iter().take(MAX_LISTED) {
        let (icon, detail) = if notice.opened() {
            (":red_circle: Open", truncate(&notice.summary, 2_000))
        } else {
            let lasted = notice.lasted.as_deref().unwrap_or("a while");
            (":large_green_circle: Cleared", format!("Lasted {lasted}."))
        };
        message = message.section(Section::new(slack::markdown!(
            "{}  {}\n{}",
            slack::Markdown::raw(format!("*{icon}*")),
            slack::link(notice.url.as_str(), truncate(&notice.title, 200)),
            detail,
        )));
    }
    if batch.notices.len() > MAX_LISTED {
        message = message.context([format!(
            "And {} more on Supernova.",
            batch.notices.len() - MAX_LISTED
        )]);
    }
    message.actions([Button::link("Open Supernova", batch.link)])
}

/// The Discord message for a batch: an embed per alert, red or green.
///
/// Links go in the text rather than each embed's `url`, because Discord
/// shows only the first of several embeds with the same URL, and one site
/// can have several alerts.
pub fn discord_message(batch: &Batch<'_>) -> Value {
    let listed = batch.notices.len().min(MAX_LISTED);
    let share = DISCORD_EMBED_TEXT / listed.max(1);
    let embeds: Vec<Value> = batch
        .notices
        .iter()
        .take(MAX_LISTED)
        .map(|notice| {
            let (status, color, detail, at) = if notice.opened() {
                (
                    "Open",
                    DISCORD_OPEN,
                    notice.summary.clone(),
                    notice.opened_at,
                )
            } else {
                let lasted = notice.lasted.as_deref().unwrap_or("a while");
                (
                    "Cleared",
                    DISCORD_CLEARED,
                    format!("Lasted {lasted}."),
                    notice.resolved_at.unwrap_or(notice.opened_at),
                )
            };
            let title = escape_discord(&format!("{status}: {}", notice.title), 200);
            let link = format!("\n[Open in Supernova]({})", notice.url);
            let room = share
                .saturating_sub(title.chars().count() + link.chars().count())
                .min(2_000);
            json!({
                "title": title,
                "description": format!("{}{link}", escape_discord(&detail, room)),
                "color": color,
                "timestamp": at,
            })
        })
        .collect();

    let mut content = format!("**{}**", escape_discord(batch.heading, 300));
    if batch.notices.len() > listed {
        content.push_str(&format!(
            "\nAnd {} more on Supernova.",
            batch.notices.len() - listed
        ));
    }
    // Angle brackets keep Discord from adding a preview of the dashboard.
    content.push_str(&format!("\n[See all alerts](<{}>)", batch.link));
    json!({
        "content": content,
        "embeds": embeds,
        // Nothing in a site's name or an error can ping anyone.
        "allowed_mentions": { "parse": [] },
    })
}

/// Text with Discord's formatting characters escaped, at most `max`
/// characters long including the escapes.
fn escape_discord(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut length = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let special = matches!(
            c,
            '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '[' | ']' | '#' | '@'
        );
        let width = 1 + usize::from(special);
        // Room for the ellipsis, unless this is the last character.
        let reserve = usize::from(chars.peek().is_some());
        if length + width + reserve > max {
            if length < max {
                out.push('…');
            }
            break;
        }
        if special {
            out.push('\\');
        }
        out.push(c);
        length += width;
    }
    out
}

/// The JSON a webhook receives for a batch.
pub fn webhook_body(batch: &Batch<'_>) -> Value {
    let alerts: Vec<Value> = batch
        .notices
        .iter()
        .map(|notice| {
            json!({
                "id": notice.id,
                "key": notice.key,
                "kind": notice.kind,
                "status": if notice.opened() { "open" } else { "resolved" },
                "title": notice.title,
                "summary": notice.summary,
                "url": notice.url,
                "opened_at": notice.opened_at,
                "resolved_at": notice.resolved_at,
            })
        })
        .collect();
    json!({
        "event": "alerts",
        "heading": batch.heading,
        "url": batch.link,
        "alerts": alerts,
    })
}

/// The `X-Supernova-Signature` header for a body sent at `timestamp`.
pub fn signature(secret: &str, timestamp: i64, body: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    format!(
        "t={timestamp},v1={}",
        hex::encode(mac.finalize().into_bytes())
    )
}

/// Sends a batch to every channel of a team (or, with `None`, the droplet).
pub async fn deliver(team_id: Option<i64>, batch: &Batch<'_>) -> laravel::Result<()> {
    for mut channel in AlertChannel::all_for(team_id).await? {
        let payload = match channel.kind {
            ChannelKind::Slack => serde_json::to_value(slack_message(batch))?,
            ChannelKind::Discord => discord_message(batch),
            ChannelKind::Webhook => webhook_body(batch),
        };
        let result = post(&channel, &payload).await;
        record(&mut channel, result).await?;
    }
    Ok(())
}

/// Sends a channel a message saying it's connected, and records the result.
pub async fn send_test(channel: &mut AlertChannel) -> laravel::Result<Result<(), String>> {
    let payload = match channel.kind {
        ChannelKind::Slack => serde_json::to_value(Message::new(
            "Supernova is connected. Alerts will be posted here.",
        ))?,
        ChannelKind::Discord => json!({
            "content": "Supernova is connected. Alerts will be posted here.",
            "allowed_mentions": { "parse": [] },
        }),
        ChannelKind::Webhook => json!({ "event": "test", "alerts": [] }),
    };
    let result = post(channel, &payload).await;
    record(channel, result.clone()).await?;
    Ok(result)
}

async fn record(channel: &mut AlertChannel, result: Result<(), String>) -> laravel::Result<()> {
    match result {
        Ok(()) => {
            let now = laravel::now().timestamp();
            update!(channel {
                last_sent_at: Some(now),
                last_error: None::<String>
            })
            .await?;
        }
        Err(error) => {
            // The URL is the credential, so it never goes in the log.
            tracing::warn!(channel = channel.id, %error, "couldn't send an alert to a channel");
            update!(channel {
                last_error: Some(error)
            })
            .await?;
        }
    }
    Ok(())
}

/// Posts JSON to the channel, signed for webhooks, without following
/// redirects (which could lead anywhere).
async fn post(channel: &AlertChannel, payload: &Value) -> Result<(), String> {
    let url = channel.url.as_str();
    check_url(channel.kind, url)?;
    // Slack's and Discord's hosts are fixed; a webhook's is pinned to what was checked.
    let pinned = match channel.kind {
        ChannelKind::Slack | ChannelKind::Discord => None,
        ChannelKind::Webhook => pinned_addresses(url).await?,
    };
    let url = match channel.kind {
        ChannelKind::Discord => discord_url(url)?,
        ChannelKind::Slack | ChannelKind::Webhook => url.to_string(),
    };
    let body = payload.to_string();
    let mut request = client::post(url)
        .configure_transport(move |transport| {
            let transport = transport.redirect(reqwest::redirect::Policy::none());
            match &pinned {
                Some((host, addresses)) => transport.resolve_to_addrs(host, addresses),
                None => transport,
            }
        })
        .timeout(10.seconds())
        .header("user-agent", "Supernova-Alerts/1");
    if channel.kind == ChannelKind::Webhook {
        let now = laravel::now().timestamp().as_second();
        request = request.header(
            "x-supernova-signature",
            signature(channel.secret.as_str(), now, &body),
        );
    }
    let response = request
        .body(body, "application/json")
        .await
        .map_err(|error| match error.is_timeout() {
            true => "It didn't answer within 10 seconds.".to_string(),
            false => "Couldn't connect to it.".to_string(),
        })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let hint = match (channel.kind, status) {
            (ChannelKind::Slack, 403 | 404 | 410) => {
                " Slack no longer accepts this webhook; make a new one."
            }
            (ChannelKind::Discord, 401 | 403 | 404) => {
                " Discord no longer accepts this webhook; make a new one."
            }
            (ChannelKind::Discord, 429) => " Discord is limiting how often this webhook can post.",
            _ => "",
        };
        return Err(format!("It answered {status}.{hint}"));
    }
    Ok(())
}

/// A Discord webhook's URL with `wait=true`, without which Discord doesn't
/// say when a message wasn't saved. Other parameters, such as `thread_id`,
/// are kept.
fn discord_url(url: &str) -> Result<String, String> {
    let mut parsed =
        reqwest::Url::parse(url.trim()).map_err(|_| "That isn't a full URL.".to_string())?;
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(name, _)| name != "wait")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    parsed
        .query_pairs_mut()
        .clear()
        .extend_pairs(kept)
        .append_pair("wait", "true");
    Ok(parsed.into())
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_urls_come_from_slack() {
        let slack = ChannelKind::Slack;
        assert!(check_url(slack, "https://hooks.slack.com/services/T0/B0/xyz").is_ok());
        assert!(check_url(slack, "https://example.com/services/T0").is_err());
        assert!(check_url(slack, "http://hooks.slack.com/services/T0").is_err());
    }

    #[test]
    fn discord_urls_are_a_webhooks_own() {
        let discord = ChannelKind::Discord;
        for good in [
            "https://discord.com/api/webhooks/123456789012345678/abc-DEF_9",
            "https://discord.com/api/v10/webhooks/123456789012345678/abc",
            "https://discordapp.com/api/webhooks/123456789012345678/abc",
            "https://canary.discord.com/api/webhooks/123456789012345678/abc/",
            "https://discord.com/api/webhooks/123456789012345678/abc?thread_id=42",
        ] {
            assert!(check_url(discord, good).is_ok(), "{good} should be fine");
        }
        for bad in [
            "http://discord.com/api/webhooks/123/abc",
            "https://discord.com/channels/123/456",
            "https://discord.com/api/webhooks/123",
            "https://discord.com/api/webhooks/123/abc/slack",
            "https://discord.com/api/webhooks/me/abc",
            "https://discord.com.example.com/api/webhooks/123/abc",
            "https://hooks.slack.com/services/T0/B0/xyz",
        ] {
            assert!(check_url(discord, bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn discord_posts_wait_for_an_answer_and_keep_the_thread() {
        let url = "https://discord.com/api/webhooks/1/abc";
        assert_eq!(discord_url(url).unwrap(), format!("{url}?wait=true"));
        assert_eq!(
            discord_url(&format!("{url}?wait=false&thread_id=42")).unwrap(),
            format!("{url}?thread_id=42&wait=true")
        );
    }

    #[test]
    fn webhooks_must_be_public_https() {
        let hook = ChannelKind::Webhook;
        assert!(check_url(hook, "https://alerts.example.com/supernova").is_ok());
        assert!(check_url(hook, "https://203.0.113.9.nip.io/x").is_ok());
        for bad in [
            "http://alerts.example.com/",
            "https://localhost/x",
            "https://app:8000/x",
            "https://127.0.0.1/x",
            "https://10.0.0.5/x",
            "https://169.254.169.254/latest",
            "https://[::1]/x",
            "https://[fd00::1]/x",
            "https://[::ffff:10.0.0.1]/x",
            "https://db.internal/x",
            "https://user:pass@alerts.example.com/",
            "not a url",
        ] {
            assert!(check_url(hook, bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn signatures_cover_the_time_and_body() {
        let one = signature("secret", 100, r#"{"a":1}"#);
        assert!(one.starts_with("t=100,v1="));
        assert_ne!(one, signature("secret", 101, r#"{"a":1}"#));
        assert_ne!(one, signature("secret", 100, r#"{"a":2}"#));
        assert_ne!(one, signature("other", 100, r#"{"a":1}"#));
    }

    fn notice(id: i64, resolved: bool) -> Notice {
        let at: Timestamp = "2026-12-16T15:00:00Z".parse().unwrap();
        Notice {
            id,
            key: format!("site:{id}:traffic"),
            kind: "traffic".into(),
            title: format!("Site <!channel> {id}: traffic spike"),
            summary: "4000 requests in 15 minutes".into(),
            url: format!("https://supernova.test/sites/{id}"),
            opened_at: at,
            resolved_at: resolved.then_some(at),
            lasted: resolved.then(|| "15 minutes".to_string()),
        }
    }

    #[test]
    fn slack_lists_ten_and_escapes_names() {
        let notices: Vec<Notice> = (1..=12).map(|id| notice(id, id % 2 == 0)).collect();
        let batch = Batch {
            heading: "Acme: 6 alerts opened and 6 cleared",
            notices: &notices,
            link: "https://supernova.test/teams/acme/alerts",
        };
        let json = serde_json::to_value(slack_message(&batch)).unwrap();
        let blocks = json["blocks"].as_array().unwrap();
        // Header, ten alerts, "and 2 more", the button.
        assert_eq!(blocks.len(), 13);
        let text = json.to_string();
        assert!(!text.contains("<!channel>"));
        assert!(text.contains("And 2 more on Supernova."));
        assert!(text.contains("Lasted 15 minutes."));
    }

    #[test]
    fn discord_lists_ten_within_its_limits_and_pings_nobody() {
        let mut notices: Vec<Notice> = (1..=12).map(|id| notice(id, id % 2 == 0)).collect();
        for notice in &mut notices {
            notice.title = format!("@everyone **[{}]", "_".repeat(400));
            notice.summary = "*".repeat(5_000);
        }
        let message = discord_message(&Batch {
            heading: "Acme: 6 alerts opened and 6 cleared",
            notices: &notices,
            link: "https://supernova.test/teams/acme/alerts",
        });
        let embeds = message["embeds"].as_array().unwrap();
        assert_eq!(embeds.len(), 10);
        assert_eq!(embeds[0]["color"], DISCORD_OPEN);
        assert_eq!(embeds[1]["color"], DISCORD_CLEARED);
        let length = |value: &Value| value.as_str().unwrap().chars().count();
        assert!(embeds.iter().all(|embed| length(&embed["title"]) <= 256));
        let total: usize = embeds
            .iter()
            .map(|embed| length(&embed["title"]) + length(&embed["description"]))
            .sum();
        assert!(total <= DISCORD_EMBED_TEXT, "{total}");
        assert!(
            embeds[0]["description"]
                .as_str()
                .unwrap()
                .ends_with("[Open in Supernova](https://supernova.test/sites/1)")
        );
        assert!(length(&message["content"]) <= 2_000);
        assert!(
            message["content"]
                .as_str()
                .unwrap()
                .contains("And 2 more on Supernova.")
        );
        assert_eq!(message["allowed_mentions"], json!({ "parse": [] }));
    }

    #[test]
    fn discord_text_is_escaped_and_cut_whole() {
        assert_eq!(escape_discord("a_b", 10), r"a\_b");
        assert_eq!(escape_discord("abc", 3), "abc");
        assert_eq!(escape_discord("abcd", 3), "ab…");
        // Never a lone backslash at the cut.
        assert_eq!(escape_discord("a__", 3), "a…");
    }

    #[test]
    fn webhooks_get_every_alert() {
        let notices = [notice(1, false), notice(2, true)];
        let body = webhook_body(&Batch {
            heading: "Acme: 1 alert opened and 1 cleared",
            notices: &notices,
            link: "https://supernova.test/teams/acme/alerts",
        });
        assert_eq!(body["event"], "alerts");
        assert_eq!(body["alerts"][0]["status"], "open");
        assert_eq!(body["alerts"][1]["status"], "resolved");
        assert_eq!(body["alerts"].as_array().unwrap().len(), 2);
    }
}
