//! A new site deploys as soon as it has a repository and a domain.

mod support;

use app::models::{
    CloudflareAccount, Deployment, DeploymentStatus, GithubApp, GithubInstallation, Project, Role,
    Site, Team, User, Zone,
};
use app::workflows::DeploySite;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::workflow;
use serde_json::{Value, json};

/// A team that connected GitHub (`dvflw`) and the zone acme.test.
async fn connected_team() -> laravel::Result<(Team, User, Project)> {
    let (team, user) = support::member(Role::Member).await?;
    create!(GithubApp::factory() { app_id: 9001 }).await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    installation.teams().attach(&team).await?;
    // The token is cached, so no real key is needed.
    laravel::cache::put(
        "github:installation-token:9001:42",
        "ghs_test".to_string(),
        std::time::Duration::from_secs(60),
    )
    .await?;
    let account = create!(CloudflareAccount::factory() { api_token: "good-token" }).await?;
    account.teams().attach(&team).await?;
    create!(Zone::factory() {
        cloudflare_account_id: account.id,
        cloudflare_id: "zone1",
        name: "acme.test",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    Ok((team, user, project))
}

/// GitHub with a `main` branch and no other, and Cloudflare with `records`
/// for the site's domain.
fn fake_apis(records: Value) -> client::HttpFake {
    client::fake()
        .with(
            "api.github.com/repos/dvflw/acme-www/commits/*",
            |request: &client::Request| {
                if !request.url().to_string().ends_with("main") {
                    return client::response().status(422).json(json!({}));
                }
                client::response().json(json!({
                    "sha": "0123456789abcdef",
                    "commit": { "message": "Fix the footer" },
                    "author": { "login": "michael" },
                }))
            },
        )
        .with(
            "api.cloudflare.com/client/v4/zones/zone1/dns_records*",
            json!({ "success": true, "errors": [], "result": records }),
        )
        .prevent_stray_requests()
}

fn form(domain: &'static str, branch: &'static str) -> [(&'static str, &'static str); 5] {
    [
        ("name", "Acme www"),
        ("framework", "static"),
        ("repository", "dvflw/acme-www"),
        ("production_branch", branch),
        ("domain", domain),
    ]
}

#[laravel::test]
async fn a_new_site_deploys_once_without_a_push(app: Application) -> laravel::Result<()> {
    let (team, user, project) = connected_team().await?;
    let workflows = workflow::fake();
    let _http = fake_apis(json!([]));
    let sites = format!("/teams/{}/projects/{}/sites", team.slug, project.slug);

    app.post(&sites)
        .acting_as(&user)
        .form(form("www.acme.test", "main"))
        .await
        .assert_redirect_to(format!("{sites}/acme-www"));

    let deployment = Deployment::query().sole().await?;
    assert_eq!(deployment.status, DeploymentStatus::Queued);
    assert_eq!(deployment.trigger, "first");
    assert_eq!(deployment.commit_sha, "0123456789abcdef");
    assert_eq!(deployment.commit_message.as_deref(), Some("Fix the footer"));
    assert_eq!(deployment.pull_request, None);
    workflows.assert_started_where(|started: &DeploySite| started.deployment_id == deployment.id);

    // Saving it again doesn't deploy it again.
    app.put(format!("{sites}/acme-www"))
        .acting_as(&user)
        .form(form("www.acme.test", "main"))
        .await
        .assert_redirect();
    assert_eq!(Deployment::query().count().await?, 1);
    Ok(())
}

#[laravel::test]
async fn a_domain_in_use_or_a_missing_branch_waits_for_a_push(
    app: Application,
) -> laravel::Result<()> {
    let (team, user, project) = connected_team().await?;
    let _workflows = workflow::fake();
    let _http = fake_apis(json!([{
        "id": "r1", "type": "A", "name": "www.acme.test", "content": "192.0.2.1", "ttl": 1,
    }]));
    let sites = format!("/teams/{}/projects/{}/sites", team.slug, project.slug);

    for branch in ["main", "gone"] {
        app.post(&sites)
            .acting_as(&user)
            .form(form("www.acme.test", branch))
            .await
            .assert_redirect();
    }

    assert_eq!(Site::query().count().await?, 2);
    assert_eq!(Deployment::query().count().await?, 0);
    Ok(())
}

#[laravel::test]
async fn a_site_deploys_when_it_gets_its_domain(app: Application) -> laravel::Result<()> {
    let (team, user, project) = connected_team().await?;
    let _workflows = workflow::fake();
    let _http = fake_apis(json!([]));
    let sites = format!("/teams/{}/projects/{}/sites", team.slug, project.slug);

    app.post(&sites)
        .acting_as(&user)
        .form(form("", "main"))
        .await
        .assert_redirect();
    assert_eq!(Deployment::query().count().await?, 0);

    app.put(format!("{sites}/acme-www"))
        .acting_as(&user)
        .form(form("www.acme.test", "main"))
        .await
        .assert_redirect();
    assert_eq!(Deployment::query().sole().await?.trigger, "first");
    Ok(())
}
