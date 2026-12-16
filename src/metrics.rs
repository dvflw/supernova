//! CPU and memory for the droplet and every container on it, sampled once a
//! minute by the `monitor` service and kept in Postgres for 14 days. Next.js
//! sites show theirs on the site page; admins see the whole server under
//! Settings → Server. Cloudflare can't see any of this, so it's the one
//! thing Supernova measures itself, and it needs no extra service.

use async_trait::async_trait;
use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

/// How long samples are kept.
pub const KEEP_DAYS: i64 = 14;

/// Charts show the last 24 hours in 5-minute steps.
const CHART_HOURS: i64 = 24;
const STEP_MINUTES: i64 = 5;

/// A container's usage at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerSample {
    pub name: String,
    /// Set on a site's containers.
    pub site_id: Option<i64>,
    pub pull_request: Option<i32>,
    /// CPU cores in use.
    pub cpu: f64,
    pub cpu_limit: Option<f64>,
    /// Bytes in use, not counting file cache the kernel can drop.
    pub memory: i64,
    pub memory_limit: Option<i64>,
    pub restarts: i64,
}

/// The droplet's counters at one moment. CPU is cumulative, so its share is
/// worked out from two samples.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostCounters {
    /// Jiffies spent busy, and in all, across every core.
    pub cpu_busy: u64,
    pub cpu_total: u64,
    pub cores: i32,
    pub memory_used: i64,
    pub memory_total: i64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub load1: f64,
}

/// Where samples come from: Docker and /proc on the droplet, or a fake in
/// tests.
#[async_trait]
pub trait MetricSource: Send + Sync {
    /// Every running container.
    async fn containers(&self) -> laravel::Result<Vec<ContainerSample>>;
    async fn host(&self) -> laravel::Result<HostCounters>;
}

/// Takes one sample a minute, remembering the last CPU counters.
pub struct Sampler<S> {
    source: S,
    last: Option<HostCounters>,
}

impl<S: MetricSource> Sampler<S> {
    pub fn new(source: S) -> Self {
        Self { source, last: None }
    }

    /// Stores one sample of the host and of every running container.
    pub async fn sample(&mut self) -> laravel::Result<()> {
        let now = laravel::now().timestamp();
        let (host, containers) = (self.source.host().await, self.source.containers().await);

        match host {
            Ok(host) => {
                // The first sample has nothing to compare with, so it only
                // remembers the counters.
                if let Some(last) = self.last.replace(host.clone()) {
                    let total = host.cpu_total.saturating_sub(last.cpu_total);
                    let busy = host.cpu_busy.saturating_sub(last.cpu_busy);
                    let cpu = if total == 0 {
                        0.0
                    } else {
                        busy as f64 / total as f64
                    };
                    db::table("host_metrics")
                        .insert(values! {
                            sampled_at: now,
                            cpu: cpu.clamp(0.0, 1.0),
                            cores: host.cores,
                            memory_used: host.memory_used,
                            memory_total: host.memory_total,
                            disk_used: host.disk_used,
                            disk_total: host.disk_total,
                            load1: host.load1,
                        })
                        .await?;
                }
            }
            Err(error) => tracing::warn!(%error, "couldn't read the host's usage"),
        }

        let mut containers = containers?;
        // A deleted site's container keeps running until it's removed; its
        // samples count as Supernova's own rather than failing the insert.
        let live = existing_sites(containers.iter().filter_map(|c| c.site_id)).await?;
        for container in &mut containers {
            if container.site_id.is_some_and(|id| !live.contains(&id)) {
                container.site_id = None;
                container.pull_request = None;
            }
        }
        if !containers.is_empty() {
            let rows: Vec<_> = containers
                .iter()
                .map(|c| {
                    values! {
                        site_id: c.site_id,
                        pull_request: c.pull_request,
                        container: c.name.as_str(),
                        sampled_at: now,
                        cpu: c.cpu,
                        cpu_limit: c.cpu_limit,
                        memory: c.memory,
                        memory_limit: c.memory_limit,
                        restarts: c.restarts,
                    }
                })
                .collect();
            db::table("container_metrics").insert(rows).await?;
        }
        Ok(())
    }
}

/// Which of these sites still exist.
pub async fn existing_sites(
    ids: impl IntoIterator<Item = i64>,
) -> laravel::Result<std::collections::HashSet<i64>> {
    let ids: Vec<i64> = ids.into_iter().collect();
    if ids.is_empty() {
        return Ok(Default::default());
    }
    let found: Vec<i64> = db::table("sites")
        .filter(col("id").is_in(ids))
        .pluck("id")
        .await?;
    Ok(found.into_iter().collect())
}

