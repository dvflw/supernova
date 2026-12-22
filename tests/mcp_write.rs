mod support;

use app::models::{
    AuditLog, CloudflareAccount, Deployment, DeploymentStatus, EnvScope, GithubApp,
    GithubInstallation, PersonalAccessToken, Project, Role, Scope, Site, SiteEnvVar, Team, User,
    Zone,
};
use app::workflows::DeploySite;
use laravel::db::{self, col, values};
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::workflow;
use serde_json::{Value, json};

/// A team with someone in `role`, a GitHub-linked site on shop.example.com
/// in the zone example.com.
async fn setup(role: Role) -> laravel::Result<(Team, User, Site)> {
    let (team, user) = support::member(role).await?;
    GithubApp::factory().create().await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    installation.teams().attach(&team).await?;
    let account = create!(CloudflareAccount::factory() { api_token: "good-token" }).await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        cloudflare_account_id: account.id,
        cloudflare_id: "cf-zone",
        name: "example.com",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        slug: "shop",
        domain: "shop.example.com",
        zone_id: zone.id,
        repository: "dvflw/shop",
    })
    .await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "0123456789abcdef",
        github_installation_id: installation.id,
    })
    .await?;
    Ok((team, user, site))
}

async fn token(user: &User, team: &Team, scopes: &[Scope]) -> laravel::Result<String> {
    Ok(
        PersonalAccessToken::issue(user, team, "Claude", scopes, None)
            .await?
            .1,
    )
}

fn call(tool: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })
}

#[laravel::test]
async fn write_tools_need_a_write_token(app: Application) -> laravel::Result<()> {
    let (team, user, _) = setup(Role::Member).await?;
    let read = token(&user, &team, &[]).await?;
    let write = token(&user, &team, &[Scope::Write]).await?;
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    app.post("/mcp")
        .token(&read)
        .json(list.clone())
        .await
        .assert_json_count_at("result.tools", 12);
    app.post("/mcp")
        .token(&write)
        .json(list)
        .await
        .assert_json_count_at("result.tools", 22);
    app.post("/mcp")
        .token(&read)
        .json(call("purge_cache", json!({ "site": "shop" })))
        .await
        .assert_json_path("error.code", -32602);

    Ok(())
}

#[laravel::test]
async fn members_deploy_and_set_variables_but_viewers_cant(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (team, member, site) = setup(Role::Member).await?;
    let write = token(&member, &team, &[Scope::Write]).await?;

    let deployed = app
        .post("/mcp")
        .token(&write)
        .json(call("deploy_site", json!({ "site": "shop" })))
        .await;
    deployed
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.deployment.status", "queued")
        .assert_json_path(
            "result.structuredContent.deployment.commit",
            "0123456789abcdef",
        );
    let id = deployed.json()["result"]["structuredContent"]["deployment"]["id"]
        .as_i64()
        .unwrap();
    workflows.assert_started_where::<DeploySite>(|run| run.deployment_id == id);

    app.post("/mcp")
        .token(&write)
        .json(call("set_env_var", json!({ "site": "shop", "key": "API_URL", "value": "https://api.example.com", "environment": "production" })))
        .await
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.result", "added");
    let vars = SiteEnvVar::all_for(site.id).await?;
    assert_eq!(vars.len(), 1);
    assert_eq!(vars[0].value.as_str(), "https://api.example.com");
    assert_eq!(vars[0].environment, EnvScope::Production);
    // The value stays out of the audit log.
    let logged: Vec<String> = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::description)
        .await?;
    assert!(logged.iter().any(|line| line.contains("API_URL")));
    assert!(!logged.iter().any(|line| line.contains("api.example.com")));

    app.post("/mcp")
        .token(&write)
        .json(call(
            "set_env_var",
            json!({ "site": "shop", "key": "PORT", "value": "1" }),
        ))
        .await
        .assert_json_path("result.isError", true);

    // A viewer's write token still can't change anything.
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    let theirs = token(&viewer, &team, &[Scope::Write]).await?;
    app.post("/mcp")
        .token(&theirs)
        .json(call("deploy_site", json!({ "site": "shop" })))
        .await
        .assert_json_path("result.isError", true);
    assert_eq!(Deployment::query().count().await?, 2);

    Ok(())
}

