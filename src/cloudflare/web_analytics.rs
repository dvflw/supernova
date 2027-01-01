//! Cloudflare Web Analytics: what visitors' own browsers report, such as
//! page views and the Core Web Vitals. It's free and sets no cookies. Unlike
//! the traffic numbers it belongs to an account, not a zone, and only counts
//! pages that carry Cloudflare's small script, which Cloudflare adds by
//! itself to a zone's proxied pages while the zone's switch is on.

use serde_json::{Value, json};

use super::{Cloudflare, Error, Result, probe, send, total_pages};
use crate::cloud::{DailyVisitors, PageVitals, VisitorReport, VisitorSwitch, Vitals};

/// The 75th percentile is what Google judges a page by.
const P75: &str =
    "quantiles { largestContentfulPaintP75 interactionToNextPaintP75 cumulativeLayoutShiftP75 }";

/// The pages a report lists.
const PAGES: usize = 10;

/// Real visitors of `hosts` from `start` (inclusive) to `end`, both RFC 3339.
/// Values are JSON strings, which are valid GraphQL strings.
fn filter(hosts: &[String], start: &str, end: &str) -> String {
    let quoted = |value: &str| Value::from(value).to_string();
    let hosts: Vec<String> = hosts.iter().map(|host| quoted(host)).collect();
    format!(
        "{{ datetime_geq: {}, datetime_lt: {}, requestHost_in: [{}], bot: 0 }}",
        quoted(start),
        quoted(end),
        hosts.join(", "),
    )
}

/// Cloudflare measures times in microseconds, and answers 0 or less when
/// nobody's browser reported one.
fn vitals(group: &Value) -> Vitals {
    let quantiles = &group["quantiles"];
    let samples = group["count"].as_i64().unwrap_or(0);
    let ms = |name: &str| {
        quantiles[name]
            .as_f64()
            .filter(|micros| *micros > 0.0)
            .map(|micros| (micros / 1000.0).round() as i32)
    };
    Vitals {
        samples,
        lcp_ms: ms("largestContentfulPaintP75"),
        inp_ms: ms("interactionToNextPaintP75"),
        // A page that never shifts scores a perfect 0.
        cls: quantiles["cumulativeLayoutShiftP75"]
            .as_f64()
            .filter(|score| *score >= 0.0 && samples > 0)
            .map(|score| (score * 1000.0).round() / 1000.0),
    }
}

/// A zone's entry in the account's list of Web Analytics sites.
struct Entry {
    id: String,
    on: bool,
}

impl Cloudflare {
    /// Runs a GraphQL query against the account and returns its `accounts[0]`.
    async fn account_graphql(&self, account_id: &str, body: &str) -> Result<Value> {
        let query = format!(
            "query($account: string!) {{ viewer {{ accounts(filter: {{ accountTag: $account }}) {{ {body} }} }} }}"
        );
        let data = self
            .graphql(&query, json!({ "account": account_id }))
            .await?;
        Ok(data["viewer"]["accounts"][0].clone())
    }

    /// Page views, visits and Web Vitals of `hosts` per host and day (UTC).
    pub async fn daily_visitors(
        &self,
        account_id: &str,
        hosts: &[String],
        start: &str,
        end: &str,
    ) -> Result<Vec<DailyVisitors>> {
        if hosts.is_empty() {
            return Ok(Vec::new());
        }
        let filter = filter(hosts, start, end);
        let by_day = "dimensions { date requestHost }";
        let account = self
            .account_graphql(
                account_id,
                &format!(
                    "views: rumPageloadEventsAdaptiveGroups(limit: 10000, filter: {filter}) {{ count sum {{ visits }} {by_day} }} \
                     vitals: rumWebVitalsEventsAdaptiveGroups(limit: 10000, filter: {filter}) {{ count {P75} {by_day} }}"
                ),
            )
            .await?;

        let mut rows: std::collections::BTreeMap<(String, String), DailyVisitors> =
            Default::default();
        for alias in ["views", "vitals"] {
            for group in account[alias].as_array().into_iter().flatten() {
                let name = |dimension: &str| {
                    group["dimensions"][dimension]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                };
                let (host, day) = (name("requestHost"), name("date"));
                if host.is_empty() || day.is_empty() {
                    continue;
                }
                let row =
                    rows.entry((host.clone(), day.clone()))
                        .or_insert_with(|| DailyVisitors {
                            host,
                            day,
                            ..Default::default()
                        });
                if alias == "views" {
                    row.views = group["count"].as_i64().unwrap_or(0);
                    row.visits = group["sum"]["visits"].as_i64().unwrap_or(0);
                } else {
                    row.vitals = vitals(group);
                }
            }
        }
        Ok(rows.into_values().collect())
    }

