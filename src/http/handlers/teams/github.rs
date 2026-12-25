//! A team's GitHub connection: creating Supernova's GitHub App (once, by a
//! team owner), installing it on GitHub accounts, and the repositories that
//! the team's installations can deploy.

use futures_util::future::{join, join_all};
use laravel::inertia::{self, HttpResponse, Page, props};
use laravel::model::create;
use laravel::prelude::*;
use laravel::session::Session;
use laravel::str;
use serde_json::json;

use crate::github;
use crate::models::{AuditLog, GithubApp, GithubInstallation, Team, TeamPolicy, User};

pub async fn index(
    user: Authenticated<User>,
    team: Team,
    session: Session,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let app = GithubApp::current().await?;
    let can = json!({
        "manage": user.can(TeamPolicy::manage, &team).await?,
        "own": user.can(TeamPolicy::own, &team).await?,
    });

    // Without an app, owners get the manifest form that creates one. The
    // state ties GitHub's redirect back to this session and team.
    let manifest = if app.is_none() && user.can(TeamPolicy::own, &team).await? {
        let state = str::random(40);
        session.put(
            "github.manifest",
            json!({ "state": state, "team": team.id }),
        );
        let app_url = laravel::config().app.url.clone();
        Some(json!({
            "state": state,
            "manifest": github::manifest(&app_url, "Supernova").to_string(),
        }))
    } else {
        None
    };

    // Everything GitHub is asked for the page, at once.
    let linked = team.github_installations().get().await?;
    let app_ref = app.as_ref();
    let installations = join_all(linked.iter().map(|installation| async move {
        let Some(app) = app_ref else {
            return json!({ "installation": installation, "repositories": { "items": [] }, "missing": [] });
        };
        let id = installation.installation_id;
        let (repositories, found) =
            join(github::repositories(app, id), github::installation(app, id)).await;
        let repositories = match repositories {
            Ok(repositories) => json!({ "items": repositories }),
            Err(error) => json!({ "items": [], "error": error.to_string() }),
        };
        // If GitHub didn't answer, the repositories' error says so.
        let (missing, settings_url) = found
            .map(|found| (found.missing(), found.html_url))
            .unwrap_or_default();
        json!({
            "installation": installation,
            "repositories": repositories,
            "missing": missing,
            "settings_url": settings_url,
        })
    }))
    .await;

    let app = app.map(|app| {
        json!({
            "name": app.name,
            "slug": app.slug,
            "owner": app.owner,
            "html_url": app.html_url,
        })
    });
    let webhook_path = "/webhooks/github";

    Ok(inertia::render(
        "github/Index",
        props! { team, app, manifest, installations, webhook_path, can },
    ))
}

/// Sends an admin to GitHub to install the app. GitHub sends them back to
/// `/github/setup`, which links the installation to this team.
pub async fn install(
    user: Authenticated<User>,
    team: Team,
    session: Session,
) -> laravel::Result<HttpResponse> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let Some(app) = GithubApp::current().await? else {
        return Err(laravel::abort(404));
    };

    let state = str::random(40);
    session.put("github.install", json!({ "state": state, "team": team.id }));

    inertia::location(format!(
        "https://github.com/apps/{}/installations/new?state={state}",
        app.slug
    ))
}

/// Unlinks an installation from the team. The app stays installed on GitHub,
/// and other teams keep using it.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    github_installation: GithubInstallation,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;

    github_installation.teams().detach(&team).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "github.unlinked",
        format!(
            "Unlinked the GitHub account {}",
            github_installation.account_login
        ),
    )
    .await?;

    inertia::flash(
        "toast",
        format!("Unlinked {}.", github_installation.account_login),
    )?;

    Ok(redirect!(index, &team))
}

#[laravel::query]
pub struct ManifestCallback {
    code: String,
    state: String,
}

