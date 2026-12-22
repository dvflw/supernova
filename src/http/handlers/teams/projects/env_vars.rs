//! Environment variables of a site, and those a project shares with all its
//! sites. Members who can deploy may set and remove them; values are stored
//! encrypted. Builds read them on the next deploy; a running Next.js site can
//! restart with them straight away (`apply`).

use laravel::inertia;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde_json::{Value, json};

use crate::models::{
    AuditLog, EnvScope, Project, ProjectEnvVar, Site, SiteEnvVar, Team, TeamPolicy, User,
};

/// Set for every Next.js container by Supernova itself.
pub const RESERVED: [&str; 3] = ["PORT", "HOSTNAME", "NODE_ENV"];

#[laravel::input]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct EnvVarForm {
    #[validate(required, max_length(128), regex(r"\A[A-Za-z_][A-Za-z0-9_]*\z").message("Use letters, digits and underscores, starting with a letter, like API_URL."))]
    pub key: String,
    #[validate(max_length(32768))]
    pub value: Option<String>,
    /// Which deploys get it; all of them when left out.
    pub environment: Option<EnvScope>,
}

#[laravel::input]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct EnvVarKey {
    #[validate(required, max_length(128))]
    pub key: String,
    pub environment: Option<EnvScope>,
}

#[laravel::input]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct EnvImport {
    /// A whole `.env` file.
    #[validate(required, max_length(262144))]
    pub text: String,
    pub environment: Option<EnvScope>,
}

/// Whose variable it is.
#[derive(Clone, Copy)]
pub enum Owner<'a> {
    Site(&'a Site),
    Project(&'a Project),
}

impl Owner<'_> {
    fn name(&self) -> &str {
        match self {
            Owner::Site(site) => &site.name,
            Owner::Project(project) => &project.name,
        }
    }

    /// Sets a variable, replacing the value of one with the same key and
    /// scope. Says whether it was "added" or "updated". Callers check the key
    /// isn't `RESERVED`; the value never goes in a log.
    pub async fn save(
        &self,
        key: &str,
        value: String,
        environment: EnvScope,
    ) -> laravel::Result<&'static str> {
        match self {
            Owner::Site(site) => {
                let existing = SiteEnvVar::query()
                    .filter(SiteEnvVar::site_id.eq(site.id))
                    .filter(SiteEnvVar::key.eq(key))
                    .filter(SiteEnvVar::environment.eq(environment))
                    .first()
                    .await?;
                if let Some(mut var) = existing {
                    update!(var { value: value }).await?;
                    return Ok("updated");
                }
                create!(SiteEnvVar {
                    site_id: site.id,
                    key: key.to_string(),
                    value: value,
                    environment,
                })
                .await?;
            }
            Owner::Project(project) => {
                let existing = ProjectEnvVar::query()
                    .filter(ProjectEnvVar::project_id.eq(project.id))
                    .filter(ProjectEnvVar::key.eq(key))
                    .filter(ProjectEnvVar::environment.eq(environment))
                    .first()
                    .await?;
                if let Some(mut var) = existing {
                    update!(var { value: value }).await?;
                    return Ok("updated");
                }
                create!(ProjectEnvVar {
                    project_id: project.id,
                    key: key.to_string(),
                    value: value,
                    environment,
                })
                .await?;
            }
        }
        Ok("added")
    }

    /// Returns whether there was one to remove.
    pub async fn remove(&self, key: &str, environment: EnvScope) -> laravel::Result<bool> {
        let removed = match self {
            Owner::Site(site) => {
                SiteEnvVar::query()
                    .filter(SiteEnvVar::site_id.eq(site.id))
                    .filter(SiteEnvVar::key.eq(key))
                    .filter(SiteEnvVar::environment.eq(environment))
                    .delete()
                    .await?
            }
            Owner::Project(project) => {
                ProjectEnvVar::query()
                    .filter(ProjectEnvVar::project_id.eq(project.id))
                    .filter(ProjectEnvVar::key.eq(key))
                    .filter(ProjectEnvVar::environment.eq(environment))
                    .delete()
                    .await?
            }
        };
        Ok(removed > 0)
    }
}

/// A project's shared variables for its page. Viewers see only the keys.
pub async fn shared(project_id: i64, show_values: bool) -> laravel::Result<Vec<Value>> {
    Ok(ProjectEnvVar::all_for(project_id)
        .await?
        .into_iter()
        .map(|var| {
            json!({
                "key": var.key,
                "environment": var.environment,
                "value": show_values.then(|| var.value.into_inner()),
            })
        })
        .collect())
}

/// Adds a variable, or replaces the value of one with the same key.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<EnvVarForm>,
) -> laravel::Result<Redirect> {
    set(&user, &team, Owner::Site(&site), input).await?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}

pub async fn store_shared(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    input: ValidRequest<EnvVarForm>,
) -> laravel::Result<Redirect> {
    set(&user, &team, Owner::Project(&project), input).await?;
    Ok(redirect!(super::show, &team, &project))
}

