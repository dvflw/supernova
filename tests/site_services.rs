mod support;

use app::http::handlers::teams::projects::services;
use app::integrations;
use app::models::{AuditLog, Framework, Project, Role, Site, SiteEnvVar, Team, User};
use app::site_services::{self, Link, Service};
use app::traffic::Range;
use app::{bugsink, umami};
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

fn umami_settings() -> umami::Settings {
    umami::Settings {
        url: "https://stats.test".into(),
        api_key: "umami_secret-1234".into(),
        dashboard_url: Some("https://umami.test".into()),
        script_url: None,
    }
}

fn bugsink_settings() -> bugsink::Settings {
    bugsink::Settings {
        url: "https://errors.test".into(),
        token: "token-5678".into(),
        dashboard_url: Some("https://bugsink.test".into()),
        ingest_url: Some("https://ingest.test".into()),
    }
}

/// Umami with two sites and Bugsink with two pages of projects.
fn fakes() -> HttpFake {
    client::fake()
        .with("stats.test/api/websites/ab-1/stats*", json!({
            "pageviews": "300", "visitors": 120, "visits": 150, "bounces": 60, "totaltime": "9000",
            "comparison": { "pageviews": 200, "visitors": 100 },
        }))
        .with("stats.test/api/websites/ab-1/metrics*", |request: &Request| {
            client::response().json(match request.url().to_string().contains("type=path") {
                true => json!([{ "x": "/", "y": 90 }, { "x": "/menu", "y": "40" }]),
                false => json!([{ "x": "", "y": 70 }, { "x": "duckduckgo.com", "y": 12 }]),
            })
        })
        .with("stats.test/api/websites/ab-1", json!({ "id": "ab-1", "name": "Bakery", "domain": "www.bakery.test" }))
        .with("stats.test/api/websites*", |request: &Request| {
            client::response().json(match request.method().as_str() {
                "POST" => json!({ "id": "ab-9", "name": "New", "domain": "bakery.test" }),
                _ => json!({ "data": [
                    { "id": "ab-1", "name": "Bakery", "domain": "www.bakery.test" },
                    { "id": "ab-2", "name": "other.test", "domain": "other.test" },
                ], "count": 2 }),
            })
        })
        .with("errors.test/api/canonical/0/projects/7/event-counts/", json!({ "buckets": [{ "count": 3 }, { "count": 4 }] }))
        .with("errors.test/api/canonical/0/projects/7/", json!({ "id": 7, "name": "bakery.test", "dsn": "http://key@errors.test:8000/7" }))
        .with("errors.test/api/canonical/0/projects/*", |request: &Request| {
            client::response().json(match request.url().to_string().contains("cursor=2") {
                true => json!({ "next": null, "results": [{ "id": 7, "name": "bakery.test" }] }),
                // A private host, as Bugsink behind a proxy may say.
                false => json!({ "next": "http://10.0.0.2/api/canonical/0/projects/?cursor=2", "results": [{ "id": 3, "name": "other.test" }] }),
            })
        })
        .with("errors.test/api/canonical/0/issues/*", json!({ "next": null, "results": [{
            "id": "u-1", "friendly_id": "BAKERY-1", "calculated_type": "TypeError", "calculated_value": "x is undefined",
            "transaction": "/menu", "first_seen": "2026-12-30T10:00:00Z", "last_seen": "2027-01-01T10:00:00Z",
            "digested_event_count": 5,
        }] }))
        .prevent_stray_requests()
}

async fn setup(role: Role) -> laravel::Result<(Team, User, Project, Site, String)> {
    integrations::save(&umami_settings(), None).await?;
    integrations::save(&bugsink_settings(), None).await?;
    let (team, user) = support::member(role).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        framework: Framework::Nextjs,
        domain: "bakery.test",
    })
    .await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    Ok((team, user, project, site, url))
}

async fn link_bugsink(site: &Site) -> laravel::Result<()> {
    let link = Link {
        external_id: "7".into(),
        name: "bakery.test".into(),
        dsn: Some("http://key@errors.test:8000/7".into()),
        server: Some("https://errors.test".into()),
    };
    site_services::save(site.id, Service::Bugsink, &link).await
}

