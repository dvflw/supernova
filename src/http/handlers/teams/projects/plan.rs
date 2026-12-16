//! A Next.js site's plan: how much CPU and memory its production container
//! gets. Owners and admins change it; the running container is resized in
//! place, with no restart.

use laravel::inertia;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};

use crate::models::{AuditLog, Framework, Plan, Project, Site, Team, TeamPolicy, User};
use crate::workflows::ResizeSite;

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct PlanForm {
    pub plan: Plan,
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut site: Site,
    input: ValidRequest<PlanForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let plan = form.plan;

    if site.framework != Framework::Nextjs {
        invalid!(plan => "Only Next.js sites run on the droplet, so only they have a plan.");
    }
    if site.plan == plan {
        return Ok(redirect!(super::sites::show, &team, &project, &site));
    }

    let capacity = crate::capacity::capacity().await?;
    if !capacity.fits(site.id, site.plan, plan) {
        invalid!(plan => format!(
            "The droplet has room for {} MB of sites, and the other live sites use {} MB. \
             Pick a smaller plan, move a site down, or resize the droplet.",
            capacity.available_mb.unwrap_or_default(),
            capacity.committed_mb - site.plan.resources().memory_mb,
        ));
    }

    let previous = site.plan;
    update!(site { plan }).await?;
    ResizeSite { site_id: site.id }.start().await?;

    let resources = plan.resources();
    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.plan_changed",
        format!(
            "Moved {} from the {} plan to {} ({} MB, {} CPU)",
            site.name,
            previous.label(),
            plan.label(),
            resources.memory_mb,
            resources.cpus
        ),
    )
    .await?;

    inertia::flash(
        "toast",
        format!(
            "{} plan saved. The running container is resized in place.",
            plan.label()
        ),
    )?;

    Ok(redirect!(super::sites::show, &team, &project, &site))
}
