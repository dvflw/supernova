mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use app::alerts;
use app::mail::{AlertOpened, AlertResolved};
use app::models::{CloudflareAccount, Framework, Project, Role, Site, Team, User, Zone};
use laravel::db::{self, col, values};
use laravel::http::client::{self, HttpFake, Request};
use laravel::mail;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;

const NOW: &str = "2026-12-16T15:07:00Z";

/// Cloudflare's analytics answering with `requests` (and `errors` 5xx) for
/// shop.example.com, or failing while `down` is set.
fn fake_analytics(
    requests: Arc<AtomicI64>,
    errors: Arc<AtomicI64>,
    down: Arc<AtomicBool>,
) -> HttpFake {
    client::fake()
        .with("api.cloudflare.com/client/v4/graphql", move |_: &Request| {
            if down.load(Ordering::SeqCst) {
                return client::response().status(502).body("bad gateway");
            }
            let group = |count: i64| {
                json!([{
                    "count": count,
                    "sum": { "visits": 1, "edgeResponseBytes": 1 },
                    "dimensions": { "clientRequestHTTPHost": "shop.example.com", "datetimeHour": "2026-12-16T15:00:00Z" },
                }])
            };
            let total = requests.load(Ordering::SeqCst);
            let zone = json!({
                "total": group(total),
                "cached": group(total / 4),
                "e4": [],
                "e5": group(errors.load(Ordering::SeqCst)),
            });
            client::response().json(json!({ "data": { "viewer": { "zones": [zone] } }, "errors": null }))
        })
        .prevent_stray_requests()
}

/// A team whose owner and admin look after a site on shop.example.com.
async fn watched_site() -> laravel::Result<(Team, [User; 2], Site)> {
    let (team, owner) = support::member(Role::Owner).await?;
    let admin = User::factory().create().await?;
    support::join(&team, &admin, Role::Admin).await?;
    let account = create!(CloudflareAccount::factory() { api_token: "good-token" }).await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        cloudflare_account_id: account.id,
        name: "example.com",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        name: "Shop",
        framework: Framework::Nextjs,
        domain: "shop.example.com",
        zone_id: zone.id,
    })
    .await?;
    Ok((team, [owner, admin], site))
}

/// A week of the same hour at `requests` an hour.
async fn usual(site: &Site, requests: i64) -> laravel::Result<()> {
    for day in 1..=7 {
        let hour: Timestamp = format!("2026-12-{:02}T15:00:00Z", 16 - day).parse()?;
        db::table("site_traffic")
            .insert(values! {
                site_id: site.id, host: "shop.example.com", hour: hour,
                requests: requests, visits: 1_i64, bytes: 1_i64, cached: 0_i64,
                errors_4xx: 0_i64, errors_5xx: 0_i64,
            })
            .await?;
    }
    Ok(())
}

async fn open_alerts(key: &str) -> laravel::Result<u64> {
    db::table("alerts")
        .filter(col("key").eq(key))
        .filter(col("resolved_at").is_null())
        .count()
        .await
}

#[laravel::test]
async fn a_traffic_spike_opens_once_and_clears_with_an_email_each_way(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let requests = Arc::new(AtomicI64::new(4_000));
    let errors = Arc::new(AtomicI64::new(0));
    let down = Arc::new(AtomicBool::new(false));
    let _http = fake_analytics(requests.clone(), errors.clone(), down.clone());
    let mail = mail::fake();
    let (_, [owner, admin], site) = watched_site().await?;
    // Usually 2,400 an hour: 600 per 15 minutes. 4,000 is over 6×.
    usual(&site, 2_400).await?;
    let key = format!("site:{}:traffic", site.id);

    alerts::check_all().await?;
    assert_eq!(open_alerts(&key).await?, 1);
    mail.assert_queued_times::<AlertOpened>(2);
    for user in [&owner, &admin] {
        mail.assert_queued_where::<AlertOpened>(|queued| {
            queued.has_to(user.email.as_str())
                && queued.mailable().subject_line == "Shop: traffic spike"
                && queued.mailable().summary.contains("4000 requests")
                && queued
                    .mailable()
                    .summary
                    .contains("3000 of them weren't served")
        });
    }

    // Still spiking: no second alert or email.
    app.travel(5.minutes());
    alerts::check_all().await?;
    assert_eq!(db::table("alerts").count().await?, 1);
    mail.assert_queued_times::<AlertOpened>(2);

    // Cloudflare not answering says nothing about the spike.
    down.store(true, Ordering::SeqCst);
    requests.store(500, Ordering::SeqCst);
    app.travel(5.minutes());
    alerts::check_all().await?;
    assert_eq!(open_alerts(&key).await?, 1);

    down.store(false, Ordering::SeqCst);
    app.travel(5.minutes());
    alerts::check_all().await?;
    assert_eq!(open_alerts(&key).await?, 0);
    mail.assert_queued_times::<AlertResolved>(2);
    mail.assert_queued_where::<AlertResolved>(|queued| queued.mailable().opened == "15 minutes");

    Ok(())
}

