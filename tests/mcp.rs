mod support;

use app::models::{
    AuditLog, CloudAccount, Deployment, DeploymentStatus, Membership, PersonalAccessToken, Project,
    Role, Scope, Site, Team, User, Zone,
};
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

/// A team with a member, one project and a site on shop.example.com.
async fn team_with_site() -> laravel::Result<(Team, User, Project, Site)> {
    let (team, user) = support::member(Role::Member).await?;
    let project =
        create!(Project::factory() { team_id: team.id, name: "Acme", slug: "acme" }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        name: "Shop",
        slug: "shop",
        domain: "shop.example.com",
    })
    .await?;
    Ok((team, user, project, site))
}

async fn token(user: &User, team: &Team) -> laravel::Result<String> {
    Ok(
        PersonalAccessToken::issue(user, team, "Claude", &[Scope::Read], None)
            .await?
            .1,
    )
}

fn rpc(id: i64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn call(id: i64, tool: &str, arguments: Value) -> Value {
    rpc(
        id,
        "tools/call",
        json!({ "name": tool, "arguments": arguments }),
    )
}

#[laravel::test]
async fn agents_need_a_live_token_of_a_current_member(app: Application) -> laravel::Result<()> {
    let (team, user, _, _) = team_with_site().await?;
    let ping = rpc(1, "ping", json!({}));

    app.post("/mcp").json(ping.clone()).await.assert_status(401);
    app.post("/mcp")
        .token("snp_not-a-real-token")
        .json(ping.clone())
        .await
        .assert_status(401);

    let plaintext = token(&user, &team).await?;
    // Only the hash is stored.
    let stored = PersonalAccessToken::query().first().await?.unwrap();
    assert_ne!(stored.token_hash, plaintext);
    app.post("/mcp")
        .token(&plaintext)
        .json(ping.clone())
        .await
        .assert_ok()
        .assert_json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }));

    // A web page on another site can't use it.
    app.post("/mcp")
        .token(&plaintext)
        .header("origin", "https://evil.example")
        .json(ping.clone())
        .await
        .assert_status(403);

    // No event stream to open.
    app.get("/mcp").token(&plaintext).await.assert_status(405);

    // Expired tokens stop working.
    let expired = PersonalAccessToken::issue(
        &user,
        &team,
        "Old",
        &[],
        Some(laravel::now().minus(1.minutes()).timestamp()),
    )
    .await?
    .1;
    app.post("/mcp")
        .token(&expired)
        .json(ping.clone())
        .await
        .assert_status(401);

    // So do tokens of people who left the team.
    Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .delete()
        .await?;
    app.post("/mcp")
        .token(&plaintext)
        .json(ping)
        .await
        .assert_status(401);

    Ok(())
}

#[laravel::test]
async fn an_agent_sees_its_teams_sites_deploys_and_alerts(app: Application) -> laravel::Result<()> {
    let (team, user, _, site) = team_with_site().await?;
    let plaintext = token(&user, &team).await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Failed,
        trigger: "push",
        branch: "main",
        commit_sha: "abc1234",
        log: "npm ERR! missing script: build",
        error: "The build failed.",
    })
    .await?;

    let initialized = app
        .post("/mcp")
        .token(&plaintext)
        .json(rpc(1, "initialize", json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } })))
        .await;
    initialized
        .assert_ok()
        .assert_json_path("result.protocolVersion", "2025-03-26")
        .assert_json_path("result.serverInfo.name", "supernova");

    // Notifications get no answer.
    app.post("/mcp")
        .token(&plaintext)
        .json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await
        .assert_status(202);

    app.post("/mcp")
        .token(&plaintext)
        .json(rpc(2, "tools/list", json!({})))
        .await
        .assert_json_count_at("result.tools", 12)
        .assert_json_path("result.tools.0.annotations.readOnlyHint", true);

    let sites = app
        .post("/mcp")
        .token(&plaintext)
        .json(call(3, "list_sites", json!({})))
        .await;
    sites
        .assert_json_path("result.isError", false)
        .assert_json_path(
            "result.structuredContent.sites.0.domain",
            "shop.example.com",
        )
        .assert_json_path(
            "result.structuredContent.sites.0.production.status",
            "failed",
        );
    let deployment = sites.json()["result"]["structuredContent"]["sites"][0]["production"]["id"]
        .as_i64()
        .unwrap();

    app.post("/mcp")
        .token(&plaintext)
        .json(call(
            4,
            "get_site",
            json!({ "site": "https://shop.example.com/" }),
        ))
        .await
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.slug", "shop");

    app::deploy_steps::start(deployment, "build").await?;
    app.post("/mcp")
        .token(&plaintext)
        .json(call(
            5,
            "get_deployment_logs",
            json!({ "deployment": deployment }),
        ))
        .await
        .assert_json_path(
            "result.structuredContent.log",
            "npm ERR! missing script: build",
        )
        .assert_json_path("result.structuredContent.steps.0.step", "Build");

    // Another team's site and deployment look like nothing at all.
    let (other, _) = support::member(Role::Owner).await?;
    let other_project = create!(Project::factory() { team_id: other.id }).await?;
    let other_site =
        create!(Site::factory() { project_id: other_project.id, slug: "other-shop" }).await?;
    let theirs = create!(Deployment {
        site_id: other_site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "def5678",
    })
    .await?;
    assert_ne!(other.id, team.id);
    app.post("/mcp")
        .token(&plaintext)
        .json(call(
            6,
            "get_deployment_logs",
            json!({ "deployment": theirs.id }),
        ))
        .await
        .assert_json_path("result.isError", true);
    app.post("/mcp")
        .token(&plaintext)
        .json(call(7, "get_site", json!({ "site": "nope" })))
        .await
        .assert_json_path("result.isError", true);

    // Unknown tools and methods are protocol errors.
    app.post("/mcp")
        .token(&plaintext)
        .json(call(8, "delete_everything", json!({})))
        .await
        .assert_json_path("error.code", -32602);
    app.post("/mcp")
        .token(&plaintext)
        .json(rpc(9, "resources/list", json!({})))
        .await
        .assert_json_path("error.code", -32601);

    // Every tool call is in the audit log.
    let audited = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .filter(AuditLog::action.eq("mcp.list_sites"))
        .count()
        .await?;
    assert_eq!(audited, 1);

    Ok(())
}

