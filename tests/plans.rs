mod support;

use std::sync::Arc;

use app::models::{
    AuditLog, Deployment, DeploymentStatus, Framework, Plan, Project, Role, Site, Team,
};
use app::runtime::{FakeDriver, RuntimeDriver};
use app::workflows::ResizeSite;
use laravel::db::{self, values};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel::workflow;
use serde_json::json;

/// A live Next.js site in the team's project.
async fn live_site(project: &Project, name: &str) -> laravel::Result<Site> {
    let site = create!(Site::factory() {
        project_id: project.id,
        name: name,
        framework: Framework::Nextjs,
    })
    .await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "0123456789abcdef0123456789abcdef01234567",
        finished_at: Timestamp::now(),
    })
    .await?;
    Ok(site)
}

async fn droplet_with(memory_mb: i64) -> laravel::Result<()> {
    db::table("host_metrics")
        .insert(values! {
            sampled_at: Timestamp::now(),
            cpu: 0.1,
            cores: 1,
            memory_used: 900_i64 << 20,
            memory_total: memory_mb << 20,
            disk_used: 10_i64 << 30,
            disk_total: 50_i64 << 30,
            load1: 0.2,
        })
        .await?;
    Ok(())
}

fn url(team: &Team, project: &Project, site: &Site) -> String {
    format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    )
}

#[laravel::test]
async fn admins_change_a_plan_and_the_container_is_resized_in_place(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (team, admin) = support::member(Role::Admin).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = live_site(&project, "Shop").await?;
    live_site(&project, "Blog").await?;
    // Another team's site, not deployed yet, still claims its plan, but
    // only as a number.
    let (other_team, _) = support::member(Role::Owner).await?;
    let other_project = create!(Project::factory() { team_id: other_team.id }).await?;
    create!(Site::factory() {
        project_id: other_project.id,
        name: "Secret client",
        framework: Framework::Nextjs,
    })
    .await?;
    droplet_with(4096).await?;
    let url = url(&team, &project, &site);

    app.get(&url)
        .acting_as(&admin)
        .await
        .assert_inertia()
        .equals("site.plan", "small")
        .equals("can.plan", true)
        .has_count("plans", 3)
        .load_deferred_props()
        .await
        // 4 GB less 1 GB for the platform and 512 MB for two previews.
        .equals("capacity.available_mb", 2560)
        .equals("capacity.committed_mb", 768)
        .has_count("capacity.sites", 2)
        .equals("capacity.other_teams_mb", 256);

    app.put(format!("{url}/plan"))
        .acting_as(&admin)
        .from(&url)
        .json(json!({ "plan": "large" }))
        .await
        .assert_redirect_to(&url);

    let site = Site::find(site.id).await?.expect("site");
    assert_eq!(site.plan, Plan::Large);
    workflows.assert_started_where::<ResizeSite>(|run| run.site_id == site.id);

    let log = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::description)
        .await?;
    assert_eq!(
        log,
        ["Moved Shop from the Small plan to Large (1024 MB, 2 CPU)"]
    );

    Ok(())
}

#[laravel::test]
async fn a_plan_the_droplet_cannot_hold_is_refused(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (team, owner) = support::member(Role::Owner).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = live_site(&project, "Shop").await?;
    live_site(&project, "Blog").await?;
    // 2 GB leaves 512 MB for production: two small sites.
    droplet_with(2048).await?;
    let url = url(&team, &project, &site);

    app.put(format!("{url}/plan"))
        .acting_as(&owner)
        .from(&url)
        .json(json!({ "plan": "medium" }))
        .await
        .assert_invalid(&["plan"]);
    assert_eq!(Site::find(site.id).await?.unwrap().plan, Plan::Small);
    workflows.assert_nothing_started();

    // Static sites have no plan.
    let static_site =
        create!(Site::factory() { project_id: project.id, framework: Framework::Astro }).await?;
    app.put(format!("{}/plan", self::url(&team, &project, &static_site)))
        .acting_as(&owner)
        .json(json!({ "plan": "large" }))
        .await
        .assert_invalid(&["plan"]);

    Ok(())
}

#[laravel::test]
async fn members_cannot_change_plans(app: Application) -> laravel::Result<()> {
    let (team, member) = support::member(Role::Member).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = live_site(&project, "Shop").await?;

    app.put(format!("{}/plan", url(&team, &project, &site)))
        .acting_as(&member)
        .json(json!({ "plan": "large" }))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn the_resize_applies_the_plan_saved_now(app: Application) -> laravel::Result<()> {
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    let (team, _) = support::member(Role::Owner).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let mut site = live_site(&project, "Shop").await?;
    laravel::model::update!(site { plan: Plan::Medium }).await?;

    app.workflow(ResizeSite { site_id: site.id })
        .await
        .assert_completed();

    assert_eq!(driver.calls(), [format!("resize {} 512MB 1 cpus", site.id)]);

    Ok(())
}
