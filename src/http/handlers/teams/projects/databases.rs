//! A project's databases and file storage (`crate::databases`), on the
//! project's page. Owners
//! and admins add, change, restore and delete them; anyone who can edit the
//! project can back them up.

use laravel::inertia;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde_json::{Value, json};

use crate::databases::{self, backups};
use crate::models::{
    AuditLog, DatabaseKind, DatabaseStatus, Deployment, DeploymentStatus, Framework, Plan, Project,
    ProjectDatabase, Site, Team, TeamPolicy, User,
};
use crate::workflows::{BackUpProjectDatabase, RemoveDatabase, RestoreDatabase, StartDatabase};

/// What the project's page shows.
pub async fn on_page(project: &Project) -> laravel::Result<Value> {
    let databases = ProjectDatabase::query()
        .filter(ProjectDatabase::project_id.eq(project.id))
        .order_by(ProjectDatabase::site_id.asc())
        .get()
        .await?;
    let sites: Vec<Site> = Site::query()
        .filter(Site::project_id.eq(project.id))
        .filter(Site::framework.eq(Framework::Nextjs))
        .order_by(Site::name.asc())
        .get()
        .await?;
    let mut all_backups = if databases.is_empty() {
        Vec::new()
    } else {
        backups::of(databases.iter().map(|database| database.id).collect()).await?
    };

    let mut rows = Vec::new();
    for database in &databases {
        let (own, others): (Vec<_>, Vec<_>) = all_backups
            .into_iter()
            .partition(|backup| backup.project_database_id == database.id);
        all_backups = others;
        rows.push(json!({
            "id": database.id,
            "site": sites.iter().find(|site| Some(site.id) == database.site_id).map(|site| &site.name),
            "kind": database.kind,
            "plan": database.plan,
            "keep": backups::keep(database.kind),
            "status": database.status,
            "error": database.error,
            "size_bytes": database.size_bytes,
            "ready": database.ready_at.is_some(),
            "backups": own,
            "restart": without_it(database, &databases, &sites).await?,
        }));
    }
    let plans: Vec<Value> = Plan::ALL
        .iter()
        .map(|plan| {
            json!({ "key": plan, "label": plan.label(), "memory_mb": plan.resources().memory_mb, "files_mb": databases::room_mb(*plan) })
        })
        .collect();
    Ok(json!({
        "rows": rows,
        "plans": plans,
        "sites": sites.iter().map(|site| json!({ "id": site.id, "name": site.name })).collect::<Vec<_>>(),
        "off_site": crate::integrations::get::<crate::storage::Bucket>().await?.is_some(),
    }))
}

/// The live sites that were last started before the database was there, so
/// they don't have its address yet.
async fn without_it(
    database: &ProjectDatabase,
    all: &[ProjectDatabase],
    sites: &[Site],
) -> laravel::Result<Vec<Value>> {
    let Some(ready_at) = database.ready_at else {
        return Ok(Vec::new());
    };
    let mut waiting = Vec::new();
    for site in sites {
        let uses_it = match database.site_id {
            Some(id) => id == site.id,
            None => !all
                .iter()
                .any(|other| other.kind == database.kind && other.site_id == Some(site.id)),
        };
        if !uses_it {
            continue;
        }
        let live = Deployment::query()
            .filter(Deployment::site_id.eq(site.id))
            .filter(Deployment::status.eq(DeploymentStatus::Ready))
            .filter(Deployment::pull_request.is_null())
            .order_by(Deployment::id.desc())
            .first()
            .await?;
        if live.is_some_and(|live| live.started_at.is_none_or(|started| started < ready_at)) {
            waiting.push(json!({ "name": site.name, "slug": site.slug }));
        }
    }
    Ok(waiting)
}

async fn log(
    request: &Request,
    team: &Team,
    user: &User,
    action: &str,
    description: String,
) -> laravel::Result<()> {
    AuditLog::record(request, team.id, user, action, description).await?;
    Ok(())
}

