//! The tools MCP clients can call. Each names what it needs (`scope`) and
//! answers with JSON, or with a message the agent can act on when the
//! arguments don't match anything.

use std::collections::HashMap;

use laravel::prelude::*;
use laravel::validation::{Validate, ValidationError};
use serde_json::{Value, json};

use super::{Caller, databases};
use crate::http::handlers::teams::projects::sites::{self, SiteForm};
use crate::http::handlers::teams::projects::{deployments, env_vars, services};
use crate::http::handlers::teams::zones::{RECORD_KINDS, delete_record, record_input};
use crate::models::{
    AuditLog, CloudAccount, Deployment, EnvScope, Framework, Project, ProjectEnvVar, Scope, Site,
    SiteEnvVar, Zone,
};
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
    /// Calling it twice with the same arguments does no more than once.
    pub idempotent: bool,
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
        idempotent: true,
    },
    Tool {
        name: "list_sites",
        title: "List sites",
        description: "Every site of the team (or of one project) with its domain, framework, latest production deploy and open alerts.",
        scope: Scope::Read,
        properties: || json!({ "project": { "type": "string", "description": "Only this project's sites (its slug)." } }),
        required: &[],
        idempotent: true,
    },
    Tool {
        name: "get_site",
        title: "Get a site",
        description: "One site in detail: settings, the live production deploy, running previews, uptime over 24 hours and open alerts.",
        scope: Scope::Read,
        properties: site_args,
        required: &["site"],
        idempotent: true,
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
        idempotent: true,
    },
    Tool {
        name: "get_deployment_logs",
        title: "Get a deployment's build log",
        description: "The build log of one deployment (its last 20,000 characters), how many seconds each step took, and why it failed, if it did.",
        scope: Scope::Read,
        properties: || json!({ "deployment": { "type": "integer", "description": "The deployment's id, from list_deployments." } }),
        required: &["deployment"],
        idempotent: true,
    },
    Tool {
        name: "get_site_metrics",
        title: "Get a site's resource use",
        description: "A Next.js site's container CPU and memory over the last 24 hours against its plan's limits, and its restarts. Static sites have none.",
        scope: Scope::Read,
        properties: site_args,
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "get_analytics",
        title: "Get a site's traffic",
        description: "Visitor traffic from Cloudflare: requests, visits, bytes, cache hits and errors, in totals and over time. Also the Core Web Vitals visitors' browsers reported (75th percentiles, for the site, each day and the busiest pages), when Web Analytics is on, and visitors, page views, top pages and referrers from Umami, when the site is linked to it.",
        scope: Scope::Read,
        properties: || {
            let mut args = site_args();
            args["range"] = json!({ "type": "string", "enum": ["24h", "7d", "30d", "90d", "1y"], "description": "The period (24h if left out)." });
            args
        },
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "get_errors",
        title: "Get a site's errors",
        description: "The open issues Bugsink has for the site, the ones seen last first, and how many errors came in over the last 24 hours.",
        scope: Scope::Read,
        properties: site_args,
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "list_alerts",
        title: "List alerts",
        description: "The team's open alerts (traffic spikes, server errors, strained containers) and those of the last 30 days.",
        scope: Scope::Read,
        properties: || json!({ "open_only": { "type": "boolean", "description": "Only open alerts." } }),
        required: &[],
        idempotent: true,
    },
    Tool {
        name: "list_dns_records",
        title: "List DNS records",
        description: "A zone's DNS records, read live from the provider that keeps them.",
        scope: Scope::Read,
        properties: || json!({ "zone": { "type": "string", "description": "The zone's domain, such as example.com." } }),
        required: &["zone"],
        idempotent: true,
    },
    Tool {
        name: "list_databases",
        title: "List databases and file storage",
        description: "The databases and file storage on the team's server: whose each is, its status, plan, size and backups, and the live sites that need a restart (apply_env_vars) before they can use it. Passwords are never shown.",
        scope: Scope::Read,
        properties: || json!({ "project": { "type": "string", "description": "Only this project's (its slug)." } }),
        required: &[],
        idempotent: true,
    },
    Tool {
        name: "deploy_site",
        title: "Deploy a site",
        description: "Builds and deploys a site's latest production commit again, or the commit of a given deployment (a preview's redeploys as its preview). Returns the new deployment; follow it with list_deployments.",
        scope: Scope::Write,
        properties: || {
            let mut args = site_args();
            args["deployment"] = json!({ "type": "integer", "description": "Redeploy this deployment's commit instead of the latest production one." });
            args
        },
        required: &["site"],
        idempotent: false,
    },
    Tool {
        name: "set_env_var",
        title: "Set an environment variable",
        description: "Sets one of a site's environment variables (replacing the value of one with the same key and scope). It applies from the next deploy.",
        scope: Scope::Write,
        properties: || {
            let mut args = site_args();
            args["key"] = json!({ "type": "string", "description": "Letters, digits and underscores, starting with a letter, like API_URL." });
            args["value"] = json!({ "type": "string" });
            args["environment"] = json!({ "type": "string", "enum": ["all", "production", "preview"], "description": "Which deploys get it (all if left out)." });
            args
        },
        required: &["site", "key", "value"],
        idempotent: true,
    },
    Tool {
        name: "get_runtime_logs",
        title: "Get a site's runtime logs",
        description: "What a Next.js site's container printed in the last 7 days, newest lines last. Search the text, keep only warnings or errors, or look at a pull request's preview. Not for viewers: logs can hold secrets.",
        scope: Scope::Read,
        properties: || {
            let mut args = site_args();
            args["search"] = json!({ "type": "string", "description": "Text the line contains, ignoring case." });
            args["level"] = json!({ "type": "string", "enum": ["warn", "error"], "description": "Only lines this serious or worse." });
            args["minutes"] = json!({ "type": "integer", "minimum": 1, "maximum": 10080, "description": "Only the last this many minutes." });
            args["pull_request"] = json!({ "type": "integer", "description": "This pull request's preview instead of production." });
            args["limit"] = json!({ "type": "integer", "minimum": 1, "maximum": 500, "description": "How many lines (100 if left out)." });
            args
        },
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "list_env_vars",
        title: "List environment variables",
        description: "The keys a site's deploys get, which deploys get them, and whether they come from its project. Values are never shown.",
        scope: Scope::Read,
        properties: site_args,
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "get_audit_log",
        title: "Get the audit log",
        description: "Who changed what in the team, newest first, including DNS changes made outside Supernova. Team admins and owners only.",
        scope: Scope::Read,
        properties: || {
            json!({
                "search": { "type": "string", "description": "Text the entry contains, such as a site's name." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "How many (50 if left out)." },
            })
        },
        required: &[],
        idempotent: true,
    },
    Tool {
        name: "create_site",
        title: "Create a site",
        description: "Adds a site to a project. With a repository and a domain it deploys right away, unless the domain already has DNS records; then the next push to its production branch deploys it.",
        scope: Scope::Write,
        properties: || {
            let mut args = site_settings();
            args["project"] = json!({ "type": "string", "description": "The project's slug, from list_projects." });
            args
        },
        required: &["project", "name"],
        idempotent: false,
    },
    Tool {
        name: "update_site",
        title: "Change a site's settings",
        description: "Changes the settings given and leaves the others. An empty string clears one. A new domain or build setting applies from the next deploy. Taking the domain away takes the site offline, so that needs a token that can do destructive things.",
        scope: Scope::Write,
        properties: || {
            let mut args = site_settings();
            for (key, value) in site_args().as_object().expect("an object") {
                args[key] = value.clone();
            }
            args
        },
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "stop_deployment",
        title: "Stop a deployment",
        description: "Stops a deployment that's queued or building. What's live stays live.",
        scope: Scope::Write,
        properties: || json!({ "deployment": { "type": "integer", "description": "The deployment's id, from list_deployments." } }),
        required: &["deployment"],
        idempotent: true,
    },
    Tool {
        name: "apply_env_vars",
        title: "Restart a site with its variables",
        description: "Restarts a live Next.js site with its current environment variables, without a build. Variables the build reads, such as NEXT_PUBLIC_ ones, need deploy_site instead.",
        scope: Scope::Write,
        properties: site_args,
        required: &["site"],
        idempotent: false,
    },
    Tool {
        name: "remove_env_var",
        title: "Remove an environment variable",
        description: "Removes one of a site's own environment variables. The value can't be brought back. It applies from the next deploy.",
        scope: Scope::WriteDestructive,
        properties: || {
            let mut args = site_args();
            args["key"] = json!({ "type": "string" });
            args["environment"] = json!({ "type": "string", "enum": ["all", "production", "preview"], "description": "The scope it was set for (all if left out)." });
            args
        },
        required: &["site", "key"],
        idempotent: true,
    },
    Tool {
        name: "create_dns_record",
        title: "Add a DNS record",
        description: "Adds an A, AAAA, CNAME, TXT, MX or NS record to one of the team's zones. Team admins and owners only.",
        scope: Scope::Write,
        properties: record_args,
        required: &["zone", "type", "name", "content"],
        idempotent: false,
    },
    Tool {
        name: "update_dns_record",
        title: "Change a DNS record",
        description: "Replaces a DNS record (its id from list_dns_records) with the given fields. Team admins and owners only.",
        scope: Scope::Write,
        properties: || {
            let mut args = record_args();
            args["record"] = json!({ "type": "string", "description": "The record's id, from list_dns_records." });
            args
        },
        required: &["zone", "record", "type", "name", "content"],
        idempotent: true,
    },
    Tool {
        name: "purge_cache",
        title: "Purge a site's cache",
        description: "Clears Cloudflare's cache for the site's domain, so visitors get fresh pages.",
        scope: Scope::Write,
        properties: site_args,
        required: &["site"],
        idempotent: true,
    },
    Tool {
        name: "silence_alert",
        title: "Mute an alert",
        description: "Mutes an alert (its id from list_alerts) for some hours: no email, Discord, Slack or webhook messages, including if it fires again in that time. 0 hours unmutes. Team admins and owners only.",
        scope: Scope::Write,
        properties: || {
            json!({
                "alert": { "type": "integer", "description": "The alert's id, from list_alerts." },
                "hours": { "type": "integer", "minimum": 0, "maximum": 168, "description": "How long, up to a week (168). 0 unmutes." },
            })
        },
        required: &["alert", "hours"],
        idempotent: true,
    },
    Tool {
        name: "create_database",
        title: "Add a database or file storage",
        description: "Adds a Postgres database or S3 file storage on the team's server, for one Next.js site or, without a site, for all of a project's to share. It starts in the background; follow it with list_databases. Sites get DATABASE_URL or the S3_ variables by themselves at their next deploy or apply_env_vars, and previews get data of their own. Team admins and owners only.",
        scope: Scope::Write,
        properties: || {
            let mut args = plan_args();
            args["kind"] = json!({ "type": "string", "enum": ["postgres", "files"], "description": "postgres for a database, files for S3 file storage." });
            args["site"] = json!({ "type": "string", "description": "The Next.js site it's for (slug, domain or name). Leave it out to share it in the project." });
            args["project"] = json!({ "type": "string", "description": "The project's slug, from list_projects. Required without a site." });
            args
        },
        required: &["kind"],
        idempotent: false,
    },
    Tool {
        name: "change_database_plan",
        title: "Change a database's plan",
        description: "Moves a database or file storage to another plan, which restarts it for a moment. With the plan it already has, it tries a failed start again. Team admins and owners only.",
        scope: Scope::Write,
        properties: || {
            let mut args = plan_args();
            args["database"] = database_arg();
            args
        },
        required: &["database", "plan"],
        idempotent: true,
    },
    Tool {
        name: "back_up_database",
        title: "Back up a database",
        description: "Backs a database or file storage up now, besides its nightly backup. The oldest backups make room. Follow it with list_databases.",
        scope: Scope::Write,
        properties: || json!({ "database": database_arg() }),
        required: &["database"],
        idempotent: false,
    },
    Tool {
        name: "restore_database",
        title: "Restore a database",
        description: "Replaces what's in a database or file storage with one of its backups (an id from list_databases). What's there now is backed up first. Team admins and owners only.",
        scope: Scope::WriteDestructive,
        properties: || {
            json!({
                "database": database_arg(),
                "backup": { "type": "integer", "description": "The backup's id, from list_databases." },
            })
        },
        required: &["database", "backup"],
        idempotent: false,
    },
    Tool {
        name: "delete_database",
        title: "Delete a database",
        description: "Deletes a database or file storage with all its data and backups. It can't be undone. Team admins and owners only.",
        scope: Scope::WriteDestructive,
        properties: || {
            json!({
                "database": database_arg(),
                "name": { "type": "string", "description": "To confirm: the name of the site it belongs to, or of the project if it's shared." },
            })
        },
        required: &["database", "name"],
        idempotent: true,
    },
    Tool {
        name: "rollback_site",
        title: "Roll a site back",
        description: "Sends a site's traffic back to one of its last 5 releases before the current one (a deployment id from list_deployments). Nothing is rebuilt. Visitors see the older version straight away.",
        scope: Scope::WriteDestructive,
        properties: || {
            let mut args = site_args();
            args["deployment"] = json!({ "type": "integer", "description": "The earlier production deployment to go back to." });
            args
        },
        required: &["site", "deployment"],
        idempotent: false,
    },
    Tool {
        name: "delete_dns_record",
        title: "Delete a DNS record",
        description: "Deletes a DNS record (its id from list_dns_records). It can't be undone; recreate it with create_dns_record. Team admins and owners only.",
        scope: Scope::WriteDestructive,
        properties: || {
            json!({
                "zone": { "type": "string", "description": "The zone's domain, such as example.com." },
                "record": { "type": "string", "description": "The record's id, from list_dns_records." },
            })
        },
        required: &["zone", "record"],
        idempotent: false,
    },
    Tool {
        name: "set_under_attack_mode",
        title: "Switch Under Attack mode",
        description: "Turns Cloudflare's Under Attack mode on or off for a zone. On, every visitor gets a browser check first (and uptime checks pause); off restores the zone's previous security level. Team admins and owners only.",
        scope: Scope::WriteDestructive,
        properties: || {
            json!({
                "zone": { "type": "string", "description": "The zone's domain, such as example.com." },
                "on": { "type": "boolean" },
            })
        },
        required: &["zone", "on"],
        idempotent: true,
    },
];

