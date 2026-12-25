//! Sites served straight from this server, with no cloud account.

mod support;

use std::sync::Arc;

use app::models::{
    CloudAccount, Deployment, DeploymentStatus, Framework, GithubInstallation, Project, Role, Site,
    Team, User, Zone,
};
use app::runtime::{FakeDriver, RuntimeDriver};
use app::workflows::RunRelease;
use app::{hosting, this_server};
use laravel::Application;
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

const HERE: &str = "203.0.113.5";

fn answering() -> Application {
    app::testing::configure()
        .with_env("PUBLIC_IP", HERE)
        .with_env("BUILDKIT_HOST", "tcp://buildkitd:1234")
        .create()
}

async fn domain(team: &Team, name: &str) -> laravel::Result<Zone> {
    Ok(this_server::add_domain(team, name)
        .await?
        .expect("the domain is free"))
}

async fn site(team: &Team, framework: Framework) -> laravel::Result<(Site, Deployment)> {
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        slug: "acme-www",
        framework,
        repository: "dvflw/acme-www",
        production_branch: "main",
        domain: "www.acme.test",
    })
    .await?;
    Site::match_zones(team).await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    let deployment = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "rollback",
        branch: "main",
        commit_sha: "abc123",
        commit_message: "Fix the footer",
        github_installation_id: installation.id,
        image: Some("supernova/site-1:7".to_string()),
    })
    .await?;
    Ok((Site::find_or_fail(site.id).await?, deployment))
}

#[laravel::test(app = answering)]
async fn a_nextjs_site_runs_without_any_cloud(app: Application) -> laravel::Result<()> {
    let (team, _) = support::member(Role::Owner).await?;
    domain(&team, "acme.test").await?;
    let (mut site, deployment) = site(&team, Framework::Nextjs).await?;
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    // Nothing may be asked of Cloudflare, or of anyone else.
    let _http = client::fake().prevent_stray_requests();

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let container = format!("sn-site-{}-{}", site.id, deployment.id);
    assert_eq!(
        driver.calls(),
        [
            format!("start {container} supernova/site-1:7"),
            format!("promote www.acme.test {container}"),
            "https on www.acme.test".into(),
            format!("stop all but {container}"),
        ]
    );
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    assert!(!deployment.log.unwrap_or_default().contains("Cloudflare"));

    // The background jobs that read from Cloudflare leave it alone.
    app::dns_drift::check_all().await?;
    app::traffic::sync_all().await?;

    // Losing its domain takes it offline.
    update!(site {
        domain: None::<String>
    })
    .await?;
    hosting::retire_all(site.id).await?;
    hosting::sweep().await?;
    assert_eq!(
        driver.calls()[4..],
        [
            "https off www.acme.test".to_string(),
            format!("remove releases {}", site.id),
        ]
    );

    Ok(())
}

#[laravel::test(app = answering)]
async fn hostnames_redirect_from_here(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    domain(&team, "acme.test").await?;
    let (mut site, deployment) = site(&team, Framework::Nextjs).await?;
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    let _http = client::fake().prevent_stray_requests();
    let project = Project::find_or_fail(site.project_id).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    app.post(format!("{url}/redirects"))
        .acting_as(&owner)
        .form(json!({ "hostname": "acme.test" }))
        .await
        .assert_redirect();

    // Going live brings the redirect up too.
    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();
    let stopped = format!("stop all but sn-site-{}-{}", site.id, deployment.id);
    assert_eq!(
        driver.calls()[2..],
        [
            "https on www.acme.test",
            &stopped,
            "redirect acme.test www.acme.test",
            "https on acme.test",
        ]
    );

    // They swap: the old redirect goes, but its hostname keeps answering.
    app::redirects::remove(site.id, "acme.test").await?;
    update!(site {
        domain: Some("acme.test".to_string())
    })
    .await?;
    app::redirects::add(site.id, "www.acme.test").await?;
    let mut again = Deployment::find_or_fail(deployment.id).await?;
    update!(again {
        status: DeploymentStatus::Queued
    })
    .await?;
    let before = driver.calls().len();
    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();
    hosting::sweep().await?;
    let calls = driver.calls()[before..].to_vec();
    assert_eq!(
        calls[2..],
        [
            "redirect acme.test off",
            "https on acme.test",
            &stopped,
            "redirect www.acme.test acme.test",
            "https on www.acme.test",
            // The sweep makes sure.
            "redirect acme.test off",
        ],
        "{calls:?}"
    );

    Ok(())
}

fn at_acme() -> Application {
    app::testing::configure()
        .with_env("PUBLIC_IP", HERE)
        .with_env("APP_URL", "https://www.acme.test")
        .create()
}

