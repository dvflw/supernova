//! `/api/v1`: what a connected app may read about its team's sites. Fields
//! are only ever added; one that changes or goes away means a `v2`.

use std::collections::{HashMap, HashSet};

use laravel::cache;
use laravel::db::{self, FromRow, col};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::connections::{self, deployment_json};
use crate::integrations;
use crate::models::{Connection, Deployment, Project, Site, Team};
use crate::site_services::{self, Service};
use crate::{bugsink, certificates, traffic, umami, uptime, vitals};

const CALLS_PER_MINUTE: u32 = 120;
const LONGEST_DAYS: i64 = 400;

fn refuse(status: u16, message: &str) -> Response {
    Json(json!({ "message": message }))
        .into_response()
        .with_status(status)
}

fn answer(body: Value) -> Response {
    Json(body)
        .into_response()
        .with_header("cache-control", "no-store")
}

/// Who's asking, or the response that turns them away.
async fn caller(request: &Request) -> laravel::Result<Result<(Connection, Team), Response>> {
    let connection = match request.bearer_token() {
        Some(token) => connections::authenticate(token).await?,
        None => None,
    };
    let Some(connection) = connection else {
        return Ok(Err(refuse(
            401,
            "That token isn't valid, or the app was disconnected.",
        )));
    };
    let key = format!("api:{}", connection.id);
    if let Err(limited) = rate_limit::attempt(&key, Limit::per_minute(CALLS_PER_MINUTE)).await? {
        let seconds = limited.retry_after().as_secs().max(1);
        return Ok(Err(refuse(429, "Too many requests. Try again shortly.")
            .with_header("retry-after", seconds.to_string())));
    }
    let team = Team::find_or_fail(connection.team_id).await?;
    Ok(Ok((connection, team)))
}

macro_rules! caller {
    ($request:expr) => {
        match caller(&$request).await? {
            Ok(caller) => caller,
            Err(response) => return Ok(response),
        }
    };
}

fn about(connection: &Connection, team: &Team) -> Value {
    json!({
        "supernova": env!("CARGO_PKG_VERSION"),
        "connection": connection.name,
        "team": { "id": team.id, "name": team.name, "slug": team.slug },
    })
}

#[laravel::input]
#[validate(anyone)]
pub struct Swap {
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
}

/// `POST /api/v1/connect`: the code from `/connect` for the token and the
/// secret that signs events.
pub async fn connect(request: Request) -> laravel::Result<Response> {
    let key = format!("connect:{}", request.ip());
    if rate_limit::attempt(&key, Limit::per_minute(30))
        .await?
        .is_err()
    {
        return Ok(refuse(429, "Too many requests. Try again shortly."));
    }
    let wrong = "That code doesn't work any more. Connect again.";
    let Ok(Swap {
        code: Some(code),
        redirect_uri: Some(redirect_uri),
        code_verifier: Some(verifier),
    }) = request.parse::<Swap>()
    else {
        return Ok(refuse(422, "Send code, redirect_uri and code_verifier."));
    };
    let Some(connected) = connections::redeem(&code, &redirect_uri, &verifier).await? else {
        return Ok(refuse(400, wrong));
    };
    let team = Team::find_or_fail(connected.connection.team_id).await?;
    let mut body = about(&connected.connection, &team);
    body["token"] = json!(connected.token);
    body["webhook_secret"] = json!(connected.secret);
    Ok(answer(body))
}

/// `GET /api/v1`: whether Supernova answers and the token works.
pub async fn index(request: Request) -> laravel::Result<Response> {
    let (connection, team) = caller!(request);
    Ok(answer(about(&connection, &team)))
}

/// `DELETE /api/v1/connection`: the app disconnects itself.
pub async fn disconnect(request: Request) -> laravel::Result<Response> {
    let (connection, _) = caller!(request);
    connection.delete().await?;
    Ok(().with_status(204))
}

async fn projects(team: &Team) -> laravel::Result<HashMap<i64, Project>> {
    let projects = team.projects().get().await?;
    Ok(projects.into_iter().map(|p| (p.id, p)).collect())
}