    /// `host`'s page views, visits and Web Vitals from `start` to `end`, with
    /// the vitals of its most viewed pages.
    pub async fn visitor_report(
        &self,
        account_id: &str,
        host: &str,
        start: &str,
        end: &str,
    ) -> Result<VisitorReport> {
        let filter = filter(&[host.to_ascii_lowercase()], start, end);
        let account = self
            .account_graphql(
                account_id,
                &format!(
                    "views: rumPageloadEventsAdaptiveGroups(limit: 1, filter: {filter}) {{ count sum {{ visits }} }} \
                     vitals: rumWebVitalsEventsAdaptiveGroups(limit: 1, filter: {filter}) {{ count {P75} }} \
                     pages: rumWebVitalsEventsAdaptiveGroups(limit: {PAGES}, orderBy: [count_DESC], filter: {filter}) {{ count {P75} dimensions {{ requestPath }} }}"
                ),
            )
            .await?;

        Ok(VisitorReport {
            views: account["views"][0]["count"].as_i64().unwrap_or(0),
            visits: account["views"][0]["sum"]["visits"].as_i64().unwrap_or(0),
            vitals: vitals(&account["vitals"][0]),
            pages: account["pages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|group| {
                    Some(PageVitals {
                        path: group["dimensions"]["requestPath"].as_str()?.to_string(),
                        vitals: vitals(group),
                    })
                })
                .collect(),
        })
    }

    /// The zone's Web Analytics entry, if it was ever turned on.
    async fn web_analytics_entry(&self, account_id: &str, zone_id: &str) -> Result<Option<Entry>> {
        let mut page = 1;
        loop {
            let envelope = send::<Vec<Value>>(
                self.request()
                    .get("/accounts/{account}/rum/site_info/list")
                    .url_parameters([("account", account_id)])
                    .query(json!({ "per_page": 50, "page": page })),
            )
            .await?;
            let found = envelope
                .result
                .iter()
                .find(|entry| entry["ruleset"]["zone_tag"] == zone_id);
            if let Some(entry) = found {
                let id = entry["site_tag"].as_str().unwrap_or_default().to_string();
                let on = entry["auto_install"] == true && entry["ruleset"]["enabled"] != false;
                return Ok(Some(Entry { id, on }));
            }
            if page >= total_pages(&envelope.result_info) {
                return Ok(None);
            }
            page += 1;
        }
    }

    /// Whether Cloudflare adds its script to the zone's pages by itself.
    pub async fn web_analytics(&self, account_id: &str, zone_id: &str) -> Result<VisitorSwitch> {
        let entry = self.web_analytics_entry(account_id, zone_id).await?;
        Ok(match entry {
            Some(Entry { on: true, .. }) => VisitorSwitch::On,
            _ => VisitorSwitch::Off,
        })
    }

    /// Turns that on or off, for every proxied hostname in the zone.
    pub async fn set_web_analytics(&self, account_id: &str, zone_id: &str, on: bool) -> Result<()> {
        let entry = self.web_analytics_entry(account_id, zone_id).await?;
        let request = match entry {
            Some(entry) => self
                .request()
                .put("/accounts/{account}/rum/site_info/{site}")
                .url_parameters([("account", account_id), ("site", &entry.id)])
                .json(json!({ "auto_install": true, "enabled": on, "zone_tag": zone_id })),
            None if on => self
                .request()
                .post("/accounts/{account}/rum/site_info")
                .url_parameters([("account", account_id)])
                .json(json!({ "auto_install": true, "zone_tag": zone_id })),
            None => return Ok(()),
        };
        send::<Value>(request).await.map(|_| ())
    }

    /// Asks for the account's page views of the last hour.
    pub(super) async fn account_analytics_probe(&self, account_id: &str) -> Result<()> {
        let now = laravel::time::Timestamp::now().as_second();
        let time = |second: i64| {
            laravel::time::Timestamp::from_second(second)
                .map(|at| at.to_string())
                .map_err(|error| Error::Unreachable(error.to_string()))
        };
        let filter = format!(
            "{{ datetime_geq: \"{}\", datetime_lt: \"{}\" }}",
            time(now - 3600)?,
            time(now)?
        );
        self.account_graphql(
            account_id,
            &format!("rumPageloadEventsAdaptiveGroups(limit: 1, filter: {filter}) {{ count }}"),
        )
        .await
        .map(|_| ())
    }

    /// Changes an entry that can't exist, so nothing changes.
    pub(super) async fn web_analytics_probe(&self, account_id: &str) -> Result<()> {
        probe(
            self.request()
                .put("/accounts/{account}/rum/site_info/{site}")
                .url_parameters([
                    ("account", account_id),
                    ("site", "00000000000000000000000000000000"),
                ])
                .json(json!({ "auto_install": "permission-check" })),
        )
        .await
    }
}