fn site_settings() -> Value {
    json!({
        "name": { "type": "string" },
        "framework": { "type": "string", "enum": ["nextjs", "astro", "static"], "description": "Needed unless hosted_elsewhere is true." },
        "hosted_elsewhere": { "type": "boolean", "description": "True when another host serves the site, so Supernova only watches it: uptime, certificate, traffic and Web Vitals, without deploys. Needs a domain. Set it to false, with a framework and repository, to move the site to Supernova." },
        "repository": { "type": "string", "description": "A GitHub repository as owner/name." },
        "production_branch": { "type": "string", "description": "main if left out." },
        "domain": { "type": "string", "description": "In one of the team's zones, such as www.example.com." },
        "root_directory": { "type": "string", "description": "The folder to build, for monorepos." },
        "build_command": { "type": "string" },
        "output_directory": { "type": "string", "description": "Where the build writes the site, such as dist." },
        "watch_paths": { "type": "string", "description": "Folders or patterns, one per line. Pushes that change none of them don't deploy the site." },
    })
}

fn plan_args() -> Value {
    json!({
        "plan": { "type": "string", "enum": ["small", "medium", "large"], "description": "Its memory: 256 MB, 512 MB or 1 GB. New ones are small if left out." },
    })
}

fn database_arg() -> Value {
    json!({ "type": "integer", "description": "The database's or file storage's id, from list_databases." })
}

