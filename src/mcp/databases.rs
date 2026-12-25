//! The tools for a project's databases and file storage. They do what its
//! page does (`crate::http::handlers::teams::projects::databases`).

use serde_json::{Value, json};

use super::Caller;
use super::tools::{Catalog, NEEDS_ADMIN, NEEDS_MEMBER, Outcome, catalog, text};
use crate::http::handlers::teams::projects::databases as page;
use crate::models::{DatabaseKind, DatabaseStatus, Plan, Project, ProjectDatabase};
use crate::workflows::BackUpProjectDatabase;

pub async fn list(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let mut ids: Vec<i64> = match text(args, "project") {
        Some(slug) => match catalog.project(slug) {
            Ok(project) => vec![project.id],
            Err(message) => return Ok(Err(message)),
        },
        None => catalog.projects.keys().copied().collect(),
    };
    // Most projects have none, and each one's page takes a few queries.
    ids = ProjectDatabase::query()
        .filter(ProjectDatabase::project_id.is_in(ids))
        .pluck(ProjectDatabase::project_id)
        .await?;
    ids.sort_unstable();
    ids.dedup();

    let mut databases = Vec::new();
    for project in ids.iter().filter_map(|id| catalog.projects.get(id)) {
        let mut on_page = page::on_page(project).await?;
        if let Some(rows) = on_page["rows"].as_array_mut() {
            for row in rows {
                row["project"] = json!(project.slug);
                databases.push(row.take());
            }
        }
    }
    Ok(Ok(json!({
        "databases": databases,
        "note": "Without a site, all of the project's Next.js sites share it. The sites under restart are live but can't use it until apply_env_vars or a deploy.",
    })))
}

fn plan(args: &Value) -> Result<Option<Plan>, String> {
    match text(args, "plan") {
        None => Ok(None),
        Some("small") => Ok(Some(Plan::Small)),
        Some("medium") => Ok(Some(Plan::Medium)),
        Some("large") => Ok(Some(Plan::Large)),
        Some(other) => Err(format!("Use small, medium or large, not {other}.")),
    }
}

/// The team's database the arguments name, with its project. Another team's
/// looks the same as a missing one.
async fn find<'a>(
    catalog: &'a Catalog,
    args: &Value,
) -> laravel::Result<Result<(&'a Project, ProjectDatabase), String>> {
    let Some(id) = args.get("database").and_then(Value::as_i64) else {
        return Ok(Err("Pass the database's id, from list_databases.".into()));
    };
    let database = ProjectDatabase::find(id).await?;
    Ok(database
        .and_then(|database| Some((catalog.projects.get(&database.project_id)?, database)))
        .ok_or_else(|| format!("The team has no database or file storage {id}.")))
}

pub async fn create(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let kind = match text(args, "kind") {
        Some("postgres") => DatabaseKind::Postgres,
        Some("files") => DatabaseKind::Files,
        _ => {
            return Ok(Err(
                "Use postgres (a database) or files (file storage) for the kind.".into(),
            ));
        }
    };
    let plan = match plan(args) {
        Ok(plan) => plan.unwrap_or_default(),
        Err(message) => return Ok(Err(message)),
    };
    let catalog = catalog(caller).await?;
    // The framework turns empty strings into null, so an empty site is a
    // mistake here rather than a wish to share.
    let site = match args.get("site") {
        Some(site) if site.is_null() => {
            return Ok(Err(
                "The site is empty. Name it, or leave site out to share this in the project."
                    .into(),
            ));
        }
        Some(_) => match catalog.site(args) {
            Ok(site) => Some(site),
            Err(message) => return Ok(Err(message)),
        },
        None => None,
    };
    let project = match (site, text(args, "project")) {
        (Some(site), _) => &catalog.projects[&site.project_id],
        (None, Some(slug)) => match catalog.project(slug) {
            Ok(project) => project,
            Err(message) => return Ok(Err(message)),
        },
        (None, None) => {
            return Ok(Err(
                "Name the site it's for, or the project whose sites share it.".into(),
            ));
        }
    };
    let database = match page::create(project, site, kind, plan).await? {
        Ok(database) => database,
        Err(why) => return Ok(Err(why)),
    };
    let whose = site.map_or(&project.name, |site| &site.name);
    caller
        .audit(
            "database.created",
            format!("Added {} for {whose} through MCP", kind.a()),
        )
        .await?;
    Ok(Ok(json!({
        "database": database.id,
        "project": project.slug,
        "site": site.map(|site| &site.slug),
        "kind": kind,
        "plan": plan,
        "status": database.status,
        "note": "It's starting. Once list_databases says ready, sites get its address at their next deploy, or call apply_env_vars for a live one.",
    })))
}

pub async fn change_plan(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let plan = match plan(args) {
        Ok(Some(plan)) => plan,
        Ok(None) => return Ok(Err("Pass the plan: small, medium or large.".into())),
        Err(message) => return Ok(Err(message)),
    };
    let catalog = catalog(caller).await?;
    let (project, mut database) = match find(&catalog, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    if let Err(why) = page::change_plan(&mut database, plan).await? {
        return Ok(Err(why));
    }
    let whose = page::label(project, &database).await?;
    caller
        .audit(
            "database.plan_changed",
            format!(
                "Started {whose}'s {} on the {} plan through MCP",
                database.kind.noun(),
                plan.label()
            ),
        )
        .await?;
    Ok(Ok(json!({
        "database": database.id,
        "plan": plan,
        "status": database.status,
        "note": "It's starting on the plan. Follow it with list_databases.",
    })))
}

pub async fn back_up(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let (_, database) = match find(&catalog, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    // The backup itself would quietly do nothing.
    if database.ready_at.is_none() || database.status == DatabaseStatus::Removing {
        return Ok(Err(
            "It isn't running, so there's nothing to back up.".into()
        ));
    }
    BackUpProjectDatabase {
        database_id: database.id,
        nightly: false,
    }
    .start()
    .await?;
    Ok(Ok(json!({
        "database": database.id,
        "result": "started",
        "note": "The backup shows in list_databases in a moment.",
    })))
}

pub async fn restore(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let Some(backup) = args.get("backup").and_then(Value::as_i64) else {
        return Ok(Err("Pass the backup's id, from list_databases.".into()));
    };
    let catalog = catalog(caller).await?;
    let (project, mut database) = match find(&catalog, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    let backup = match page::put_back(&mut database, backup).await? {
        Ok(backup) => backup,
        Err(why) => return Ok(Err(why)),
    };
    let whose = page::label(project, &database).await?;
    caller
        .audit(
            "database.restored",
            format!(
                "Restored {whose}'s {} to its backup from {} through MCP",
                database.kind.noun(),
                backup.started_at
            ),
        )
        .await?;
    Ok(Ok(json!({
        "database": database.id,
        "backup": backup,
        "status": database.status,
        "note": "Follow it with list_databases.",
    })))
}

pub async fn delete(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let catalog = catalog(caller).await?;
    let (project, mut database) = match find(&catalog, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    let name = text(args, "name").unwrap_or_default();
    let whose = match page::delete(project, &mut database, name).await? {
        Ok(whose) => whose,
        Err(why) => return Ok(Err(why)),
    };
    caller
        .audit(
            "database.deleted",
            format!(
                "Deleted {whose}'s {} with its data and backups through MCP",
                database.kind.noun()
            ),
        )
        .await?;
    Ok(Ok(
        json!({ "database": database.id, "status": database.status }),
    ))
}
