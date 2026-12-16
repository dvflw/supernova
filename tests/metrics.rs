mod support;

use std::sync::{Arc, Mutex};

use app::metrics::{self, ContainerSample, HostCounters, MetricSource, Sampler};
use app::models::{Framework, Project, Role, Site, User};
use async_trait::async_trait;
use laravel::db;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

const NOW: &str = "2026-12-16T20:00:00Z";

#[derive(Clone, Default)]
struct Fake {
    containers: Arc<Mutex<Vec<ContainerSample>>>,
    host: Arc<Mutex<HostCounters>>,
}

#[async_trait]
impl MetricSource for Fake {
    async fn containers(&self) -> laravel::Result<Vec<ContainerSample>> {
        Ok(self.containers.lock().unwrap().clone())
    }

    async fn host(&self) -> laravel::Result<HostCounters> {
        Ok(self.host.lock().unwrap().clone())
    }
}

fn host(cpu_busy: u64, cpu_total: u64) -> HostCounters {
    HostCounters {
        cpu_busy,
        cpu_total,
        cores: 1,
        memory_used: 900 << 20,
        memory_total: 2048 << 20,
        disk_used: 20 << 30,
        disk_total: 50 << 30,
        load1: 0.42,
    }
}

fn site_container(site: &Site, memory_mb: i64, restarts: i64) -> ContainerSample {
    ContainerSample {
        name: format!("sn-site-{}-3", site.id),
        site_id: Some(site.id),
        pull_request: None,
        cpu: 0.25,
        cpu_limit: Some(0.5),
        memory: memory_mb << 20,
        memory_limit: Some(256 << 20),
        restarts,
    }
}

fn postgres() -> ContainerSample {
    ContainerSample {
        name: "supernova-postgres-1".into(),
        site_id: None,
        pull_request: None,
        cpu: 0.05,
        cpu_limit: None,
        memory: 300 << 20,
        memory_limit: None,
        restarts: 0,
    }
}

async fn nextjs_site() -> laravel::Result<(app::models::Team, User, Project, Site)> {
    let (team, user) = support::member(Role::Viewer).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        framework: Framework::Nextjs,
        name: "Acme",
    })
    .await?;
    Ok((team, user, project, site))
}

#[laravel::test]
async fn host_cpu_comes_from_two_samples_and_containers_from_each(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let (_, _, _, site) = nextjs_site().await?;
    let fake = Fake::default();
    *fake.host.lock().unwrap() = host(1_000, 10_000);
    // A deleted site's container, still running, doesn't spoil the batch.
    let mut orphan = site_container(&site, 50, 0);
    orphan.site_id = Some(site.id + 1_000);
    orphan.name = "sn-site-gone-1".into();
    *fake.containers.lock().unwrap() = vec![site_container(&site, 100, 0), postgres(), orphan];
    let mut sampler = Sampler::new(fake.clone());

    sampler.sample().await?;
    // Nothing to compare the CPU counters with yet.
    assert_eq!(db::table("host_metrics").count().await?, 0);
    assert_eq!(db::table("container_metrics").count().await?, 3);
    let orphans = db::table("container_metrics")
        .filter(db::col("container").eq("sn-site-gone-1") & db::col("site_id").is_null())
        .count()
        .await?;
    assert_eq!(orphans, 1);

    app.travel(1.minutes());
    *fake.host.lock().unwrap() = host(1_300, 11_000);
    sampler.sample().await?;
    let cpu: f64 = db::table("host_metrics").value("cpu").await?.unwrap();
    assert!((cpu - 0.3).abs() < 1e-9, "{cpu}");
    assert_eq!(db::table("container_metrics").count().await?, 6);

    app.travel(15.days());
    assert_eq!(metrics::prune().await?, 7);
    Ok(())
}

#[laravel::test]
async fn the_site_page_shows_its_container_over_the_last_day(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let (team, viewer, project, site) = nextjs_site().await?;
    let fake = Fake::default();
    let mut sampler = Sampler::new(fake.clone());
    // An hour of samples; the container restarted twice along the way, and
    // a preview's samples don't count.
    for minute in 0..60 {
        let mut preview = site_container(&site, 999, 50);
        preview.name = format!("sn-site-{}-pr-4", site.id);
        preview.pull_request = Some(4);
        *fake.containers.lock().unwrap() = vec![
            site_container(&site, 100 + minute, minute / 30 + i64::from(minute == 59)),
            preview,
        ];
        sampler.sample().await?;
        app.travel(1.minutes());
    }

    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    app.get(&url)
        .acting_as(&viewer)
        .await
        .assert_inertia()
        .load_deferred_props()
        .await
        .has_count("resources.points", 12)
        .equals("resources.points.0.memory", 104 << 20)
        .equals("resources.latest.memory", 159 << 20)
        .equals("resources.latest.cpu_limit", 0.5)
        .equals("resources.memory_limit", 256 << 20)
        .equals("resources.restarts", 2);
    Ok(())
}

#[laravel::test]
async fn admins_see_the_server_and_its_containers(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let (team, mut user, _, site) = nextjs_site().await?;
    update!(user {
        current_team_id: Some(team.id),
    })
    .await?;
    app.get("/settings/server")
        .acting_as(&user)
        .await
        .assert_status(403);

    let fake = Fake::default();
    *fake.containers.lock().unwrap() = vec![site_container(&site, 100, 0), postgres()];
    let mut sampler = Sampler::new(fake.clone());
    *fake.host.lock().unwrap() = host(0, 0);
    sampler.sample().await?;
    app.travel(1.minutes());
    *fake.host.lock().unwrap() = host(500, 1_000);
    sampler.sample().await?;

    update!(user { is_admin: true }).await?;
    app.get("/settings/server")
        .acting_as(&user)
        .await
        .assert_inertia()
        .component("settings/Server")
        .equals("server.latest.cpu", 0.5)
        .equals("server.latest.memory_total", 2048_i64 << 20)
        .has_count("server.points", 1)
        // Most memory first; site containers carry the site's name.
        .equals("server.containers.0.container", "supernova-postgres-1")
        .equals("server.containers.1.site", "Acme");

    // Old samples don't count as running.
    app.travel(10.minutes());
    app.get("/settings/server")
        .acting_as(&user)
        .await
        .assert_inertia()
        .has_count("server.containers", 0);
    Ok(())
}