fn record_args() -> Value {
    json!({
        "zone": { "type": "string", "description": "The zone's domain, such as example.com." },
        "type": { "type": "string", "enum": RECORD_KINDS },
        "name": { "type": "string", "description": "@ for the zone itself, a subdomain such as www, or the full name." },
        "content": { "type": "string", "description": "An address, a host name or text, by type." },
        "ttl": { "type": "integer", "minimum": 1, "maximum": 86400, "description": "Seconds; 1 (the default) is automatic." },
        "proxied": { "type": "boolean", "description": "Through Cloudflare's proxy (A, AAAA and CNAME only). Defaults to false." },
        "priority": { "type": "integer", "minimum": 0, "maximum": 65535, "description": "MX records only, and required for them." },
        "comment": { "type": "string" },
    })
}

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
                    "destructiveHint": tool.scope == Scope::WriteDestructive,
                    "idempotentHint": tool.idempotent,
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
        "get_errors" => get_errors(caller, &args).await,
        "list_alerts" => list_alerts(caller, &args).await,
        "list_dns_records" => list_dns_records(caller, &args).await,
        "list_databases" => databases::list(caller, &args).await,
        "create_database" => databases::create(caller, &args).await,
        "change_database_plan" => databases::change_plan(caller, &args).await,
        "back_up_database" => databases::back_up(caller, &args).await,
        "restore_database" => databases::restore(caller, &args).await,
        "delete_database" => databases::delete(caller, &args).await,
        "deploy_site" => deploy_site(caller, &args).await,
        "set_env_var" => set_env_var(caller, &args).await,
        "get_runtime_logs" => get_runtime_logs(caller, &args).await,
        "list_env_vars" => list_env_vars(caller, &args).await,
        "get_audit_log" => get_audit_log(caller, &args).await,
        "create_site" => create_site(caller, &args).await,
        "update_site" => update_site(caller, &args).await,
        "stop_deployment" => stop_deployment(caller, &args).await,
        "apply_env_vars" => apply_env_vars(caller, &args).await,
        "remove_env_var" => remove_env_var(caller, &args).await,
        "create_dns_record" => write_dns_record(caller, &args, false).await,
        "update_dns_record" => write_dns_record(caller, &args, true).await,
        "purge_cache" => purge_cache(caller, &args).await,
        "silence_alert" => silence_alert(caller, &args).await,
        "rollback_site" => rollback_site(caller, &args).await,
        "delete_dns_record" => delete_dns_record(caller, &args).await,
        "set_under_attack_mode" => set_under_attack_mode(caller, &args).await,
        _ => Ok(Err(format!("There's no tool named {name}."))),
    }
}

