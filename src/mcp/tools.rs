//! The tools MCP clients can call. Each names what it needs (`scope`) and
//! answers with JSON, or with a message the agent can act on when the
//! arguments don't match anything.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::Caller;
use crate::models::{CloudflareAccount, Deployment, Project, Scope, Site, Zone};
use crate::traffic::Range;

/// A tool as `tools/list` describes it.
pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub scope: Scope,
    /// Properties of the input object, and which are required.
    pub properties: fn() -> Value,
    pub required: &'static [&'static str],
}

/// What a tool answers: JSON, or a message for the agent.
pub type Outcome = laravel::Result<Result<Value, String>>;

fn site_args() -> Value {
    json!({
        "site": { "type": "string", "description": "The site's slug, domain or name." },
        "project": { "type": "string", "description": "The project's slug, if two projects have a site with the same slug." },
    })
}

fn no_args() -> Value {
    json!({})
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "list_projects",
        title: "List projects",
        description: "The team's projects and the sites in each.",
        scope: Scope::Read,
        properties: no_args,
        required: &[],
    },
    Tool {
        name: "list_sites",
        title: "List sites",
        description: "Every site of the team (or of one project) with its domain, framework, latest production deploy and open alerts.",
        scope: Scope::Read,
        properties: || json!({ "project": { "type": "string", "description": "Only this project's sites (its slug)." } }),
        required: &[],
    },
    Tool {
        name: "get_site",
        title: "Get a site",
        description: "One site in detail: settings, the live production deploy, running previews, uptime over 24 hours and open alerts.",
        scope: Scope::Read,
        properties: site_args,
        required: &["site"],
    },
    Tool {
        name: "list_deployments",
        title: "List deployments",
        description: "A site's recent deployments, newest first, production and previews.",
        scope: Scope::Read,
        properties: || {
            let mut args = site_args();
            args["limit"] = json!({ "type": "integer", "minimum": 1, "maximum": 50, "description": "How many (10 if left out)." });
            args
        },
        required: &["site"],
    },
    Tool {
        name: "get_deployment_logs",
        title: "Get a deployment's build log",
        description: "The build log of one deployment (its last 20,000 characters) and why it failed, if it did.",
        scope: Scope::Read,
        properties: || json!({ "deployment": { "type": "integer", "description": "The deployment's id, from list_deployments." } }),
        required: &["deployment"],
    },
    Tool {
        name: "get_site_metrics",
        title: "Get a site's resource use",
        description: "A Next.js site's container CPU and memory over the last 24 hours against its plan's limits, and its restarts. Static sites have none.",
        scope: Scope::Read,
        properties: site_args,
        required: &["site"],
    },
    Tool {
        name: "get_analytics",
        title: "Get a site's traffic",
        description: "Visitor traffic from Cloudflare: requests, visits, bytes, cache hits and errors, in totals and over time.",
        scope: Scope::Read,
        properties: || {
            let mut args = site_args();
            args["range"] = json!({ "type": "string", "enum": ["24h", "7d", "30d"], "description": "The period (24h if left out)." });
            args
        },
        required: &["site"],
    },
    Tool {
        name: "list_alerts",
        title: "List alerts",
        description: "The team's open alerts (traffic spikes, server errors, strained containers) and those of the last 30 days.",
        scope: Scope::Read,
        properties: || json!({ "open_only": { "type": "boolean", "description": "Only open alerts." } }),
        required: &[],
    },
    Tool {
        name: "list_dns_records",
        title: "List DNS records",
        description: "A zone's DNS records, read live from Cloudflare.",
        scope: Scope::Read,
        properties: || json!({ "zone": { "type": "string", "description": "The zone's domain, such as example.com." } }),
        required: &["zone"],
    },
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

/// The tools this caller's token can use, as `tools/list` returns them.
pub fn list(caller: &Caller) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|tool| caller.token.allows(tool.scope))
        .map(|tool| {
            json!({
                "name": tool.name,
                "title": tool.title,
                "description": tool.description,
                "inputSchema": {
                    "type": "object",
                    "properties": (tool.properties)(),
                    "required": tool.required,
                },
                "annotations": {
                    "title": tool.title,
                    "readOnlyHint": tool.scope == Scope::Read,
                    "openWorldHint": false,
                },
            })
        })
        .collect()
}

