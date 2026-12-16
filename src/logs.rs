//! Container logs for Next.js sites. The `logs` service (`supernova
//! logs:collect`) copies what each site container writes to stdout and
//! stderr into `site_logs` every few seconds; the dashboard searches and
//! tails them from there. Lines are kept for 7 days.

use std::collections::HashMap;

use async_trait::async_trait;
use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

/// How long lines are kept.
pub const KEEP_DAYS: i64 = 7;

/// Longer lines are cut, so one runaway line can't fill the table.
pub const MAX_LINE: usize = 8 * 1024;

/// At most this many lines are stored per container per pass; the rest are
/// counted in one marker line instead.
pub const MAX_LINES_PER_PASS: usize = 5_000;

/// A container that belongs to a site.
#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub site_id: i64,
    /// Set on a pull request preview's container.
    pub pull_request: Option<i32>,
}

/// One line a container wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: Timestamp,
    /// `stdout` or `stderr`.
    pub stream: &'static str,
    pub text: String,
}

/// Where logs come from: Docker on the droplet, or a fake in tests.
#[async_trait]
pub trait LogSource: Send + Sync {
    /// The running and stopped site containers.
    async fn containers(&self) -> laravel::Result<Vec<Container>>;
    /// The container's lines written at or after `since` (whole seconds).
    async fn lines(&self, container: &str, since: i64) -> laravel::Result<Vec<Line>>;
}

/// Copies new lines from every site container, remembering per container
/// the last line it stored so nothing is stored twice.
pub struct Collector<S> {
    source: S,
    /// Container ID to the time of the last stored line (`None` when it
    /// has none yet), so the database is asked only on first sight.
    cursors: HashMap<String, Option<Timestamp>>,
}

impl<S: LogSource> Collector<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            cursors: HashMap::new(),
        }
    }

    /// One pass over every container. Returns the lines stored.
    pub async fn collect(&mut self) -> laravel::Result<usize> {
        let containers = self.source.containers().await?;
        let mut stored = 0;
        for container in &containers {
            match self.collect_one(container).await {
                Ok(count) => stored += count,
                Err(error) => {
                    tracing::warn!(container = %container.name, %error, "couldn't copy container logs")
                }
            }
        }
        // Forget containers that are gone.
        self.cursors
            .retain(|id, _| containers.iter().any(|c| &c.id == id));
        Ok(stored)
    }

    async fn collect_one(&mut self, container: &Container) -> laravel::Result<usize> {
        let cursor = match self.cursors.get(&container.id) {
            Some(cursor) => *cursor,
            // After a restart, carry on from the last stored line.
            None => {
                let cursor = last_stored(&container.name).await?;
                self.cursors.insert(container.id.clone(), cursor);
                cursor
            }
        };
        let since = match cursor {
            Some(cursor) => cursor.as_second(),
            None => laravel::now()
                .minus(KEEP_DAYS.days())
                .timestamp()
                .as_second(),
        };

        // Docker filters by whole seconds, so lines in the cursor's own
        // second come back again: keep only the newer ones.
        let mut lines: Vec<Line> = self
            .source
            .lines(&container.id, since)
            .await?
            .into_iter()
            .filter(|line| cursor.is_none_or(|cursor| line.at > cursor))
            .collect();
        let Some(last) = lines.last().map(|line| line.at) else {
            return Ok(0);
        };

        let dropped = lines.len().saturating_sub(MAX_LINES_PER_PASS);
        if dropped > 0 {
            lines.drain(..dropped);
            lines.insert(
                0,
                Line {
                    at: lines[0].at,
                    stream: "stderr",
                    text: format!(
                        "[Supernova skipped {dropped} lines written too quickly to keep]"
                    ),
                },
            );
        }

        let count = lines.len();
        for chunk in lines.chunks(500) {
            let rows: Vec<_> = chunk
                .iter()
                .map(|line| {
                    values! {
                        site_id: container.site_id,
                        container: container.name.as_str(),
                        pull_request: container.pull_request,
                        stream: line.stream,
                        logged_at: line.at,
                        line: clip(&line.text),
                    }
                })
                .collect();
            db::table("site_logs").insert(rows).await?;
        }
        self.cursors.insert(container.id.clone(), Some(last));
        Ok(count)
    }
}

