mod support;

use app::models::{
    AuditLog, Deployment, DeploymentStatus, GithubApp, GithubInstallation, Project, Role, Site,
    Team,
};
use app::workflows::DeploySite;
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::workflow;
use serde_json::{Value, json};

const SECRET: &str = "webhook-secret";

/// A throwaway RSA key in GitHub's PKCS#1 format, made with openssl so no
/// private key lives in the repository.
fn test_key() -> String {
    let dir = std::env::temp_dir().join(format!("supernova-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("key.pem");
    if !path.exists() {
        let status = std::process::Command::new("openssl")
            .args(["genrsa", "-traditional", "-out"])
            .arg(&path)
            .arg("2048")
            .stderr(std::process::Stdio::null())
            .status()
            .expect("openssl");
        assert!(status.success(), "openssl genrsa failed");
    }
    std::fs::read_to_string(path).expect("key")
}

/// A team whose site deploys `dvflw/acme-www` from `main`, through a linked
/// installation.
async fn linked_site(role: Role) -> laravel::Result<(Team, Site, GithubInstallation)> {
    let (team, _) = support::member(role).await?;
    GithubApp::factory().create().await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    installation.teams().attach(&team).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        repository: "dvflw/acme-www",
        production_branch: "main",
    })
    .await?;
    Ok((team, site, installation))
}

fn push_payload(installation: i64, repository: &str, branch: &str) -> Value {
    json!({
        "ref": format!("refs/heads/{branch}"),
        "after": "0123456789abcdef0123456789abcdef01234567",
        "deleted": false,
        "repository": { "full_name": repository },
        "installation": { "id": installation },
        "head_commit": { "message": "Fix the footer\n\nLonger text", "author": { "username": "michael" } },
        "sender": { "login": "michael" },
    })
}

async fn deliver(
    app: &Application,
    event: &str,
    payload: &Value,
    secret: &str,
) -> laravel::testing::TestResponse {
    let body = payload.to_string();
    app.post("/webhooks/github")
        .header("content-type", "application/json")
        .header("x-github-event", event)
        .header(
            "x-hub-signature-256",
            app::github::sign(secret, body.as_bytes()),
        )
        .body(body)
        .await
}

#[laravel::test]
async fn a_signed_push_to_the_production_branch_queues_a_deployment(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (_, site, installation) = linked_site(Role::Owner).await?;

    deliver(
        &app,
        "push",
        &push_payload(42, "DVFLW/acme-www", "main"),
        SECRET,
    )
    .await
    .assert_status(202);

    let deployments = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .get()
        .await?;
    assert_eq!(deployments.len(), 1);
    assert_eq!(deployments[0].status, DeploymentStatus::Queued);
    assert_eq!(
        deployments[0].commit_sha,
        "0123456789abcdef0123456789abcdef01234567"
    );
    assert_eq!(deployments[0].author.as_deref(), Some("michael"));
    assert_eq!(deployments[0].github_installation_id, Some(installation.id));
    let id = deployments[0].id;
    workflows.assert_started_where::<DeploySite>(|run| run.deployment_id == id);

    // Other branches, other repositories and other installations don't deploy.
    deliver(
        &app,
        "push",
        &push_payload(42, "dvflw/acme-www", "feature"),
        SECRET,
    )
    .await
    .assert_status(202);
    deliver(
        &app,
        "push",
        &push_payload(42, "dvflw/other", "main"),
        SECRET,
    )
    .await
    .assert_status(202);
    create!(GithubInstallation::factory() { installation_id: 7 }).await?;
    deliver(
        &app,
        "push",
        &push_payload(7, "dvflw/acme-www", "main"),
        SECRET,
    )
    .await
    .assert_status(202);
    assert_eq!(Deployment::query().count().await?, 1);

    Ok(())
}

