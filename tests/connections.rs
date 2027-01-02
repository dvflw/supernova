mod support;

use app::connections;
use app::models::{
    AuditLog, Connection, Deployment, DeploymentStatus, Project, Role, Site, Team, User,
};
use app::uptime::{self, Kind, Outcome};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::db::{self, col, values};
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

// An address, because these tests have no DNS.
const APP: &str = "https://203.0.114.9/supernova/callback";
const HOOK: &str = "https://203.0.114.9/webhooks/supernova";
const VERIFIER: &str = "a-verifier-that-is-at-least-forty-three-characters-long";
const NOW: &str = "2027-02-01T00:30:00Z";

fn asked() -> Value {
    json!({
        "name": "Tradehall",
        "redirect_uri": APP,
        "webhook_url": HOOK,
        "code_challenge": URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER)),
        "state": "s&1",
    })
}

async fn decide(app: &Application, user: &User, changes: Value) -> laravel::testing::TestResponse {
    let mut form = asked();
    for (key, value) in changes.as_object().unwrap() {
        form[key] = value.clone();
    }
    app.post("/connect").acting_as(user).json(form).await
}

/// Connects the app and returns its token and secret.
async fn connect(app: &Application, user: &User, team: &Team) -> (String, String) {
    let response = decide(app, user, json!({ "approve": true, "team_id": team.id })).await;
    let back = Url::parse(response.header("location").expect("a redirect")).unwrap();
    assert!(back.as_str().starts_with(APP));
    let code = back.query_pairs().find(|(key, _)| key == "code").unwrap().1;
    let swap = json!({ "code": code, "redirect_uri": APP, "code_verifier": VERIFIER });
    let response = app.post("/api/v1/connect").json(swap.clone()).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["team"]["slug"], team.slug.as_str());
    // A code works once.
    app.post("/api/v1/connect")
        .json(swap)
        .await
        .assert_status(400);
    let text = |key: &str| body[key].as_str().unwrap().to_string();
    (text("token"), text("webhook_secret"))
}

async fn site(team: &Team) -> laravel::Result<Site> {
    let project = create!(Project::factory() { team_id: team.id }).await?;
    create!(Site::factory() { project_id: project.id, slug: format!("shop-{}", team.id), domain: "shop.test" }).await
}

#[laravel::test]
async fn an_admin_connects_an_app_to_their_team(app: Application) -> laravel::Result<()> {
    let (team, admin) = support::member(Role::Admin).await?;
    let (other, _) = support::member(Role::Owner).await?;
    support::join(&other, &admin, Role::Member).await?;

    // Only a team they manage.
    decide(
        &app,
        &admin,
        json!({ "approve": true, "team_id": other.id }),
    )
    .await
    .assert_unprocessable();
    let refused = decide(&app, &admin, json!({ "approve": false })).await;
    assert!(
        refused
            .header("location")
            .unwrap()
            .contains("error=access_denied")
    );

    let (token, _) = connect(&app, &admin, &team).await;
    let listed = app.get("/api/v1").token(&token).await;
    listed.assert_ok().assert_json_path("team.id", team.id);

    // Connecting again replaces it.
    let (newer, _) = connect(&app, &admin, &team).await;
    app.get("/api/v1").token(&token).await.assert_status(401);
    assert_eq!(Connection::query().count().await?, 1);

    let connection = Connection::query().first().await?.unwrap();
    app.delete(format!(
        "/teams/{}/connections/{}",
        other.slug, connection.id
    ))
    .acting_as(&admin)
    .await
    .assert_forbidden();
    app.delete(format!(
        "/teams/{}/connections/{}",
        team.slug, connection.id
    ))
    .acting_as(&admin)
    .await
    .assert_redirect();
    app.get("/api/v1").token(&newer).await.assert_status(401);
    let logged = AuditLog::query().pluck(AuditLog::action).await?;
    assert!(logged.contains(&"connection.removed".to_string()));
    Ok(())
}