#[laravel::test]
async fn a_busy_weekday_is_compared_with_itself_and_a_site_can_set_its_own_limit(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake_analytics(
        Arc::new(AtomicI64::new(4_000)),
        Arc::new(AtomicI64::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let _mail = mail::fake();
    let (_, _, mut site) = watched_site().await?;
    // Quiet all week, but this weekday is always this busy.
    usual(&site, 2_400).await?;
    for hour in ["2026-12-02", "2026-11-25", "2026-11-18"] {
        let hour: Timestamp = format!("{hour}T15:00:00Z").parse()?;
        db::table("site_traffic")
            .insert(values! {
                site_id: site.id, host: "shop.example.com", hour: hour,
                requests: 20_000_i64, visits: 1_i64, bytes: 1_i64, cached: 0_i64,
                errors_4xx: 0_i64, errors_5xx: 0_i64,
            })
            .await?;
    }
    let key = format!("site:{}:traffic", site.id);
    alerts::check_all().await?;
    assert_eq!(open_alerts(&key).await?, 0);

    laravel::model::update!(site {
        alert_requests: Some(3_000)
    })
    .await?;
    alerts::check_all().await?;
    assert_eq!(open_alerts(&key).await?, 1);
    Ok(())
}

#[laravel::test]
async fn server_errors_and_a_full_disk_alert_the_right_people(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _http = fake_analytics(
        Arc::new(AtomicI64::new(400)),
        Arc::new(AtomicI64::new(60)),
        Arc::new(AtomicBool::new(false)),
    );
    let mail = mail::fake();
    let (team, [owner, _], site) = watched_site().await?;
    let mut root = User::factory().create().await?;
    update!(root { is_admin: true }).await?;

    for minutes in [1, 2, 3] {
        db::table("host_metrics")
            .insert(values! {
                sampled_at: laravel::now().minus(minutes.minutes()).timestamp(),
                cpu: 0.2, cores: 1, memory_used: 900_i64 << 20, memory_total: 2048_i64 << 20,
                disk_used: 45_i64 << 30, disk_total: 50_i64 << 30, load1: 0.3,
            })
            .await?;
    }

    alerts::check_all().await?;
    assert_eq!(open_alerts(&format!("site:{}:errors", site.id)).await?, 1);
    assert_eq!(open_alerts("host:disk").await?, 1);
    mail.assert_queued_where::<AlertOpened>(|queued| {
        queued.has_to(owner.email.as_str())
            && queued.mailable().subject_line == "Shop: 15% server errors"
    });
    // The droplet's alerts go to Supernova's admins, not to teams.
    mail.assert_queued_where::<AlertOpened>(|queued| {
        queued.has_to(root.email.as_str())
            && queued.mailable().subject_line == "Droplet disk 90% full"
    });
    // Two for the site (owner and admin), one for the droplet.
    mail.assert_queued_times::<AlertOpened>(3);

    // No samples (the monitor stopped) says nothing about the disk.
    app.travel(15.minutes());
    alerts::check_all().await?;
    assert_eq!(open_alerts("host:disk").await?, 1);
    // Samples with room on the disk do.
    for minutes in [1, 2, 3] {
        db::table("host_metrics")
            .insert(values! {
                sampled_at: laravel::now().minus(minutes.minutes()).timestamp(),
                cpu: 0.2, cores: 1, memory_used: 900_i64 << 20, memory_total: 2048_i64 << 20,
                disk_used: 20_i64 << 30, disk_total: 50_i64 << 30, load1: 0.3,
            })
            .await?;
    }
    app.travel(5.minutes());
    alerts::check_all().await?;
    assert_eq!(open_alerts("host:disk").await?, 0);

    // Viewers see their team's alerts; other teams don't.
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    app.get(format!("/teams/{}/alerts", team.slug))
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_inertia()
        .component("teams/Alerts")
        .has_count("alerts", 1)
        .equals("alerts.0.site", "Shop")
        .etc();
    let (other, outsider) = support::member(Role::Owner).await?;
    app.get(format!("/teams/{}/alerts", other.slug))
        .acting_as(&outsider)
        .await
        .assert_inertia()
        .has_count("alerts", 0)
        .etc();

    Ok(())
}
