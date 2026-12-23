mod support;

use app::alert_channels;
use app::alerts::{self, Firing};
use app::mail::{AlertDigest, AlertOpened, AlertResolved};
use app::models::{AlertChannel, ChannelKind, Project, Role, Site, Team, User};
use laravel::db::{self, col};
use laravel::http::client::{self, HttpFake, Request};
use laravel::mail;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};

const NOW: &str = "2026-12-16T15:07:00Z";
const SLACK: &str = "https://hooks.slack.com/services/T000/B000/secretpart";
const DISCORD: &str = "https://discord.com/api/webhooks/123456789012345678/secretpart";
// A public address, so the test needs no DNS.
const HOOK: &str = "https://93.184.215.14/supernova";
const SECRET: &str = "a-long-enough-secret";

/// Slack and the webhook both answering 200.
fn fake_channels() -> HttpFake {
    client::fake()
        .with("hooks.slack.com/*", |_: &Request| {
            client::response().body("ok")
        })
        .with("93.184.215.14/*", |_: &Request| {
            client::response().status(204)
        })
        .prevent_stray_requests()
}

/// A team whose owner and admin look after two sites.
async fn team_with_sites() -> laravel::Result<(Team, [User; 2], [Site; 2])> {
    let (team, owner) = support::member(Role::Owner).await?;
    let admin = User::factory().create().await?;
    support::join(&team, &admin, Role::Admin).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let shop = create!(Site::factory() { project_id: project.id, name: "Shop" }).await?;
    let blog = create!(Site::factory() { project_id: project.id, name: "Blog" }).await?;
    Ok((team, [owner, admin], [shop, blog]))
}

fn firing(site: &Site, kind: &'static str) -> Firing {
    Firing {
        key: format!("site:{}:{kind}", site.id),
        site_id: Some(site.id),
        kind,
        title: format!("{}: {kind}", site.name),
        summary: format!("{} is busy", site.name),
        value: 1.0,
    }
}

async fn channel(team: &Team, kind: ChannelKind, url: &str) -> laravel::Result<AlertChannel> {
    create!(AlertChannel {
        team_id: Some(team.id),
        kind,
        name: "Ops",
        url: url,
        secret: if kind == ChannelKind::Webhook {
            SECRET
        } else {
            ""
        },
    })
    .await
}

fn json_body(request: &Request) -> Value {
    serde_json::from_slice(request.body()).unwrap_or(Value::Null)
}

#[laravel::test]
async fn alerts_from_one_check_go_out_as_one_message(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let http = fake_channels();
    let mail = mail::fake();
    let (team, [owner, admin], [shop, blog]) = team_with_sites().await?;
    channel(&team, ChannelKind::Slack, SLACK).await?;
    channel(&team, ChannelKind::Webhook, HOOK).await?;

    let both = [firing(&shop, "traffic"), firing(&blog, "errors")];
    alerts::reconcile(&both, |_| true).await?;
    alerts::send_pending().await?;

    // One email each, listing both, and no single-alert emails.
    mail.assert_queued_times::<AlertDigest>(2);
    mail.assert_queued_times::<AlertOpened>(0);
    for user in [&owner, &admin] {
        mail.assert_queued_where::<AlertDigest>(|queued| {
            queued.has_to(user.email.as_str())
                && queued.mailable().subject_line == format!("{}: 2 alerts opened", team.name)
                && queued.mailable().alerts.len() == 2
        });
    }

    // One Slack post and one signed webhook call, each with both alerts.
    let slack: Vec<Request> = http
        .sent()
        .into_iter()
        .filter(|request| request.url().contains("hooks.slack.com"))
        .collect();
    assert_eq!(slack.len(), 1);
    let text = json_body(&slack[0]).to_string();
    assert!(text.contains("Shop: traffic") && text.contains("Blog: errors"));

    let hooks: Vec<Request> = http
        .sent()
        .into_iter()
        .filter(|request| request.url().contains("93.184.215.14"))
        .collect();
    assert_eq!(hooks.len(), 1);
    let body = std::str::from_utf8(hooks[0].body()).unwrap();
    let signature = hooks[0].header("x-supernova-signature").unwrap();
    let timestamp: i64 = signature
        .strip_prefix("t=")
        .and_then(|rest| rest.split(',').next())
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        signature,
        alert_channels::signature(SECRET, timestamp, body)
    );
    let body = json_body(&hooks[0]);
    assert_eq!(body["alerts"].as_array().unwrap().len(), 2);
    assert_eq!(body["alerts"][0]["status"], "open");

    // Nothing more to send on the next check.
    alerts::send_pending().await?;
    assert_eq!(http.sent().len(), 2);

    // Both clear together: one "cleared" message.
    app.travel(10.minutes());
    alerts::reconcile(&[], |_| true).await?;
    alerts::send_pending().await?;
    mail.assert_queued_where::<AlertDigest>(|queued| {
        queued.mailable().subject_line == format!("{}: 2 alerts cleared", team.name)
    });
    mail.assert_queued_times::<AlertResolved>(0);
    assert_eq!(http.sent().len(), 4);

    let channels = AlertChannel::all_for(Some(team.id)).await?;
    assert!(
        channels
            .iter()
            .all(|channel| channel.last_sent_at.is_some())
    );

    Ok(())
}