pub(super) fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The team's projects and sites, keyed by id.
pub(super) struct Catalog {
    pub projects: HashMap<i64, Project>,
    pub sites: Vec<Site>,
}

pub(super) async fn catalog(caller: &Caller) -> laravel::Result<Catalog> {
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
    /// The project with the slug, or a message saying where to find it.
    pub fn project(&self, slug: &str) -> Result<&Project, String> {
        self.projects
            .values()
            .find(|project| project.slug.eq_ignore_ascii_case(slug))
            .ok_or_else(|| {
                format!("No project has the slug \"{slug}\". Call list_projects to see them.")
            })
    }

    pub fn project_slug(&self, site: &Site) -> &str {
        self.projects
            .get(&site.project_id)
            .map(|project| project.slug.as_str())
            .unwrap_or_default()
    }

    /// The site the arguments name, or a message saying what to pass.
    pub fn site(&self, args: &Value) -> Result<&Site, String> {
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
        "hosted_elsewhere": site.hosted_elsewhere,
        // Supernova doesn't know what another host runs.
        "framework": (!site.hosted_elsewhere).then_some(site.framework),
        "plan": (!site.hosted_elsewhere).then_some(site.plan),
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
            .filter(laravel::db::any([
                Deployment::error.is_null(),
                !Deployment::error.starts_with(crate::stopping::SKIPPED),
            ]))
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
    let steps: Vec<Value> = crate::deploy_steps::of(&deployment)
        .await?
        .into_iter()
        .map(|step| json!({ "step": step.label, "start": step.start, "seconds": step.seconds }))
        .collect();
    Ok(Ok(json!({
        "deployment": deployment_json(&deployment),
        "steps": steps,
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
        "90d" => Range::Quarter,
        "1y" => Range::Year,
        other => {
            return Ok(Err(format!(
                "Use 24h, 7d, 30d, 90d or 1y for the range, not {other}."
            )));
        }
    };
    let (summary, vitals, visitors) = futures_util::try_join!(
        crate::traffic::summary(site.id, domain, range),
        crate::vitals::summary(site, range),
        services::visitors(site, range, false),
    )?;
    Ok(Ok(json!({
        "site": site.slug,
        "domain": domain,
        "traffic": summary,
        "web_vitals": vitals,
        "umami": visitors,
    })))
}

async fn get_errors(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(
            "Viewers can't read errors, which can hold what a visitor typed.".into(),
        ));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let Some(panel) = services::errors(site, false).await? else {
        return Ok(Err("Bugsink isn't connected to this Supernova.".into()));
    };
    Ok(Ok(json!({ "site": site.slug, "bugsink": panel })))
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
    let Some(account) = CloudAccount::find(zone.account_id).await? else {
        return Ok(Err(format!(
            "{} isn't connected to an account any more.",
            zone.name
        )));
    };
    let records = match account.dns().records(&zone.external_id).await {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(zone = zone.name, %error, "couldn't read DNS records for MCP");
            return Ok(Err("Cloudflare didn't answer. Try again shortly.".into()));
        }
    };
    Ok(Ok(json!({ "zone": zone.name, "records": records })))
}

pub(super) const NEEDS_MEMBER: &str =
    "Viewers can't change sites; this token's owner is a viewer on the team.";
pub(super) const NEEDS_ADMIN: &str = "Only team admins and owners can do that.";

async fn deploy_site(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let source = match args.get("deployment").and_then(Value::as_i64) {
        Some(id) => Deployment::find(id)
            .await?
            .filter(|deployment| deployment.site_id == site.id),
        None => latest_production(&[site.id]).await?.remove(&site.id),
    };
    let Some(source) = source else {
        if site.hosted_elsewhere {
            return Ok(Err(format!(
                "{} is hosted elsewhere, so Supernova can't deploy it.",
                site.name
            )));
        }
        return Ok(Err(format!(
            "{} has nothing to deploy again yet: push to its production branch first.",
            site.name
        )));
    };
    let again = match deployments::redeploy_commit(&caller.user, site, &source, false).await? {
        Ok(again) => again,
        Err(message) => return Ok(Err(message)),
    };
    caller
        .audit(
            "deployment.redeployed",
            format!(
                "Redeployed {} at {} through MCP",
                site.name,
                again.commit_sha.chars().take(7).collect::<String>()
            ),
        )
        .await?;
    Ok(Ok(json!({ "deployment": deployment_json(&again) })))
}

async fn set_env_var(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let Some(key) = text(args, "key") else {
        return Ok(Err("Pass the variable's key.".into()));
    };
    if !crate::dotenv::valid_key(key) {
        return Ok(Err(
            "Use letters, digits and underscores, starting with a letter, like API_URL.".into(),
        ));
    }
    if env_vars::RESERVED.contains(&key) {
        return Ok(Err(format!("Supernova sets {key} itself.")));
    }
    let Some(value) = args.get("value").and_then(Value::as_str) else {
        return Ok(Err("Pass the value as a string.".into()));
    };
    if value.len() > 32_768 {
        return Ok(Err("Values can be up to 32 KB.".into()));
    }
    let environment = match env_scope(args) {
        Ok(environment) => environment,
        Err(message) => return Ok(Err(message)),
    };
    let action = env_vars::Owner::Site(site)
        .save(key, value.to_string(), environment)
        .await?;
    // The value never goes in the audit log or the answer.
    caller
        .audit(
            "site.env_var_saved",
            format!(
                "{} {key}{} on {} through MCP",
                if action == "added" {
                    "Added"
                } else {
                    "Updated"
                },
                env_vars::scope_note(environment),
                site.name
            ),
        )
        .await?;
    Ok(Ok(json!({
        "site": site.slug,
        "key": key,
        "environment": environment,
        "result": action,
        "note": "It applies from the next deploy.",
    })))
}

fn env_scope(args: &Value) -> Result<EnvScope, String> {
    match text(args, "environment").unwrap_or("all") {
        "all" => Ok(EnvScope::All),
        "production" => Ok(EnvScope::Production),
        "preview" => Ok(EnvScope::Preview),
        other => Err(format!("Use all, production or preview, not {other}.")),
    }
}

async fn list_env_vars(caller: &Caller, args: &Value) -> Outcome {
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let own = SiteEnvVar::all_for(site.id).await?;
    let shared = ProjectEnvVar::all_for(site.project_id).await?;
    let vars: Vec<Value> = own
        .iter()
        .map(|var| json!({ "key": var.key, "environment": var.environment, "from": "site" }))
        .chain(shared.iter().map(
            |var| json!({ "key": var.key, "environment": var.environment, "from": "project" }),
        ))
        .collect();
    Ok(Ok(json!({
        "site": site.slug,
        "variables": vars,
        "note": "The site's own variable wins over its project's with the same key.",
    })))
}

async fn remove_env_var(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let environment = match env_scope(args) {
        Ok(environment) => environment,
        Err(message) => return Ok(Err(message)),
    };
    let key = text(args, "key").unwrap_or_default();
    if !env_vars::Owner::Site(site).remove(key, environment).await? {
        return Ok(Err(format!(
            "{} has no variable {key} of its own for that scope. Call list_env_vars.",
            site.name
        )));
    }
    let scope = env_vars::scope_note(environment);
    caller
        .audit(
            "site.env_var_removed",
            format!("Removed {key}{scope} from {} through MCP", site.name),
        )
        .await?;
    Ok(Ok(
        json!({ "site": site.slug, "removed": key, "note": "It applies from the next deploy." }),
    ))
}

async fn apply_env_vars(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let restart = match deployments::restart(&caller.user, site).await? {
        Ok(restart) => restart,
        Err(message) => return Ok(Err(message)),
    };
    caller
        .audit(
            "site.env_applied",
            format!(
                "Restarted {} with its current variables through MCP",
                site.name
            ),
        )
        .await?;
    Ok(Ok(json!({ "deployment": deployment_json(&restart) })))
}

async fn get_runtime_logs(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(
            "Viewers can't read logs, which can hold secrets a site prints.".into(),
        ));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let number = |key: &str| args.get(key).and_then(Value::as_i64);
    let limit = number("limit").unwrap_or(100).clamp(1, 500) as u64;
    let from = number("minutes").map(|minutes| {
        laravel::now()
            .minus(minutes.clamp(1, 7 * 24 * 60).minutes())
            .timestamp()
    });
    let lines = crate::logs::search(
        site.id,
        &crate::logs::Search {
            text: text(args, "search").map(|text| text.chars().take(200).collect()),
            pull_request: number("pull_request").and_then(|number| i32::try_from(number).ok()),
            level: text(args, "level").map(str::to_string),
            from,
            limit,
            ..Default::default()
        },
    )
    .await?;
    let lines: Vec<Value> = lines
        .iter()
        .map(|line| json!({ "at": line.logged_at, "level": line.level, "line": line.line }))
        .collect();
    Ok(Ok(json!({
        "site": site.slug,
        "lines": lines,
        "note": if site.framework == Framework::Nextjs {
            "Newest lines last. Logs are kept for 7 days."
        } else {
            "Static sites have no server, so they print nothing."
        },
    })))
}

async fn get_audit_log(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(50)
        .clamp(1, 200);
    let mut entries = AuditLog::query().filter(AuditLog::team_id.eq(caller.team.id));
    if let Some(wanted) = text(args, "search") {
        entries = entries.filter(AuditLog::description.contains(wanted));
    }
    let entries: Vec<Value> = entries
        .with(AuditLog::user)
        .order_by(AuditLog::id.desc())
        .limit(limit as u64)
        .get()
        .await?
        .iter()
        .map(|entry| {
            json!({
                "at": entry.created_at,
                "who": entry.user.as_ref().map(|user| user.name.clone()),
                "action": entry.action,
                "what": entry.description,
            })
        })
        .collect();
    Ok(Ok(json!({ "entries": entries })))
}

async fn stop_deployment(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let id = args.get("deployment").and_then(Value::as_i64).unwrap_or(0);
    let catalog = catalog(caller).await?;
    let deployment = Deployment::find(id).await?;
    let site = deployment.as_ref().and_then(|deployment| {
        catalog
            .sites
            .iter()
            .find(|site| site.id == deployment.site_id)
    });
    let Some(site) = site else {
        return Ok(Err(format!("The team has no deployment {id}.")));
    };
    let why = format!("Stopped by {} through MCP.", caller.user.name);
    if !crate::stopping::stop(id, &why).await? {
        return Ok(Err(
            "It isn't queued or building any more, so there's nothing to stop.".into(),
        ));
    }
    caller
        .audit(
            "deployment.stopped",
            format!("Stopped deployment {id} of {} through MCP", site.name),
        )
        .await?;
    Ok(Ok(json!({ "deployment": id, "result": "stopped" })))
}

/// The settings form with the arguments' changes on top of `site`'s (or a new
/// site's) settings, checked as the dashboard checks it.
async fn site_form(site: Option<&Site>, args: &Value) -> laravel::Result<Result<SiteForm, String>> {
    // The framework turns empty strings into null, so both clear a setting.
    let given = |key: &str, now: Option<&String>| match args.get(key) {
        Some(value) => value
            .as_str()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        None => now.cloned(),
    };
    let hosted_elsewhere = args
        .get("hosted_elsewhere")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| site.is_some_and(|site| site.hosted_elsewhere));
    let moving_here = !hosted_elsewhere && site.is_some_and(|site| site.hosted_elsewhere);
    let framework = match (text(args, "framework"), site) {
        (Some("nextjs"), _) => Framework::Nextjs,
        (Some("astro"), _) => Framework::Astro,
        (Some("static"), _) => Framework::Static,
        (None, _) if hosted_elsewhere => Framework::Static,
        (None, Some(site)) if !moving_here => site.framework,
        _ => return Ok(Err("Use nextjs, astro or static for the framework.".into())),
    };
    let form = SiteForm {
        name: given("name", site.map(|site| &site.name)).unwrap_or_default(),
        framework,
        hosted_elsewhere,
        repository: given("repository", site.and_then(|s| s.repository.as_ref())),
        production_branch: given("production_branch", site.map(|s| &s.production_branch))
            .unwrap_or_else(|| "main".into()),
        domain: given("domain", site.and_then(|s| s.domain.as_ref()))
            .map(|domain| domain.to_lowercase()),
        root_directory: given(
            "root_directory",
            site.and_then(|s| s.root_directory.as_ref()),
        ),
        build_command: given("build_command", site.and_then(|s| s.build_command.as_ref())),
        output_directory: given(
            "output_directory",
            site.and_then(|s| s.output_directory.as_ref()),
        ),
        watch_paths: given("watch_paths", site.and_then(|s| s.watch_paths.as_ref())),
    };
    Ok(match form.validate().await {
        Ok(()) => Ok(form),
        Err(ValidationError::Invalid(errors)) => Err(errors
            .errors()
            .iter()
            .flat_map(|(field, messages)| {
                messages
                    .iter()
                    .map(move |message| format!("{field}: {message}"))
            })
            .collect::<Vec<_>>()
            .join(" ")),
        Err(ValidationError::Failed(error)) => return Err(error),
    })
}

