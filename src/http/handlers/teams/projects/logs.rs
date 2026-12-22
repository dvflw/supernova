//! A Next.js site's container logs: the last lines, search, and a live tail
//! that asks only for lines newer than the last one it has. Logs can hold
//! secrets a site prints, so only members who can deploy may read them.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;

use crate::logs::{self, Search};
use crate::models::{Project, Site, Team, TeamPolicy, User};

/// Lines the page shows at most; the tail keeps the newest of them.
pub const PAGE_LINES: u64 = 500;

#[laravel::query]
pub struct LogsQuery {
    /// Text to search for.
    #[default]
    pub q: Option<String>,
    /// A pull request's preview instead of production.
    #[default]
    pub pr: Option<i32>,
    /// `warn` or `error`: only lines that serious or worse.
    #[default]
    pub level: Option<String>,
    /// Only the last `15m`, `1h` or `24h`.
    #[default]
    pub last: Option<String>,
    /// Or a period around a moment: 5 minutes either side of it.
    #[default]
    pub at: Option<Timestamp>,
    /// Only lines after this ID (the live tail).
    #[default]
    pub after: Option<i64>,
}

impl LogsQuery {
    fn search(self) -> Search {
        let last = match self.last.as_deref() {
            Some("15m") => Some(15.minutes()),
            Some("1h") => Some(1.hours()),
            Some("24h") => Some(24.hours()),
            _ => None,
        };
        let around = |minutes: i64| {
            self.at
                .and_then(|at| Timestamp::from_second(at.as_second() + minutes * 60).ok())
        };
        Search {
            from: around(-5).or_else(|| last.map(|last| laravel::now().minus(last).timestamp())),
            until: around(5),
            level: self.level,
            text: self.q.map(|q| q.trim().chars().take(200).collect()),
            pull_request: self.pr,
            after: self.after,
            limit: PAGE_LINES,
        }
    }
}

pub async fn show(
    user: Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    Query(query): Query<LogsQuery>,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let filters = json!({
        "q": query.q.clone().unwrap_or_default(),
        "pr": query.pr,
        "level": query.level,
        "last": query.last,
        "at": query.at,
    });
    let search = Search {
        after: None,
        ..query.search()
    };
    let (lines, previews) =
        tokio::try_join!(logs::search(site.id, &search), logs::previews(site.id))?;

    Ok(inertia::render(
        "sites/Logs",
        props! { team, project, site, lines, previews, filters },
    ))
}

/// `GET …/logs/tail?after=<id>`: the lines written since the page last asked.
pub async fn tail(
    user: Authenticated<User>,
    team: Team,
    _project: Project,
    site: Site,
    Query(query): Query<LogsQuery>,
) -> laravel::Result<Json<serde_json::Value>> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let lines = logs::search(site.id, &query.search()).await?;
    Ok(Json(json!({ "lines": lines })))
}