#[laravel::test]
async fn an_admin_connects_umami_and_the_key_stays_with_its_address(
    app: Application,
) -> laravel::Result<()> {
    let mut user = User::factory().create().await?;
    update!(user { is_admin: true }).await?;
    let http = fakes();
    let form = |url: &str, key: &str| json!({ "url": url, "key": key, "dashboard_url": "https://umami.test/" });

    app.put("/settings/integrations/umami")
        .acting_as(&user)
        .json(form("https://stats.test/", "umami_secret-1234"))
        .await
        .assert_redirect();
    assert_eq!(integrations::get().await?, Some(umami_settings()));
    http.assert_sent(|request: &Request| {
        request.has_header("authorization", "Bearer umami_secret-1234")
    });

    // Blank keeps the key, but never sends it to another address.
    app.put("/settings/integrations/umami")
        .acting_as(&user)
        .json(form("https://stats.test", ""))
        .await
        .assert_redirect();
    app.put("/settings/integrations/umami")
        .acting_as(&user)
        .json(form("https://elsewhere.test", ""))
        .await
        .assert_unprocessable()
        .assert_see("Paste the API key");
    assert_eq!(integrations::get().await?, Some(umami_settings()));
    Ok(())
}

#[laravel::test]
async fn a_team_admin_adds_a_site_but_only_a_server_admin_picks_one(
    app: Application,
) -> laravel::Result<()> {
    let _http = fakes();
    let (team, mut user, _, site, url) = setup(Role::Admin).await?;

    // The connection covers other teams' sites too.
    let panel = services::visitors(&site, Range::Day, false).await?;
    assert_eq!(
        serde_json::to_value(panel)?,
        json!({ "state": "unlinked", "choices": [], "error": null })
    );
    app.post(format!("{url}/umami"))
        .acting_as(&user)
        .json(json!({ "external_id": "ab-1" }))
        .await
        .assert_forbidden();
    app.post(format!("{url}/umami"))
        .acting_as(&user)
        .json(json!({}))
        .await
        .assert_redirect();
    let link = site_services::link(site.id, Service::Umami).await?;
    assert_eq!(link.expect("a link").external_id, "ab-9");

    app.delete(format!("{url}/umami"))
        .acting_as(&user)
        .await
        .assert_redirect();
    assert_eq!(site_services::link(site.id, Service::Umami).await?, None);

    update!(user { is_admin: true }).await?;
    let panel = serde_json::to_value(services::visitors(&site, Range::Day, true).await?)?;
    assert_eq!(
        panel["choices"],
        json!([
            { "id": "ab-1", "label": "Bakery (www.bakery.test)", "suggested": true },
            { "id": "ab-2", "label": "other.test", "suggested": false },
        ])
    );
    app.post(format!("{url}/umami"))
        .acting_as(&user)
        .json(json!({ "external_id": "ab-1" }))
        .await
        .assert_redirect();
    let link = site_services::link(site.id, Service::Umami).await?;
    assert_eq!(link.expect("a link").name, "Bakery");

    let logged = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::action)
        .await?;
    assert_eq!(logged.len(), 3);
    Ok(())
}

#[laravel::test]
async fn members_link_nothing(app: Application) -> laravel::Result<()> {
    let http = fakes();
    let (_, user, _, site, url) = setup(Role::Member).await?;
    link_bugsink(&site).await?;
    for service in ["umami", "bugsink"] {
        app.post(format!("{url}/{service}"))
            .acting_as(&user)
            .json(json!({}))
            .await
            .assert_forbidden();
        app.delete(format!("{url}/{service}"))
            .acting_as(&user)
            .await
            .assert_forbidden();
    }
    http.assert_nothing_sent();
    assert!(
        site_services::link(site.id, Service::Bugsink)
            .await?
            .is_some()
    );
    Ok(())
}

#[laravel::test]
async fn a_linked_site_shows_its_visitors(_app: Application) -> laravel::Result<()> {
    let _http = fakes();
    let (_, _, _, site, _) = setup(Role::Viewer).await?;
    let link = umami_settings().find("ab-1").await.expect("a site");
    site_services::save(site.id, Service::Umami, &link).await?;

    let panel = serde_json::to_value(services::visitors(&site, Range::Week, false).await?)?;
    assert_eq!(panel["url"], "https://umami.test/websites/ab-1");
    assert_eq!(
        panel["code"],
        "<script defer src=\"https://stats.test/script.js\" data-website-id=\"ab-1\" data-domains=\"bakery.test\"></script>"
    );
    assert_eq!(
        panel["report"],
        json!({
            "visitors": 120, "visits": 150, "pageviews": 300,
            "bounce_rate": 40, "visit_seconds": 60,
            "previous_visitors": 100, "previous_pageviews": 200,
            "pages": [{ "name": "/", "visitors": 90 }, { "name": "/menu", "visitors": 40 }],
            "referrers": [{ "name": "duckduckgo.com", "visitors": 12 }],
        })
    );
    Ok(())
}