async fn create_site(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let mut catalog = catalog(caller).await?;
    let slug = text(args, "project").unwrap_or_default().to_lowercase();
    let project = match catalog.project(&slug) {
        Ok(project) => project.clone(),
        Err(message) => return Ok(Err(message)),
    };
    let form = match site_form(None, args).await? {
        Ok(form) => form,
        Err(message) => return Ok(Err(message)),
    };
    let site = sites::add(&caller.team, &project, form).await?;
    caller
        .audit(
            "site.created",
            format!(
                "Created the site {} in {} through MCP",
                site.name, project.name
            ),
        )
        .await?;
    catalog.sites.push(site.clone());
    let first = crate::first_deploy::start(site.id).await;
    Ok(Ok(json!({
        "site": site_json(&catalog, &site),
        "deployment_id": first.deployment_id(),
        "note": first.note(),
    })))
}

async fn update_site(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let mut site = match catalog.site(args) {
        Ok(site) => site.clone(),
        Err(message) => return Ok(Err(message)),
    };
    let form = match site_form(Some(&site), args).await? {
        Ok(form) => form,
        Err(message) => return Ok(Err(message)),
    };
    if site.domain.is_some()
        && form.domain.is_none()
        && !caller.token.allows(Scope::WriteDestructive)
    {
        return Ok(Err(
            "Taking the domain away takes the site offline, which this token may not do.".into(),
        ));
    }
    if let Some(why) = sites::refusal(&site, &form).await? {
        return Ok(Err(why));
    }
    let note = sites::change(&caller.team, &mut site, form).await?;
    caller
        .audit(
            "site.updated",
            format!("Updated the site {} through MCP", site.name),
        )
        .await?;
    let first = crate::first_deploy::start(site.id).await;
    let note = match first.note() {
        Some(first) => format!("{note} {first}"),
        None => note,
    };
    Ok(Ok(json!({
        "site": site_json(&catalog, &site),
        "deployment_id": first.deployment_id(),
        "note": note,
    })))
}

