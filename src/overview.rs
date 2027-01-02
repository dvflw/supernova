//! Every site of a team at a glance: whether it's up, what was deployed last
//! and what's wrong. The home page, the project pages and the command menu
//! read it, so it's one query over our own tables: no page waits for
//! Cloudflare.

use laravel::db::{self, FromRow};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{DeploymentStatus, Framework};

/// A check older than this says nothing about now.
const FRESH_MINUTES: i64 = 10;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct SiteRow {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub slug: String,
    pub framework: Framework,
    pub hosted_elsewhere: bool,
    pub repository: Option<String>,
    pub domain: Option<String>,
    /// Whether the last uptime check passed; `None` without a recent one.
    pub up: Option<bool>,
    /// Share of the last day's checks that passed, as a percentage.
    pub uptime: Option<f64>,
    pub response_ms: Option<i64>,
    pub open_alerts: i64,
    pub deployment_id: Option<i64>,
    pub deployment_status: Option<DeploymentStatus>,
    /// The first line of its commit message.
    pub deployment_message: Option<String>,
    pub deployed_at: Option<Timestamp>,
}

/// The team's sites, or one project's, by name. Each comes with its newest
/// production deployment, not counting commits that changed nothing it watches.
pub async fn sites(team_id: i64, project_id: Option<i64>) -> laravel::Result<Vec<SiteRow>> {
    let fresh = laravel::now().minus(FRESH_MINUTES.minutes()).timestamp();
    let day_ago = laravel::now().minus(24.hours()).timestamp();
    let skipped = format!("{}%", crate::stopping::SKIPPED);
    db::query!(
        "select s.id, s.project_id, s.name, s.slug, s.framework, s.hosted_elsewhere,
                s.repository, s.domain,
                latest.up, day.uptime, day.response_ms, coalesce(a.open_alerts, 0) as open_alerts,
                d.id as deployment_id, d.status as deployment_status,
                d.message as deployment_message, d.created_at as deployed_at
           from sites s
           join projects p on p.id = s.project_id
           left join lateral (
                select id, status, split_part(commit_message, chr(10), 1) as message, created_at
                  from deployments
                 where site_id = s.id and pull_request is null
                   and (error is null or error not like {skipped})
                 order by id desc limit 1) d on true
           left join lateral (
                select up from uptime_checks
                 where site_id = s.id and kind = 'edge' and host = lower(s.domain)
                   and checked_at >= {fresh}
                 order by checked_at desc limit 1) latest on true
           left join lateral (
                select trunc(count(*) filter (where up) * 100.0 / nullif(count(*), 0), 1)::float8
                           as uptime,
                       avg(response_ms)::bigint as response_ms
                  from uptime_checks
                 where site_id = s.id and kind = 'edge' and host = lower(s.domain)
                   and checked_at >= {day_ago}) day on true
           left join (
                select site_id, count(*) as open_alerts from alerts
                 where resolved_at is null group by site_id) a on a.site_id = s.id
          where p.team_id = {team_id}
            and ({project_id}::bigint is null or p.id = {project_id}::bigint)
          order by lower(s.name), s.id"
    )
    .select_as()
    .await
}