/// The database's name, for people: whose it is.
async fn label(project: &Project, database: &ProjectDatabase) -> laravel::Result<String> {
    let site = match database.site_id {
        Some(id) => Site::find(id).await?,
        None => None,
    };
    Ok(site.map_or_else(|| project.name.clone(), |site| site.name))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct NewDatabase {
    pub site_id: Option<i64>,
    pub kind: DatabaseKind,
    pub plan: Plan,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    input: ValidRequest<NewDatabase>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let site = match form.site_id {
        Some(id) => Some(
            Site::query()
                .filter(Site::project_id.eq(project.id))
                .filter(Site::id.eq(id))
                .first()
                .await?
                .ok_or_else(|| laravel::abort(404))?,
        ),
        None => None,
    };
    let database = match databases::add(&project, site.as_ref(), form.kind, form.plan).await? {
        Ok(database) => database,
        Err(why) => invalid!(plan => why),
    };
    StartDatabase {
        database_id: database.id,
    }
    .start()
    .await?;
    let whose = label(&project, &database).await?;
    log(
        &request,
        &team,
        &user,
        "database.created",
        format!("Added {} for {whose}", form.kind.a()),
    )
    .await?;
    Ok(redirect!(super::show, &team, &project))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct DatabasePlan {
    pub plan: Plan,
}

/// Saves the plan and starts the database on it. With the plan it has, this
/// is how a failed start is tried again.
pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut project_database: ProjectDatabase,
    input: ValidRequest<DatabasePlan>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if busy(&project_database) {
        invalid!(plan => "Something else is still happening here.");
    }
    if let Err(why) = databases::change_plan(&mut project_database, form.plan).await? {
        invalid!(plan => why);
    }
    StartDatabase {
        database_id: project_database.id,
    }
    .start()
    .await?;
    let whose = label(&project, &project_database).await?;
    log(
        &request,
        &team,
        &user,
        "database.plan_changed",
        format!(
            "Started {whose}'s {} on the {} plan",
            project_database.kind.noun(),
            form.plan.label()
        ),
    )
    .await?;
    Ok(redirect!(super::show, &team, &project))
}

fn busy(database: &ProjectDatabase) -> bool {
    !matches!(
        database.status,
        DatabaseStatus::Ready | DatabaseStatus::Failed
    )
}

pub async fn back_up(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    project_database: ProjectDatabase,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::edit_content, &team).await?;
    BackUpProjectDatabase {
        database_id: project_database.id,
        nightly: false,
    }
    .start()
    .await?;
    inertia::flash("toast", "Backing up. It shows in the list in a moment.")?;
    Ok(redirect!(super::show, &team, &project))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct Restore {
    pub backup: i64,
}

pub async fn restore(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut project_database: ProjectDatabase,
    input: ValidRequest<Restore>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if busy(&project_database) {
        invalid!(backup => "Something else is still happening here.");
    }
    let backups = backups::of(vec![project_database.id]).await?;
    let Some(backup) = backups
        .iter()
        .find(|backup| backup.id == form.backup && backup.status == "done")
    else {
        invalid!(backup => "That backup isn't there anymore.");
    };
    update!(project_database {
        status: DatabaseStatus::Restoring,
        error: None,
    })
    .await?;
    RestoreDatabase {
        database_id: project_database.id,
        backup_id: backup.id,
    }
    .start()
    .await?;
    let whose = label(&project, &project_database).await?;
    log(
        &request,
        &team,
        &user,
        "database.restored",
        format!(
            "Restored {whose}'s {} to its backup from {}",
            project_database.kind.noun(),
            backup.started_at
        ),
    )
    .await?;
    Ok(redirect!(super::show, &team, &project))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct Goodbye {
    /// The name on the page, typed over: this can't be undone.
    #[validate(required)]
    pub name: String,
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut project_database: ProjectDatabase,
    input: ValidRequest<Goodbye>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let whose = label(&project, &project_database).await?;
    if form.name.trim() != whose {
        invalid!(name => format!("Type {whose} to delete its {}.", project_database.kind.noun()));
    }
    update!(project_database {
        status: DatabaseStatus::Removing,
        error: None,
    })
    .await?;
    RemoveDatabase {
        database_id: project_database.id,
    }
    .start()
    .await?;
    log(
        &request,
        &team,
        &user,
        "database.deleted",
        format!(
            "Deleted {whose}'s {} with its data and backups",
            project_database.kind.noun()
        ),
    )
    .await?;
    Ok(redirect!(super::show, &team, &project))
}
