mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use app::mail::{AlertOpened, AlertResolved};
use app::models::{
    Deployment, DeploymentStatus, Framework, GithubInstallation, Project, Role, Site, Team, User,
};
use app::uptime::{self, Kind, Outcome};
use laravel::db::{self, col, values};
use laravel::http::client::{self, HttpFake, Request};
use laravel::mail;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;

/// The site answers 200 through Cloudflare; its container answers with
/// whatever `origin` holds.
fn fake_site(origin: Arc<AtomicU16>) -> HttpFake {
    client::fake()
        .with("www.example.com/*", client::response().status(200))
        .with("app:8000/*", move |_: &Request| {
            client::response().status(origin.load(Ordering::SeqCst))
        })
        .prevent_stray_requests()
}

/// A Next.js site that went live once, in a team with an owner, an admin
/// and a member.
async fn live_site(framework: Framework) -> laravel::Result<(Team, [User; 3], Project, Site)> {
    let (team, owner) = support::member(Role::Owner).await?;
    let admin = User::factory().create().await?;
    support::join(&team, &admin, Role::Admin).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;

    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        framework,
        domain: "www.example.com",
    })
    .await?;
    let installation = GithubInstallation::factory().create().await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "fedcba9876543210fedcba9876543210fedcba98",
        github_installation_id: installation.id,
        finished_at: Timestamp::now(),
    })
    .await?;

    Ok((team, [owner, admin, member], project, site))
}

async fn checks(site_id: i64, kind: &str) -> laravel::Result<u64> {
    db::table("uptime_checks")
        .filter(col("site_id").eq(site_id) & col("kind").eq(kind))
        .count()
        .await
}

async fn open_incidents(site_id: i64) -> laravel::Result<u64> {
    db::table("uptime_incidents")
        .filter(col("site_id").eq(site_id) & col("ended_at").is_null())
        .count()
        .await
}

#[laravel::test]
async fn two_failures_open_an_incident_and_a_good_check_closes_it(
    app: Application,
) -> laravel::Result<()> {
    let origin = Arc::new(AtomicU16::new(502));
    let http = fake_site(origin.clone());
    let mail = mail::fake();
    let (team, [owner, admin, _member], _, site) = live_site(Framework::Nextjs).await?;

    uptime::check_all().await?;
    assert_eq!(checks(site.id, "edge").await?, 1);
    assert_eq!(checks(site.id, "origin").await?, 1);
    http.assert_sent(|request: &Request| {
        request.url().starts_with("http://app:8000/")
            && request.has_header("host", "www.example.com")
    });
    // One failure is a blip, not an outage.
    assert_eq!(open_incidents(site.id).await?, 0);
    mail.assert_nothing_sent();

    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(open_incidents(site.id).await?, 1);
    mail.assert_queued_times::<AlertOpened>(2);
    for user in [&owner, &admin] {
        mail.assert_queued_where::<AlertOpened>(|queued| {
            queued.has_to(user.email.as_str())
                && queued
                    .mailable()
                    .subject_line
                    .ends_with("is down on the droplet")
                && queued.mailable().summary
                    == "www.example.com failed two checks in a row on the droplet: HTTP 502"
        });
    }
    // The five-minute alert check leaves it open, and it's on the team's page.
    app::alerts::reconcile(&[], |key| !app::alerts::is_uptime(key)).await?;
    app.get(format!("/teams/{}/alerts", team.slug))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .has_count("alerts", 1)
        .equals("alerts.0.kind", "origin_down")
        .etc();

    // Still down: no new incident and no new email.
    app.travel(1.minutes());
    uptime::check_all().await?;
    mail.assert_queued_times::<AlertOpened>(2);

    origin.store(200, Ordering::SeqCst);
    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(open_incidents(site.id).await?, 0);
    mail.assert_queued_times::<AlertResolved>(2);

    let summary = uptime::summary(&site).await?;
    assert_eq!(summary.checks.len(), 2);
    assert_eq!(summary.checks[0].up, Some(true));
    assert_eq!(summary.checks[0].day, Some(100.0));
    assert_eq!(summary.checks[1].day, Some(25.0));
    assert_eq!(summary.incidents.len(), 1);
    assert!(summary.incidents[0].ended_at.is_some());

    Ok(())
}

