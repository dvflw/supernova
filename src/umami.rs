//! Umami (<https://umami.is>), self-hosted web analytics: who visits a site,
//! without cookies. Its numbers stay there and are asked live, kept for ten
//! minutes. A static site's pages get Umami's tag while they're published.

use std::path::Path;

use laravel::cache;
use laravel::http::client;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::integrations::{self, FromEnv};
use crate::models::Site;
use crate::site_services::{self, Choice, Link, ask, bare};
use crate::traffic::{HOUR, Range};

const LISTED: usize = 8;

/// How many sites a page of the list has, and how many pages are read.
const PAGE: usize = 200;
const MAX_PAGES: usize = 10;

/// Where Umami is. Its parts can be at different addresses: the API and the
/// script in public, and the dashboard behind a sign-in of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub url: String,
    pub api_key: String,
    pub dashboard_url: Option<String>,
    pub script_url: Option<String>,
}

impl integrations::Service for Settings {
    const NAME: &'static str = "umami";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Counted {
    pub name: String,
    pub visitors: i64,
}

/// A period's visitors, with the same length of time before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub visitors: i64,
    pub visits: i64,
    pub pageviews: i64,
    /// The share of visits that saw one page, as a percentage.
    pub bounce_rate: Option<i64>,
    pub visit_seconds: Option<i64>,
    pub previous_visitors: i64,
    pub previous_pageviews: i64,
    pub pages: Vec<Counted>,
    pub referrers: Vec<Counted>,
}

/// Umami sends counts as numbers or, from some databases, as text.
fn number(value: &Value) -> i64 {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0.0) as i64
}

fn link_of(site: &Value) -> Option<Link> {
    Some(Link {
        external_id: site["id"].as_str()?.to_string(),
        name: site["name"].as_str().unwrap_or_default().to_string(),
        dsn: None,
        server: None,
    })
}

impl Settings {
    fn api(&self, path: &str) -> String {
        format!("{}/api{path}", self.url)
    }

    async fn get(&self, path: &str, query: Value) -> Result<Value, String> {
        let request = client::get(self.api(path))
            .query(query)
            .token(&self.api_key);
        ask("Umami", request).await
    }

    /// Every site the key can see.
    async fn sites(&self) -> Result<Vec<Value>, String> {
        let mut sites = Vec::new();
        for page in 1..=MAX_PAGES {
            let query = json!({
                "includeTeams": "true", "pageSize": PAGE, "page": page, "orderBy": "name",
            });
            let listed = self.get("/websites", query).await?;
            let found = listed["data"]
                .as_array()
                .ok_or("That address answered, but not like Umami's API.")?;
            sites.extend(found.iter().cloned());
            if found.len() < PAGE {
                break;
            }
        }
        Ok(sites)
    }

    /// Checks the address and the key, and counts the sites there.
    pub async fn verify(&self) -> Result<usize, String> {
        Ok(self.sites().await?.len())
    }

    /// What `site` can be linked to.
    pub async fn choices(&self, site: &Site) -> Result<Vec<Choice>, String> {
        let wanted = bare(site_services::name_of(site));
        Ok(self
            .sites()
            .await?
            .iter()
            .filter_map(|found| {
                let link = link_of(found)?;
                let domain = found["domain"].as_str().unwrap_or_default();
                Some(Choice {
                    id: link.external_id,
                    label: match domain.is_empty() || domain == link.name {
                        true => link.name,
                        false => format!("{} ({domain})", link.name),
                    },
                    suggested: bare(domain) == wanted,
                })
            })
            .collect())
    }

    pub async fn find(&self, id: &str) -> Result<Link, String> {
        let site = self
            .get(&format!("/websites/{}", segment(id)?), json!({}))
            .await?;
        link_of(&site).ok_or_else(|| "Umami has no such site.".into())
    }

    /// Adds the site to Umami.
    pub async fn create(&self, site: &Site) -> Result<Link, String> {
        let name = site_services::name_of(site);
        let request = client::post(self.api("/websites"))
            .token(&self.api_key)
            .json(json!({ "name": site.name, "domain": bare(name) }));
        let made = ask("Umami", request).await?;
        link_of(&made).ok_or_else(|| "Umami didn't say which site it made.".into())
    }

    pub fn site_url(&self, id: &str) -> String {
        let dashboard = self.dashboard_url.as_deref().unwrap_or(&self.url);
        format!("{dashboard}/websites/{id}")
    }

    /// The tag for the site's pages. It only counts on the site's own
    /// domain, so a preview or someone's own machine doesn't.
    pub fn tag(&self, id: &str, domain: Option<&str>) -> String {
        let script = match &self.script_url {
            Some(script) => script.clone(),
            None => format!("{}/script.js", self.url),
        };
        let only = domain
            .map(|domain| format!(" data-domains=\"{}\"", attribute(domain)))
            .unwrap_or_default();
        format!(
            "<script defer src=\"{}\" data-website-id=\"{}\"{only}></script>",
            attribute(&script),
            attribute(id)
        )
    }