#[laravel::test]
async fn a_wrong_verifier_or_address_gets_no_token(app: Application) -> laravel::Result<()> {
    let (team, admin) = support::member(Role::Owner).await?;
    let response = decide(&app, &admin, json!({ "approve": true, "team_id": team.id })).await;
    let back = Url::parse(response.header("location").unwrap()).unwrap();
    let code = back.query_pairs().find(|(key, _)| key == "code").unwrap().1;
    app.post("/api/v1/connect")
        .json(json!({ "code": code, "redirect_uri": APP, "code_verifier": "x".repeat(50) }))
        .await
        .assert_status(400);
    assert_eq!(Connection::query().count().await?, 0);

    for changes in [
        json!({ "redirect_uri": "http://203.0.114.9/callback" }),
        json!({ "redirect_uri": "https://tradehall.test@evil.test/callback" }),
        json!({ "redirect_uri": "javascript:alert(1)" }),
        json!({ "webhook_url": "https://elsewhere.test/hook" }),
        json!({ "webhook_url": "https://10.0.0.1/hook" }),
        json!({ "code_challenge": "short" }),
    ] {
        let mut form = changes.clone();
        form["approve"] = json!(true);
        form["team_id"] = json!(team.id);
        let response = decide(&app, &admin, form).await;
        assert_eq!(response.status().as_u16(), 422, "{changes}");
    }
    Ok(())
}

#[laravel::test]
async fn an_app_reads_only_its_teams_sites(app: Application) -> laravel::Result<()> {
    let (team, admin) = support::member(Role::Owner).await?;
    let (other, _) = support::member(Role::Owner).await?;
    let (shop, theirs) = (site(&team).await?, site(&other).await?);
    let (token, _) = connect(&app, &admin, &team).await;
    app.get("/api/v1/sites").await.assert_status(401);

    // A check on this server says nothing about what visitors get.
    db::table("uptime_checks")
        .insert(values! { site_id: shop.id, kind: "origin", host: "shop.test", checked_at: laravel::now().timestamp(), up: false })
        .await?;
    app.get("/api/v1/sites")
        .token(&token)
        .await
        .assert_ok()
        .assert_json_count_at("sites", 1)
        .assert_json_path("sites.0.id", shop.id)
        .assert_json_path("sites.0.status", "unknown");
    for path in [
        "",
        "/deployments",
        "/report?from=2027-01-01T00:00:00Z&to=2027-02-01T00:00:00Z",
    ] {
        app.get(format!("/api/v1/sites/{}{path}", theirs.id))
            .token(&token)
            .await
            .assert_not_found();
        app.get(format!("/api/v1/sites/{}{path}", shop.id))
            .token(&token)
            .await
            .assert_ok();
    }
    app.get(format!("/api/v1/sites/{}/report?from=x", shop.id))
        .token(&token)
        .await
        .assert_unprocessable();
    Ok(())
}

#[laravel::test]
async fn a_months_report_adds_up_what_was_counted(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let (team, admin) = support::member(Role::Owner).await?;
    let mut shop = site(&team).await?;
    let at = |text: &str| text.parse::<Timestamp>().unwrap();
    laravel::model::update!(shop {
        created_at: at("2026-06-01T00:00:00Z")
    })
    .await?;
    // Checked since the middle of November, of which only the start is left.
    for when in [
        "2026-11-15T12:00:00Z",
        "2027-01-05T12:00:00Z",
        "2027-02-01T00:29:00Z",
    ] {
        db::table("uptime_checks")
            .insert(values! { site_id: shop.id, kind: "edge", host: "shop.test", checked_at: at(when), up: true })
            .await?;
    }
    // Twelve hours before the month to twelve hours in, and one before it.
    for (from, to) in [
        ("2026-12-31T12:00:00Z", "2027-01-01T12:00:00Z"),
        ("2026-12-01T00:00:00Z", "2026-12-02T00:00:00Z"),
    ] {
        db::table("uptime_incidents")
            .insert(values! { site_id: shop.id, kind: "edge", host: "shop.test", started_at: at(from), ended_at: at(to), reason: "HTTP 502" })
            .await?;
    }
    for (hour, requests) in [
        ("2026-12-31T23:00:00Z", 1_i64),
        ("2027-01-01T00:00:00Z", 20),
        ("2027-01-31T23:00:00Z", 300),
        ("2027-02-01T00:00:00Z", 4000),
    ] {
        db::table("site_traffic")
            .insert(values! {
                site_id: shop.id, host: "shop.test", hour: at(hour), requests: requests, visits: 2_i64,
                bytes: 5_i64, cached: 1_i64, errors_4xx: 0_i64, errors_5xx: 0_i64,
            })
            .await?;
    }
    uptime::prune().await?;
    // Nothing is known of the time before the first check.
    let before = uptime::between(
        &shop,
        at("2026-11-01T00:00:00Z").as_second(),
        at("2026-11-15T12:00:00Z").as_second(),
    );
    assert_eq!(before.await?, None);

    let (token, _) = connect(&app, &admin, &team).await;
    let response = app
        .get(format!(
            "/api/v1/sites/{}/report?from=2027-01-01T00:00:00Z&to=2027-02-01T00:00:00Z",
            shop.id
        ))
        .token(&token)
        .await;
    let report = response.json();
    // Half a day of 31.
    assert_eq!(report["uptime"]["percent"], 98.387, "{report}");
    assert_eq!(report["uptime"]["outages"].as_array().unwrap().len(), 1);
    assert_eq!(report["traffic"]["requests"], 320);
    assert_eq!(report["visitors"], Value::Null);
    assert_eq!(report["web_vitals"], Value::Null);

    // With every check deleted, the time that was checked still counts, and
    // the weeks since, which nobody checked, don't.
    db::table("uptime_checks").delete().await?;
    app.travel_to(at("2027-04-01T00:00:00Z"));
    let december = uptime::between(
        &shop,
        at("2026-12-01T00:00:00Z").as_second(),
        at("2026-12-11T00:00:00Z").as_second(),
    );
    assert_eq!(december.await?.map(|period| period.percent), Some(90.0));
    let february = uptime::between(
        &shop,
        at("2027-02-02T00:00:00Z").as_second(),
        at("2027-03-01T00:00:00Z").as_second(),
    );
    assert_eq!(february.await?, None);
    Ok(())
}