#[laravel::test]
async fn unsigned_or_forged_webhooks_are_rejected(app: Application) -> laravel::Result<()> {
    linked_site(Role::Owner).await?;

    deliver(
        &app,
        "push",
        &push_payload(42, "dvflw/acme-www", "main"),
        "wrong-secret",
    )
    .await
    .assert_status(401);
    app.post("/webhooks/github")
        .header("x-github-event", "push")
        .body(push_payload(42, "dvflw/acme-www", "main").to_string())
        .await
        .assert_status(401);

    assert_eq!(Deployment::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn uninstalling_the_app_on_github_removes_the_installation(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, installation) = linked_site(Role::Owner).await?;

    deliver(
        &app,
        "installation",
        &json!({ "action": "suspend", "installation": { "id": 42 } }),
        SECRET,
    )
    .await
    .assert_status(202);
    let suspended = GithubInstallation::find(installation.id)
        .await?
        .expect("installation");
    assert!(suspended.suspended_at.is_some());

    // A suspended installation doesn't deploy.
    deliver(
        &app,
        "push",
        &push_payload(42, "dvflw/acme-www", "main"),
        SECRET,
    )
    .await
    .assert_status(202);
    assert_eq!(Deployment::query().count().await?, 0);

    deliver(
        &app,
        "installation",
        &json!({ "action": "deleted", "installation": { "id": 42 } }),
        SECRET,
    )
    .await
    .assert_status(202);
    app.assert_model_missing(&installation).await;

    Ok(())
}

#[laravel::test]
async fn owners_create_the_app_through_the_manifest_flow(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let (_, admin) = support::member(Role::Admin).await?;
    support::join(&team, &admin, Role::Admin).await?;
    let http = client::fake()
        .with(
            "api.github.com/app-manifests/abc123/conversions",
            json!({
                "id": 9001, "slug": "supernova-dvflw", "name": "Supernova",
                "owner": { "login": "dvflw", "type": "Organization" },
                "html_url": "https://github.com/apps/supernova-dvflw",
                "client_id": "Iv1.x", "client_secret": "cs", "webhook_secret": "ws",
                "pem": "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n",
            }),
        )
        .prevent_stray_requests();

    // Only owners get the manifest form.
    app.get(format!("/teams/{}/github", team.slug))
        .acting_as(&admin)
        .await
        .assert_inertia()
        .equals("manifest", Value::Null)
        .etc();
    app.get(format!("/teams/{}/github", team.slug))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .component("github/Index")
        .has("manifest.state")
        .etc();

    // A callback whose state this browser didn't start is refused.
    app.get("/github/manifest?code=abc123&state=forged")
        .acting_as(&owner)
        .with_session(json!({ "github": { "manifest": { "state": "real", "team": team.id } } }))
        .await
        .assert_forbidden();
    http.assert_nothing_sent();

    app.get("/github/manifest?code=abc123&state=real")
        .acting_as(&owner)
        .with_session(json!({ "github": { "manifest": { "state": "real", "team": team.id } } }))
        .await
        .assert_redirect_to(format!("/teams/{}/github", team.slug));

    let created = GithubApp::current().await?.expect("app");
    assert_eq!(created.app_id, 9001);
    assert_eq!(created.webhook_secret.as_str(), "ws");
    let actions = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::action)
        .await?;
    assert_eq!(actions, ["github.app_created"]);

    Ok(())
}

#[laravel::test]
async fn installing_the_app_links_the_installation_to_the_team(
    app: Application,
) -> laravel::Result<()> {
    let (team, admin) = support::member(Role::Admin).await?;
    let private_key = test_key();
    create!(GithubApp::factory() { app_id: 9001, private_key: &private_key }).await?;
    let http = client::fake()
        .with(
            "api.github.com/app/installations/555",
            json!({ "id": 555, "account": { "login": "dvflw", "type": "Organization" }, "suspended_at": null,
                "html_url": "https://github.com/organizations/dvflw/settings/installations/555",
                // Installed before the app asked for pull requests.
                "permissions": { "contents": "read", "metadata": "read", "deployments": "write", "pull_requests": "read" },
                "events": ["push"],
            }),
        )
        .with("api.github.com/app/installations/555/access_tokens", json!({ "token": "ghs_test" }))
        .with("github.com/login/oauth/access_token", |request: &client::Request| {
            assert_eq!(request.data()["code"], "good-code");
            assert_eq!(request.data()["client_id"], "Iv1.test");
            client::response().json(json!({ "access_token": "ghu_test", "token_type": "bearer" }))
        })
        .with(
            "api.github.com/user/installations*",
            json!({ "installations": [{ "id": 555 }, { "id": 556 }] }),
        )
        .with(
            "api.github.com/installation/repositories*",
            json!({ "repositories": [{ "full_name": "dvflw/acme-www", "default_branch": "main", "private": true, "html_url": "https://github.com/dvflw/acme-www" }] }),
        )
        .prevent_stray_requests();

    // Someone else's installation ID, or no proof from GitHub, is refused.
    let session = json!({ "github": { "install": { "state": "s1", "team": team.id } } });
    app.get("/github/setup?installation_id=999&setup_action=install&state=s1&code=good-code")
        .acting_as(&admin)
        .with_session(session.clone())
        .await
        .assert_forbidden();
    app.get("/github/setup?installation_id=555&setup_action=install&state=s1")
        .acting_as(&admin)
        .with_session(session)
        .await
        .assert_forbidden();
    assert_eq!(GithubInstallation::query().count().await?, 0);

    app.get("/github/setup?installation_id=555&setup_action=install&state=s1&code=good-code")
        .acting_as(&admin)
        .with_session(json!({ "github": { "install": { "state": "s1", "team": team.id } } }))
        .await
        .assert_redirect_to(format!("/teams/{}/github", team.slug));

    let installation = GithubInstallation::first_where(GithubInstallation::installation_id.eq(555))
        .await?
        .expect("installation");
    assert_eq!(installation.account_login, "dvflw");
    assert_eq!(installation.teams().count().await?, 1);

    // GitHub was asked as the app, with a signed JWT.
    http.assert_sent(|request| {
        request.method() == Method::GET
            && request.url().ends_with("/app/installations/555")
            && request.header("authorization").is_some_and(|value| {
                value.starts_with("Bearer ") && value.matches('.').count() == 2
            })
    });

    // The page lists the installation's repositories, read with an
    // installation token.
    app.get(format!("/teams/{}/github", team.slug))
        .acting_as(&admin)
        .await
        .assert_inertia()
        .equals(
            "installations.0.repositories.items.0.full_name",
            "dvflw/acme-www",
        )
        .has_count("installations.0.missing", 2)
        .equals(
            "installations.0.missing.0.permission",
            "Pull requests: Read and write",
        )
        .equals("installations.0.missing.1.permission", "Pull request event")
        .etc();
    http.assert_sent(|request| {
        request.url().contains("/installation/repositories")
            && request.has_header("authorization", "Bearer ghs_test")
    });

    // Another team can't unlink it through its own URL.
    let (other, stranger) = support::member(Role::Owner).await?;
    app.delete(format!(
        "/teams/{}/github/installations/{}",
        other.slug, installation.id
    ))
    .acting_as(&stranger)
    .await
    .assert_not_found();

    Ok(())
}

