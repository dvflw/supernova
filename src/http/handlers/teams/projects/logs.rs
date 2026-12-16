//! A Next.js site's container logs: the last lines, search, and a live tail
//! that asks only for lines newer than the last one it has. Logs can hold
//! secrets a site prints, so only members who can deploy may read them.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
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
    /// Only lines after this ID (the live tail).
    #[default]
    pub after: Option<i64>,
}

impl LogsQuery {
    fn search(self) -> Search {
        Search {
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

    let filters = json!({ "q": query.q.clone().unwrap_or_default(), "pr": query.pr });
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
