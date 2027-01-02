mod support;

use app::models::{CloudAccount, Project, Role, Site, Team, User, Zone};
use app::traffic::{self, Range};
use laravel::db::{self, col, values};
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};

const ZONE: &str = "fedcba9876543210fedcba9876543210";
const NOW: &str = "2026-12-16T12:30:00Z";

/// Cloudflare's GraphQL API with traffic at 10:00 and 11:00 UTC today, for
/// the site's host and for one Supernova doesn't know.
fn fake_analytics() -> HttpFake {
    client::fake()
        .with("api.cloudflare.com/client/v4/graphql", |request: &Request| {
            let query = request.data()["query"].as_str().unwrap_or_default().to_string();
            let group = |host: &str, hour: &str, count: i64, sum: Value| {
                json!({
                    "count": count,
                    "sum": sum,
                    "dimensions": { "clientRequestHTTPHost": host, "datetimeHour": hour },
                })
            };
            let top = |names: &[(&str, i64)]| -> Value {
                names
                    .iter()
                    .map(|(name, count)| json!({ "count": count, "dimensions": { "value": name } }))
                    .collect()
            };

            let zone = if query.contains("total:") {
                json!({
                    "total": [
                        group("www.example.com", "2026-12-16T10:00:00Z", 100, json!({ "visits": 40, "edgeResponseBytes": 5000 })),
                        group("www.example.com", "2026-12-16T11:00:00Z", 50, json!({ "visits": 10, "edgeResponseBytes": 2500 })),
                        group("other.example.com", "2026-12-16T10:00:00Z", 999, json!({ "visits": 9, "edgeResponseBytes": 9 })),
                    ],
                    "cached": [group("www.example.com", "2026-12-16T10:00:00Z", 60, Value::Null)],
                    "e4": [group("www.example.com", "2026-12-16T10:00:00Z", 3, Value::Null)],
                    "e5": [group("www.example.com", "2026-12-16T11:00:00Z", 1, Value::Null)],
                })
            } else if query.contains("referrers:") {
                json!({ "referrers": top(&[("www.example.com", 80), ("", 50), ("news.ycombinator.com", 12)]) })
            } else {
                json!({
                    "paths": top(&[("/", 90), ("/about", 10)]),
                    "countries": top(&[("US", 70), ("CA", 30)]),
                })
            };

            client::response().json(json!({ "data": { "viewer": { "zones": [zone] } }, "errors": null }))
        })
        .prevent_stray_requests()
}

async fn site_on_zone(role: Role) -> laravel::Result<(Team, User, Project, Site, Zone)> {
    let (team, user) = support::member(role).await?;
    let account = create!(CloudAccount::factory() { api_token: "good-token" }).await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        account_id: account.id,
        external_id: ZONE,
        name: "example.com",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        domain: "www.example.com",
        zone_id: zone.id,
    })
    .await?;
    Ok((team, user, project, site, zone))
}

#[derive(db::FromRow, Debug, PartialEq)]
struct Stored {
    hour: Timestamp,
    requests: i64,
    visits: i64,
    bytes: i64,
    cached: i64,
    errors_4xx: i64,
    errors_5xx: i64,
}

async fn stored(site_id: i64) -> laravel::Result<Vec<Stored>> {
    db::table("site_traffic")
        .select([
            "hour",
            "requests",
            "visits",
            "bytes",
            "cached",
            "errors_4xx",
            "errors_5xx",
        ])
        .filter(col("site_id").eq(site_id))
        .order_by(col("hour").asc())
        .get()
        .await
}

