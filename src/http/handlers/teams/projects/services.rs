//! A site's Umami site and Bugsink project: make one, pick an existing one,
//! or forget it.

use laravel::inertia;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use serde_json::{Value, json};

use crate::bugsink;
use crate::integrations;
use crate::models::{AuditLog, Framework, Project, Site, Team, TeamPolicy, User};
use crate::site_services::{self, Choice, Link, Service};
use crate::traffic::Range;
use crate::umami;

// The connection covers every team on the server, so a team's own admins can
// add their site to it, but only a server admin sees and picks what's there.
#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct LinkForm {
    /// Left out to make a new one.
    #[validate(max_length(100))]
    pub external_id: Option<String>,
}

/// What a card shows when its service is connected.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Panel<R> {
    Unlinked {
        /// Empty for everyone but a server admin.
        choices: Vec<Choice>,
        error: Option<String>,
    },
    Linked {
        name: String,
        url: String,
        /// What goes in the site by hand: Umami's tag or Bugsink's DSN.
        code: Option<String>,
        report: Option<R>,
        error: Option<String>,
    },
}

/// What the page needs to know before the numbers: which cards to show.
pub async fn connected() -> laravel::Result<Value> {
    let (umami, bugsink) = futures_util::try_join!(
        integrations::get::<umami::Settings>(),
        integrations::get::<bugsink::Settings>(),
    )?;
    Ok(json!({ "umami": umami.is_some(), "bugsink": bugsink.is_some() }))
}

fn unlinked<R>(choices: Option<Result<Vec<Choice>, String>>) -> Panel<R> {
    let (choices, error) = match choices {
        None => (Vec::new(), None),
        Some(Ok(choices)) => (choices, None),
        Some(Err(error)) => (Vec::new(), Some(error)),
    };
    Panel::Unlinked { choices, error }
}

fn answered<R>(
    site: &Site,
    service: Service,
    report: laravel::Result<R>,
) -> (Option<R>, Option<String>) {
    match report {
        Ok(report) => (Some(report), None),
        Err(error) => {
            tracing::warn!(site = site.id, service = service.as_str(), %error, "a service didn't answer");
            (None, Some(error.to_string()))
        }
    }
}

pub async fn visitors(
    site: &Site,
    range: Range,
    picks: bool,
) -> laravel::Result<Option<Panel<umami::Report>>> {
    let Some(settings) = integrations::get::<umami::Settings>().await? else {
        return Ok(None);
    };
    let Some(link) = site_services::link(site.id, Service::Umami).await? else {
        let choices = match picks {
            true => Some(settings.choices(site).await),
            false => None,
        };
        return Ok(Some(unlinked(choices)));
    };
    let report = settings.report(&link.external_id, range).await;
    let (report, error) = answered(site, Service::Umami, report);
    Ok(Some(Panel::Linked {
        url: settings.site_url(&link.external_id),
        code: Some(settings.tag(&link.external_id, site.domain.as_deref())),
        name: link.name,
        report,
        error,
    }))
}

pub async fn errors(site: &Site, picks: bool) -> laravel::Result<Option<Panel<bugsink::Report>>> {
    let Some(settings) = integrations::get::<bugsink::Settings>().await? else {
        return Ok(None);
    };
    let Some(link) = site_services::link(site.id, Service::Bugsink).await? else {
        let choices = match picks {
            true => Some(settings.choices(site).await),
            false => None,
        };
        return Ok(Some(unlinked(choices)));
    };
    let report = settings.report(&link.external_id).await;
    let (report, error) = answered(site, Service::Bugsink, report);
    Ok(Some(Panel::Linked {
        url: settings.project_url(&link.external_id),
        code: link.dsn.as_deref().map(|dsn| settings.dsn(dsn)),
        name: link.name,
        report,
        error,
    }))
}

const NOT_CONNECTED: &str = "It isn't connected any more. See Settings → Integrations.";

async fn counterpart(
    site: &Site,
    service: Service,
    id: Option<&str>,
) -> laravel::Result<Result<Link, String>> {
    Ok(match service {
        Service::Umami => match (integrations::get::<umami::Settings>().await?, id) {
            (Some(settings), Some(id)) => settings.find(id).await,
            (Some(settings), None) => settings.create(site).await,
            (None, _) => Err(NOT_CONNECTED.into()),
        },
        Service::Bugsink => match (integrations::get::<bugsink::Settings>().await?, id) {
            (Some(settings), Some(id)) => settings.find(id).await,
            (Some(settings), None) => settings.create(site).await,
            (None, _) => Err(NOT_CONNECTED.into()),
        },
    })
}

struct Page {
    user: User,
    team: Team,
    project: Project,
    site: Site,
}

async fn link(
    page: Page,
    service: Service,
    input: ValidRequest<LinkForm>,
) -> laravel::Result<Redirect> {
    let Page {
        user,
        team,
        project,
        site,
    } = page;
    let (form, request) = input.into_parts();
    if form.external_id.is_some() && !user.is_admin {
        return Err(laravel::abort(403));
    }
    let found = match counterpart(&site, service, form.external_id.as_deref()).await? {
        Ok(found) => found,
        Err(why) => invalid!(external_id => why),
    };
    site_services::save(site.id, service, &found).await?;
    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.service_linked",
        format!(
            "Linked {} to {} in {}",
            site.name,
            found.name,
            service.label()
        ),
    )
    .await?;
    // A static site's pages and a site's variables are set by a deploy.
    let next = match (service, site.framework) {
        _ if site.hosted_elsewhere => "",
        (Service::Umami, Framework::Nextjs) => {
            " Add the tag to the site's layout to start counting."
        }
        _ => " It counts from the next deploy.",
    };
    inertia::flash(
        "toast",
        format!("Linked to {} in {}.{next}", found.name, service.label()),
    )?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}

async fn unlink(page: Page, service: Service, request: Request) -> laravel::Result<Redirect> {
    let Page {
        user,
        team,
        project,
        site,
    } = page;
    user.authorize(TeamPolicy::manage, &team).await?;
    site_services::unlink(site.id, service).await?;
    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.service_unlinked",
        format!("Unlinked {} from {}", site.name, service.label()),
    )
    .await?;
    inertia::flash(
        "toast",
        format!(
            "Unlinked. What {} has about the site stays there.",
            service.label()
        ),
    )?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}

pub async fn link_umami(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<LinkForm>,
) -> laravel::Result<Redirect> {
    let page = Page {
        user,
        team,
        project,
        site,
    };
    link(page, Service::Umami, input).await
}

pub async fn unlink_umami(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    request: Request,
) -> laravel::Result<Redirect> {
    let page = Page {
        user,
        team,
        project,
        site,
    };
    unlink(page, Service::Umami, request).await
}

pub async fn link_bugsink(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    input: ValidRequest<LinkForm>,
) -> laravel::Result<Redirect> {
    let page = Page {
        user,
        team,
        project,
        site,
    };
    link(page, Service::Bugsink, input).await
}

pub async fn unlink_bugsink(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    request: Request,
) -> laravel::Result<Redirect> {
    let page = Page {
        user,
        team,
        project,
        site,
    };
    unlink(page, Service::Bugsink, request).await
}