fn pull_request_payload(action: &str, head_repository: &str) -> Value {
    json!({
        "action": action,
        "repository": { "full_name": "dvflw/acme-www" },
        "installation": { "id": 42 },
        "sender": { "login": "michael" },
        "pull_request": {
            "number": 7,
            "title": "New pricing page",
            "user": { "login": "sam" },
            "head": {
                "ref": "pricing",
                "sha": "fedcba9876543210fedcba9876543210fedcba98",
                "repo": { "full_name": head_repository },
            },
        },
    })
}

#[laravel::test]
async fn a_pull_request_queues_a_preview_of_its_head(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (_, site, installation) = linked_site(Role::Owner).await?;

    deliver(
        &app,
        "pull_request",
        &pull_request_payload("opened", "dvflw/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);

    let preview = Deployment::query().first().await?.expect("a preview");
    assert_eq!(preview.site_id, site.id);
    assert_eq!(preview.trigger, "preview");
    assert_eq!(preview.pull_request, Some(7));
    assert_eq!(preview.branch, "pricing");
    assert_eq!(
        preview.commit_sha,
        "fedcba9876543210fedcba9876543210fedcba98"
    );
    assert_eq!(preview.commit_message.as_deref(), Some("New pricing page"));
    assert_eq!(preview.author.as_deref(), Some("sam"));
    assert_eq!(preview.github_installation_id, Some(installation.id));
    workflows.assert_started_where::<DeploySite>(|run| run.deployment_id == preview.id);

    // New commits build again; closing doesn't, and stops what's still
    // building.
    deliver(
        &app,
        "pull_request",
        &pull_request_payload("synchronize", "dvflw/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);
    deliver(
        &app,
        "pull_request",
        &pull_request_payload("closed", "dvflw/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);
    assert_eq!(Deployment::query().count().await?, 2);
    for preview in Deployment::query().get().await? {
        assert_eq!(preview.status, DeploymentStatus::Cancelled);
        assert!(preview.cancelled_at.is_some());
    }

    Ok(())
}

#[laravel::test]
async fn pull_requests_from_forks_get_no_preview(app: Application) -> laravel::Result<()> {
    let _workflows = workflow::fake();
    linked_site(Role::Owner).await?;

    deliver(
        &app,
        "pull_request",
        &pull_request_payload("opened", "stranger/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);

    assert_eq!(Deployment::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn closing_a_pull_request_takes_its_nextjs_preview_down(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (_, site, _) = linked_site(Role::Owner).await?;
    let mut site = site;
    laravel::model::update!(site {
        framework: app::models::Framework::Nextjs,
    })
    .await?;

    deliver(
        &app,
        "pull_request",
        &pull_request_payload("opened", "dvflw/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);
    let preview = Deployment::query().first().await?.expect("a preview");
    workflows.assert_started_where::<DeploySite>(|run| run.deployment_id == preview.id);

    deliver(
        &app,
        "pull_request",
        &pull_request_payload("closed", "dvflw/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);
    workflows.assert_started_where::<app::workflows::RemovePreview>(|run| {
        run.site_id == site.id && run.pull_request == 7
    });
    // A preview that was live counts as taken down, keeping its status.
    let mut live = Deployment::find(preview.id).await?.unwrap();
    assert!(live.cancelled_at.is_some());
    laravel::model::update!(live {
        status: DeploymentStatus::Ready,
        cancelled_at: None::<laravel::time::Timestamp>,
    })
    .await?;
    deliver(
        &app,
        "pull_request",
        &pull_request_payload("closed", "dvflw/acme-www"),
        SECRET,
    )
    .await
    .assert_status(202);
    let live = Deployment::find(preview.id).await?.unwrap();
    assert_eq!(live.status, DeploymentStatus::Ready);
    assert!(live.cancelled_at.is_some());

    Ok(())
}