/// The team's zone the arguments name, with its account.
async fn team_zone(
    caller: &Caller,
    args: &Value,
) -> laravel::Result<Result<(Zone, CloudAccount), String>> {
    let Some(wanted) = text(args, "zone") else {
        return Ok(Err("Name the zone, such as example.com.".into()));
    };
    let zones = Zone::for_team(&caller.team).await?;
    let Some(zone) = zones
        .into_iter()
        .find(|zone| zone.name.eq_ignore_ascii_case(wanted))
    else {
        return Ok(Err(format!(
            "The team has no zone {wanted}. Call list_sites or ask an admin which zones are connected."
        )));
    };
    let Some(account) = CloudAccount::find(zone.account_id).await? else {
        return Ok(Err(format!(
            "{} isn't connected to an account any more.",
            zone.name
        )));
    };
    Ok(Ok((zone, account)))
}

/// Record names the dashboard accepts: `@`, `*`, or host-name characters.
fn valid_record_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '*' | '@'))
        && (name == "@" || !name.contains('@'))
        && !name.starts_with('.')
        && !name.ends_with('.')
}

async fn write_dns_record(caller: &Caller, args: &Value, replace: bool) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let (zone, account) = match team_zone(caller, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    let kind = text(args, "type").unwrap_or_default().to_uppercase();
    if !RECORD_KINDS.contains(&kind.as_str()) {
        return Ok(Err(format!("Use one of {}.", RECORD_KINDS.join(", "))));
    }
    let name = text(args, "name").unwrap_or_default().to_lowercase();
    if !valid_record_name(&name) {
        return Ok(Err("Use @, a subdomain such as www, or a full name.".into()));
    }
    let Some(content) = text(args, "content").filter(|content| content.len() <= 4096) else {
        return Ok(Err(
            "Pass the record's content (up to 4,096 characters).".into()
        ));
    };
    let ttl = args.get("ttl").and_then(Value::as_u64).unwrap_or(1);
    if !(1..=86_400).contains(&ttl) {
        return Ok(Err("Use a TTL from 1 (automatic) to 86400 seconds.".into()));
    }
    let priority = args.get("priority").and_then(Value::as_u64);
    if priority.is_some_and(|priority| priority > 65_535) {
        return Ok(Err("Priorities go up to 65535.".into()));
    }
    if kind == "MX" && priority.is_none() {
        return Ok(Err("MX records need a priority.".into()));
    }
    let comment = text(args, "comment").map(|comment| comment.chars().take(100).collect());
    let input = record_input(
        &zone,
        kind,
        &name,
        content,
        ttl as u32,
        args.get("proxied")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        priority.map(|priority| priority as u32),
        comment,
    );

    let dns = account.dns();
    let result = if replace {
        let Some(id) = text(args, "record") else {
            return Ok(Err("Pass the record's id, from list_dns_records.".into()));
        };
        dns.update(&zone.external_id, id, &input).await
    } else {
        dns.create(&zone.external_id, &input).await
    };
    let record = match result {
        Ok(record) => record,
        // Cloudflare's own explanation, such as a record that already exists.
        Err(error) => return Ok(Err(error.to_string())),
    };
    crate::dns_drift::refresh(&zone, &account, &[&record.id]).await;
    caller
        .audit(
            if replace {
                "dns.updated"
            } else {
                "dns.created"
            },
            format!(
                "{} the {} record {} → {} through MCP",
                if replace { "Changed" } else { "Added" },
                record.kind,
                record.name,
                record.content
            ),
        )
        .await?;
    Ok(Ok(json!({ "zone": zone.name, "record": record })))
}