#[laravel::test]
async fn the_sync_copies_hourly_traffic_and_backfills_30_days_once(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let http = fake_analytics();
    let (_, _, _, site, zone) = site_on_zone(Role::Admin).await?;

    traffic::sync_all().await?;

    // 29 days and 30 minutes, a day per query.
    http.assert_sent_count(30);
    http.assert_sent(|request: &Request| {
        let query = request.data()["query"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        query.contains("datetime_geq: \"2026-11-17T12:00:00Z\"")
            && query.contains("requestSource: \"eyeball\"")
            && query.contains("clientRequestHTTPHost_in: [\"www.example.com\"]")
    });

    let rows = stored(site.id).await?;
    assert_eq!(
        rows,
        [
            Stored {
                hour: "2026-12-16T10:00:00Z".parse()?,
                requests: 100,
                visits: 40,
                bytes: 5000,
                cached: 60,
                errors_4xx: 3,
                errors_5xx: 0,
            },
            Stored {
                hour: "2026-12-16T11:00:00Z".parse()?,
                requests: 50,
                visits: 10,
                bytes: 2500,
                cached: 0,
                errors_4xx: 0,
                errors_5xx: 1,
            },
        ]
    );

    // The next hour only re-fetches the last few hours, and rewrites them
    // rather than adding duplicates.
    app.travel(1.hours());
    let sites = Site::query().filter(Site::id.eq(site.id)).get().await?;
    let written = traffic::sync_zone(&zone, &sites).await?;
    assert_eq!(written, 2);
    http.assert_sent_count(31);
    http.assert_sent(|request: &Request| {
        request.data()["query"]
            .as_str()
            .unwrap_or_default()
            .contains("datetime_geq: \"2026-12-16T09:00:00Z\"")
    });
    assert_eq!(stored(site.id).await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn the_summary_fills_empty_periods_and_totals_the_range(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake_analytics();
    let (_, _, _, site, _) = site_on_zone(Role::Admin).await?;
    traffic::sync_all().await?;

    let day = traffic::summary(site.id, "www.example.com", Range::Day).await?;
    assert_eq!(day.points.len(), 24);
    assert_eq!(day.points[0].at, "2026-12-15T13:00:00Z");
    assert_eq!(day.points[21].at, "2026-12-16T10:00:00Z");
    assert_eq!(day.points[21].requests, 100);
    assert_eq!(day.points[23].requests, 0);
    assert_eq!(day.totals.requests, 150);
    assert_eq!(day.totals.cached, 60);
    assert_eq!(day.totals.errors_4xx + day.totals.errors_5xx, 4);
    assert!(day.synced_at.is_some());

    let month = traffic::summary(site.id, "www.example.com", Range::Month).await?;
    assert_eq!(month.points.len(), 30);
    assert_eq!(month.points[29].at, "2026-12-16T00:00:00Z");
    assert_eq!(month.points[29].requests, 150);
    assert_eq!(month.points[29].visits, 50);
    // Nothing to compare with yet.
    assert_eq!(month.previous, None);

    // Later the day before is on record, and so is a release.
    db::table("site_traffic")
        .insert(values! {
            site_id: site.id, host: "www.example.com",
            hour: "2026-12-14T14:00:00Z".parse::<Timestamp>()?,
            requests: 75_i64, visits: 1_i64, bytes: 1_i64, cached: 0_i64,
            errors_4xx: 0_i64, errors_5xx: 0_i64,
        })
        .await?;
    let released: Timestamp = "2026-12-16T09:30:00Z".parse()?;
    create!(app::models::Deployment {
        site_id: site.id,
        status: app::models::DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "a1",
        commit_message: "New prices\n\nMore",
        finished_at: released,
    })
    .await?;
    let day = traffic::summary(site.id, "www.example.com", Range::Day).await?;
    assert_eq!(day.previous.unwrap().requests, 75);
    assert_eq!(day.deploys.len(), 1);
    assert_eq!(day.deploys[0].message.as_deref(), Some("New prices"));

    let year = traffic::summary(site.id, "www.example.com", Range::Year).await?;
    assert_eq!(year.points.len(), 52);
    assert_eq!(year.totals.requests, 225);

    Ok(())
}

#[laravel::test]
async fn rows_older_than_13_months_are_pruned(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let (_, _, _, site, _) = site_on_zone(Role::Admin).await?;
    for hour in ["2025-11-01T00:00:00Z", "2025-12-01T00:00:00Z"] {
        db::table("site_traffic")
            .insert(values! {
                site_id: site.id,
                host: "www.example.com",
                hour: hour.parse::<Timestamp>()?,
                requests: 1_i64,
                visits: 1_i64,
                bytes: 1_i64,
                cached: 0_i64,
                errors_4xx: 0_i64,
                errors_5xx: 0_i64,
            })
            .await?;
    }

    assert_eq!(traffic::prune().await?, 1);
    assert_eq!(stored(site.id).await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn the_site_page_loads_traffic_and_top_lists_after_it_renders(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake_analytics();
    let (team, viewer, project, site, _) = site_on_zone(Role::Viewer).await?;
    traffic::sync_all().await?;

    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    let page = app.get(&url).acting_as(&viewer).await.assert_inertia();
    page.missing("traffic")
        .missing("top")
        .deferred("default", &["traffic", "uptime", "resources", "capacity"])
        .deferred("top", &["top"])
        .deferred("vitals", &["vitals"]);

    let loaded = page.load_deferred_props().await;
    loaded
        .equals("traffic.range", "24h")
        .has_count("traffic.points", 24)
        .equals("traffic.totals.requests", 150)
        .equals("top.paths.0", json!({ "name": "/", "requests": 90 }))
        .equals("top.countries.1", json!({ "name": "CA", "requests": 30 }))
        // The site's own pages and blank referrers aren't referrers.
        .equals(
            "top.referrers",
            json!([{ "name": "news.ycombinator.com", "requests": 12 }]),
        );

    app.get(format!("{url}?range=30d"))
        .acting_as(&viewer)
        .await
        .assert_inertia()
        .load_deferred_props()
        .await
        .equals("traffic.range", "30d")
        .has_count("traffic.points", 30);

    Ok(())
}

#[laravel::test]
async fn a_new_domain_fetches_its_last_30_days_again(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake_analytics();
    let (team, admin, project, site, _) = site_on_zone(Role::Admin).await?;
    traffic::sync_all().await?;
    let synced = || async {
        db::table("sites")
            .filter(col("id").eq(site.id))
            .value::<Option<Timestamp>>("traffic_synced_at")
            .await
    };
    assert!(synced().await?.flatten().is_some());

    app.put(format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    ))
    .acting_as(&admin)
    .json(json!({
        "name": site.name,
        "framework": "static",
        "production_branch": "main",
        "domain": "shop.example.com",
    }))
    .await
    .assert_redirect();

    assert_eq!(synced().await?.flatten(), None);

    // The old domain's numbers aren't shown as the new domain's.
    let summary = traffic::summary(site.id, "shop.example.com", Range::Day).await?;
    assert_eq!(summary.totals.requests, 0);
    assert_eq!(stored(site.id).await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn sites_sharing_a_domain_each_get_its_traffic(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake_analytics();
    let (_, _, project, site, zone) = site_on_zone(Role::Admin).await?;
    let twin = create!(Site::factory() {
        project_id: project.id,
        domain: "www.example.com",
        zone_id: zone.id,
    })
    .await?;

    traffic::sync_all().await?;

    assert_eq!(stored(site.id).await?.len(), 2);
    assert_eq!(stored(twin.id).await?.len(), 2);

    Ok(())
}
