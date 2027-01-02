//! Bugsink (<https://www.bugsink.com>), a self-hosted error tracker that
//! Sentry's SDKs report to. Supernova shows a site's open issues, asked live
//! and kept for two minutes, and gives the sites it runs the address to
//! report to.

use laravel::cache;
use laravel::http::client::{self, reqwest::Url};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::integrations::{self, FromEnv};
use crate::models::{Framework, Site};
use crate::site_services::{self, Choice, Link, ask, bare};

/// How many pages of a list are read.
const MAX_PAGES: usize = 10;

/// Open issues are counted up to this many.
const COUNTED: usize = 100;

const LISTED: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub url: String,
    pub token: String,
    pub dashboard_url: Option<String>,
    /// Where sites report to, when Bugsink's own DSNs name a private
    /// address.
    pub ingest_url: Option<String>,
}

impl integrations::Service for Settings {
    const NAME: &'static str = "bugsink";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// One kind of error, grouped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub id: String,
    pub title: String,
    /// The page or function it came from.
    pub place: Option<String>,
    pub events: i64,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub open: usize,
    /// There are more than were counted.
    pub more: bool,
    pub events_last_day: i64,
    /// The ones seen last.
    pub issues: Vec<Issue>,
}

fn link_of(project: &Value) -> Option<Link> {
    Some(Link {
        external_id: project["id"].as_i64()?.to_string(),
        name: project["name"].as_str().unwrap_or_default().to_string(),
        dsn: project["dsn"]
            .as_str()
            .filter(|dsn| !dsn.is_empty())
            .map(str::to_string),
        server: None,
    })
}

/// The part of a DSN that's random, and so tells projects apart.
fn key(dsn: Option<&str>) -> Option<String> {
    let dsn = Url::parse(dsn?).ok()?;
    Some(dsn.username().to_string()).filter(|key| !key.is_empty())
}

impl Settings {
    fn api(&self, path: &str) -> String {
        format!("{}/api/canonical/0{path}", self.url)
    }

    async fn get(&self, url: String, query: Value) -> Result<Value, String> {
        let mut request = client::get(url).token(&self.token);
        // An empty query would replace the one a next page's address has.
        if query.as_object().is_some_and(|query| !query.is_empty()) {
            request = request.query(query);
        }
        ask("Bugsink", request).await
    }

    /// A list's items, up to `limit`, and whether there are more.
    async fn all(
        &self,
        path: &str,
        query: Value,
        limit: usize,
    ) -> Result<(Vec<Value>, bool), String> {
        let mut page = self.get(self.api(path), query).await?;
        let mut items = Vec::new();
        for read in 1.. {
            let results = page["results"]
                .as_array()
                .ok_or("That address answered, but not like Bugsink's API.")?;
            items.extend(results.iter().cloned());
            let Some(next) = page["next"].as_str().filter(|next| !next.is_empty()) else {
                break;
            };
            if items.len() >= limit || read == MAX_PAGES {
                items.truncate(limit);
                return Ok((items, true));
            }
            // Bugsink builds it from the host it saw, which may differ from
            // the address that reaches it; and the token only goes there.
            let next = Url::parse(next).map_err(|_| "Bugsink's next page has no address.")?;
            let query = next.query().unwrap_or_default();
            page = self
                .get(format!("{}?{query}", self.api(path)), json!({}))
                .await?;
        }
        let more = items.len() > limit;
        items.truncate(limit);
        Ok((items, more))
    }

    async fn projects(&self) -> Result<Vec<Value>, String> {
        Ok(self.all("/projects/", json!({}), 1000).await?.0)
    }

    /// Checks the address and the token, and counts the projects there.
    pub async fn verify(&self) -> Result<usize, String> {
        Ok(self.projects().await?.len())
    }

    /// What `site` can be linked to.
    pub async fn choices(&self, site: &Site) -> Result<Vec<Choice>, String> {
        let wanted = [bare(site_services::name_of(site)), bare(&site.name)];
        Ok(self
            .projects()
            .await?
            .iter()
            .filter_map(link_of)
            .map(|link| Choice {
                suggested: wanted.contains(&bare(&link.name)),
                id: link.external_id,
                label: link.name,
            })
            .collect())
    }

    pub async fn find(&self, id: &str) -> Result<Link, String> {
        let id: i64 = id
            .parse()
            .map_err(|_| "That isn't the ID of a Bugsink project.")?;
        let project = self
            .get(self.api(&format!("/projects/{id}/")), json!({}))
            .await?;
        let link = link_of(&project).ok_or("Bugsink has no such project.")?;
        Ok(Link {
            server: Some(self.url.clone()),
            ..link
        })
    }

    /// The site's project, if it's on this server.
    pub async fn link(&self, site_id: i64) -> laravel::Result<Option<Link>> {
        let link = site_services::link(site_id, site_services::Service::Bugsink).await?;
        Ok(link.filter(|link| link.server.as_ref() == Some(&self.url)))
    }

    /// Keeps the links of a Bugsink that only changed its address, and
    /// returns how many sites stay linked to another one. Those count as
    /// unlinked.
    pub async fn adopt(&self) -> laravel::Result<usize> {
        let mut left = 0;
        for (site_id, old) in site_services::all(site_services::Service::Bugsink).await? {
            if old.server.as_ref() == Some(&self.url) {
                continue;
            }
            let found = self.find(&old.external_id).await.ok();
            let same = |new: &Link| {
                let key = key(new.dsn.as_deref());
                key.is_some() && key == self::key(old.dsn.as_deref())
            };
            match found.filter(same) {
                Some(new) => {
                    site_services::save(site_id, site_services::Service::Bugsink, &new).await?
                }
                None => left += 1,
            }
        }
        Ok(left)
    }