#[laravel::test]
async fn admins_change_dns_and_mute_alerts(app: Application) -> laravel::Result<()> {
    let http = client::fake()
        .with("api.cloudflare.com/client/v4/zones/cf-zone/dns_records", |request: &Request| {
            let body: Value = request.json().unwrap();
            client::response().json(json!({
                "success": true,
                "result": { "id": "new", "type": body["type"], "name": body["name"], "content": body["content"], "ttl": 1, "proxied": false },
            }))
        })
        .with("api.cloudflare.com/client/v4/zones/cf-zone/dns_records*", |_: &Request| {
            client::response().json(json!({ "success": true, "result": [], "result_info": { "page": 1, "total_pages": 1 } }))
        })
        .with("api.cloudflare.com/client/v4/zones/cf-zone/purge_cache", |_: &Request| {
            client::response().json(json!({ "success": true, "result": { "id": "cf-zone" } }))
        })
        .prevent_stray_requests();
    let (team, owner, site) = setup(Role::Owner).await?;
    let write = token(&owner, &team, &[Scope::Write]).await?;

    app.post("/mcp")
        .token(&write)
        .json(call(
            "create_dns_record",
            json!({ "zone": "example.com", "type": "txt", "name": "_verify", "content": "abc" }),
        ))
        .await
        .assert_json_path("result.isError", false)
        .assert_json_path(
            "result.structuredContent.record.name",
            "_verify.example.com",
        );
    http.assert_sent(|request| {
        request.method() == "POST"
            && request.url().ends_with("/zones/cf-zone/dns_records")
            && request
                .json::<Value>()
                .is_ok_and(|body| body["name"] == "_verify.example.com")
    });
    app.post("/mcp")
        .token(&write)
        .json(call("create_dns_record", json!({ "zone": "example.com", "type": "MX", "name": "@", "content": "mail.example.com" })))
        .await
        .assert_json_path("result.isError", true);

    app.post("/mcp")
        .token(&write)
        .json(call("purge_cache", json!({ "site": "shop" })))
        .await
        .assert_json_path("result.structuredContent.purged", "shop.example.com");

    // Muting the team's alert, and not another team's.
    let now = laravel::now().timestamp();
    db::table("alerts")
        .insert(values! {
            site_id: site.id, key: format!("site:{}:traffic", site.id), kind: "traffic",
            title: "Shop: traffic spike", summary: "Busy", opened_at: now, peak: 1.0,
            open_notified: true, resolve_notified: false,
        })
        .await?;
    db::table("alerts")
        .insert(values! {
            key: "host:disk", kind: "disk", title: "Droplet disk", summary: "Full",
            opened_at: now, peak: 1.0, open_notified: true, resolve_notified: false,
        })
        .await?;
    let ours: i64 = db::table("alerts")
        .filter(col("kind").eq("traffic"))
        .value("id")
        .await?
        .unwrap();
    let host: i64 = db::table("alerts")
        .filter(col("kind").eq("disk"))
        .value("id")
        .await?
        .unwrap();
    app.post("/mcp")
        .token(&write)
        .json(call("silence_alert", json!({ "alert": ours, "hours": 24 })))
        .await
        .assert_json_path("result.isError", false);
    app.post("/mcp")
        .token(&write)
        .json(call("silence_alert", json!({ "alert": host, "hours": 24 })))
        .await
        .assert_json_path("result.isError", true);
    assert_eq!(db::table("alert_mutes").count().await?, 1);

    // Members can't change DNS.
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let theirs = token(&member, &team, &[Scope::Write]).await?;
    app.post("/mcp")
        .token(&theirs)
        .json(call(
            "create_dns_record",
            json!({ "zone": "example.com", "type": "A", "name": "www", "content": "192.0.2.1" }),
        ))
        .await
        .assert_json_path("result.isError", true);

    Ok(())
}
