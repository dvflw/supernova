pub mod databases;
pub mod deployments;
pub mod env_vars;
pub mod logs;
pub mod monitoring;
pub mod plan;
pub mod preview_password;
pub mod redirects;
pub mod services;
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
        .order_by(Project::name.asc())
        .get()
        .await?;
    let sites = crate::overview::sites(team.id, None).await?;

    let can = json!({ "create": user.can(TeamPolicy::edit_content, &team).await? });

    Ok(inertia::render(
        "projects/Index",
        props! { team, projects, sites, can },
    ))
}

/// `GET /teams/{team}/jump`: what the command menu can open, asked for once
/// the first time it's opened.
pub async fn jump(
    user: Authenticated<User>,
    team: Team,
) -> laravel::Result<Json<serde_json::Value>> {
    user.authorize(TeamPolicy::view, &team).await?;
    let projects = Project::query()
        .filter(Project::team_id.eq(team.id))
        .order_by(Project::name.asc())
        .get()
        .await?;
    let base = format!("/teams/{}/projects", team.slug);
    let sites = Site::query()
        .filter(Site::project_id.is_in(projects.iter().map(|p| p.id).collect::<Vec<_>>()))
        .order_by(Site::name.asc())
        .get()
        .await?;
    let zones = crate::models::Zone::for_team(&team).await?;

    let mut items = Vec::new();
    for site in &sites {
        let Some(project) = projects.iter().find(|p| p.id == site.project_id) else {
            continue;
        };
        let url = format!("{base}/{}/sites/{}", project.slug, site.slug);
        items.push(json!({
            "kind": "Site",
            "label": site.name,
            "hint": site.domain.as_deref().unwrap_or(&project.name),
            "href": url,
        }));
        if site.framework == crate::models::Framework::Nextjs {
            items.push(json!({
                "kind": "Logs",
                "label": format!("{} logs", site.name),
                "hint": project.name,
                "href": format!("{url}/logs"),
            }));
        }
    }
    for project in &projects {
        items.push(json!({
            "kind": "Project",
            "label": project.name,
            "hint": project.description,
            "href": format!("{base}/{}", project.slug),
        }));
    }
    for zone in &zones {
        items.push(json!({
            "kind": "DNS",
            "label": zone.name,
            "hint": "Records and edge settings",
            "href": format!("/teams/{}/zones/{}", team.slug, zone.external_id),
        }));
    }
    Ok(Json(json!(items)))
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

    let sites = crate::overview::sites(team.id, Some(project.id)).await?;
    let show_values = user.can(TeamPolicy::edit_content, &team).await?;
    let env = env_vars::shared(project.id, show_values).await?;
    let databases = databases::on_page(&project).await?;

    let can = json!({
        "edit": user.can(TeamPolicy::edit_content, &team).await?,
        "delete": user.can(TeamPolicy::manage, &team).await?,
    });

    Ok(inertia::render(
        "projects/Show",
        props! { team, project, sites, env, databases, can },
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

    if let Some(why) = crate::databases::in_the_way(&[project.id], None).await? {
        inertia::flash("toast", why)?;
        return Ok(redirect!(show, &team, &project));
    }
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
