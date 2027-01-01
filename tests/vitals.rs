mod support;

use app::cloud::VisitorSwitch;
use app::models::{AuditLog, CloudAccount, Project, Role, Site, Team, User, Zone};
use app::traffic::Range;
use app::vitals;
use laravel::db::{self, col};
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};

const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";
const ZONE: &str = "fedcba9876543210fedcba9876543210";
const NOW: &str = "2026-12-16T12:30:00Z";

fn vital(count: i64, lcp: f64, inp: f64, cls: f64, dimensions: Value) -> Value {
    json!({
        "count": count,
        // Microseconds, but for the layout shift.
        "quantiles": {
            "largestContentfulPaintP75": lcp,
            "interactionToNextPaintP75": inp,
            "cumulativeLayoutShiftP75": cls,
        },
        "dimensions": dimensions,
    })
}

/// Cloudflare with two days of reports for www.example.com, and with
/// `switch` as its list of Web Analytics sites.
fn fake(switch: Value) -> HttpFake {
    client::fake()
        .with("api.cloudflare.com/client/v4/graphql", |request: &Request| {
            let data = request.data();
            assert_eq!(data["variables"]["account"], ACCOUNT);
            let query = data["query"].as_str().unwrap_or_default().to_string();
            let on = |day: &str| json!({ "date": day, "requestHost": "www.example.com" });
            let account = if query.contains("pages:") {
                json!({
                    "views": [{ "count": 300, "sum": { "visits": 120 } }],
                    "vitals": [vital(280, 2_140_400.0, 96_000.0, 0.0214, Value::Null)],
                    "pages": [
                        vital(200, 1_900_000.0, 80_000.0, 0.0, json!({ "requestPath": "/" })),
                        vital(40, 4_600_000.0, -1.0, 0.31, json!({ "requestPath": "/shop" })),
                    ],
                })
            } else {
                json!({
                    "views": [
                        { "count": 100, "sum": { "visits": 40 }, "dimensions": on("2026-12-15") },
                        { "count": 7, "sum": { "visits": 7 }, "dimensions": on("2026-12-16") },
                    ],
                    "vitals": [vital(90, 2_000_000.0, 100_000.0, 0.05, on("2026-12-15"))],
                })
            };
            client::response()
                .json(json!({ "data": { "viewer": { "accounts": [account] } }, "errors": null }))
        })
        .with("api.cloudflare.com/client/v4/accounts/*", move |request: &Request| {
            let result = if request.url().contains("/list") { switch.clone() } else { json!({}) };
            client::response().json(json!({
                "success": true, "errors": [], "result": result,
                "result_info": { "page": 1, "total_pages": 1 },
            }))
        })
        .prevent_stray_requests()
}

async fn site_on_zone(role: Role) -> laravel::Result<(Team, User, Project, Site)> {
    let (team, user) = support::member(role).await?;
    let account = create!(CloudAccount::factory() {
        external_id: ACCOUNT,
        api_token: "good-token",
    })
    .await?;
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
    Ok((team, user, project, site))
}

fn query_has(request: &Request, text: &str) -> bool {
    request.data()["query"]
        .as_str()
        .is_some_and(|query| query.contains(text))
}

#[laravel::test]
async fn the_sync_fetches_a_month_once_and_then_the_last_days(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let http = fake(json!([]));
    let (_, _, _, site) = site_on_zone(Role::Admin).await?;

    vitals::sync_all().await?;
    http.assert_sent_count(1);
    http.assert_sent(|request: &Request| {
        query_has(request, "datetime_geq: \"2026-11-17T00:00:00Z\"")
            && query_has(request, "requestHost_in: [\"www.example.com\"]")
    });

    vitals::sync_all().await?;
    http.assert_sent_count(2);
    http.assert_sent(|request: &Request| {
        query_has(request, "datetime_geq: \"2026-12-14T00:00:00Z\"")
    });

    // After a few days without an answer, it goes back to where it was.
    app.travel(5.days());
    vitals::sync_all().await?;
    http.assert_sent_count(3);
    http.assert_sent(|request: &Request| {
        query_has(request, "datetime_geq: \"2026-12-14T00:00:00Z\"")
            && query_has(request, "datetime_lt: \"2026-12-21T12:30:00Z\"")
    });
    app.travel_to(NOW.parse::<Timestamp>()?);
    // Rewritten, not added again.
    let rows = db::table("site_vitals")
        .filter(col("site_id").eq(site.id))
        .count()
        .await?;
    assert_eq!(rows, 2);

    let summary = vitals::summary(&site, Range::Day).await?.expect("vitals");
    // A day nobody reported a vital on is left out of the chart.
    assert_eq!(summary.days.len(), 1);
    assert_eq!(summary.days[0].day, "2026-12-15T00:00:00Z".parse()?);
    assert_eq!(summary.days[0].lcp_ms, Some(2000));
    assert_eq!(summary.days[0].inp_ms, Some(100));
    assert_eq!(summary.days[0].cls, Some(0.05));
    assert_eq!(summary.from, "2026-12-10T00:00:00Z".parse()?);

    app.travel(400.days());
    assert_eq!(vitals::prune().await?, 2);
    Ok(())
}

