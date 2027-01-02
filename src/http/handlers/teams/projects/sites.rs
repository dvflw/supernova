use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde_json::json;

use crate::http::handlers::teams::projects;
use crate::models::{
    AuditLog, CloudAccount, Deployment, Framework, Plan, Project, ProjectDatabase, Site,
    SiteEnvVar, Team, TeamPolicy, User, Zone,
};
use crate::traffic::{self, Range};

pub async fn create(
    user: Authenticated<User>,
    team: Team,
    project: Project,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    Ok(inertia::render("sites/Create", props! { team, project }))
}

#[laravel::input(fills = Site)]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct SiteForm {
    #[validate(required, max_length(80))]
    pub name: String,
    pub framework: Framework,
    /// Another host serves it, and Supernova only watches it.
    #[serde(default)]
    pub hosted_elsewhere: bool,
    /// A GitHub repository as `owner/name`.
    #[validate(max_length(200), regex(r"\A[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z").message("Enter the repository as owner/name."))]
    pub repository: Option<String>,
    #[validate(required, max_length(200), regex(r"\A[A-Za-z0-9._/-]+\z").message("Enter a valid branch name."))]
    pub production_branch: String,
    #[transform(lowercase)]
    #[validate(required_if_accepted(hosted_elsewhere), max_length(253), regex(r"\A([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}\z").message("Enter a domain like www.example.com."))]
    pub domain: Option<String>,
    /// A subdirectory of the repository, for monorepos.
    #[validate(max_length(200), regex(r"\A[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*\z").message("Enter a folder like apps/web."))]
    pub root_directory: Option<String>,
    #[validate(max_length(500), regex(r"\A[^\r\n]+\z").message("Enter the build command on one line."))]
    pub build_command: Option<String>,
    #[validate(max_length(200), regex(r"\A[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*\z").message("Enter a folder like dist."))]
    pub output_directory: Option<String>,
    /// Folders and patterns, one per line, that deploy the site.
    #[validate(max_length(2000))]
    pub watch_paths: Option<String>,
}

impl SiteForm {
    /// A site hosted elsewhere has nothing to build or run, so a push can't
    /// deploy it and nothing counts it as a container.
    fn settled(self) -> SiteForm {
        if !self.hosted_elsewhere {
            return self;
        }
        SiteForm {
            framework: Framework::Static,
            repository: None,
            root_directory: None,
            build_command: None,
            output_directory: None,
            watch_paths: None,
            ..self
        }
    }
}

/// Why the form can't be saved for this site.
pub async fn refusal(site: &Site, form: &SiteForm) -> laravel::Result<Option<String>> {
    if !form.hosted_elsewhere || site.hosted_elsewhere {
        return Ok(None);
    }
    let deployed = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .exists()
        .await?;
    let databases = ProjectDatabase::query()
        .filter(ProjectDatabase::site_id.eq(site.id))
        .exists()
        .await?;
    Ok((deployed || databases).then(|| {
        "Supernova already runs this site. To watch it on another host, delete it here and add it again.".into()
    }))
}

/// Creates a site from a form that was checked.
pub async fn add(team: &Team, project: &Project, form: SiteForm) -> laravel::Result<Site> {
    let slug = Site::unique_slug(&form.name).await?;
    let site = create!(Site {
        project_id: project.id,
        slug,
        ..form.settled()
    })
    .await?;
    Site::match_zones(team).await?;
    Ok(site)
}

/// Changes a site to a form that was checked, and says what that means for
/// its address.
pub async fn change(team: &Team, site: &mut Site, form: SiteForm) -> laravel::Result<String> {
    let old_domain = site.domain.clone();
    let moving_here = !form.hosted_elsewhere && (site.hosted_elsewhere || site.moving_here);
    update!(site {
        moving_here,
        ..form.settled()
    })
    .await?;
    Site::match_zones(team).await?;
    if site.domain != old_domain {
        if let Some(domain) = &site.domain {
            // It serves the site from its next deploy instead. Until then
            // it keeps redirecting.
            crate::redirects::remove(site.id, domain).await?;
        }
        // The new domain's last 30 days are fetched on the next sync.
        traffic::reset(site.id).await?;
    }
    // A new domain moves the site on its next deploy, and the old one goes
    // then. Without a domain there's no next deploy, so it goes now.
    if site.domain.is_none() && old_domain.is_some() {
        crate::hosting::retire_all(site.id).await?;
        crate::redirects::reset(site.id).await?;
        crate::hosting::sweep_soon().await;
    }
    Ok(match (&old_domain, &site.domain) {
        (Some(old), Some(new)) if old != new && !site.hosted_elsewhere => {
            format!("Site saved. {old} keeps serving until the next deploy puts {new} live.")
        }
        _ => "Site saved.".into(),
    })
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    input: ValidRequest<SiteForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    let site = add(&team, &project, form).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.created",
        format!("Created the site {} in {}", site.name, project.name),
    )
    .await?;

    if let Some(note) = crate::first_deploy::start(site.id).await.note() {
        inertia::flash("toast", format!("Site created. {note}"))?;
    }

    Ok(redirect!(show, &team, &project, &site))
}

#[laravel::query]
pub struct ShowQuery {
    #[default]
    pub range: Range,
    /// How many deployments to list. "Show older" asks for more.
    #[default]
    pub listed: usize,
}

