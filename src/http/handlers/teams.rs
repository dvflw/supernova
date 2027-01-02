//! Teams: create, rename, delete. Everything else about a team lives in the
//! nested modules, under `/teams/{team}/...`.

pub mod alerts;
pub mod audit_logs;
pub mod cloud_accounts;
pub mod github;
pub mod invitations;
pub mod memberships;
pub mod projects;
pub mod server_domains;
pub mod zones;

use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde_json::json;

use crate::http::handlers::dashboard;
use crate::models::{AuditLog, Connection, Membership, Project, Role, Team, TeamPolicy, User};

/// Creates a team with `user` as its owner and makes it their current team.
pub async fn create_for(user: &User, name: &str) -> laravel::Result<Team> {
    laravel::db::transaction(async |_| {
        let slug = Team::unique_slug(name).await?;
        let team = create!(Team { name, slug }).await?;

        create!(Membership {
            team_id: team.id,
            user_id: user.id,
            role: Role::Owner,
        })
        .await?;

        let mut user = user.clone();
        update!(user {
            current_team_id: team.id
        })
        .await?;

        Ok(team)
    })
    .await
}

#[laravel::input]
#[validate(authenticated)]
pub struct TeamForm {
    #[validate(required, max_length(80))]
    name: String,
}

pub async fn create() -> Page {
    inertia::render("teams/Create", props! {})
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<TeamForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    let team = create_for(&user, form.name.trim()).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "team.created",
        format!("Created the team {}", team.name),
    )
    .await?;

    Ok(redirect!(projects::index, &team))
}

pub async fn show(user: Authenticated<User>, team: Team) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::view, &team).await?;

    Ok(redirect!(projects::index, &team))
}

pub async fn edit(user: Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let can = json!({ "delete": user.can(TeamPolicy::own, &team).await? });

    let connections = Connection::query()
        .filter(Connection::team_id.eq(team.id))
        .order_by(Connection::id.asc())
        .get()
        .await?;

    Ok(inertia::render(
        "teams/Settings",
        props! { team, can, connections },
    ))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct UpdateTeam {
    #[validate(required, max_length(80))]
    name: String,
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut team: Team,
    input: ValidRequest<UpdateTeam>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    let old = team.name.clone();
    let name = form.name.trim();

    update!(team { name }).await?;

    if old != team.name {
        AuditLog::record(
            &request,
            team.id,
            &user,
            "team.renamed",
            format!("Renamed the team from {old} to {}", team.name),
        )
        .await?;
    }

    inertia::flash("toast", "Team saved.")?;

    Ok(Redirect::back())
}

pub async fn destroy(user: Authenticated<User>, team: Team) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::own, &team).await?;

    let project_ids = Project::query()
        .filter(Project::team_id.eq(team.id))
        .pluck(Project::id)
        .await?;
    if let Some(why) = crate::databases::in_the_way(&project_ids, None).await? {
        inertia::flash("toast", why)?;
        return Ok(redirect!(projects::index, &team));
    }

    // The audit log goes with the team, so there's nothing to record here.
    laravel::db::transaction(async |_| {
        crate::this_server::release_domains(&team).await?;
        team.clone().delete().await?;
        Ok(())
    })
    .await?;
    crate::hosting::sweep_soon().await;

    inertia::flash("toast", "Team deleted.")?;

    Ok(redirect!(dashboard::index))
}