/// Deletes samples older than 14 days.
pub async fn prune() -> laravel::Result<u64> {
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    let containers = db::table("container_metrics")
        .filter(col("sampled_at").lt(cutoff))
        .delete()
        .await?;
    let host = db::table("host_metrics")
        .filter(col("sampled_at").lt(cutoff))
        .delete()
        .await?;
    Ok(containers + host)
}

/// Reads the droplet's counters from /proc and the root filesystem. A
/// container sees the host's /proc/stat, /proc/meminfo and /proc/loadavg,
/// and its root filesystem sits on the host's disk.
pub async fn read_host() -> laravel::Result<HostCounters> {
    let read = |path: &'static str| async move {
        tokio::fs::read_to_string(path)
            .await
            .map_err(|e| laravel::Error::msg(format!("Couldn't read {path}: {e}")))
    };
    let (cpu_busy, cpu_total) = parse_proc_stat(&read("/proc/stat").await?)
        .ok_or_else(|| laravel::Error::msg("Couldn't parse /proc/stat"))?;
    let cores = read("/proc/stat")
        .await?
        .lines()
        .filter(|line| line.starts_with("cpu") && !line.starts_with("cpu "))
        .count() as i32;
    let (memory_used, memory_total) = parse_meminfo(&read("/proc/meminfo").await?)
        .ok_or_else(|| laravel::Error::msg("Couldn't parse /proc/meminfo"))?;
    let load1 = read("/proc/loadavg")
        .await?
        .split_whitespace()
        .next()
        .and_then(|load| load.parse().ok())
        .unwrap_or(0.0);
    let disk = rustix::fs::statvfs("/")
        .map_err(|e| laravel::Error::msg(format!("Couldn't read disk usage: {e}")))?;
    let block = disk.f_frsize as i64;
    let disk_total = disk.f_blocks as i64 * block;
    let disk_used = disk_total - disk.f_bavail as i64 * block;

    Ok(HostCounters {
        cpu_busy,
        cpu_total,
        cores,
        memory_used,
        memory_total,
        disk_used,
        disk_total,
        load1,
    })
}

/// Parses /proc/stat's first line into busy and total jiffies. Idle and
/// I/O wait count as not busy.
pub fn parse_proc_stat(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|field| field.parse().ok())
        .collect::<Option<_>>()?;
    // user nice system idle iowait irq softirq steal (guest time is already
    // in user and nice).
    let total: u64 = fields.iter().take(8).sum();
    let idle = fields.get(3)? + fields.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// Parses /proc/meminfo into used and total bytes, where used is what
/// isn't available (so file cache doesn't count).
pub fn parse_meminfo(meminfo: &str) -> Option<(i64, i64)> {
    let field = |name: &str| -> Option<i64> {
        let line = meminfo.lines().find(|line| line.starts_with(name))?;
        let kb: i64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    Some((total - available, total))
}

/// One chart step.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Point {
    pub at: Timestamp,
    /// Cores in use, averaged over the step.
    pub cpu: f64,
    /// The most memory used in the step.
    pub memory: i64,
}

/// A site's production containers over the last 24 hours.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SiteResources {
    pub points: Vec<Point>,
    /// The newest sample if it's from the last 3 minutes, so the container
    /// is running.
    pub latest: Option<Latest>,
    /// The newest sample's limits, running or not.
    pub cpu_limit: Option<f64>,
    pub memory_limit: Option<i64>,
    /// Restarts in the last 24 hours.
    pub restarts: i64,
}

/// The newest sample.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Latest {
    pub sampled_at: Timestamp,
    pub cpu: f64,
    pub cpu_limit: Option<f64>,
    pub memory: i64,
    pub memory_limit: Option<i64>,
}

fn since() -> Timestamp {
    laravel::now().minus(CHART_HOURS.hours()).timestamp()
}

/// Steps start on whole 5 minutes.
fn step() -> String {
    format!("{STEP_MINUTES} minutes")
}