#[laravel::test]
async fn a_failing_channel_is_noted_and_doesnt_hold_up_email(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let http = client::fake()
        .with("hooks.slack.com/*", |_: &Request| {
            client::response().status(404).body("no_service")
        })
        .prevent_stray_requests();
    let mail = mail::fake();
    let (team, _, [shop, _]) = team_with_sites().await?;
    let slack = channel(&team, ChannelKind::Slack, SLACK).await?;

    alerts::reconcile(&[firing(&shop, "traffic")], |_| true).await?;
    alerts::send_pending().await?;
    mail.assert_queued_times::<AlertOpened>(2);

    let slack = AlertChannel::find(slack.id).await?.unwrap();
    let error = slack.last_error.unwrap();
    assert!(error.contains("404"), "{error}");
    // The webhook URL is the credential: it never shows up in the error.
    assert!(!error.contains("secretpart"));

    // One try only: the alert counts as sent.
    alerts::send_pending().await?;
    assert_eq!(http.sent().len(), 1);

    Ok(())
}

#[laravel::test]
async fn discord_gets_one_message_and_says_when_its_webhook_is_gone(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let http = client::fake()
        .with("discord.com/*", |request: &Request| {
            // Deleted by the time the alerts clear.
            match json_body(request).to_string().contains("Cleared") {
                true => client::response().status(404),
                false => client::response().json(json!({ "id": "1" })),
            }
        })
        .prevent_stray_requests();
    let _mail = mail::fake();
    let (team, [owner, _], [shop, _]) = team_with_sites().await?;

    // Added through the form, which sends a test message.
    let url = format!("/teams/{}/alert-channels", team.slug);
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "kind": "discord", "name": "Ops", "url": SLACK }))
        .await
        .assert_invalid(&["url"]);
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "kind": "discord", "name": "#alerts", "url": DISCORD }))
        .await
        .assert_redirect();
    assert_eq!(http.sent().len(), 1);
    assert_eq!(http.sent()[0].url(), format!("{DISCORD}?wait=true"));

    // Two alerts on one site are one post with both.
    let both = [firing(&shop, "traffic"), firing(&shop, "errors")];
    alerts::reconcile(&both, |_| true).await?;
    alerts::send_pending().await?;
    assert_eq!(http.sent().len(), 2);
    let body = json_body(&http.sent()[1]);
    assert_eq!(body["embeds"].as_array().unwrap().len(), 2);
    assert_eq!(body["embeds"][0]["title"], "Open: Shop: traffic");
    assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));

    app.travel(10.minutes());
    alerts::reconcile(&[], |_| true).await?;
    alerts::send_pending().await?;
    let [channel] = AlertChannel::all_for(Some(team.id))
        .await?
        .try_into()
        .unwrap();
    let error = channel.last_error.unwrap();
    assert!(
        error.contains("Discord no longer accepts this webhook"),
        "{error}"
    );
    assert!(!error.contains("secretpart"));

    Ok(())
}

