//! Hostnames that redirect to a site's domain.

use laravel::inertia;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};

use crate::models::{AuditLog, Project, Site, Team, TeamPolicy, User};
use crate::workflows::SyncRedirects;

// Admins only, as for DNS: it changes what a hostname in the zone answers.
#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct RedirectForm {
    #[transform(lowercase)]
    #[validate(required, max_length(253), regex(r"\A([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}\z").message("Enter a hostname like example.com."))]
    pub hostname: String,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<RedirectForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if let Some(why) = crate::redirects::refusal(&team, &site, &form.hostname).await? {
        invalid!(hostname => why);
    }
    crate::redirects::add(site.id, &form.hostname).await?;
    SyncRedirects { site_id: site.id }.start().await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.redirect_added",
        format!("Redirected {} to {}", form.hostname, site.name),
    )
    .await?;
    inertia::flash(
        "toast",
        format!("Setting up {}. It takes a few seconds.", form.hostname),
    )?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<RedirectForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if crate::redirects::remove(site.id, &form.hostname).await? {
        SyncRedirects { site_id: site.id }.start().await?;
        AuditLog::record(
            &request,
            team.id,
            &user,
            "site.redirect_removed",
            format!("Stopped redirecting {} to {}", form.hostname, site.name),
        )
        .await?;
        inertia::flash("toast", format!("Removed {}.", form.hostname))?;
    }
    Ok(redirect!(super::sites::show, &team, &project, &site))
}