#[laravel::test]
async fn a_linked_site_shows_its_errors(_app: Application) -> laravel::Result<()> {
    let _http = fakes();
    let (_, _, _, site, _) = setup(Role::Member).await?;

    // On the second page of the list.
    let choices = bugsink_settings().choices(&site).await.expect("choices");
    assert_eq!(choices.len(), 2);
    assert!(choices[1].suggested && choices[1].id == "7");

    let link = bugsink_settings().find("7").await.expect("a project");
    site_services::save(site.id, Service::Bugsink, &link).await?;
    let panel = serde_json::to_value(services::errors(&site, false).await?)?;
    assert_eq!(panel["code"], "https://key@ingest.test/7");
    let report = &panel["report"];
    assert_eq!(
        (&report["open"], &report["events_last_day"]),
        (&json!(1), &json!(7))
    );
    assert_eq!(report["issues"][0]["title"], "TypeError: x is undefined");
    assert_eq!(
        report["issues"][0]["url"],
        "https://bugsink.test/issues/issue/u-1/"
    );
    Ok(())
}

#[laravel::test]
async fn a_service_that_fails_says_so_on_its_own_card(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(
        "errors.test/*",
        client::response().status(403).json(json!({})),
    );
    let (_, _, _, site, _) = setup(Role::Member).await?;
    link_bugsink(&site).await?;
    let panel = serde_json::to_value(services::errors(&site, false).await?)?;
    assert_eq!(panel["report"], Value::Null);
    assert!(
        panel["error"]
            .as_str()
            .unwrap()
            .contains("didn't accept the key"),
        "{panel}"
    );
    Ok(())
}

#[laravel::test]
async fn a_linked_site_gets_the_address_to_report_to(_app: Application) -> laravel::Result<()> {
    let (_, _, _, site, _) = setup(Role::Member).await?;
    assert!(SiteEnvVar::pairs(&site, false).await?.is_empty());
    link_bugsink(&site).await?;

    let value = |pairs: &[(String, String)], key: &str| {
        pairs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    };
    let pairs = SiteEnvVar::pairs(&site, true).await?;
    let dsn = Some("https://key@ingest.test/7".to_string());
    assert_eq!(value(&pairs, "SENTRY_DSN"), dsn);
    assert_eq!(value(&pairs, "NEXT_PUBLIC_SENTRY_DSN"), dsn);
    assert_eq!(
        value(&pairs, "SENTRY_ENVIRONMENT").as_deref(),
        Some("preview")
    );

    // Someone's own value wins.
    create!(SiteEnvVar {
        site_id: site.id,
        key: "SENTRY_DSN",
        value: "https://own.test/1".to_string()
    })
    .await?;
    let pairs = SiteEnvVar::pairs(&site, false).await?;
    assert_eq!(
        value(&pairs, "SENTRY_DSN").as_deref(),
        Some("https://own.test/1")
    );
    assert_eq!(
        pairs.iter().filter(|(key, _)| key == "SENTRY_DSN").count(),
        1
    );

    integrations::remove::<bugsink::Settings>(None).await?;
    assert_eq!(SiteEnvVar::pairs(&site, false).await?.len(), 1);
    Ok(())
}

/// Project 7 on another server belongs to someone else, unless it's the same
/// Bugsink at a new address.
#[laravel::test]
async fn links_dont_follow_to_another_bugsink(app: Application) -> laravel::Result<()> {
    let project = |dsn: &str| json!({ "id": 7, "name": "x", "dsn": dsn });
    let _http = client::fake()
        .with(
            "other.test/api/canonical/0/projects/7/",
            project("https://else@other.test/7"),
        )
        .with(
            "moved.test/api/canonical/0/projects/7/",
            project("https://key@moved.test/7"),
        )
        .with(
            "*/api/canonical/0/projects/",
            json!({ "next": null, "results": [] }),
        )
        .prevent_stray_requests();
    let (_, mut user, _, site, _) = setup(Role::Admin).await?;
    update!(user { is_admin: true }).await?;
    link_bugsink(&site).await?;
    for (url, pairs, state) in [
        ("https://other.test", 0, "unlinked"),
        ("https://moved.test", 3, "linked"),
    ] {
        app.put("/settings/integrations/bugsink")
            .acting_as(&user)
            .json(json!({ "url": url, "key": "token" }))
            .await
            .assert_redirect();
        assert_eq!(SiteEnvVar::pairs(&site, false).await?.len(), pairs, "{url}");
        let panel = serde_json::to_value(services::errors(&site, false).await?)?;
        assert_eq!(panel["state"], state, "{url}");
    }
    Ok(())
}

#[laravel::test]
async fn umamis_list_is_read_to_its_end(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with("stats.test/api/websites*", |request: &Request| {
        let ids = match request.url().to_string().contains("page=2") {
            true => 200..203,
            false => 0..200,
        };
        let sites: Value = ids.map(|id| json!({ "id": format!("s-{id}") })).collect();
        client::response().json(json!({ "data": sites }))
    });
    assert_eq!(umami_settings().verify().await, Ok(203));
    Ok(())
}