#[laravel::test]
async fn dns_records_are_read_live_from_cloudflare(app: Application) -> laravel::Result<()> {
    let http = client::fake()
        .with("api.cloudflare.com/client/v4/zones/cf-zone/dns_records*", |_: &Request| {
            client::response().json(json!({
                "success": true,
                "result": [{ "id": "r1", "type": "A", "name": "shop.example.com", "content": "192.0.2.1", "ttl": 1, "proxied": true, "proxiable": true }],
                "result_info": { "page": 1, "total_pages": 1 },
            }))
        })
        .prevent_stray_requests();
    let (team, user, _, _) = team_with_site().await?;
    let account = create!(CloudAccount::factory() { api_token: "good-token" }).await?;
    account.teams().attach(&team).await?;
    create!(Zone::factory() {
        account_id: account.id,
        external_id: "cf-zone",
        name: "example.com",
    })
    .await?;
    let plaintext = token(&user, &team).await?;

    app.post("/mcp")
        .token(&plaintext)
        .json(call(
            1,
            "list_dns_records",
            json!({ "zone": "example.com" }),
        ))
        .await
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.records.0.content", "192.0.2.1");
    http.assert_sent(|request| request.url().contains("/zones/cf-zone/dns_records"));

    app.post("/mcp")
        .token(&plaintext)
        .json(call(2, "list_dns_records", json!({ "zone": "other.com" })))
        .await
        .assert_json_path("result.isError", true);

    Ok(())
}

#[laravel::test]
async fn people_make_and_revoke_their_own_tokens(app: Application) -> laravel::Result<()> {
    let (team, user, _, _) = team_with_site().await?;

    app.post("/settings/tokens")
        .acting_as(&user)
        .json(json!({ "name": "Claude", "team_id": team.id.to_string(), "days": "90" }))
        .await
        .assert_redirect();
    let [token] = PersonalAccessToken::query()
        .get()
        .await?
        .try_into()
        .unwrap();
    assert_eq!(token.scopes, "read");
    assert!(token.expires_at.is_some());

    // Read and write, when asked.
    app.post("/settings/tokens")
        .acting_as(&user)
        .json(json!({ "name": "Deployer", "team_id": team.id, "access": "write", "days": 0 }))
        .await
        .assert_redirect();
    let deployer = PersonalAccessToken::query()
        .filter(PersonalAccessToken::name.eq("Deployer"))
        .first()
        .await?
        .unwrap();
    assert_eq!(deployer.scopes, "read,write");
    assert!(deployer.expires_at.is_none());
    deployer.delete().await?;

    // Not for a team they aren't on.
    let (other, _) = support::member(Role::Owner).await?;
    app.post("/settings/tokens")
        .acting_as(&user)
        .from("/settings/tokens")
        .json(json!({ "name": "Sneaky", "team_id": other.id, "days": 0 }))
        .await
        .assert_invalid(&["team_id"]);

    // The page lists it without its hash.
    let mut user = user;
    update!(user {
        current_team_id: Some(team.id)
    })
    .await?;
    let page = app.get("/settings/tokens").acting_as(&user).await;
    assert!(!page.text().contains(&token.token_hash));
    page.assert_inertia()
        .component("settings/Tokens")
        .has_count("tokens", 1)
        .etc();

    // Only its owner can revoke it.
    let stranger = User::factory().create().await?;
    app.delete(format!("/settings/tokens/{}", token.id))
        .acting_as(&stranger)
        .await
        .assert_not_found();
    app.delete(format!("/settings/tokens/{}", token.id))
        .acting_as(&user)
        .await
        .assert_redirect();
    assert_eq!(PersonalAccessToken::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn each_token_is_rate_limited(app: Application) -> laravel::Result<()> {
    let (team, user, _, _) = team_with_site().await?;
    let mine = token(&user, &team).await?;
    let other = token(&user, &team).await?;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    // The limit gives a call back every half second, so a slow run would
    // earn one back before the last call. Stop the clock.
    app.freeze_time();

    for _ in 0..app::mcp::CALLS_PER_MINUTE {
        app.post("/mcp")
            .token(&mine)
            .json(ping.clone())
            .await
            .assert_ok();
    }
    app.post("/mcp")
        .token(&mine)
        .json(ping.clone())
        .await
        .assert_status(429)
        .assert_json_path("error.code", -32000);
    // Another token has its own allowance.
    app.post("/mcp").token(&other).json(ping).await.assert_ok();

    Ok(())
}
