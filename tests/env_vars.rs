//! Pasted `.env` files, variables a project shares, restarting with new
//! ones, and the agent tools and audit log filters around them.

mod support;

use app::models::{
    AuditLog, Deployment, DeploymentStatus, EnvScope, Framework, PersonalAccessToken, Project,
    ProjectEnvVar, Role, Scope, Site, SiteEnvVar, Team, User,
};
use app::workflows::RunRelease;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::workflow;
use serde_json::{Value, json};

async fn setup(role: Role, framework: Framework) -> laravel::Result<(Team, User, Project, Site)> {
    let (team, user) = support::member(role).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        slug: "shop",
        framework,
    })
    .await?;
    Ok((team, user, project, site))
}

async fn live(site: &Site, image: &str) -> laravel::Result<Deployment> {
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "0123456789abcdef",
        image: image,
        finished_at: laravel::now().timestamp(),
    })
    .await
}

fn call(tool: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })
}

#[laravel::test]
async fn a_pasted_file_is_saved_and_a_sites_own_variable_wins(
    app: Application,
) -> laravel::Result<()> {
    let (team, user, project, site) = setup(Role::Member, Framework::Nextjs).await?;
    let project_url = format!("/teams/{}/projects/{}", team.slug, project.slug);
    let site_url = format!("{project_url}/sites/{}", site.slug);

    app.post(format!("{project_url}/env/import"))
        .acting_as(&user)
        .json(json!({ "text": "API_URL=https://shared.test\nMAIL_KEY=shared-secret\nPORT=3000" }))
        .await
        .assert_redirect_to(&project_url);
    app.post(format!("{site_url}/env/import"))
        .acting_as(&user)
        .json(json!({ "text": "API_URL='https://shop.test'", "environment": "production" }))
        .await
        .assert_redirect_to(&site_url);

    let pairs = |vars: &[(&str, &str)]| -> Vec<(String, String)> {
        vars.iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    };
    assert_eq!(
        SiteEnvVar::pairs(&site, false).await?,
        pairs(&[
            ("API_URL", "https://shop.test"),
            ("MAIL_KEY", "shared-secret")
        ])
    );
    assert_eq!(
        SiteEnvVar::pairs(&site, true).await?,
        pairs(&[
            ("API_URL", "https://shared.test"),
            ("MAIL_KEY", "shared-secret")
        ])
    );
    let logged = AuditLog::query()
        .order_by(AuditLog::id)
        .first_or_fail()
        .await?;
    assert_eq!(
        logged.description,
        format!("Imported API_URL, MAIL_KEY on {}", project.name)
    );

    // A line it can't read saves nothing.
    app.post(format!("{site_url}/env/import"))
        .acting_as(&user)
        .json(json!({ "text": "GOOD=1\nnot a variable" }))
        .await
        .assert_invalid(&["text"]);
    assert_eq!(SiteEnvVar::all_for(site.id).await?.len(), 1);

    // The site's page names the project's, without the values.
    app.get(&site_url)
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals(
            "shared_env.0",
            json!({ "key": "API_URL", "environment": "all", "value": null }),
        );

    app.delete(format!("{project_url}/env"))
        .acting_as(&user)
        .json(json!({ "key": "MAIL_KEY" }))
        .await
        .assert_redirect_to(&project_url);
    assert_eq!(ProjectEnvVar::all_for(project.id).await?.len(), 1);

    // Viewers can't, and another team's project isn't found.
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    app.put(format!("{project_url}/env"))
        .acting_as(&viewer)
        .json(json!({ "key": "A", "value": "1" }))
        .await
        .assert_forbidden();
    app.get(&project_url)
        .acting_as(&viewer)
        .await
        .assert_inertia()
        .equals(
            "env.0",
            json!({ "key": "API_URL", "environment": "all", "value": null }),
        );
    Ok(())
}

#[laravel::test]
async fn a_site_restarts_with_its_live_image(app: Application) -> laravel::Result<()> {
    let (team, user, project, site) = setup(Role::Member, Framework::Nextjs).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    let workflows = workflow::fake();

    // Nothing is live yet.
    app.post(format!("{url}/env/apply"))
        .acting_as(&user)
        .await
        .assert_redirect_to(&url);
    workflows.assert_nothing_started();

    live(&site, "supernova/site-1:1").await?;
    app.post(format!("{url}/env/apply"))
        .acting_as(&user)
        .await
        .assert_redirect();
    let restart = Deployment::query()
        .order_by(Deployment::id.desc())
        .first_or_fail()
        .await?;
    assert_eq!(restart.trigger, "variables");
    assert_eq!(restart.image.as_deref(), Some("supernova/site-1:1"));
    workflows.assert_started_where::<RunRelease>(|run| run.deployment_id == restart.id);
    Ok(())
}