/// GitHub sends the browser here after creating the app from the manifest.
pub async fn manifest_callback(
    Authenticated(user): Authenticated<User>,
    session: Session,
    Query(query): Query<ManifestCallback>,
    request: Request,
) -> laravel::Result<Redirect> {
    let team = pending_team(&session, "github.manifest", &query.state).await?;
    user.authorize(TeamPolicy::own, &team).await?;

    if GithubApp::current().await?.is_some() {
        inertia::flash("toast", "Supernova already has a GitHub App.")?;
        return Ok(redirect!(index, &team));
    }

    let created = github::convert_manifest(&query.code).await?;
    let app = create!(GithubApp {
        app_id: created.id,
        slug: &created.slug,
        name: &created.name,
        owner: &created.owner.login,
        html_url: &created.html_url,
        client_id: &created.client_id,
        client_secret: &created.client_secret,
        private_key: &created.pem,
        webhook_secret: &created.webhook_secret,
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "github.app_created",
        format!("Created the GitHub App {} on {}", app.name, app.owner),
    )
    .await?;

    inertia::flash(
        "toast",
        "GitHub App created. Now install it on your GitHub account.",
    )?;

    Ok(redirect!(index, &team))
}

#[laravel::query]
pub struct SetupCallback {
    installation_id: i64,
    state: Option<String>,
    /// The installer's OAuth code (the app requests authorization on install).
    code: Option<String>,
}

/// GitHub sends the browser here after someone installs or changes the app.
pub async fn setup_callback(
    Authenticated(user): Authenticated<User>,
    session: Session,
    Query(query): Query<SetupCallback>,
    request: Request,
) -> laravel::Result<Redirect> {
    // Changing an installation's repositories on GitHub also lands here, but
    // without our state; there's nothing to link then.
    let Some(state) = &query.state else {
        return Ok(Redirect::to("/"));
    };
    let team = pending_team(&session, "github.install", state).await?;
    user.authorize(TeamPolicy::manage, &team).await?;

    let Some(app) = GithubApp::current().await? else {
        return Err(laravel::abort(404));
    };
    // Don't trust the installation ID in the query string: anyone can type
    // one. It must be an installation the signed-in person can see on
    // GitHub, which their OAuth code proves.
    let Some(code) = &query.code else {
        return Err(laravel::abort(403));
    };
    let visible = github::user_installations(&app, code).await?;
    if !visible.contains(&query.installation_id) {
        return Err(laravel::abort(403));
    }
    // And it must really belong to this app.
    let found = github::installation(&app, query.installation_id).await?;

    let installation = GithubInstallation::update_or_create(
        GithubInstallation::installation_id.eq(found.id),
        create!(GithubInstallation {
            account_login: &found.account.login,
            account_type: &found.account.kind,
            ..
        }),
    )
    .await?;
    if !installation
        .teams()
        .query()
        .filter(Team::id.eq(team.id))
        .exists()
        .await?
    {
        installation.teams().attach(&team).await?;
    }

    AuditLog::record(
        &request,
        team.id,
        &user,
        "github.linked",
        format!("Linked the GitHub account {}", installation.account_login),
    )
    .await?;

    let missing: Vec<String> = found
        .missing()
        .into_iter()
        .map(|missing| missing.permission)
        .collect();
    let mut toast = format!("Linked {}.", installation.account_login);
    if !missing.is_empty() {
        toast.push_str(&format!(" It's missing {}.", missing.join(", ")));
    }
    inertia::flash("toast", toast)?;

    Ok(redirect!(index, &team))
}

/// The team that started a GitHub round trip, if `state` matches the one
/// this session stored under `key`. A mismatch is a 403: the redirect didn't
/// come from a flow this browser started.
async fn pending_team(session: &Session, key: &str, state: &str) -> laravel::Result<Team> {
    let pending: Option<serde_json::Value> = session.pull(key);
    let Some(pending) = pending else {
        return Err(laravel::abort(403));
    };
    if pending["state"].as_str() != Some(state) {
        return Err(laravel::abort(403));
    }
    let team_id = pending["team"].as_i64().unwrap_or_default();
    Team::find(team_id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}
