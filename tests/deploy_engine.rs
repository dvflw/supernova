//! Stopping, replacing and skipping deployments, their progress, and what
//! they tell pull requests and alerts.

mod support;

use std::sync::{Arc, Mutex};

use app::models::{
    Deployment, DeploymentStatus, GithubApp, GithubInstallation, Project, Role, Site, Team, User,
};
use laravel::db::{self, col};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn site() -> laravel::Result<(Team, User, Project, Site)> {
    let (team, user) = support::member(Role::Member).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        name: "Shop",
        repository: "dvflw/shop",
        production_branch: "main",
    })
    .await?;
    Ok((team, user, project, site))
}

async fn deployment(
    site: &Site,
    status: DeploymentStatus,
    sha: &str,
    pull_request: Option<i32>,
) -> laravel::Result<Deployment> {
    create!(Deployment {
        site_id: site.id,
        status,
        trigger: if pull_request.is_some() {
            "preview"
        } else {
            "push"
        },
        pull_request,
        branch: "main",
        commit_sha: sha,
    })
    .await
}

async fn status(id: i64) -> laravel::Result<DeploymentStatus> {
    Ok(Deployment::find_or_fail(id).await?.status)
}

#[laravel::test]
async fn members_stop_a_build_but_not_one_going_live(app: Application) -> laravel::Result<()> {
    let (team, user, project, site) = site().await?;
    let building = deployment(&site, DeploymentStatus::Building, "aaaaaaaa", None).await?;
    let deploying = deployment(&site, DeploymentStatus::Deploying, "bbbbbbbb", None).await?;
    let url = |id| {
        format!(
            "/teams/{}/projects/{}/sites/{}/deployments/{id}",
            team.slug, project.slug, site.slug
        )
    };

    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    app.post(format!("{}/cancel", url(building.id)))
        .acting_as(&viewer)
        .await
        .assert_forbidden();

    for id in [building.id, deploying.id] {
        app.post(format!("{}/cancel", url(id)))
            .acting_as(&user)
            .await
            .assert_redirect();
    }
    let stopped = Deployment::find_or_fail(building.id).await?;
    assert_eq!(stopped.status, DeploymentStatus::Cancelled);
    assert!(stopped.cancelled_at.is_some());
    assert_eq!(stopped.error, Some(format!("Stopped by {}.", user.name)));
    assert_eq!(status(deploying.id).await?, DeploymentStatus::Deploying);
    Ok(())
}

#[laravel::test]
async fn a_newer_commit_replaces_what_it_makes_pointless(_app: Application) -> laravel::Result<()> {
    let (_, _, _, site) = site().await?;
    let (_, _, _, other) = self::site().await?;
    let building = deployment(&site, DeploymentStatus::Building, "a1", None).await?;
    let queued = deployment(&site, DeploymentStatus::Queued, "a2", None).await?;
    let elsewhere = deployment(&other, DeploymentStatus::Queued, "a3", None).await?;
    let preview = deployment(&site, DeploymentStatus::Building, "b1", Some(7)).await?;
    let another_pr = deployment(&site, DeploymentStatus::Queued, "b2", Some(8)).await?;

    let push = deployment(&site, DeploymentStatus::Queued, "a4a4a4a4a4", None).await?;
    app::stopping::replace_older(&push).await?;
    // The running build finishes, so a busy branch still ships.
    assert_eq!(status(building.id).await?, DeploymentStatus::Building);
    assert_eq!(status(queued.id).await?, DeploymentStatus::Cancelled);
    assert_eq!(status(elsewhere.id).await?, DeploymentStatus::Queued);
    assert_eq!(status(preview.id).await?, DeploymentStatus::Building);
    assert_eq!(status(push.id).await?, DeploymentStatus::Queued);
    assert_eq!(
        Deployment::find_or_fail(queued.id).await?.error.as_deref(),
        Some("Replaced by a newer commit, a4a4a4a.")
    );

    let synchronize = deployment(&site, DeploymentStatus::Queued, "b3", Some(7)).await?;
    app::stopping::replace_older(&synchronize).await?;
    assert_eq!(status(preview.id).await?, DeploymentStatus::Cancelled);
    assert_eq!(status(another_pr.id).await?, DeploymentStatus::Queued);
    Ok(())
}