/// The site's page in Supernova.
fn page(team: &Team, project: &Project, site: &Site) -> String {
    let base = laravel::config().app.url.trim_end_matches('/').to_string();
    format!(
        "{base}/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    )
}

fn site_json(team: &Team, project: &Project, site: &Site, status: &str) -> Value {
    let page = page(team, project, site);
    json!({
        "id": site.id,
        "slug": site.slug,
        "name": site.name,
        "project": { "slug": project.slug, "name": project.name },
        "domain": site.domain,
        "repository": site.repository,
        "hosted_elsewhere": site.hosted_elsewhere,
        "framework": (!site.hosted_elsewhere).then_some(site.framework),
        "status": status,
        "dashboard_url": page,
        // Where the site's page shows each thing.
        "pages": { "traffic": format!("{page}#traffic"), "monitoring": format!("{page}#monitoring") },
    })
}

#[derive(FromRow)]
struct Checked {
    site_id: i64,
    host: String,
}

/// Each site's `up`, `down` or, before its first check, `unknown`.
async fn statuses(sites: &[Site]) -> laravel::Result<HashMap<i64, &'static str>> {
    let ids: Vec<i64> = sites.iter().map(|site| site.id).collect();
    let hosts = |rows: Vec<Checked>| -> HashSet<(i64, String)> {
        rows.into_iter()
            .map(|row| (row.site_id, row.host))
            .collect()
    };
    let down = hosts(
        db::table("uptime_incidents")
            .select(["site_id", "host"])
            .filter(col("site_id").is_in(&ids))
            .filter(col("kind").eq("edge"))
            .filter(col("ended_at").is_null())
            .get()
            .await?,
    );
    // Checks come every minute, so an hour shows who's being checked.
    let checked = hosts(
        db::table("uptime_checks")
            .select(["site_id", "host"])
            .filter(col("site_id").is_in(&ids))
            .filter(col("kind").eq("edge"))
            .filter(col("checked_at").ge(laravel::now().minus(1.hours()).timestamp()))
            .distinct()
            .get()
            .await?,
    );
    Ok(sites
        .iter()
        .map(|site| {
            let host = site.domain.as_deref().unwrap_or_default();
            let key = (site.id, host.to_ascii_lowercase());
            let status = match (down.contains(&key), checked.contains(&key)) {
                (true, _) => "down",
                (_, true) => "up",
                _ => "unknown",
            };
            (site.id, status)
        })
        .collect())
}

/// `GET /api/v1/sites`
pub async fn sites(request: Request) -> laravel::Result<Response> {
    let (_, team) = caller!(request);
    let projects = projects(&team).await?;
    let ids: Vec<i64> = projects.keys().copied().collect();
    let sites = Site::query()
        .filter(Site::project_id.is_in(&ids))
        .order_by(Site::name.asc())
        .order_by(Site::id.asc())
        .get()
        .await?;
    let statuses = statuses(&sites).await?;
    let sites: Vec<Value> = sites
        .iter()
        .map(|site| site_json(&team, &projects[&site.project_id], site, statuses[&site.id]))
        .collect();
    Ok(answer(json!({ "sites": sites })))
}

#[derive(Deserialize)]
pub struct SiteParams {
    site: i64,
}

async fn find(team: &Team, id: i64) -> laravel::Result<Option<(Project, Site)>> {
    let Some(site) = Site::find(id).await? else {
        return Ok(None);
    };
    let project = Project::find(site.project_id).await?;
    Ok(project
        .filter(|project| project.team_id == team.id)
        .map(|project| (project, site)))
}

const NO_SITE: &str = "This connection's team has no such site.";

/// How many errors are open, and nothing about what they say.
async fn open_errors(site: &Site) -> laravel::Result<Option<Value>> {
    let Some(settings) = integrations::get::<bugsink::Settings>().await? else {
        return Ok(None);
    };
    let Some(link) = settings.link(site.id).await? else {
        return Ok(None);
    };
    Ok(match settings.report(&link.external_id).await {
        Ok(report) => Some(json!({
            "open": report.open,
            "more": report.more,
            "events_last_day": report.events_last_day,
        })),
        Err(error) => {
            tracing::warn!(site = site.id, %error, "couldn't count the errors");
            None
        }
    })
}