async fn purge_cache(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let target = match crate::workflows::deploy_site::Target::of(site).await {
        Ok(target) => target,
        Err(error) => return Ok(Err(error.to_string())),
    };
    let edge = target.account.edge();
    if !edge.caches() {
        return Ok(Err(format!(
            "{} is served straight from this server, which keeps no cache to purge.",
            target.hostname
        )));
    }
    if let Err(error) = edge.purge(&target.zone.external_id, &target.hostname).await {
        return Ok(Err(format!(
            "Cloudflare didn't purge {}: {error}. The token may need Cache Purge permission.",
            target.hostname
        )));
    }
    caller
        .audit(
            "site.cache_purged",
            format!("Purged the cache of {} through MCP", target.hostname),
        )
        .await?;
    Ok(Ok(json!({ "site": site.slug, "purged": target.hostname })))
}

async fn silence_alert(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let Some(id) = args.get("alert").and_then(Value::as_i64) else {
        return Ok(Err("Pass the alert's id, from list_alerts.".into()));
    };
    let Some(hours) = args
        .get("hours")
        .and_then(Value::as_i64)
        .filter(|hours| (0..=168).contains(hours))
    else {
        return Ok(Err("Pass hours from 0 (unmute) to 168 (a week).".into()));
    };
    let catalog = catalog(caller).await?;
    // Only the team's own sites' alerts; the droplet's are for Supernova's admins.
    let alert = crate::http::handlers::alert_settings::find_alert(id).await;
    let Some(alert) = alert.ok().filter(|alert| {
        alert
            .site_id
            .is_some_and(|site_id| catalog.sites.iter().any(|site| site.id == site_id))
    }) else {
        return Ok(Err(format!("The team has no alert {id}.")));
    };
    let until = crate::http::handlers::alert_settings::mute_end(hours);
    crate::alerts::mute(&alert.key, until, caller.user.id).await?;
    let said = match hours {
        0 => format!("Unmuted {}", alert.title),
        _ => format!(
            "Muted {} {}",
            alert.title,
            crate::http::handlers::alert_settings::mute_label(hours)
        ),
    };
    caller
        .audit("alerts.muted", format!("{said} through MCP"))
        .await?;
    Ok(Ok(json!({ "alert": id, "muted_until": until })))
}