#[laravel::test]
async fn agents_set_up_a_site_and_never_see_values(app: Application) -> laravel::Result<()> {
    let (team, user, project, site) = setup(Role::Admin, Framework::Static).await?;
    let issue = async |scopes: &[Scope]| -> laravel::Result<String> {
        Ok(
            PersonalAccessToken::issue(&user, &team, "Claude", scopes, None)
                .await?
                .1,
        )
    };
    let write = issue(&[Scope::Write]).await?;
    let destructive = issue(&[Scope::Write, Scope::WriteDestructive]).await?;
    create!(SiteEnvVar {
        site_id: site.id,
        key: "API_KEY",
        value: "hunter2".to_string(),
        environment: EnvScope::All,
    })
    .await?;

    let list = app
        .post("/mcp")
        .token(&write)
        .json(call("list_env_vars", json!({ "site": "shop" })))
        .await;
    list.assert_json_path("result.structuredContent.variables.0.key", "API_KEY");
    assert!(!list.text().contains("hunter2"));

    app.post("/mcp")
        .token(&write)
        .json(call(
            "create_site",
            json!({ "project": project.slug, "name": "Blog", "framework": "astro", "domain": "Blog.example.com" }),
        ))
        .await
        .assert_json_path("result.isError", false);
    let blog = Site::query()
        .filter(Site::name.eq("Blog"))
        .first_or_fail()
        .await?;
    assert_eq!(blog.domain.as_deref(), Some("blog.example.com"));
    assert_eq!(blog.production_branch, "main");

    // The dashboard's rules hold here too.
    app.post("/mcp")
        .token(&write)
        .json(call(
            "update_site",
            json!({ "site": blog.slug, "domain": "not a domain" }),
        ))
        .await
        .assert_json_path("result.isError", true);
    app.post("/mcp")
        .token(&write)
        .json(call(
            "update_site",
            json!({ "site": blog.slug, "output_directory": "dist" }),
        ))
        .await
        .assert_json_path("result.isError", false);
    let blog = Site::find_or_fail(blog.id).await?;
    assert_eq!(blog.output_directory.as_deref(), Some("dist"));
    assert_eq!(blog.framework, Framework::Astro);
    assert_eq!(blog.domain.as_deref(), Some("blog.example.com"));

    // Taking a site offline takes a destructive token.
    let offline = call("update_site", json!({ "site": blog.slug, "domain": "" }));
    app.post("/mcp")
        .token(&write)
        .json(offline.clone())
        .await
        .assert_json_path("result.isError", true);
    app.post("/mcp")
        .token(&destructive)
        .json(offline)
        .await
        .assert_json_path("result.isError", false);
    assert_eq!(Site::find_or_fail(blog.id).await?.domain, None);

    let remove = call(
        "remove_env_var",
        json!({ "site": "shop", "key": "API_KEY" }),
    );
    app.post("/mcp").token(&write).json(remove.clone()).await;
    assert_eq!(SiteEnvVar::all_for(site.id).await?.len(), 1);
    app.post("/mcp")
        .token(&destructive)
        .json(remove)
        .await
        .assert_json_path("result.isError", false);
    assert_eq!(SiteEnvVar::all_for(site.id).await?.len(), 0);

    app.post("/mcp")
        .token(&write)
        .json(call("get_audit_log", json!({ "search": "Blog" })))
        .await
        .assert_json_path("result.isError", false)
        .assert_json_path(
            "result.structuredContent.entries.0.what",
            "Updated the site Blog through MCP",
        );
    Ok(())
}

#[laravel::test]
async fn agents_stop_builds_and_members_read_logs(app: Application) -> laravel::Result<()> {
    let (team, user, _, site) = setup(Role::Member, Framework::Nextjs).await?;
    let token = PersonalAccessToken::issue(&user, &team, "Claude", &[Scope::Write], None)
        .await?
        .1;
    let mut building = live(&site, "supernova/site-1:1").await?;
    update!(building {
        status: DeploymentStatus::Building
    })
    .await?;

    app.post("/mcp")
        .token(&token)
        .json(call(
            "stop_deployment",
            json!({ "deployment": building.id }),
        ))
        .await
        .assert_json_path("result.isError", false);
    assert_ne!(
        Deployment::find_or_fail(building.id).await?.status,
        DeploymentStatus::Building
    );
    app.post("/mcp")
        .token(&token)
        .json(call("stop_deployment", json!({ "deployment": 999_999 })))
        .await
        .assert_json_path("result.isError", true);

    for (level, line) in [("info", "ready"), ("error", "Error: boom")] {
        laravel::db::table("site_logs")
            .insert(laravel::db::values! {
                site_id: site.id, container: "sn-1", stream: "stdout", level: level, line: line,
                logged_at: laravel::now().timestamp(),
            })
            .await?;
    }
    app.post("/mcp")
        .token(&token)
        .json(call(
            "get_runtime_logs",
            json!({ "site": "shop", "level": "error", "minutes": 60 }),
        ))
        .await
        .assert_json_path("result.structuredContent.lines.0.line", "Error: boom")
        .assert_json_count_at("result.structuredContent.lines", 1);

    // Only admins read the audit log, and viewers read no logs.
    app.post("/mcp")
        .token(&token)
        .json(call("get_audit_log", json!({})))
        .await
        .assert_json_path("result.isError", true);
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    let theirs = PersonalAccessToken::issue(&viewer, &team, "Claude", &[], None)
        .await?
        .1;
    app.post("/mcp")
        .token(&theirs)
        .json(call("get_runtime_logs", json!({ "site": "shop" })))
        .await
        .assert_json_path("result.isError", true);
    Ok(())
}

#[laravel::test]
async fn the_audit_log_filters(app: Application) -> laravel::Result<()> {
    let (team, owner, project, site) = setup(Role::Owner, Framework::Nextjs).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}/env",
        team.slug, project.slug, site.slug
    );
    for (user, key) in [(&owner, "ONE"), (&member, "TWO")] {
        app.put(&url)
            .acting_as(user)
            .json(json!({ "key": key, "value": "1" }))
            .await;
    }
    let log = format!("/teams/{}/audit-logs", team.slug);
    for (query, count) in [
        ("", 2),
        ("?q=two", 1),
        (&*format!("?user={}", owner.id), 1),
        ("?area=Sites+and+variables", 2),
        ("?area=Deploys", 0),
    ] {
        app.get(format!("{log}{query}"))
            .acting_as(&owner)
            .await
            .assert_inertia()
            .has_count("entries.data", count);
    }
    Ok(())
}