#[laravel::test]
async fn the_site_page_shows_the_period_and_its_pages(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake(json!([{
        "site_tag": "a1", "auto_install": true,
        "ruleset": { "zone_tag": ZONE, "enabled": true },
    }]));
    let (_, _, _, site) = site_on_zone(Role::Viewer).await?;

    let summary = vitals::summary(&site, Range::Week).await?.expect("vitals");
    assert_eq!(summary.switch, VisitorSwitch::On);
    let report = summary.report.expect("report");
    assert_eq!((report.views, report.visits), (300, 120));
    assert_eq!(report.vitals.lcp_ms, Some(2140));
    assert_eq!(report.vitals.inp_ms, Some(96));
    assert_eq!(report.vitals.cls, Some(0.021));
    assert_eq!(report.pages[0].vitals.cls, Some(0.0));
    // Nobody clicked anything there, which isn't the same as instantly.
    assert_eq!(report.pages[1].path, "/shop");
    assert_eq!(report.pages[1].vitals.inp_ms, None);
    Ok(())
}

#[laravel::test]
async fn a_provider_that_fails_leaves_the_rest_of_the_page(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = client::fake().with(
        "api.cloudflare.com/*",
        client::response().status(403).json(json!({
            "success": false,
            "errors": [{ "code": 10000, "message": "Authentication error" }],
        })),
    );
    let (team, admin, project, site) = site_on_zone(Role::Admin).await?;

    let summary = vitals::summary(&site, Range::Day).await?.expect("vitals");
    assert_eq!(summary.report, None);
    assert_eq!(summary.switch, VisitorSwitch::Unknown);

    // Turning it on names the permission it needs.
    app.put(format!(
        "/teams/{}/projects/{}/sites/{}/web-analytics",
        team.slug, project.slug, site.slug
    ))
    .acting_as(&admin)
    .json(json!({ "on": true }))
    .await
    .assert_unprocessable()
    .assert_see("Account Settings: Edit");

    // No domain with a provider that hears from browsers: nothing to show.
    let elsewhere = create!(Site::factory() {
        project_id: project.id,
        domain: "www.example.net",
    })
    .await?;
    assert_eq!(vitals::summary(&elsewhere, Range::Day).await?, None);
    Ok(())
}

#[laravel::test]
async fn only_admins_turn_it_on_for_the_zone(app: Application) -> laravel::Result<()> {
    let http = fake(json!([]));
    let (team, admin, project, site) = site_on_zone(Role::Admin).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}/web-analytics",
        team.slug, project.slug, site.slug
    );

    app.put(&url)
        .acting_as(&member)
        .json(json!({ "on": true }))
        .await
        .assert_forbidden();
    http.assert_nothing_sent();

    app.put(&url)
        .acting_as(&admin)
        .json(json!({ "on": true }))
        .await
        .assert_redirect();
    http.assert_sent(|request: &Request| {
        request.url().ends_with("/rum/site_info")
            && request.data() == json!({ "auto_install": true, "zone_tag": ZONE })
    });
    let logged = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::action)
        .await?;
    assert_eq!(logged, ["zone.web_analytics_changed"]);
    Ok(())
}

#[laravel::test]
async fn turning_it_off_keeps_the_zones_entry(app: Application) -> laravel::Result<()> {
    let http = fake(json!([
        { "site_tag": "other", "auto_install": true, "ruleset": { "zone_tag": "x", "enabled": true } },
        { "site_tag": "a1", "auto_install": true, "ruleset": { "zone_tag": ZONE, "enabled": true } },
    ]));
    let (team, admin, project, site) = site_on_zone(Role::Admin).await?;
    app.put(format!(
        "/teams/{}/projects/{}/sites/{}/web-analytics",
        team.slug, project.slug, site.slug
    ))
    .acting_as(&admin)
    .json(json!({ "on": false }))
    .await
    .assert_redirect();
    http.assert_sent(|request: &Request| {
        request.url().ends_with("/rum/site_info/a1")
            && request.data() == json!({ "auto_install": true, "enabled": false, "zone_tag": ZONE })
    });
    Ok(())
}
