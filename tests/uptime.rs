mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use app::mail::{SiteDown, SiteRecovered};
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
    let (_, [owner, admin, _member], _, site) = live_site(Framework::Nextjs).await?;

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
    mail.assert_queued_times::<SiteDown>(2);
    for user in [&owner, &admin] {
        mail.assert_queued_where::<SiteDown>(|queued| {
            queued.has_to(user.email.as_str())
                && queued.mailable().reason == "HTTP 502"
                && queued.mailable().checked == "on the droplet"
        });
    }

    // Still down: no new incident and no new email.
    app.travel(1.minutes());
    uptime::check_all().await?;
    mail.assert_queued_times::<SiteDown>(2);

    origin.store(200, Ordering::SeqCst);
    app.travel(1.minutes());
    uptime::check_all().await?;
    assert_eq!(open_incidents(site.id).await?, 0);
    mail.assert_queued_times::<SiteRecovered>(2);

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
    let _http = client::fake().with(
        "www.example.com/*",
        client::response()
            .status(403)
            .header("cf-mitigated", "challenge"),
    );
    assert_eq!(
        uptime::check(Kind::Edge, "www.example.com").await,
        Outcome::Challenged
    );

    let _http = client::fake().with("www.example.com/*", client::failed_connection());
    assert!(matches!(
        uptime::check(Kind::Edge, "www.example.com").await,
        Outcome::Down { status: None, .. }
    ));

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
    mail.assert_queued_where::<SiteDown>(|queued| queued.mailable().domain == "shop.example.com");

    // The page reads only the new domain's checks.
    let summary = uptime::summary(&site).await?;
    assert_eq!(summary.checks[0].up, Some(false));
    assert_eq!(summary.checks[0].day, Some(0.0));

    Ok(())
}
