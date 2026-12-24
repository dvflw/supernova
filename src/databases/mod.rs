//! Databases for projects: Postgres (`postgres`) or file storage (`files`) on
//! this server, one container each (`docker`), for one Next.js site or shared
//! by all of its project's.
//!
//! Sites get their addresses by themselves (`SiteEnvVar::pairs`), and their
//! containers join the database's network when they start. The dashboard only
//! writes down what's wanted; the `runtime` queue does it, because only that
//! can reach Docker.

pub mod backups;
pub mod docker;
mod files;
pub mod host;
mod postgres;

use laravel::db;
use laravel::model::{create, update};
use laravel::time::Timestamp;
use ring::rand::{SecureRandom, SystemRandom};

pub use docker::DockerDatabases;
pub use files::room_mb;
pub use host::{DatabaseHost, DatabaseSpec, FakeDatabases, Part, files_env, name, url};

use crate::models::{
    DatabaseKind, DatabaseStatus, Framework, Plan, Project, ProjectDatabase, Site,
};
use crate::support::exclusive;

/// A password that needs no escaping in a URL or in SQL.
pub fn new_password() -> String {
    let mut bytes = [0u8; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system has random numbers");
    hex::encode(bytes)
}

/// Held while anything happens to a database, so a backup never meets a
/// restore or a restart.
pub fn lock(id: i64) -> String {
    format!("database:{id}")
}

fn no_room(capacity: &crate::capacity::Capacity) -> String {
    format!(
        "This server has room for {} MB of sites and databases, and {} MB is taken. Pick a smaller plan, or use a bigger server.",
        capacity.available_mb.unwrap_or_default(),
        capacity.committed_mb
    )
}

/// Notes a new database, or says why there can't be one.
pub async fn add(
    project: &Project,
    site: Option<&Site>,
    kind: DatabaseKind,
    plan: Plan,
) -> laravel::Result<Result<ProjectDatabase, String>> {
    if site.is_some_and(|site| site.framework != Framework::Nextjs) {
        return Ok(Err(format!(
            "Only Next.js sites run on this server, so only they can use {} here.",
            kind.a()
        )));
    }
    let site_id = site.map(|site| site.id);
    db::transaction(async |_| {
        crate::capacity::lock().await?;
        let existing = ProjectDatabase::query()
            .filter(ProjectDatabase::project_id.eq(project.id))
            .get()
            .await?;
        if existing
            .iter()
            .any(|database| database.site_id == site_id && database.kind == kind)
        {
            return Ok(Err(match site {
                Some(site) => format!("{} already has {}.", site.name, kind.a()),
                None => format!("This project already has {} its sites share.", kind.a()),
            }));
        }
        let capacity = crate::capacity::capacity().await?;
        if !capacity.has_room(plan.resources().memory_mb) {
            return Ok(Err(no_room(&capacity)));
        }
        let database = create!(ProjectDatabase {
            project_id: project.id,
            site_id,
            kind,
            plan,
            password: new_password(),
            preview_password: new_password(),
        })
        .await?;
        Ok::<_, laravel::Error>(Ok(database))
    })
    .await
}

/// Notes another plan, or says why it doesn't fit.
pub async fn change_plan(
    database: &mut ProjectDatabase,
    plan: Plan,
) -> laravel::Result<Result<(), String>> {
    db::transaction(async |_| {
        crate::capacity::lock().await?;
        // Someone may have changed it since the page was loaded, and the
        // capacity counts what they picked.
        database.refresh().await?;
        let more = plan.resources().memory_mb - database.plan.resources().memory_mb;
        let capacity = crate::capacity::capacity().await?;
        if !capacity.has_room(more) {
            return Ok(Err(no_room(&capacity)));
        }
        update!(database {
            plan,
            status: DatabaseStatus::Creating,
            error: None,
        })
        .await?;
        Ok::<_, laravel::Error>(Ok(()))
    })
    .await
}

/// Why a project (or one of its sites) can't be deleted yet: it would take
/// its data along.
pub async fn in_the_way(
    project_ids: &[i64],
    site_id: Option<i64>,
) -> laravel::Result<Option<&'static str>> {
    let mut databases =
        ProjectDatabase::query().filter(ProjectDatabase::project_id.is_in(project_ids.to_vec()));
    if let Some(site_id) = site_id {
        databases = databases.filter(ProjectDatabase::site_id.eq(site_id));
    }
    Ok(databases
        .exists()
        .await?
        .then_some("Delete its databases and file storage first, on the project's page. That deletes their data too."))
}

/// Starts the database the way its row says.
pub async fn start(id: i64) -> laravel::Result<()> {
    exclusive(&lock(id), async {
        let Some(mut database) = ProjectDatabase::find(id).await? else {
            return Ok(());
        };
        if database.status == DatabaseStatus::Removing {
            return Ok(());
        }
        let host = laravel::resolve::<dyn DatabaseHost>().await?;
        host.ensure(&database.spec()).await?;
        let size_bytes = host.size(&database.spec()).await?;
        let ready_at = database.ready_at.unwrap_or_else(Timestamp::now);
        update!(database {
            status: DatabaseStatus::Ready,
            error: None,
            size_bytes: Some(size_bytes),
            ready_at: Some(ready_at),
        })
        .await?;
        Ok(())
    })
    .await
}

/// Removes the database, its data and its backups, then its row.
pub async fn remove(id: i64) -> laravel::Result<()> {
    exclusive(&lock(id), async {
        let Some(database) = ProjectDatabase::find(id).await? else {
            return Ok(());
        };
        let host = laravel::resolve::<dyn DatabaseHost>().await?;
        host.remove(id).await?;
        backups::forget(id).await?;
        database.delete().await?;
        Ok(())
    })
    .await
}

/// Notes on the database's page that something failed.
pub async fn failed(id: i64, error: &laravel::Error) -> laravel::Result<()> {
    if let Some(mut database) = ProjectDatabase::find(id).await? {
        update!(database {
            status: DatabaseStatus::Failed,
            error: Some(error.to_string()),
        })
        .await?;
    }
    Ok(())
}