#[laravel::test]
async fn an_older_build_never_replaces_a_newer_release(_app: Application) -> laravel::Result<()> {
    let (_, _, _, site) = site().await?;
    let older = deployment(&site, DeploymentStatus::Building, "a1", None).await?;
    assert!(!app::stopping::overtaken(&older).await?);

    // Rolling back doesn't stop a build that's under way.
    let mut newer = deployment(&site, DeploymentStatus::Ready, "a2", None).await?;
    update!(newer {
        trigger: "rollback"
    })
    .await?;
    assert!(!app::stopping::overtaken(&older).await?);
    update!(newer { trigger: "push" }).await?;
    assert!(app::stopping::overtaken(&older).await?);
    Ok(())
}

#[laravel::test]
async fn a_page_gets_only_the_log_it_doesnt_have(app: Application) -> laravel::Result<()> {
    let (team, user, project, site) = site().await?;
    let building = deployment(&site, DeploymentStatus::Building, "aaaaaaaa", None).await?;
    let mut log = app::build::BuildLog::new(building.id);
    log.step("source").await?;
    log.line("Downloading").await?;
    // A mark can arrive in two pieces.
    log.chunk("added 3 packages\n@sn bui").await?;
    log.chunk("ld 1797916820\ncompilé").await?;
    log.flush().await?;
    log.line("Done").await?;

    let url = format!(
        "/teams/{}/projects/{}/sites/{}/deployments/{}/progress",
        team.slug, project.slug, site.slug, building.id
    );
    let all: serde_json::Value = app.get(&url).acting_as(&user).await.assert_ok().json();
    assert_eq!(all["log"], "Downloading\nadded 3 packages\ncompilé\nDone\n");
    assert_eq!(all["length"], 42);
    let labels: Vec<_> = all["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["label"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(labels, ["Get the source", "Build"]);
    assert!(all["steps"][0]["start"].is_i64());
    // Where each step's part of the log starts: "Build" after npm's line.
    assert_eq!(all["steps"][0]["log_at"], 0);
    assert_eq!(all["steps"][1]["log_at"], 29);
    assert!(all["elapsed"].is_i64());

    let rest: serde_json::Value = app
        .get(format!("{url}?after=37"))
        .acting_as(&user)
        .await
        .json();
    assert_eq!(rest["log"], "Done\n");
    Ok(())
}

#[laravel::test]
async fn a_failed_deploy_alerts_until_one_works(_app: Application) -> laravel::Result<()> {
    let (_, _, _, site) = site().await?;
    let preview = deployment(&site, DeploymentStatus::Failed, "b1", Some(7)).await?;
    app::alerts::deploy_failed(&preview, "It broke.").await;
    let open = || async {
        db::table("alerts")
            .filter(col("resolved_at").is_null())
            .pluck::<String>("title")
            .await
    };
    assert!(open().await?.is_empty());

    for sha in ["a1", "a2"] {
        let failed = deployment(&site, DeploymentStatus::Failed, sha, None).await?;
        app::alerts::deploy_failed(&failed, "The build failed.").await;
    }
    assert_eq!(open().await?, ["Shop: deploy failed"]);
    // The five-minute check leaves it alone.
    app::alerts::check_all().await?;
    assert_eq!(open().await?.len(), 1);
    app::alerts::deploy_worked(site.id).await;
    assert!(open().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn a_pull_request_gets_one_comment_kept_up_to_date(_app: Application) -> laravel::Result<()> {
    let (_, _, _, site) = site().await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    let mut preview = deployment(&site, DeploymentStatus::Building, "b1b1b1b1", Some(7)).await?;
    update!(preview {
        github_installation_id: installation.id
    })
    .await?;

    let sent: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = sent.clone();
    let _http = client::fake()
        .with(
            "api.github.com/repos/dvflw/shop/issues/*",
            move |request: &Request| {
                let body = request.data()["body"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let state = if body.contains("Open the preview") {
                    "ready"
                } else {
                    "building"
                };
                seen.lock()
                    .unwrap()
                    .push(format!("{} {state}", request.method()));
                let gone = request.method() == Method::PATCH && body.contains("c3c3c3c");
                client::response()
                    .status(if gone { 404 } else { 200 })
                    .json(json!({ "id": 99 }))
            },
        )
        .prevent_stray_requests();

    let refresh = || app::pr_comments::refresh("t", "dvflw/shop", 7, installation.id);
    refresh().await?;
    update!(preview {
        status: DeploymentStatus::Ready,
        preview_url: Some("https://pr-7.test".to_string()),
    })
    .await?;
    refresh().await?;
    // Someone deleted the comment: it's posted again.
    update!(preview {
        commit_sha: "c3c3c3c3"
    })
    .await?;
    refresh().await?;
    assert_eq!(
        *sent.lock().unwrap(),
        ["POST building", "PATCH ready", "PATCH ready", "POST ready"]
    );
    Ok(())
}

#[laravel::test]
async fn a_push_that_changes_nothing_watched_is_skipped(app: Application) -> laravel::Result<()> {
    let (team, _, _, mut site) = site().await?;
    update!(site {
        watch_paths: Some("apps/shop\npackages/ui".to_string())
    })
    .await?;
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
    let live = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "1111111111",
        finished_at: laravel::now().timestamp(),
    })
    .await?;
    let _http = client::fake()
        .with(
            "api.github.com/repos/dvflw/shop/compare/1111111111...docs",
            json!({ "status": "ahead", "files": [{ "filename": "docs/a.md" }] }),
        )
        .with(
            "api.github.com/repos/dvflw/shop/compare/1111111111...ui",
            json!({ "status": "ahead", "files": [
                { "filename": "old/b.tsx", "previous_filename": "packages/ui/b.tsx", "status": "renamed" }
            ] }),
        )
        // A pull request's branch is often behind the one it goes into.
        .with(
            "api.github.com/repos/dvflw/shop/compare/main...bump",
            json!({ "status": "diverged", "files": [{ "filename": "Cargo.toml" }] }),
        )
        .prevent_stray_requests();

    let mut preview = deployment(&site, DeploymentStatus::Queued, "bump", Some(7)).await?;
    update!(preview {
        github_installation_id: installation.id
    })
    .await?;
    app.workflow(app::workflows::DeploySite {
        deployment_id: preview.id,
    })
    .await;
    let preview = Deployment::find_or_fail(preview.id).await?;
    assert_eq!(
        (preview.status, preview.error.unwrap_or_default()),
        (
            DeploymentStatus::Cancelled,
            "Skipped: the pull request changes nothing this site watches.".to_string()
        )
    );

    let mut results = Vec::new();
    for sha in ["docs", "ui"] {
        let mut push = deployment(&site, DeploymentStatus::Queued, sha, None).await?;
        update!(push {
            github_installation_id: installation.id
        })
        .await?;
        app.workflow(app::workflows::DeploySite {
            deployment_id: push.id,
        })
        .await;
        let push = Deployment::find_or_fail(push.id).await?;
        results.push((push.status, push.error.unwrap_or_default()));
    }
    assert_eq!(
        results[0],
        (
            DeploymentStatus::Cancelled,
            "Skipped: nothing this site watches changed since 1111111.".to_string()
        )
    );
    // Builds aren't set up in this test, so going ahead means failing there.
    assert_eq!(results[1].0, DeploymentStatus::Failed);
    assert!(
        results[1].1.contains("Builds aren't set up"),
        "{}",
        results[1].1
    );
    assert_eq!(status(live.id).await?, DeploymentStatus::Ready);
    Ok(())
}