pub async fn show(
    user: Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let can = json!({
        "edit": user.can(TeamPolicy::edit_content, &team).await?,
        "delete": user.can(TeamPolicy::manage, &team).await?,
        "plan": user.can(TeamPolicy::manage, &team).await?,
    });

    let zone = match site.zone_id {
        Some(id) => match Zone::find(id).await? {
            Some(zone) => {
                let account = CloudAccount::find(zone.account_id).await?;
                Some(json!({
                    "name": zone.name,
                    "external_id": zone.external_id,
                    "provider": account.as_ref().map(|account| account.provider),
                    "counts_traffic": account.as_ref().is_some_and(|account| account.edge().counts_traffic()),
                    "account": account.map(|account| account.name),
                }))
            }
            None => None,
        },
        None => None,
    };

    // The release that's live, and the ones it can roll back to. They're
    // always listed, however much came after them.
    let releases = super::deployments::releases(&site).await?;
    let (deployments, older) = super::deployments::recent(&site, &releases, query.listed).await?;
    let skipped = super::deployments::skipped(&site).await?;
    let releases: Vec<i64> = releases.iter().map(|release| release.id).collect();

    // Members who can deploy see values; viewers see only the keys.
    let show_values = user.can(TeamPolicy::edit_content, &team).await?;
    let env: Vec<serde_json::Value> = SiteEnvVar::all_for(site.id)
        .await?
        .into_iter()
        .map(|var| {
            json!({
                "key": var.key,
                "environment": var.environment,
                "value": show_values.then(|| var.value.into_inner()),
            })
        })
        .collect();
    // The project's, by key: the site can set its own instead.
    let shared_env = super::env_vars::shared(project.id, false).await?;
    let redirects = crate::redirects::of(site.id).await?;
    // Members share it with whoever reviews the previews; viewers only learn
    // that there is one.
    let preview_password = json!({
        "set": site.preview_password.is_some(),
        "value": site.preview_password.as_deref().filter(|_| show_values),
    });

    // Copied hourly from Cloudflare; the top lists are asked live, so they
    // load on their own and a Cloudflare failure only hides them.
    let range = query.range;
    let site_id = site.id;
    let domain = site.domain.clone().unwrap_or_default();
    let traffic = inertia::defer(async move || traffic::summary(site_id, &domain, range).await);
    let for_top = site.clone();
    let top = inertia::defer(async move || match traffic::top(&for_top, range).await {
        Ok(top) => top,
        Err(error) => {
            tracing::warn!(site = for_top.id, %error, "couldn't load top traffic");
            None
        }
    })
    .group("top");

    let for_vitals = site.clone();
    let vitals = inertia::defer(async move || crate::vitals::summary(&for_vitals, range).await)
        .group("vitals");

    // Each from its own server, so neither holds up the rest of the page.
    let services = super::services::connected().await?;
    let picks = user.is_admin;
    let for_visitors = site.clone();
    let visitors =
        inertia::defer(async move || super::services::visitors(&for_visitors, range, picks).await)
            .group("visitors");
    // Like logs, errors can hold what a visitor typed.
    let for_errors = site.clone();
    let errors = inertia::defer(async move || match show_values {
        true => super::services::errors(&for_errors, picks).await,
        false => Ok(None),
    })
    .group("errors");

    let for_uptime = site.clone();
    let uptime = inertia::defer(async move || crate::uptime::summary(&for_uptime).await);
    // CPU and memory over the last day, for Next.js containers.
    let resources = inertia::defer(async move || crate::metrics::site(site_id).await);
    // The droplet's memory and what the live Next.js sites' plans claim.
    // Other teams' sites appear only as a total.
    let for_capacity = team.clone();
    let capacity = inertia::defer(async move || {
        let projects: Vec<i64> = for_capacity
            .projects()
            .get()
            .await?
            .iter()
            .map(|p| p.id)
            .collect();
        let team_sites: Vec<i64> = Site::query()
            .filter(Site::project_id.is_in(&projects))
            .pluck(Site::id)
            .await?;
        Ok::<_, laravel::Error>(crate::capacity::capacity().await?.for_team(&team_sites))
    });
    let plans: Vec<_> = Plan::ALL
        .iter()
        .map(|plan| {
            let resources = plan.resources();
            json!({
                "key": plan,
                "label": plan.label(),
                "memory_mb": resources.memory_mb,
                "cpus": resources.cpus,
            })
        })
        .collect();

    Ok(inertia::render(
        "sites/Show",
        props! { team, project, site, zone, deployments, older, skipped, releases, env, shared_env, redirects, preview_password, can, plans, services, visitors => visitors, "site_errors" => errors, traffic => traffic, top => top, vitals => vitals, uptime => uptime, resources => resources, capacity => capacity },
    ))
}

pub async fn edit(
    user: Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let can = json!({ "delete": user.can(TeamPolicy::manage, &team).await? });

    Ok(inertia::render(
        "sites/Edit",
        props! { team, project, site, can },
    ))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut site: Site,
    input: ValidRequest<SiteForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if let Some(why) = refusal(&site, &form).await? {
        invalid!(hosted_elsewhere => why);
    }

    let toast = change(&team, &mut site, form).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.updated",
        format!("Updated the site {}", site.name),
    )
    .await?;

    // A site that was missing its domain or repository may be ready now.
    let toast = match crate::first_deploy::start(site.id).await.note() {
        Some(note) => format!("{toast} {note}"),
        None => toast,
    };
    inertia::flash("toast", toast)?;

    Ok(redirect!(show, &team, &project, &site))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;

    if let Some(why) = crate::databases::in_the_way(&[project.id], Some(site.id)).await? {
        inertia::flash("toast", why)?;
        return Ok(redirect!(projects::show, &team, &project));
    }
    let name = site.name.clone();
    site.delete().await?;
    crate::hosting::sweep_soon().await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.deleted",
        format!("Deleted the site {name}"),
    )
    .await?;

    inertia::flash("toast", "Site deleted.")?;

    Ok(redirect!(projects::show, &team, &project))
}