/// The site's production usage. `None` if it hasn't been sampled lately,
/// which is the case for static sites.
pub async fn site(site_id: i64) -> laravel::Result<Option<SiteResources>> {
    let since = since();
    let step = step();
    let points: Vec<Point> = db::query!(
        "select date_bin({step}::interval, sampled_at, timestamp '2000-01-01') as at,
                avg(cpu) as cpu, max(memory)::bigint as memory
           from container_metrics
          where site_id = {site_id} and pull_request is null and sampled_at >= {since}
          group by 1 order by 1"
    )
    .select_as()
    .await?;
    if points.is_empty() {
        return Ok(None);
    }

    let newest: Option<Latest> = db::table("container_metrics")
        .select(["sampled_at", "cpu", "cpu_limit", "memory", "memory_limit"])
        .filter(col("site_id").eq(site_id))
        .filter(col("pull_request").is_null())
        .filter(col("sampled_at").ge(since))
        .order_by(col("sampled_at").desc())
        .first()
        .await?;
    let (cpu_limit, memory_limit) = newest
        .as_ref()
        .map_or((None, None), |n| (n.cpu_limit, n.memory_limit));
    let fresh = laravel::now().minus(3.minutes()).timestamp();
    let latest = newest.filter(|n| n.sampled_at >= fresh);

    // Each container counts its own restarts.
    let restarts: Option<i64> = db::query!(
        "select sum(restarts)::bigint from (
            select max(restarts) - min(restarts) as restarts from container_metrics
             where site_id = {site_id} and pull_request is null and sampled_at >= {since}
             group by container) per_container"
    )
    .scalar::<Option<i64>>()
    .await?
    .flatten();

    Ok(Some(SiteResources {
        points,
        latest,
        cpu_limit,
        memory_limit,
        restarts: restarts.unwrap_or(0),
    }))
}

/// One host chart step.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct HostPoint {
    pub at: Timestamp,
    /// Share of all cores busy, 0 to 1.
    pub cpu: f64,
    pub memory_used: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct HostLatest {
    pub sampled_at: Timestamp,
    pub cpu: f64,
    pub cores: i32,
    pub memory_used: i64,
    pub memory_total: i64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub load1: f64,
}

/// A container on the server page.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct ServerContainer {
    pub container: String,
    pub site_id: Option<i64>,
    pub pull_request: Option<i32>,
    pub cpu: f64,
    pub cpu_limit: Option<f64>,
    pub memory: i64,
    pub memory_limit: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Server {
    pub points: Vec<HostPoint>,
    pub latest: Option<HostLatest>,
    /// Running containers, most memory first.
    pub containers: Vec<ServerContainer>,
}

/// The droplet over the last 24 hours, and what's running on it now.
pub async fn server() -> laravel::Result<Server> {
    let since = since();
    let step = step();
    let points: Vec<HostPoint> = db::query!(
        "select date_bin({step}::interval, sampled_at, timestamp '2000-01-01') as at,
                avg(cpu) as cpu, max(memory_used)::bigint as memory_used
           from host_metrics where sampled_at >= {since}
          group by 1 order by 1"
    )
    .select_as()
    .await?;
    let latest: Option<HostLatest> = db::table("host_metrics")
        .select([
            "sampled_at",
            "cpu",
            "cores",
            "memory_used",
            "memory_total",
            "disk_used",
            "disk_total",
            "load1",
        ])
        .order_by(col("sampled_at").desc())
        .first()
        .await?;

    // The containers in the newest sample.
    let newest: Option<Timestamp> = db::table("container_metrics")
        .filter(col("sampled_at").ge(laravel::now().minus(3.minutes()).timestamp()))
        .max("sampled_at")
        .await?;
    let containers = match newest {
        Some(newest) => {
            db::table("container_metrics")
                .select([
                    "container",
                    "site_id",
                    "pull_request",
                    "cpu",
                    "cpu_limit",
                    "memory",
                    "memory_limit",
                ])
                .filter(col("sampled_at").eq(newest))
                .order_by(col("memory").desc())
                .get()
                .await?
        }
        None => Vec::new(),
    };

    Ok(Server {
        points,
        latest,
        containers,
    })
}

#[cfg(test)]
mod tests {
    use super::{parse_meminfo, parse_proc_stat};

    #[test]
    fn proc_files_are_parsed() {
        let stat = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 50 2 25 400 10 1 1 0 0 0\n";
        assert_eq!(parse_proc_stat(stat), Some((160, 980)));
        assert_eq!(parse_proc_stat("intr 1 2 3"), None);

        let meminfo = "MemTotal:        2014000 kB\nMemFree:          100000 kB\nMemAvailable:     1014000 kB\n";
        assert_eq!(
            parse_meminfo(meminfo),
            Some((1_000_000 * 1024, 2_014_000 * 1024))
        );
    }
}