pub async fn run(name: &str, caller: &Caller, args: Value) -> Outcome {
    match name {
        "list_projects" => list_projects(caller).await,
        "list_sites" => list_sites(caller, &args).await,
        "get_site" => get_site(caller, &args).await,
        "list_deployments" => list_deployments(caller, &args).await,
        "get_deployment_logs" => get_deployment_logs(caller, &args).await,
        "get_site_metrics" => get_site_metrics(caller, &args).await,
        "get_analytics" => get_analytics(caller, &args).await,
        "list_alerts" => list_alerts(caller, &args).await,
        "list_dns_records" => list_dns_records(caller, &args).await,
        _ => Ok(Err(format!("There's no tool named {name}."))),
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The team's projects and sites, keyed by id.
struct Catalog {
    projects: HashMap<i64, Project>,
    sites: Vec<Site>,
}

async fn catalog(caller: &Caller) -> laravel::Result<Catalog> {
    let projects: HashMap<i64, Project> = caller
        .team
        .projects()
        .get()
        .await?
        .into_iter()
        .map(|project| (project.id, project))
        .collect();
    let ids: Vec<i64> = projects.keys().copied().collect();
    let sites = Site::query()
        .filter(Site::project_id.is_in(&ids))
        .order_by(Site::name.asc())
        .get()
        .await?;
    Ok(Catalog { projects, sites })
}

impl Catalog {
    fn project_slug(&self, site: &Site) -> &str {
        self.projects
            .get(&site.project_id)
            .map(|project| project.slug.as_str())
            .unwrap_or_default()
    }

    /// The site the arguments name, or a message saying what to pass.
    fn site(&self, args: &Value) -> Result<&Site, String> {
        let Some(wanted) = text(args, "site") else {
            return Err("Name the site (its slug, domain or name).".into());
        };
        let wanted = wanted.to_lowercase();
        let wanted = wanted
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/');
        let project = text(args, "project").map(str::to_lowercase);
        let matches: Vec<&Site> = self
            .sites
            .iter()
            .filter(|site| {
                project
                    .as_deref()
                    .is_none_or(|slug| self.project_slug(site) == slug)
            })
            .filter(|site| {
                site.slug == wanted
                    || site
                        .domain
                        .as_deref()
                        .is_some_and(|domain| domain.eq_ignore_ascii_case(wanted))
                    || site.name.to_lowercase() == wanted
            })
            .collect();
        match matches.as_slice() {
            [site] => Ok(site),
            [] => Err(format!(
                "No site matches \"{wanted}\". Call list_sites to see the team's sites."
            )),
            _ => Err(format!(
                "Several sites match \"{wanted}\" (in {}). Pass the project too.",
                matches
                    .iter()
                    .map(|site| self.project_slug(site))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

fn site_json(catalog: &Catalog, site: &Site) -> Value {
    json!({
        "slug": site.slug,
        "name": site.name,
        "project": catalog.project_slug(site),
        "domain": site.domain,
        "framework": site.framework,
        "plan": site.plan,
        "repository": site.repository,
        "production_branch": site.production_branch,
    })
}

fn deployment_json(deployment: &Deployment) -> Value {
    json!({
        "id": deployment.id,
        "status": deployment.status,
        "trigger": deployment.trigger,
        "branch": deployment.branch,
        "commit": deployment.commit_sha,
        "message": deployment.commit_message,
        "author": deployment.author,
        "pull_request": deployment.pull_request,
        "preview_url": deployment.preview_url,
        "error": deployment.error,
        "started_at": deployment.started_at,
        "finished_at": deployment.finished_at,
    })
}

/// Each site's newest production deployment, one query per site so a busy
/// site can't crowd the others out.
async fn latest_production(site_ids: &[i64]) -> laravel::Result<HashMap<i64, Deployment>> {
    let mut latest: HashMap<i64, Deployment> = HashMap::new();
    for &site_id in site_ids {
        let newest = Deployment::query()
            .filter(Deployment::site_id.eq(site_id))
            .filter(Deployment::pull_request.is_null())
            .order_by(Deployment::id.desc())
            .first()
            .await?;
        if let Some(deployment) = newest {
            latest.insert(site_id, deployment);
        }
    }
    Ok(latest)
}

async fn open_alert_counts(site_ids: &[i64]) -> laravel::Result<HashMap<i64, usize>> {
    let mut counts = HashMap::new();
    for alert in crate::alerts::listed(Some(site_ids)).await? {
        if alert.resolved_at.is_none()
            && let Some(site_id) = alert.site_id
        {
            *counts.entry(site_id).or_insert(0) += 1;
        }
    }
    Ok(counts)
}

async fn list_projects(caller: &Caller) -> Outcome {
    let catalog = catalog(caller).await?;
    let mut projects: Vec<&Project> = catalog.projects.values().collect();
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    let projects: Vec<Value> = projects
        .iter()
        .map(|project| {
            let sites: Vec<Value> = catalog
                .sites
                .iter()
                .filter(|site| site.project_id == project.id)
                .map(|site| json!({ "slug": site.slug, "name": site.name, "domain": site.domain }))
                .collect();
            json!({
                "slug": project.slug,
                "name": project.name,
                "description": project.description,
                "sites": sites,
            })
        })
        .collect();
    Ok(Ok(
        json!({ "team": caller.team.name, "projects": projects }),
    ))
}

async fn list_sites(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let project = text(args, "project").map(str::to_lowercase);
    if let Some(slug) = &project
        && !catalog
            .projects
            .values()
            .any(|project| &project.slug == slug)
    {
        return Ok(Err(format!(
            "No project has the slug \"{slug}\". Call list_projects to see them."
        )));
    }
    let sites: Vec<&Site> = catalog
        .sites
        .iter()
        .filter(|site| {
            project
                .as_deref()
                .is_none_or(|slug| catalog.project_slug(site) == slug)
        })
        .collect();
    let ids: Vec<i64> = sites.iter().map(|site| site.id).collect();
    let latest = latest_production(&ids).await?;
    let alerts = open_alert_counts(&ids).await?;
    let sites: Vec<Value> = sites
        .iter()
        .map(|site| {
            let mut value = site_json(&catalog, site);
            value["production"] = latest
                .get(&site.id)
                .map(deployment_json)
                .unwrap_or(Value::Null);
            value["open_alerts"] = json!(alerts.get(&site.id).copied().unwrap_or(0));
            value
        })
        .collect();
    Ok(Ok(json!({ "sites": sites })))
}

async fn get_site(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let mut value = site_json(&catalog, site);
    value["production"] = latest_production(&[site.id])
        .await?
        .get(&site.id)
        .map(deployment_json)
        .unwrap_or(Value::Null);

    // Previews still up: the newest per open pull request (closing one
    // stamps all its deployments cancelled).
    let previews = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::pull_request.is_not_null())
        .filter(Deployment::cancelled_at.is_null())
        .order_by(Deployment::id.desc())
        .limit(50)
        .get()
        .await?;
    let mut seen = std::collections::HashSet::new();
    let previews: Vec<Value> = previews
        .iter()
        .filter(|deployment| seen.insert(deployment.pull_request))
        .map(deployment_json)
        .collect();
    value["previews"] = json!(previews);

    let uptime = crate::uptime::summary(site).await?;
    value["uptime"] = serde_json::to_value(&uptime)?;
    let alerts: Vec<Value> = crate::alerts::listed(Some(&[site.id]))
        .await?
        .into_iter()
        .filter(|alert| alert.resolved_at.is_none())
        .map(|alert| json!({ "kind": alert.kind, "title": alert.title, "summary": alert.summary, "opened_at": alert.opened_at }))
        .collect();
    value["open_alerts"] = json!(alerts);
    Ok(Ok(value))
}

async fn list_deployments(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(10)
        .clamp(1, 50);
    let deployments: Vec<Value> = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .order_by(Deployment::id.desc())
        .limit(limit as u64)
        .get()
        .await?
        .iter()
        .map(deployment_json)
        .collect();
    Ok(Ok(json!({ "site": site.slug, "deployments": deployments })))
}

/// The most of a build log one call returns.
const LOG_CHARS: usize = 20_000;

async fn get_deployment_logs(caller: &Caller, args: &Value) -> Outcome {
    let Some(id) = args.get("deployment").and_then(Value::as_i64) else {
        return Ok(Err(
            "Pass the deployment's id, from list_deployments.".into()
        ));
    };
    let catalog = catalog(caller).await?;
    let deployment = Deployment::find(id).await?;
    // Another team's deployment looks the same as a missing one.
    let Some(deployment) = deployment.filter(|deployment| {
        catalog
            .sites
            .iter()
            .any(|site| site.id == deployment.site_id)
    }) else {
        return Ok(Err(format!("The team has no deployment {id}.")));
    };
    let log = deployment.log.clone().unwrap_or_default();
    let total = log.chars().count();
    let log: String = if total > LOG_CHARS {
        log.chars().skip(total - LOG_CHARS).collect()
    } else {
        log
    };
    Ok(Ok(json!({
        "deployment": deployment_json(&deployment),
        "log": log,
        "truncated": total > LOG_CHARS,
    })))
}

async fn get_site_metrics(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let resources = crate::metrics::site(site.id).await?;
    Ok(Ok(json!({
        "site": site.slug,
        "framework": site.framework,
        "plan": site.plan,
        "resources": resources,
        "note": if resources.is_none() { "No container samples in the last 24 hours (static sites have no container)." } else { "CPU is a share of one core; memory is in bytes; points are 5-minute averages." },
    })))
}

async fn get_analytics(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let Some(domain) = site.domain.as_deref() else {
        return Ok(Err(format!(
            "{} has no domain yet, so it has no traffic.",
            site.name
        )));
    };
    let range = match text(args, "range").unwrap_or("24h") {
        "24h" => Range::Day,
        "7d" => Range::Week,
        "30d" => Range::Month,
        other => {
            return Ok(Err(format!(
                "Use 24h, 7d or 30d for the range, not {other}."
            )));
        }
    };
    let summary = crate::traffic::summary(site.id, domain, range).await?;
    Ok(Ok(json!({
        "site": site.slug,
        "domain": domain,
        "traffic": summary,
    })))
}

async fn list_alerts(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let names: HashMap<i64, &Site> = catalog.sites.iter().map(|site| (site.id, site)).collect();
    let ids: Vec<i64> = names.keys().copied().collect();
    let open_only = args
        .get("open_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let listed = crate::alerts::listed(Some(&ids)).await?;
    let keys: Vec<&str> = listed.iter().map(|alert| alert.key.as_str()).collect();
    let muted = crate::alerts::muted_until(&keys).await?;
    let alerts: Vec<Value> = listed
        .iter()
        .filter(|alert| !open_only || alert.resolved_at.is_none())
        .map(|alert| {
            json!({
                "id": alert.id,
                "site": alert.site_id.and_then(|id| names.get(&id)).map(|site| site.slug.clone()),
                "kind": alert.kind,
                "status": if alert.resolved_at.is_none() { "open" } else { "resolved" },
                "title": alert.title,
                "summary": alert.summary,
                "opened_at": alert.opened_at,
                "resolved_at": alert.resolved_at,
                "muted_until": muted.get(&alert.key),
            })
        })
        .collect();
    Ok(Ok(json!({ "alerts": alerts })))
}

async fn list_dns_records(caller: &Caller, args: &Value) -> Outcome {
    let Some(wanted) = text(args, "zone") else {
        return Ok(Err("Name the zone, such as example.com.".into()));
    };
    let zones = Zone::for_team(&caller.team).await?;
    let Some(zone) = zones
        .iter()
        .find(|zone| zone.name.eq_ignore_ascii_case(wanted))
    else {
        let names: Vec<&str> = zones.iter().map(|zone| zone.name.as_str()).collect();
        return Ok(Err(format!(
            "The team has no zone {wanted}. Its zones: {}.",
            if names.is_empty() {
                "none yet".to_string()
            } else {
                names.join(", ")
            }
        )));
    };
    let Some(account) = CloudflareAccount::find(zone.cloudflare_account_id).await? else {
        return Ok(Err(format!(
            "{} isn't connected to an account any more.",
            zone.name
        )));
    };
    let records = match account.client().dns_records(&zone.cloudflare_id).await {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(zone = zone.name, %error, "couldn't read DNS records for MCP");
            return Ok(Err("Cloudflare didn't answer. Try again shortly.".into()));
        }
    };
    Ok(Ok(json!({ "zone": zone.name, "records": records })))
}