#[laravel::test]
async fn static_sites_get_only_the_edge_check_and_unreleased_sites_none(
    _app: Application,
) -> laravel::Result<()> {
    let _http = fake_site(Arc::new(AtomicU16::new(200)));
    let (_, _, project, site) = live_site(Framework::Astro).await?;
    let unreleased = create!(Site::factory() {
        project_id: project.id,
        domain: "new.example.com",
    })
    .await?;

    uptime::check_all().await?;

    assert_eq!(checks(site.id, "edge").await?, 1);
    assert_eq!(checks(site.id, "origin").await?, 0);
    assert_eq!(checks(unreleased.id, "edge").await?, 0);

    Ok(())
}

#[laravel::test]
async fn a_cloudflare_challenge_says_nothing_about_the_site(
    _app: Application,
) -> laravel::Result<()> {
    let site = create!(Site::factory() { domain: "www.example.com" }).await?;
    let _http = client::fake().with(
        "www.example.com/*",
        client::response()
            .status(403)
            .header("cf-mitigated", "challenge"),
    );
    assert_eq!(uptime::check(Kind::Edge, &site).await, Outcome::Challenged);

    let _http = client::fake().with("www.example.com/*", client::failed_connection());
    assert!(matches!(
        uptime::check(Kind::Edge, &site).await,
        Outcome::Down { status: None, .. }
    ));

    Ok(())
}

#[laravel::test]
async fn a_chosen_page_has_to_exist_and_say_the_right_thing(
    app: Application,
) -> laravel::Result<()> {
    let (team, [_, _, member], project, site) = live_site(Framework::Nextjs).await?;
    app.put(format!(
        "/teams/{}/projects/{}/sites/{}/monitoring",
        team.slug, project.slug, site.slug
    ))
    .acting_as(&member)
    .json(json!({ "uptime_path": "/health", "uptime_text": "Add to cart", "alert_requests": 900 }))
    .await
    .assert_redirect();
    let site = Site::find_or_fail(site.id).await?;
    assert_eq!(site.alert_requests, Some(900));
    assert_eq!(site.alert_error_percent, None);

    for (status, body, reason) in [
        (200, "<b>Add to cart</b>", None),
        (200, "<b>Add&nbsp;to</b>\n  cart", None),
        (404, "Add to cart", Some("HTTP 404")),
        (
            200,
            "Sorry",
            Some("/health answered, but without \"Add to cart\""),
        ),
    ] {
        let _http = client::fake()
            .with(
                "www.example.com/health",
                client::response().status(status).body(body),
            )
            .prevent_stray_requests();
        match (uptime::check(Kind::Edge, &site).await, reason) {
            (Outcome::Up { .. }, None) => {}
            (Outcome::Down { reason, .. }, Some(expected)) => assert_eq!(reason, expected),
            (outcome, _) => panic!("{status} {body}: {outcome:?}"),
        }
    }
    Ok(())
}

#[laravel::test]
async fn old_checks_are_pruned_and_the_site_page_loads_uptime(
    app: Application,
) -> laravel::Result<()> {
    let _http = fake_site(Arc::new(AtomicU16::new(200)));
    let (team, [owner, ..], project, site) = live_site(Framework::Astro).await?;
    db::table("uptime_checks")
        .insert(values! {
            site_id: site.id,
            kind: "edge",
            host: "www.example.com",
            checked_at: laravel::now().minus(31.days()).timestamp(),
            up: false,
        })
        .await?;
    uptime::check_all().await?;

    assert_eq!(uptime::prune().await?, 1);
    assert_eq!(checks(site.id, "edge").await?, 1);

    let page = app
        .get(format!(
            "/teams/{}/projects/{}/sites/{}",
            team.slug, project.slug, site.slug
        ))
        .acting_as(&owner)
        .await
        .assert_inertia();
    page.missing("uptime")
        .deferred("default", &["traffic", "uptime", "resources", "capacity"]);
    page.load_deferred_props()
        .await
        .has_count("uptime.checks", 1)
        .equals("uptime.checks.0.kind", "edge")
        .equals("uptime.checks.0.up", true);

    Ok(())
}