async fn rollback_site(caller: &Caller, args: &Value) -> Outcome {
    if !caller.edits_content() {
        return Ok(Err(NEEDS_MEMBER.into()));
    }
    let catalog = catalog(caller).await?;
    let site = match catalog.site(args) {
        Ok(site) => site,
        Err(message) => return Ok(Err(message)),
    };
    let Some(id) = args.get("deployment").and_then(Value::as_i64) else {
        return Ok(Err(
            "Pass the deployment to go back to, from list_deployments.".into(),
        ));
    };
    let Some(target) = Deployment::find(id)
        .await?
        .filter(|deployment| deployment.site_id == site.id)
    else {
        return Ok(Err(format!("{} has no deployment {id}.", site.name)));
    };
    let rollback = match deployments::roll_back(&caller.user, site, &target).await? {
        Ok(deployments::RolledBack::Started(rollback)) => (rollback, "started"),
        Ok(deployments::RolledBack::Done(rollback)) => (rollback, "done"),
        Err(message) => return Ok(Err(message)),
    };
    caller
        .audit(
            "deployment.rolled_back",
            format!(
                "Rolled {} back to {} through MCP",
                site.name,
                target.commit_sha.chars().take(7).collect::<String>()
            ),
        )
        .await?;
    Ok(Ok(
        json!({ "rollback": rollback.1, "deployment": deployment_json(&rollback.0) }),
    ))
}

async fn delete_dns_record(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let (zone, account) = match team_zone(caller, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    let Some(id) = text(args, "record") else {
        return Ok(Err("Pass the record's id, from list_dns_records.".into()));
    };
    let record = match delete_record(&zone, &account, id).await {
        Ok(record) => record,
        Err(message) => return Ok(Err(format!("Couldn't delete the record. {message}"))),
    };
    caller
        .audit(
            "dns.deleted",
            format!(
                "Deleted the {} record {} → {} through MCP",
                record.kind, record.name, record.content
            ),
        )
        .await?;
    Ok(Ok(json!({ "zone": zone.name, "deleted": record })))
}

async fn set_under_attack_mode(caller: &Caller, args: &Value) -> Outcome {
    if !caller.manages_team() {
        return Ok(Err(NEEDS_ADMIN.into()));
    }
    let (mut zone, account) = match team_zone(caller, args).await? {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    let Some(on) = args.get("on").and_then(Value::as_bool) else {
        return Ok(Err("Pass on: true or false.".into()));
    };
    if let Err(error) = account.edge().set_under_attack(&mut zone, on).await {
        return Ok(Err(format!("Couldn't change Under Attack mode. {error}")));
    }
    let state = if on { "on" } else { "off" };
    caller
        .audit(
            "edge.under_attack",
            format!(
                "Turned Under Attack mode {state} for {} through MCP",
                zone.name
            ),
        )
        .await?;
    Ok(Ok(json!({ "zone": zone.name, "under_attack": on })))
}