/// `GET /api/v1/sites/{site}`
pub async fn site(
    Params(params): Params<SiteParams>,
    request: Request,
) -> laravel::Result<Response> {
    let (_, team) = caller!(request);
    let Some((project, site)) = find(&team, params.site).await? else {
        return Ok(refuse(404, NO_SITE));
    };
    let status = statuses(std::slice::from_ref(&site)).await?[&site.id];
    let production = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::pull_request.is_null())
        .filter(Deployment::status.eq(crate::models::DeploymentStatus::Ready))
        .order_by(Deployment::finished_at.desc())
        .first();
    let (uptime, certificate, production, errors) = futures_util::try_join!(
        uptime::summary(&site),
        certificates::status(&site),
        production,
        open_errors(&site),
    )?;
    let edge = uptime
        .checks
        .iter()
        .find(|check| check.kind == uptime::Kind::Edge);
    let mut body = site_json(&team, &project, &site, status);
    body["uptime"] = json!(edge);
    body["certificate"] = json!(certificate);
    body["production"] = json!(production.as_ref().map(|live| deployment_json(
        &site,
        &page(&team, &project, &site),
        live
    )));
    body["errors"] = json!(errors);
    Ok(answer(body))
}

#[laravel::query]
pub struct DeploymentsQuery {
    pull_request: Option<i64>,
}

/// `GET /api/v1/sites/{site}/deployments`: the last 50, newest first, or a
/// pull request's.
pub async fn deployments(
    Params(params): Params<SiteParams>,
    Query(asked): Query<DeploymentsQuery>,
    request: Request,
) -> laravel::Result<Response> {
    let (_, team) = caller!(request);
    let Some((project, site)) = find(&team, params.site).await? else {
        return Ok(refuse(404, NO_SITE));
    };
    let query = Deployment::query().filter(Deployment::site_id.eq(site.id));
    let query = match asked.pull_request {
        Some(number) => query.filter(Deployment::pull_request.eq(number)),
        None => query,
    };
    let found = query
        .order_by(Deployment::id.desc())
        .limit(50)
        .get()
        .await?;
    let page = page(&team, &project, &site);
    let deployments: Vec<Value> = found
        .iter()
        .map(|deployment| deployment_json(&site, &page, deployment))
        .collect();
    Ok(answer(json!({ "deployments": deployments })))
}

#[laravel::query]
pub struct Period {
    from: Option<String>,
    to: Option<String>,
}

/// Keeps what a service answered for ten minutes. One that fails is only
/// missing.
async fn kept<T: Serialize + serde::de::DeserializeOwned + Send + Sync + Clone + 'static>(
    key: String,
    asked: impl Future<Output = laravel::Result<T>> + Send,
) -> Option<T> {
    cache::remember(&key, 10.minutes(), async || asked.await)
        .await
        .inspect_err(|error| tracing::warn!(key, %error, "a report's part is missing"))
        .ok()
}

/// `GET /api/v1/sites/{site}/report?from=…&to=…`: the numbers for a period,
/// such as a month. What isn't counted for the site is null.
pub async fn report(
    Params(params): Params<SiteParams>,
    Query(asked): Query<Period>,
    request: Request,
) -> laravel::Result<Response> {
    let (_, team) = caller!(request);
    let Some((_, site)) = find(&team, params.site).await? else {
        return Ok(refuse(404, NO_SITE));
    };
    let time = |text: &Option<String>| {
        let text = text.as_deref()?;
        text.parse::<Timestamp>().ok().map(|at| at.as_second())
    };
    let (Some(from), Some(to)) = (time(&asked.from), time(&asked.to)) else {
        return Ok(refuse(
            422,
            "Send from and to as times, such as 2027-01-01T00:00:00Z.",
        ));
    };
    // Whole hours, which is how traffic is kept.
    let (from, to) = (
        from.div_euclid(3600) * 3600,
        (to + 3599).div_euclid(3600) * 3600,
    );
    if from >= to || to - from > LONGEST_DAYS * 24 * 3600 {
        return Ok(refuse(
            422,
            "to has to come after from, by at most 400 days.",
        ));
    }

    let visitors = async {
        let Some(link) = site_services::link(site.id, Service::Umami).await? else {
            return Ok(None);
        };
        let Some(settings) = integrations::get::<umami::Settings>().await? else {
            return Ok(None);
        };
        let key = format!("api:visitors:{}:{from}:{to}", link.external_id);
        laravel::Result::Ok(kept(key, settings.between(&link.external_id, from, to)).await)
    };
    let (uptime, traffic, visitors, web_vitals) = futures_util::try_join!(
        uptime::between(&site, from, to),
        traffic::between(&site, from, to),
        visitors,
        vitals::between(&site, from, to),
    )?;
    Ok(answer(json!({
        "from": Timestamp::from_second(from)?,
        "to": Timestamp::from_second(to)?,
        "uptime": uptime,
        "traffic": traffic,
        "visitors": visitors,
        "web_vitals": web_vitals,
    })))
}