    /// The site's visitors, kept for ten minutes.
    pub async fn report(&self, id: &str, range: Range) -> laravel::Result<Report> {
        let key = format!("umami:report:{id}:{range:?}");
        cache::remember(&key, 10.minutes(), async || {
            let to = laravel::now().timestamp().as_second();
            self.between(id, to - range.hours() * HOUR, to).await
        })
        .await
    }

    /// The visitors between two times, in seconds, asked afresh.
    pub async fn between(&self, id: &str, from: i64, to: i64) -> laravel::Result<Report> {
        self.fresh(id, from, to).await.map_err(laravel::Error::msg)
    }

    async fn fresh(&self, id: &str, from: i64, to: i64) -> Result<Report, String> {
        let id = segment(id)?;
        let period = json!({ "startAt": from * 1000, "endAt": to * 1000 });
        let top = async |kind: &str| -> Result<Vec<Counted>, String> {
            let mut query = period.clone();
            query["type"] = json!(kind);
            query["limit"] = json!(LISTED);
            let rows = self.get(&format!("/websites/{id}/metrics"), query).await?;
            let rows = rows.as_array().cloned().unwrap_or_default();
            Ok(rows
                .iter()
                .filter_map(|row| {
                    let name = row["x"].as_str().filter(|name| !name.is_empty())?;
                    Some(Counted {
                        name: name.to_string(),
                        visitors: number(&row["y"]),
                    })
                })
                .collect())
        };
        let stats = format!("/websites/{id}/stats");
        let (stats, pages, referrers) = futures_util::try_join!(
            self.get(&stats, period.clone()),
            top("path"),
            top("referrer"),
        )?;
        let visits = number(&stats["visits"]);
        let per_visit = |total: i64| (visits > 0).then(|| (total + visits / 2) / visits);
        Ok(Report {
            visitors: number(&stats["visitors"]),
            visits,
            pageviews: number(&stats["pageviews"]),
            bounce_rate: per_visit(number(&stats["bounces"]) * 100),
            visit_seconds: per_visit(number(&stats["totaltime"])),
            previous_visitors: number(&stats["comparison"]["visitors"]),
            previous_pageviews: number(&stats["comparison"]["pageviews"]),
            pages,
            referrers,
        })
    }
}

/// An ID goes in a path, so it may only hold what Umami's IDs do.
fn segment(id: &str) -> Result<&str, String> {
    match !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        true => Ok(id),
        false => Err("That isn't the ID of an Umami site.".into()),
    }
}

fn attribute(text: &str) -> String {
    html_escape::encode_double_quoted_attribute(text).into_owned()
}

/// The tag for a site's production pages, when it's linked and Umami is
/// connected.
pub async fn tag_for(site: &Site) -> laravel::Result<Option<(String, String)>> {
    let Some(link) = site_services::link(site.id, site_services::Service::Umami).await? else {
        return Ok(None);
    };
    let Some(settings) = integrations::get::<Settings>().await? else {
        return Ok(None);
    };
    let tag = settings.tag(&link.external_id, site.domain.as_deref());
    Ok(Some((link.external_id, tag)))
}

/// Puts the tag in the head of every page under `root` that doesn't name the
/// Umami site itself already, and returns how many got it.
pub fn add_tag(root: &Path, id: &str, tag: &str) -> Result<usize, String> {
    let mut added = 0;
    let files = crate::static_host::served_files(root).map_err(|error| error.to_string())?;
    for (url, path) in files {
        if !(url.ends_with(".html") || url.ends_with(".htm")) {
            continue;
        }
        let page = std::fs::read(&path).map_err(|error| format!("{url}: {error}"))?;
        if let Some(page) = tagged(&page, id, tag) {
            std::fs::write(&path, page).map_err(|error| format!("{url}: {error}"))?;
            added += 1;
        }
    }
    Ok(added)
}

/// The page with the tag at the end of its head. Bytes, because a page
/// needn't be UTF-8.
fn tagged(page: &[u8], id: &str, tag: &str) -> Option<Vec<u8>> {
    if page.windows(id.len()).any(|part| part == id.as_bytes()) {
        return None;
    }
    let end = b"</head>";
    let at = page
        .windows(end.len())
        .position(|part| part.eq_ignore_ascii_case(end))?;
    Some([&page[..at], tag.as_bytes(), &page[at..]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tag_goes_in_the_head_once() {
        let tag = "<script data-website-id=\"ab-1\"></script>";
        let page = tagged(b"<HEAD><title>\xff</title></HEAD><body>", "ab-1", tag).expect("a head");
        let wanted = [
            b"<HEAD><title>\xff</title>".as_slice(),
            tag.as_bytes(),
            b"</HEAD><body>",
        ]
        .concat();
        assert_eq!(page, wanted);
        assert_eq!(tagged(&page, "ab-1", tag), None, "it has it already");
        assert_eq!(tagged(b"<p>a fragment</p>", "ab-1", tag), None);
    }

    #[test]
    fn a_path_in_an_id_is_refused() {
        assert!(segment("0b6c-9").is_ok());
        assert!(segment("../users").is_err());
        assert!(segment("").is_err());
    }
}