#[laravel::test]
async fn a_new_domain_starts_with_a_clean_slate(app: Application) -> laravel::Result<()> {
    let origin = Arc::new(AtomicU16::new(502));
    let _http = client::fake()
        .with("www.example.com/*", client::response().status(200))
        .with("shop.example.com/*", client::response().status(503))
        .with("app:8000/*", move |_: &Request| {
            client::response().status(origin.load(Ordering::SeqCst))
        })
        .prevent_stray_requests();
    let mail = mail::fake();
    let (_, _, _, mut site) = live_site(Framework::Astro).await?;

    // www.example.com is up, so there's nothing open.
    uptime::check_all().await?;

    // One failure on the old domain and one on the new aren't two in a row.
    db::table("uptime_checks")
        .filter(col("site_id").eq(site.id))
        .update(values! { up: false })
        .await?;
    db::table("sites")
        .filter(col("id").eq(site.id))
        .update(values! { domain: "shop.example.com" })
        .await?;
    site.domain = Some("shop.example.com".into());
    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(open_incidents(site.id).await?, 0);

    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(open_incidents(site.id).await?, 1);
    mail.assert_queued_where::<AlertOpened>(|queued| {
        queued.mailable().summary.contains("shop.example.com")
    });

    // Moving on from a domain that's down says nothing about the site being
    // back up.
    db::table("sites")
        .filter(col("id").eq(site.id))
        .update(values! { domain: "www.example.com" })
        .await?;
    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(open_incidents(site.id).await?, 0);
    let open = db::table("alerts")
        .filter(col("resolved_at").is_null())
        .count()
        .await?;
    assert_eq!(open, 0);
    mail.assert_queued_times::<AlertResolved>(0);

    // The page reads only the new domain's checks.
    let summary = uptime::summary(&site).await?;
    assert_eq!(summary.checks[0].up, Some(false));
    assert_eq!(summary.checks[0].day, Some(0.0));

    Ok(())
}

#[laravel::test]
async fn an_outage_reaches_the_teams_channels_and_can_be_muted(
    app: Application,
) -> laravel::Result<()> {
    let posts = Arc::new(AtomicU16::new(0));
    let seen = posts.clone();
    let _http = client::fake()
        .with("www.example.com/*", client::response().status(503))
        .with("hooks.slack.com/*", move |_: &Request| {
            seen.fetch_add(1, Ordering::SeqCst);
            client::response().body("ok")
        })
        .prevent_stray_requests();
    let mail = mail::fake();
    let (team, _, _, site) = live_site(Framework::Astro).await?;
    create!(app::models::AlertChannel {
        team_id: team.id,
        kind: app::models::ChannelKind::Slack,
        name: "#client-alerts",
        url: "https://hooks.slack.com/services/T0/B0/x".to_string(),
        secret: String::new(),
    })
    .await?;

    uptime::check_all().await?;
    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    mail.assert_queued_times::<AlertOpened>(2);

    // A muted outage stays quiet the next time.
    db::table("alerts").delete().await?;
    db::table("alert_mutes")
        .insert(values! {
            key: format!("site:{}:down", site.id),
            muted_until: laravel::now().plus(1.hours()).timestamp(),
        })
        .await?;
    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(posts.load(Ordering::SeqCst), 1);

    Ok(())
}

#[laravel::test]
async fn the_home_page_shows_how_every_site_is_doing(app: Application) -> laravel::Result<()> {
    let (team, viewer) = support::member(Role::Viewer).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let shop = create!(Site::factory() {
        project_id: project.id,
        name: "Shop",
        domain: "Shop.acme.test",
    })
    .await?;
    create!(Site::factory() { project_id: project.id, name: "Blog" }).await?;
    // Another team's site stays out.
    Site::factory().create().await?;

    let (up, down) = (
        Outcome::Up {
            status: 200,
            ms: 100,
        },
        Outcome::Down {
            status: Some(500),
            ms: Some(300),
            reason: "HTTP 500".into(),
        },
    );
    for outcome in [&up, &up, &up, &down] {
        uptime::record(&shop, Kind::Edge, outcome).await?;
    }
    for (pull_request, message) in [(None, "Fix the cart\n\nDetails"), (Some(7), "A preview")] {
        create!(app::models::Deployment {
            site_id: shop.id,
            status: app::models::DeploymentStatus::Ready,
            trigger: "push",
            branch: "main",
            commit_sha: "a1",
            commit_message: message,
            pull_request,
        })
        .await?;
    }

    app.get(format!("/teams/{}/projects", team.slug))
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_inertia()
        .has_count("sites", 2)
        .equals("sites.0.name", "Blog")
        .equals("sites.0.up", serde_json::Value::Null)
        .equals("sites.0.deployment_status", serde_json::Value::Null)
        .equals("sites.1.up", false)
        .equals("sites.1.uptime", 75.0)
        .equals("sites.1.response_ms", 150)
        .equals("sites.1.open_alerts", 0)
        .equals("sites.1.deployment_message", "Fix the cart")
        .etc();

    let jump: serde_json::Value = app
        .get(format!("/teams/{}/jump", team.slug))
        .acting_as(&viewer)
        .await
        .assert_ok()
        .json();
    let labels: Vec<_> = jump
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(labels, ["Blog".to_string(), "Shop".into(), project.name]);
    Ok(())
}