#[laravel::test(app = at_acme)]
async fn a_site_cannot_take_the_dashboards_address(app: Application) -> laravel::Result<()> {
    let (team, _) = support::member(Role::Owner).await?;
    domain(&team, "acme.test").await?;
    let (_, deployment) = site(&team, Framework::Nextjs).await?;
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();
    assert!(driver.calls().is_empty());

    Ok(())
}

#[laravel::test(app = answering)]
async fn a_domain_page_checks_where_the_dns_points(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;

    app.post(format!("/teams/{}/server-domains", team.slug))
        .acting_as(&owner)
        .form(json!({ "domain": "Acme.test" }))
        .await
        .assert_redirect();
    let zone = Zone::query().first().await?.expect("the domain was added");
    assert_eq!(zone.name, "acme.test");
    site(&team, Framework::Nextjs).await?;

    let _http = client::fake()
        .with("cloudflare-dns.com/*", |request: &Request| {
            let answer = if request.url().contains("type=AAAA") {
                json!([])
            } else {
                json!([
                    { "name": "www.acme.test", "type": 5, "data": "acme.test." },
                    { "name": "acme.test", "type": 1, "data": HERE },
                ])
            };
            client::response().json(json!({ "Status": 0, "Answer": answer }))
        })
        .prevent_stray_requests();
    app.get(format!("/teams/{}/zones/{}", team.slug, zone.external_id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .component("zones/Server")
        .load_deferred_props()
        .await
        .has_count("records", 1)
        .equals("records.0.type", "A")
        .equals("records.0.name", "www.acme.test")
        .equals("records.0.content", HERE)
        .equals("records.0.status", "ok");

    // It can't go while a site uses it.
    app.delete(format!(
        "/teams/{}/server-domains/{}",
        team.slug, zone.external_id
    ))
    .acting_as(&owner)
    .await
    .assert_redirect();
    assert_eq!(Zone::query().count().await?, 1);

    Ok(())
}

#[laravel::test(app = answering)]
async fn a_domain_belongs_to_one_team(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let zone = domain(&team, "acme.test").await?;
    let account = CloudAccount::query().first().await?.unwrap();

    // The owner also runs a second team, which must not get at it.
    let other = Team::factory().create().await?;
    support::join(&other, &owner, Role::Owner).await?;
    for name in ["acme.test", "blog.acme.test"] {
        app.post(format!("/teams/{}/server-domains", other.slug))
            .acting_as(&owner)
            .form(json!({ "domain": name }))
            .await
            .assert_invalid(&["domain"]);
    }
    assert!(
        this_server::add_domain(&other, "acme.example")
            .await?
            .is_ok()
    );
    assert!(
        this_server::add_domain(&team, "blog.acme.test")
            .await?
            .is_ok()
    );
    app.post(format!("/teams/{}/cloud-accounts/link", other.slug))
        .acting_as(&owner)
        .form(json!({ "account_id": account.id }))
        .await
        .assert_invalid(&["account_id"]);
    app.get(format!("/teams/{}/zones/{}", other.slug, zone.external_id))
        .acting_as(&owner)
        .await
        .assert_not_found();

    // It isn't an account with a token to replace or zones to fetch.
    app.post(format!(
        "/teams/{}/cloud-accounts/{}/sync",
        team.slug, account.id
    ))
    .acting_as(&owner)
    .await
    .assert_not_found();

    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    app.post(format!("/teams/{}/server-domains", team.slug))
        .acting_as(&viewer)
        .form(json!({ "domain": "other.test" }))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test(app = answering)]
async fn deleting_a_team_frees_its_domains(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    domain(&team, "acme.test").await?;
    let (site, deployment) = site(&team, Framework::Nextjs).await?;
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    let _http = client::fake().prevent_stray_requests();
    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    app.delete(format!("/teams/{}", team.slug))
        .acting_as(&owner)
        .await
        .assert_redirect();
    hosting::sweep().await?;

    // The site still goes offline, and another team can have the domain.
    let calls = driver.calls();
    assert!(calls.contains(&"https off www.acme.test".to_string()));
    assert!(calls.contains(&format!("remove releases {}", site.id)));
    let other = Team::factory().create().await?;
    domain(&other, "acme.test").await?;

    Ok(())
}

#[laravel::test]
async fn it_takes_an_address_to_answer_at(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;

    app.post(format!("/teams/{}/server-domains", team.slug))
        .acting_as(&owner)
        .form(json!({ "domain": "acme.test" }))
        .await
        .assert_invalid(&["domain"]);
    app.get(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("server", json!(null));

    Ok(())
}