#[laravel::test]
async fn an_app_hears_signed_events_in_order_until_they_arrive(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let (team, admin) = support::member(Role::Owner).await?;
    let shop = site(&team).await?;
    let (_, secret) = connect(&app, &admin, &team).await;

    let down = Outcome::Down {
        status: Some(502),
        ms: Some(9),
        reason: "HTTP 502".into(),
    };
    uptime::record(&shop, Kind::Edge, &down).await?;
    uptime::record(&shop, Kind::Edge, &down).await?;
    uptime::record(&shop, Kind::Edge, &Outcome::Up { status: 200, ms: 9 }).await?;
    let deployment = create!(Deployment {
        site_id: shop.id,
        status: DeploymentStatus::Ready,
        trigger: "pull_request",
        branch: "footer",
        pull_request: 7,
        commit_sha: "0123456789abcdef0123456789abcdef01234567",
        commit_message: "Try a footer",
        preview_url: Some("https://pr-7.test".to_string()),
    })
    .await?;
    connections::tell_deployed(deployment.id, true).await;

    {
        let http = client::fake().with(HOOK, client::response().status(500));
        connections::deliver_due().await?;
        http.assert_sent_count(1);
        // Not due again yet, and the rest wait behind it.
        connections::deliver_due().await?;
        http.assert_sent_count(1);
        let connection = Connection::query().first().await?.unwrap();
        assert_eq!(connection.last_error.as_deref(), Some("It answered 500."));
    }

    app.travel_to("2027-02-01T00:31:01Z".parse::<Timestamp>()?);
    let http = client::fake().with(HOOK, client::response().status(204));
    connections::deliver_due().await?;
    http.assert_sent_count(3);
    http.assert_sent(|request: &Request| {
        let now = "2027-02-01T00:31:01Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        let body = String::from_utf8_lossy(request.body()).to_string();
        let signed = app::alert_channels::signature(&secret, now, &body);
        request.data()["event"] == "site.down"
            && request.data()["site"]["id"] == shop.id
            && request.data()["data"]["reason"] == "HTTP 502"
            && request.has_header("x-supernova-signature", signed.as_str())
    });
    http.assert_sent(|request: &Request| request.data()["event"] == "site.up");
    http.assert_sent(|request: &Request| {
        let data = &request.data()["data"];
        request.data()["event"] == "preview.ready"
            && data["pull_request"] == 7
            && data["url"] == "https://pr-7.test"
    });
    assert_eq!(db::table("connection_events").count().await?, 0);
    assert!(
        Connection::query()
            .first()
            .await?
            .unwrap()
            .last_error
            .is_none()
    );

    // After three days an event is dropped.
    uptime::record(&shop, Kind::Edge, &down).await?;
    uptime::record(&shop, Kind::Edge, &down).await?;
    assert_eq!(
        db::table("connection_events")
            .filter(col("attempts").eq(0))
            .count()
            .await?,
        1
    );
    app.travel_to("2027-02-05T00:00:00Z".parse::<Timestamp>()?);
    connections::deliver_due().await?;
    http.assert_sent_count(3);
    assert_eq!(db::table("connection_events").count().await?, 0);
    Ok(())
}