async fn set(
    user: &User,
    team: &Team,
    owner: Owner<'_>,
    input: ValidRequest<EnvVarForm>,
) -> laravel::Result<()> {
    let (form, request) = input.into_parts();
    if RESERVED.contains(&form.key.as_str()) {
        invalid!(key => format!("Supernova sets {} itself.", form.key));
    }
    let environment = form.environment.unwrap_or(EnvScope::All);
    let action = owner
        .save(&form.key, form.value.unwrap_or_default(), environment)
        .await?;

    // The value never goes in the audit log.
    let done = format!(
        "{} {}{}",
        capitalize(action),
        form.key,
        scope_note(environment)
    );
    AuditLog::record(
        &request,
        team.id,
        user,
        "site.env_var_saved",
        format!("{done} on {}", owner.name()),
    )
    .await?;
    inertia::flash("toast", format!("{done}. Redeploy to use it."))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<EnvVarKey>,
) -> laravel::Result<Redirect> {
    unset(&user, &team, Owner::Site(&site), input).await?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}

pub async fn destroy_shared(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    input: ValidRequest<EnvVarKey>,
) -> laravel::Result<Redirect> {
    unset(&user, &team, Owner::Project(&project), input).await?;
    Ok(redirect!(super::show, &team, &project))
}

async fn unset(
    user: &User,
    team: &Team,
    owner: Owner<'_>,
    input: ValidRequest<EnvVarKey>,
) -> laravel::Result<()> {
    let (form, request) = input.into_parts();
    let environment = form.environment.unwrap_or(EnvScope::All);
    if !owner.remove(&form.key, environment).await? {
        return Ok(());
    }
    AuditLog::record(
        &request,
        team.id,
        user,
        "site.env_var_removed",
        format!(
            "Removed {}{} from {}",
            form.key,
            scope_note(environment),
            owner.name()
        ),
    )
    .await?;
    inertia::flash(
        "toast",
        format!("Removed {}. Redeploy to stop using it.", form.key),
    )
}

/// Saves every variable of a pasted `.env` file. Others stay as they are.
pub async fn import(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<EnvImport>,
) -> laravel::Result<Redirect> {
    paste(&user, &team, Owner::Site(&site), input).await?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}

pub async fn import_shared(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    input: ValidRequest<EnvImport>,
) -> laravel::Result<Redirect> {
    paste(&user, &team, Owner::Project(&project), input).await?;
    Ok(redirect!(super::show, &team, &project))
}

async fn paste(
    user: &User,
    team: &Team,
    owner: Owner<'_>,
    input: ValidRequest<EnvImport>,
) -> laravel::Result<()> {
    let (form, request) = input.into_parts();
    let environment = form.environment.unwrap_or(EnvScope::All);
    let vars = match crate::dotenv::parse(&form.text) {
        Ok(vars) => vars,
        Err(message) => invalid!(text => message),
    };
    if let Some((key, _)) = vars.iter().find(|(_, value)| value.len() > 32_768) {
        invalid!(text => format!("{key} is longer than 32 KB."));
    }
    // Local files often have these; the droplet has its own.
    let (skipped, vars): (Vec<_>, Vec<_>) = vars
        .into_iter()
        .partition(|(key, _)| RESERVED.contains(&key.as_str()));
    if vars.is_empty() {
        invalid!(text => "There's no variable in there to save.");
    }

    let keys: Vec<String> = vars.iter().map(|(key, _)| key.clone()).collect();
    // All or none, so a failure doesn't leave half a file.
    laravel::db::transaction(async |_| {
        for (key, value) in &vars {
            owner.save(key, value.clone(), environment).await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        user,
        "site.env_var_saved",
        format!(
            "Imported {}{} on {}",
            keys.join(", "),
            scope_note(environment),
            owner.name()
        ),
    )
    .await?;
    let skipped = match skipped.as_slice() {
        [] => String::new(),
        skipped => format!(
            " Left out {}, which Supernova sets itself.",
            skipped
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>()
                .join(" and ")
        ),
    };
    inertia::flash(
        "toast",
        format!(
            "Saved {} variable{}. Redeploy to use {}.{skipped}",
            keys.len(),
            if keys.len() == 1 { "" } else { "s" },
            if keys.len() == 1 { "it" } else { "them" },
        ),
    )
}

/// Restarts a running Next.js site with its current variables, without a
/// build.
pub async fn apply(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::edit_content, &team).await?;
    match super::deployments::restart(&user, &site).await? {
        Ok(deployment) => {
            AuditLog::record(
                &request,
                team.id,
                &user,
                "site.env_applied",
                format!("Restarted {} with its current variables", site.name),
            )
            .await?;
            Ok(redirect!(
                super::deployments::show,
                &team,
                &project,
                &site,
                &deployment
            ))
        }
        Err(message) => {
            inertia::flash("toast", message)?;
            Ok(redirect!(super::sites::show, &team, &project, &site))
        }
    }
}

/// How the audit log and toasts name a variable's scope.
pub fn scope_note(environment: EnvScope) -> &'static str {
    match environment {
        EnvScope::All => "",
        EnvScope::Production => " (production only)",
        EnvScope::Preview => " (previews only)",
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