    /// Adds a project to Bugsink for the site, in its first team by name.
    pub async fn create(&self, site: &Site) -> Result<Link, String> {
        let (teams, _) = self.all("/teams/", json!({}), 1000).await?;
        let team = teams
            .iter()
            .min_by_key(|team| team["name"].as_str().unwrap_or_default().to_lowercase())
            .ok_or("Bugsink has no team to put the project in. Make one there first.")?;
        let name = bare(site_services::name_of(site));
        let taken = |projects: &[Value]| {
            projects
                .iter()
                .filter(|project| project["name"] == name.as_str())
                .filter_map(link_of)
                .max_by_key(|link| link.external_id.parse::<i64>().unwrap_or(0))
        };
        if taken(&self.projects().await?).is_some() {
            return Err(format!(
                "Bugsink already has a project called {name}. A server admin can link the site to it."
            ));
        }
        let request = client::post(self.api("/projects/"))
            .token(&self.token)
            .json(json!({ "team": team["id"], "name": name }));
        ask("Bugsink", request).await?;
        // The answer leaves out the project's number.
        let made = taken(&self.projects().await?)
            .ok_or("Bugsink made the project, but doesn't list it.")?;
        self.find(&made.external_id).await
    }

    fn dashboard(&self) -> &str {
        self.dashboard_url.as_deref().unwrap_or(&self.url)
    }

    pub fn project_url(&self, id: &str) -> String {
        format!("{}/issues/{id}/", self.dashboard())
    }

    /// The project's DSN, at the address sites can reach.
    pub fn dsn(&self, dsn: &str) -> String {
        let moved = || {
            let mut moved = Url::parse(dsn).ok()?;
            let to = Url::parse(self.ingest_url.as_deref()?).ok()?;
            moved.set_scheme(to.scheme()).ok()?;
            moved.set_host(to.host_str()).ok()?;
            moved.set_port(to.port()).ok()?;
            Some(moved.to_string())
        };
        moved().unwrap_or_else(|| dsn.to_string())
    }

    /// The project's open issues, kept for two minutes.
    pub async fn report(&self, id: &str) -> laravel::Result<Report> {
        let key = format!("bugsink:report:{}:{id}", self.url);
        cache::remember(&key, 2.minutes(), async || {
            self.fresh(id).await.map_err(laravel::Error::msg)
        })
        .await
    }

    async fn fresh(&self, id: &str) -> Result<Report, String> {
        let open = json!({ "project": id, "state": "open", "sort": "last_seen", "order": "desc" });
        let ((issues, more), counts) = futures_util::try_join!(
            self.all("/issues/", open, COUNTED),
            self.get(
                self.api(&format!("/projects/{id}/event-counts/")),
                json!({})
            ),
        )?;
        let events = counts["buckets"]
            .as_array()
            .map(|buckets| buckets.iter().filter_map(|b| b["count"].as_i64()).sum())
            .unwrap_or(0);
        Ok(Report {
            open: issues.len(),
            more,
            events_last_day: events,
            issues: issues
                .iter()
                .take(LISTED)
                .map(|issue| self.issue(issue))
                .collect(),
        })
    }

    fn issue(&self, issue: &Value) -> Issue {
        let text = |key: &str| {
            issue[key]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let id = text("id").unwrap_or_default();
        let title = [text("calculated_type"), text("calculated_value")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(": ");
        Issue {
            url: format!("{}/issues/issue/{id}/", self.dashboard()),
            id: text("friendly_id").unwrap_or(id),
            title: match title.is_empty() {
                true => "Unnamed error".into(),
                false => title,
            },
            place: text("transaction"),
            events: issue["digested_event_count"].as_i64().unwrap_or(0),
            first_seen: text("first_seen"),
            last_seen: text("last_seen"),
        }
    }
}

/// The variables that have a site's Sentry SDK report to its project. A
/// browser only gets variables with its framework's prefix.
pub async fn env(site: &Site, preview: bool) -> laravel::Result<Vec<(String, String)>> {
    // Disconnected: nobody would see what it reports.
    let Some(settings) = integrations::get::<Settings>().await? else {
        return Ok(Vec::new());
    };
    let Some(dsn) = settings.link(site.id).await?.and_then(|link| link.dsn) else {
        return Ok(Vec::new());
    };
    let dsn = settings.dsn(&dsn);
    let environment = if preview { "preview" } else { "production" };
    let public = match site.framework {
        Framework::Nextjs => "NEXT_PUBLIC_SENTRY_DSN",
        Framework::Astro | Framework::Static => "PUBLIC_SENTRY_DSN",
    };
    Ok(vec![
        ("SENTRY_DSN".into(), dsn.clone()),
        (public.into(), dsn),
        ("SENTRY_ENVIRONMENT".into(), environment.into()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dsn_moves_to_the_public_address() {
        let mut settings = Settings {
            url: "https://bugsink.internal".into(),
            token: "t".into(),
            dashboard_url: None,
            ingest_url: None,
        };
        let dsn = "http://abc123@bugsink.internal:8000/7";
        assert_eq!(settings.dsn(dsn), dsn);
        settings.ingest_url = Some("https://errors.example.com".into());
        assert_eq!(settings.dsn(dsn), "https://abc123@errors.example.com/7");
    }
}