#[laravel::test]
async fn a_muted_alert_stays_quiet_even_when_it_fires_again(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let http = fake_channels();
    let mail = mail::fake();
    let (team, [owner, _], [shop, _]) = team_with_sites().await?;
    channel(&team, ChannelKind::Slack, SLACK).await?;
    let traffic = firing(&shop, "traffic");

    alerts::reconcile(std::slice::from_ref(&traffic), |_| true).await?;
    alerts::send_pending().await?;
    mail.assert_queued_times::<AlertOpened>(2);
    let alert: i64 = db::table("alerts").value("id").await?.unwrap();

    // Members can't mute; other teams can't see the alert at all.
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    app.put(format!("/teams/{}/alerts/{alert}/mute", team.slug))
        .acting_as(&member)
        .json(json!({ "hours": 24 }))
        .await
        .assert_forbidden();
    let (other, outsider) = support::member(Role::Owner).await?;
    app.put(format!("/teams/{}/alerts/{alert}/mute", other.slug))
        .acting_as(&outsider)
        .json(json!({ "hours": 24 }))
        .await
        .assert_not_found();

    app.put(format!("/teams/{}/alerts/{alert}/mute", team.slug))
        .acting_as(&owner)
        .json(json!({ "hours": 24 }))
        .await
        .assert_redirect();
    app.get(format!("/teams/{}/alerts", team.slug))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has("alerts.0.muted_until")
        .etc();

    // It clears (quietly) and fires again within the day: still quiet.
    app.travel(10.minutes());
    alerts::reconcile(&[], |_| true).await?;
    alerts::send_pending().await?;
    app.travel(10.minutes());
    alerts::reconcile(std::slice::from_ref(&traffic), |_| true).await?;
    alerts::send_pending().await?;
    mail.assert_queued_times::<AlertOpened>(2);
    mail.assert_queued_times::<AlertResolved>(0);
    assert_eq!(http.sent().len(), 1);

    // A day later it's heard again.
    app.travel(25.hours());
    alerts::reconcile(&[], |_| true).await?;
    alerts::send_pending().await?;
    alerts::reconcile(std::slice::from_ref(&traffic), |_| true).await?;
    alerts::send_pending().await?;
    mail.assert_queued_times::<AlertOpened>(4);

    Ok(())
}

#[laravel::test]
async fn admins_add_channels_that_never_show_their_urls(app: Application) -> laravel::Result<()> {
    let http = fake_channels();
    let (team, [owner, _], _) = team_with_sites().await?;
    let url = format!("/teams/{}/alert-channels", team.slug);

    // Members can't add channels.
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    app.post(&url)
        .acting_as(&member)
        .json(json!({ "kind": "slack", "name": "Ops", "url": SLACK }))
        .await
        .assert_forbidden();

    // Slack URLs come from Slack; webhooks need a public https address and
    // a real secret.
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "kind": "slack", "name": "Ops", "url": "https://example.com/hook" }))
        .await
        .assert_invalid(&["url"]);
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "kind": "webhook", "name": "Ops", "url": "https://169.254.169.254/latest", "secret": SECRET }))
        .await
        .assert_invalid(&["url"]);
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "kind": "webhook", "name": "Ops", "url": HOOK, "secret": "short" }))
        .await
        .assert_invalid(&["secret"]);
    assert_eq!(AlertChannel::all_for(Some(team.id)).await?.len(), 0);

    // Adding one sends it a test message.
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "kind": "slack", "name": "#client-alerts", "url": SLACK }))
        .await
        .assert_redirect();
    let [channel] = AlertChannel::all_for(Some(team.id))
        .await?
        .try_into()
        .unwrap();
    assert_eq!(channel.url.as_str(), SLACK);
    http.assert_sent(|request| request.url() == SLACK);
    assert!(channel.last_sent_at.is_some());

    // The page lists it without its URL.
    let page = app
        .get(format!("/teams/{}/alerts", team.slug))
        .acting_as(&member)
        .await;
    assert!(!page.text().contains("secretpart"));
    page.assert_inertia()
        .has_count("channels", 1)
        .equals("channels.0.name", "#client-alerts")
        .equals("can.manage", false)
        .etc();

    // The droplet's channels are for Supernova's admins only.
    app.post("/settings/server/alert-channels")
        .acting_as(&owner)
        .json(json!({ "kind": "slack", "name": "Ops", "url": SLACK }))
        .await
        .assert_forbidden();
    let mut root = owner.clone();
    update!(root { is_admin: true }).await?;
    app.post("/settings/server/alert-channels")
        .acting_as(&root)
        .json(json!({ "kind": "webhook", "name": "Pager", "url": HOOK, "secret": SECRET }))
        .await
        .assert_redirect();
    assert_eq!(AlertChannel::all_for(None).await?.len(), 1);
    // A team's channel can't be removed through the droplet's routes.
    app.delete(format!("/settings/server/alert-channels/{}", channel.id))
        .acting_as(&root)
        .await
        .assert_not_found();

    // Removing it, and it's gone.
    app.delete(format!("{url}/{}", channel.id))
        .acting_as(&owner)
        .await
        .assert_redirect();
    assert_eq!(
        db::table("alert_channels")
            .filter(col("team_id").eq(team.id))
            .count()
            .await?,
        0
    );

    Ok(())
}