async fn last_stored(container: &str) -> laravel::Result<Option<Timestamp>> {
    db::table("site_logs")
        .filter(col("container").eq(container))
        .max("logged_at")
        .await
}

/// The line without its trailing newline (and carriage return), cut to
/// `MAX_LINE` bytes on a character boundary, with NUL bytes (which
/// Postgres text can't hold) removed.
pub fn clip(text: &str) -> String {
    let text = text.trim_end_matches(['\n', '\r']).replace('\0', "");
    if text.len() <= MAX_LINE {
        return text;
    }
    let mut end = MAX_LINE;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Splits Docker's `--timestamps` output (`<RFC 3339> <line>`) into the time
/// and the line.
pub fn parse_line(raw: &str, stream: &'static str) -> Option<Line> {
    let (at, text) = raw.split_once(' ')?;
    Some(Line {
        at: at.parse().ok()?,
        stream,
        text: text.to_string(),
    })
}

/// Deletes lines older than 7 days.
pub async fn prune() -> laravel::Result<u64> {
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    db::table("site_logs")
        .filter(col("logged_at").lt(cutoff))
        .delete()
        .await
}

/// One line as the logs page shows it.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Entry {
    pub id: i64,
    pub pull_request: Option<i32>,
    pub stream: String,
    pub logged_at: Timestamp,
    pub line: String,
}

/// Which lines the page asks for.
#[derive(Clone, Debug, Default)]
pub struct Search {
    /// Text the line contains, ignoring case.
    pub text: Option<String>,
    /// `None` for production, or a pull request's preview.
    pub pull_request: Option<i32>,
    /// Only lines after this one, for the live tail.
    pub after: Option<i64>,
    pub limit: u64,
}

/// The newest matching lines, oldest first.
pub async fn search(site_id: i64, search: &Search) -> laravel::Result<Vec<Entry>> {
    let mut query = db::table("site_logs")
        .select(["id", "pull_request", "stream", "logged_at", "line"])
        .filter(col("site_id").eq(site_id));
    query = match search.pull_request {
        Some(pr) => query.filter(col("pull_request").eq(pr)),
        None => query.filter(col("pull_request").is_null()),
    };
    if let Some(text) = search.text.as_deref().filter(|text| !text.is_empty()) {
        // `contains` escapes `%`, `_` and `\`, and ignores case on Postgres.
        query = query.filter(col("line").contains(text));
    }
    if let Some(after) = search.after {
        query = query.filter(col("id").gt(after));
    }
    let mut entries: Vec<Entry> = query
        .order_by(col("id").desc())
        .limit(search.limit.max(1))
        .get()
        .await?;
    entries.reverse();
    Ok(entries)
}

/// The pull requests with stored preview lines, newest first.
pub async fn previews(site_id: i64) -> laravel::Result<Vec<i32>> {
    let mut prs: Vec<i32> = db::table("site_logs")
        .filter(col("site_id").eq(site_id))
        .filter(col("pull_request").is_not_null())
        .distinct()
        .pluck("pull_request")
        .await?;
    prs.sort_unstable_by(|a, b| b.cmp(a));
    Ok(prs)
}

#[cfg(test)]
mod tests {
    use super::{MAX_LINE, clip, parse_line};

    #[test]
    fn lines_are_parsed_clipped_and_escaped() {
        let line = parse_line("2026-12-16T20:00:01.123456789Z GET / 200\n", "stdout").unwrap();
        assert_eq!(line.at.to_string(), "2026-12-16T20:00:01.123456789Z");
        assert_eq!(clip(&line.text), "GET / 200");
        assert!(parse_line("no timestamp here", "stdout").is_none());

        let long = "é".repeat(MAX_LINE);
        let clipped = clip(&long);
        assert!(clipped.len() <= MAX_LINE + "…".len());
        assert!(clipped.ends_with('…'));
        assert_eq!(clip("a\0b\r\n"), "ab");
    }
}
