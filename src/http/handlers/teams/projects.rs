pub mod deployments;
pub mod env_vars;
pub mod logs;
pub mod plan;
pub mod preview_password;
pub mod sites;

use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde_json::json;

use crate::models::{AuditLog, Project, Site, Team, TeamPolicy, User};

pub async fn index(
    Authenticated(mut user): Authenticated<User>,
    team: Team,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    if user.current_team_id != Some(team.id) {
        update!(user {
            current_team_id: team.id
        })
        .await?;
    }

    let projects = Project::query()
        .filter(Project::team_id.eq(team.id))
        .with_count(Project::sites)
        .order_by(Project::name.asc())
        .get()
        .await?;

    let can = json!({ "create": user.can(TeamPolicy::edit_content, &team).await? });

    Ok(inertia::render(
        "projects/Index",
        props! { team, projects, can },
    ))
}

pub async fn create(user: Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    Ok(inertia::render("projects/Create", props! { team }))
}

#[laravel::input(fills = Project)]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct ProjectForm {
    #[validate(required, max_length(80))]
    pub name: String,
    #[validate(max_length(500))]
    pub description: Option<String>,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    input: ValidRequest<ProjectForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    let slug = Project::unique_slug(team.id, &form.name).await?;
    let project = create!(Project {
        team_id: team.id,
        slug,
        ..form
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "project.created",
        format!("Created the project {}", project.name),
    )
    .await?;

    Ok(redirect!(show, &team, &project))
}

pub async fn show(
    user: Authenticated<User>,
    team: Team,
    project: Project,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let sites = Site::query()
        .filter(Site::project_id.eq(project.id))
        .order_by(Site::name.asc())
        .get()
        .await?;

    let can = json!({
        "edit": user.can(TeamPolicy::edit_content, &team).await?,
        "delete": user.can(TeamPolicy::manage, &team).await?,
    });

    Ok(inertia::render(
        "projects/Show",
        props! { team, project, sites, can },
    ))
}

pub async fn edit(
    user: Authenticated<User>,
    team: Team,
    project: Project,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let can = json!({ "delete": user.can(TeamPolicy::manage, &team).await? });

    Ok(inertia::render(
        "projects/Edit",
        props! { team, project, can },
    ))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    mut project: Project,
    input: ValidRequest<ProjectForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    update!(project { ..form }).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "project.updated",
        format!("Updated the project {}", project.name),
    )
    .await?;

    inertia::flash("toast", "Project saved.")?;

    Ok(redirect!(show, &team, &project))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let name = project.name.clone();
    project.delete().await?;
    crate::hosting::sweep_soon().await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "project.deleted",
        format!("Deleted the project {name} and its sites"),
    )
    .await?;

    inertia::flash("toast", "Project deleted.")?;

    Ok(redirect!(index, &team))
}
