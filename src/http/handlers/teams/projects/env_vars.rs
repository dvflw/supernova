//! A site's environment variables. Members who can deploy may set and
//! remove them; values are stored encrypted and take effect on the next
//! deploy.

use laravel::inertia;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};

use crate::models::{AuditLog, EnvScope, Project, Site, SiteEnvVar, Team, TeamPolicy, User};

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

/// Adds a variable, or replaces the value of one with the same key.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<EnvVarForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if RESERVED.contains(&form.key.as_str()) {
        invalid!(key => format!("Supernova sets {} itself.", form.key));
    }
    let environment = form.environment.unwrap_or(EnvScope::All);
    let action = save(
        &site,
        &form.key,
        form.value.unwrap_or_default(),
        environment,
    )
    .await?;

    // The value never goes in the audit log.
    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.env_var_saved",
        format!(
            "{} {}{} on {}",
            capitalize(action),
            form.key,
            scope_note(environment),
            site.name
        ),
    )
    .await?;
    inertia::flash(
        "toast",
        format!(
            "{} {}{}. Redeploy to use it.",
            capitalize(action),
            form.key,
            scope_note(environment)
        ),
    )?;

    Ok(redirect!(super::sites::show, &team, &project, &site))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<EnvVarKey>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let environment = form.environment.unwrap_or(EnvScope::All);

    let deleted = SiteEnvVar::query()
        .filter(SiteEnvVar::site_id.eq(site.id))
        .filter(SiteEnvVar::key.eq(&form.key))
        .filter(SiteEnvVar::environment.eq(environment))
        .delete()
        .await?;
    if deleted > 0 {
        AuditLog::record(
            &request,
            team.id,
            &user,
            "site.env_var_removed",
            format!(
                "Removed {}{} from {}",
                form.key,
                scope_note(environment),
                site.name
            ),
        )
        .await?;
        inertia::flash(
            "toast",
            format!("Removed {}. Redeploy to stop using it.", form.key),
        )?;
    }

    Ok(redirect!(super::sites::show, &team, &project, &site))
}

/// Sets a site's variable, replacing the value of one with the same key
/// and scope. Says whether it was "added" or "updated". Callers check the
/// key isn't `RESERVED`; the value never goes in a log.
pub async fn save(
    site: &Site,
    key: &str,
    value: String,
    environment: EnvScope,
) -> laravel::Result<&'static str> {
    let existing = SiteEnvVar::query()
        .filter(SiteEnvVar::site_id.eq(site.id))
        .filter(SiteEnvVar::key.eq(key))
        .filter(SiteEnvVar::environment.eq(environment))
        .first()
        .await?;
    Ok(match existing {
        Some(mut var) => {
            update!(var { value: value }).await?;
            "updated"
        }
        None => {
            create!(SiteEnvVar {
                site_id: site.id,
                key: key.to_string(),
                value: value,
                environment,
            })
            .await?;
            "added"
        }
    })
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
