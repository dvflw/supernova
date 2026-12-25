//! The edge policy as Cloudflare rules: a WAF custom rule that blocks
//! vulnerability scanners, one rate-limiting rule, and cache rules for Next.js
//! hosts. Every rule carries a `ref` starting with `supernova_`, so Supernova
//! can find, update and remove its own rules and leave everything else in the
//! zone as it is.
//!
//! The rules fit the Cloudflare Free plan: custom rules may use any field,
//! rate-limiting rules only the path and verified-bot fields, a 10 second
//! period and a 10 second block.

use laravel::model::update;
use serde_json::{Value, json};

use super::{Cloudflare, Error};
use crate::edge_policy::{EdgeState, Hosts, Part, PartState, Status, Toggle};
use crate::models::Zone;

const BOT_PERMISSION: &str = "Bot Management: Edit";

/// Starts the `ref` of every rule Supernova manages.
pub const REF_PREFIX: &str = "supernova_";

/// Requests one visitor (one IP, at one Cloudflare data centre) may make in
/// 10 seconds before being blocked for 10 seconds. Generous on purpose: it's
/// meant to stop floods, not busy readers.
pub const RATE_LIMIT_REQUESTS: u32 = 100;

/// The ruleset phase the part's rules live in.
fn phase(part: Part) -> &'static str {
    match part {
        Part::Firewall => "http_request_firewall_custom",
        Part::RateLimit => "http_ratelimit",
        Part::Cache => "http_request_cache_settings",
    }
}

/// The token permission the part needs, as Cloudflare names it.
fn permission(part: Part) -> &'static str {
    match part {
        Part::Firewall | Part::RateLimit => "Zone WAF: Edit",
        Part::Cache => "Cache Rules: Edit",
    }
}

/// Supernova's rules for `part`, in the order they go into the phase.
/// Empty when the part has nothing to cover.
pub fn rules(part: Part, hosts: &Hosts) -> Vec<Value> {
    match part {
        Part::Firewall if !hosts.sites.is_empty() => vec![json!({
            "ref": "supernova_block_scanners",
            "description": "Supernova: block vulnerability scanners",
            "expression": format!(
                "(http.host in {}) and (ends_with(lower(http.request.uri.path), \".php\") \
                 or starts_with(lower(http.request.uri.path), \"/wp-admin\") \
                 or starts_with(http.request.uri.path, \"/.env\") \
                 or starts_with(http.request.uri.path, \"/.git\"))",
                host_set(&hosts.sites)
            ),
            "action": "block",
            "enabled": true,
        })],
        Part::RateLimit if !hosts.sites.is_empty() => vec![json!({
            "ref": "supernova_rate_limit",
            "description": "Supernova: rate limit each visitor",
            // Free plans can't match on the host, so this covers the whole
            // zone. Next.js assets and images are left out: one page can
            // load dozens of them.
            "expression": "(not starts_with(http.request.uri.path, \"/_next/\") \
                           and not cf.bot_management.verified_bot)",
            "action": "block",
            "ratelimit": {
                "characteristics": ["cf.colo.id", "ip.src"],
                "period": 10,
                "requests_per_period": RATE_LIMIT_REQUESTS,
                "mitigation_timeout": 10,
            },
            "enabled": true,
        })],
        Part::Cache if !hosts.nextjs.is_empty() => {
            let hosts = host_set(&hosts.nextjs);
            vec![
                json!({
                    "ref": "supernova_cache_next_assets",
                    "description": "Supernova: cache Next.js assets and images",
                    // Only built assets and images: /_next/data/ carries page
                    // props, so it goes through the pages rule below and its
                    // draft-mode exclusions.
                    // Cloudflare caches .js and .css on its own, but not
                    // optimised images (/_next/image has no extension). Both
                    // follow the Cache-Control that Next.js sends: a year for
                    // hashed assets, minimumCacheTTL for images.
                    "expression": format!(
                        "(http.host in {hosts} and (starts_with(http.request.uri.path, \"/_next/static/\") \
                         or starts_with(http.request.uri.path, \"/_next/image\")))"
                    ),
                    "action": "set_cache_settings",
                    "action_parameters": {
                        "cache": true,
                        "edge_ttl": { "mode": "respect_origin" },
                        "browser_ttl": { "mode": "respect_origin" },
                    },
                    "enabled": true,
                }),
                json!({
                    "ref": "supernova_cache_next_pages",
                    "description": "Supernova: cache Next.js pages the app marks as cacheable",
                    // Pages are only kept when Next.js says so (static and ISR
                    // pages send s-maxage; dynamic ones send no-store). API
                    // routes, React Server Component requests and draft mode
                    // always go to the app. Without `browser_ttl`, a zone's own
                    // setting (4 hours by default) tells browsers to keep
                    // pages that long, so visitors miss new deploys.
                    "expression": format!(
                        "(http.host in {hosts} \
                         and not starts_with(http.request.uri.path, \"/api/\") \
                         and not http.request.uri.query contains \"_rsc=\" \
                         and not http.cookie contains \"__prerender_bypass\" \
                         and not http.cookie contains \"__next_preview_data\")"
                    ),
                    "action": "set_cache_settings",
                    "action_parameters": {
                        "cache": true,
                        "edge_ttl": { "mode": "respect_origin" },
                        "browser_ttl": { "mode": "respect_origin" },
                    },
                    "enabled": true,
                }),
            ]
        }
        _ => Vec::new(),
    }
}

/// `{"a.com" "b.com"}`, sorted, for an `in` expression.
fn host_set(hosts: &[String]) -> String {
    let mut hosts: Vec<String> = hosts
        .iter()
        .map(|host| host.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect();
    hosts.sort();
    hosts.dedup();
    let quoted: Vec<String> = hosts.iter().map(|host| format!("\"{host}\"")).collect();
    format!("{{{}}}", quoted.join(" "))
}

pub fn is_ours(rule: &Value) -> bool {
    rule["ref"]
        .as_str()
        .is_some_and(|reference| reference.starts_with(REF_PREFIX))
}

/// Compares Supernova's rules for a part with the phase's current rules.
pub fn status(ours: &[Value], existing: &[Value]) -> Status {
    let present: Vec<&Value> = existing.iter().filter(|rule| is_ours(rule)).collect();

    if ours.is_empty() {
        return if present.is_empty() {
            Status::NotNeeded
        } else {
            Status::Outdated
        };
    }
    if present.is_empty() {
        return Status::Off;
    }

    let matches = present.len() == ours.len()
        && ours.iter().all(|rule| {
            present
                .iter()
                .any(|current| current["ref"] == rule["ref"] && same_rule(current, rule))
        });

    if matches {
        Status::Applied
    } else {
        Status::Outdated
    }
}

/// Whether two rules do the same thing, ignoring fields Cloudflare adds
/// (`id`, `version`, `last_updated`) and defaults it fills in.
fn same_rule(current: &Value, wanted: &Value) -> bool {
    ["expression", "action", "description"]
        .iter()
        .all(|field| current[field] == wanted[field])
        && current["enabled"].as_bool().unwrap_or(true)
            == wanted["enabled"].as_bool().unwrap_or(true)
        && contains(&current["action_parameters"], &wanted["action_parameters"])
        && contains(&current["ratelimit"], &wanted["ratelimit"])
}

/// Whether `current` has every value in `wanted` (Cloudflare may add more).
fn contains(current: &Value, wanted: &Value) -> bool {
    match (current, wanted) {
        (_, Value::Null) => true,
        (Value::Object(current), Value::Object(wanted)) => wanted
            .iter()
            .all(|(key, value)| contains(current.get(key).unwrap_or(&Value::Null), value)),
        _ => current == wanted,
    }
}

/// Why a part couldn't be applied.
#[derive(Debug, PartialEq)]
pub struct Conflict(pub String);

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The phase's rules with Supernova's replaced by `ours`, keeping every
/// other rule as it is. Pass no rules to remove Supernova's.
///
/// Custom firewall rules stop at the first block, so Supernova's go last
/// and the zone's own rules (such as a Skip for a partner's IP) run first.
/// Cache rules combine, with later rules winning, so Supernova's go first
/// and the zone's own settings win where they overlap.
pub fn merge(part: Part, existing: Vec<Value>, ours: Vec<Value>) -> Result<Vec<Value>, Conflict> {
    let theirs: Vec<Value> = existing
        .into_iter()
        .filter(|rule| !is_ours(rule))
        .map(writable)
        .collect();

    if part == Part::RateLimit && !ours.is_empty() && !theirs.is_empty() {
        return Err(Conflict(
            "This zone already has its own rate-limiting rule, and the Free plan allows one. \
             Remove it in the Cloudflare dashboard first, or leave this part off."
                .into(),
        ));
    }

    Ok(match part {
        Part::Cache => ours.into_iter().chain(theirs).collect(),
        Part::Firewall | Part::RateLimit => theirs.into_iter().chain(ours).collect(),
    })
}

/// A rule as it can be sent back: without the fields Cloudflare sets.
fn writable(mut rule: Value) -> Value {
    if let Value::Object(fields) = &mut rule {
        for field in ["version", "last_updated", "categories"] {
            fields.remove(field);
        }
    }
    rule
}

/// Asks Cloudflare, all at once, how the zone compares with the policy.
pub async fn state(cloudflare: &Cloudflare, zone: &Zone, hosts: Hosts) -> EdgeState {
    let id = zone.external_id.as_str();

    let (firewall, rate_limit, cache, level, fight_mode) = futures_util::join!(
        cloudflare.phase_rules(id, phase(Part::Firewall)),
        cloudflare.phase_rules(id, phase(Part::RateLimit)),
        cloudflare.phase_rules(id, phase(Part::Cache)),
        cloudflare.security_level(id),
        cloudflare.bot_fight_mode(id),
    );

    let parts = [
        (Part::Firewall, firewall),
        (Part::RateLimit, rate_limit),
        (Part::Cache, cache),
    ]
    .into_iter()
    .map(|(part, existing)| {
        let rules = rules(part, &hosts);
        match existing {
            Ok(existing) => PartState {
                key: part,
                label: part.label(),
                permission: permission(part),
                status: Some(status(&rules, &existing)),
                other_rules: existing.iter().filter(|rule| !is_ours(rule)).count(),
                rules,
                error: None,
            },
            Err(error) => PartState {
                key: part,
                label: part.label(),
                permission: permission(part),
                status: None,
                other_rules: 0,
                rules,
                error: Some(explain(&error, permission(part))),
            },
        }
    })
    .collect();

    EdgeState {
        parts,
        under_attack: match level {
            Ok(level) => Toggle {
                on: Some(level == "under_attack"),
                error: None,
            },
            Err(error) => Toggle {
                on: None,
                error: Some(explain(&error, "Zone Settings: Edit")),
            },
        },
        bot_fight_mode: match fight_mode {
            Ok(on) => Toggle {
                on: Some(on),
                error: None,
            },
            Err(error) => Toggle {
                on: None,
                error: Some(explain(&error, BOT_PERMISSION)),
            },
        },
        hosts: hosts.sites,
        nextjs_hosts: hosts.nextjs,
    }
}

/// An error in words, naming the permission when the token lacks it.
fn explain(error: &Error, permission: &str) -> String {
    if error.is_forbidden() {
        format!("The account's API token needs the {permission} permission.")
    } else {
        error.to_string()
    }
}

/// Writes Supernova's rules for `part` to the zone (none removes them).
/// Returns how many of Supernova's rules the phase now has.
pub async fn write(
    cloudflare: &Cloudflare,
    zone: &Zone,
    hosts: &Hosts,
    part: Part,
    on: bool,
) -> Result<usize, String> {
    let ours = if on { rules(part, hosts) } else { Vec::new() };
    if on && ours.is_empty() {
        return Err(match part {
            Part::Cache => "No Next.js sites use this zone, so there is nothing to cache.".into(),
            _ => "No Supernova sites use this zone yet.".into(),
        });
    }

    let existing = cloudflare
        .phase_rules(&zone.external_id, phase(part))
        .await
        .map_err(|error| explain(&error, permission(part)))?;
    let count = ours.len();
    let merged = merge(part, existing, ours).map_err(|conflict| conflict.0)?;

    cloudflare
        .set_phase_rules(&zone.external_id, phase(part), merged)
        .await
        .map_err(|error| explain(&error, permission(part)))?;

    Ok(count)
}

/// Turns Under Attack mode on or off. Turning it on remembers the zone's
/// level, and turning it off restores that level (medium if unknown).
pub async fn set_under_attack(
    cloudflare: &Cloudflare,
    zone: &mut Zone,
    on: bool,
) -> Result<(), String> {
    let id = zone.external_id.clone();
    let permission = "Zone Settings: Edit";
    let current = cloudflare
        .security_level(&id)
        .await
        .map_err(|error| explain(&error, permission))?;

    if on {
        if current == "under_attack" {
            return Ok(());
        }
        cloudflare
            .set_security_level(&id, "under_attack")
            .await
            .map_err(|error| explain(&error, permission))?;
        let previous_security_level = Some(current);
        update!(zone {
            previous_security_level
        })
        .await
        .map_err(|error| error.to_string())?;
    } else {
        if current == "under_attack" {
            let level = zone
                .previous_security_level
                .clone()
                .unwrap_or_else(|| "medium".into());
            cloudflare
                .set_security_level(&id, &level)
                .await
                .map_err(|error| explain(&error, permission))?;
        }
        let previous_security_level: Option<String> = None;
        update!(zone {
            previous_security_level
        })
        .await
        .map_err(|error| error.to_string())?;
    }

    Ok(())
}

/// Turns Bot Fight Mode on or off.
pub async fn set_bot_fight_mode(
    cloudflare: &Cloudflare,
    zone: &Zone,
    on: bool,
) -> Result<(), String> {
    cloudflare
        .set_bot_fight_mode(&zone.external_id, on)
        .await
        .map_err(|error| explain(&error, BOT_PERMISSION))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Hosts {
        Hosts {
            sites: vec!["www.example.com".into(), "Shop.Example.com.".into()],
            nextjs: vec!["shop.example.com".into()],
        }
    }

    #[test]
    fn rules_cover_only_supernova_hosts() {
        let firewall = rules(Part::Firewall, &hosts());
        assert_eq!(firewall.len(), 1);
        let expression = firewall[0]["expression"].as_str().unwrap();
        assert!(expression.starts_with(r#"(http.host in {"shop.example.com" "www.example.com"})"#));

        let cache = rules(Part::Cache, &hosts());
        assert_eq!(cache.len(), 2);
        // Browsers follow the app's header, not the zone's 4 hour default.
        for rule in &cache {
            assert_eq!(
                rule["action_parameters"]["browser_ttl"]["mode"],
                "respect_origin"
            );
        }
        assert!(
            cache[1]["expression"]
                .as_str()
                .unwrap()
                .starts_with(r#"(http.host in {"shop.example.com"}"#)
        );

        // Page props (/_next/data/) only get the pages rule, which leaves
        // draft mode out.
        let assets = cache[0]["expression"].as_str().unwrap();
        assert!(assets.contains("/_next/static/") && !assets.contains("\"/_next/\""));
        assert!(
            cache[1]["expression"]
                .as_str()
                .unwrap()
                .contains("__prerender_bypass")
        );

        // No Next.js sites: no cache rules. No sites: nothing at all.
        let static_only = Hosts {
            sites: vec!["www.example.com".into()],
            nextjs: vec![],
        };
        assert!(rules(Part::Cache, &static_only).is_empty());
        for part in Part::ALL {
            assert!(rules(part, &Hosts::default()).is_empty());
        }
    }

    #[test]
    fn merging_keeps_the_zones_own_rules() {
        let theirs = json!({ "id": "r1", "ref": "r1", "version": "3", "last_updated": "x",
            "expression": "ip.src eq 192.0.2.1", "action": "skip" });
        let old_ours = json!({ "id": "r2", "ref": "supernova_block_scanners", "expression": "old", "action": "block" });
        let ours = rules(Part::Firewall, &hosts());

        let merged = merge(Part::Firewall, vec![old_ours, theirs.clone()], ours.clone()).unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["id"], "r1");
        assert!(merged[0].get("version").is_none());
        assert_eq!(merged[1], ours[0]);

        // Cache rules go first so the zone's own rules win.
        let merged = merge(
            Part::Cache,
            vec![theirs.clone()],
            rules(Part::Cache, &hosts()),
        )
        .unwrap();
        assert_eq!(merged.last().unwrap()["id"], "r1");

        // Removing leaves only theirs.
        let removed = merge(Part::Firewall, merged, vec![]).unwrap();
        assert_eq!(removed.len(), 1);

        // Free zones get one rate-limiting rule; don't replace someone's.
        assert!(
            merge(
                Part::RateLimit,
                vec![theirs],
                rules(Part::RateLimit, &hosts())
            )
            .is_err()
        );
    }

    #[test]
    fn status_compares_what_the_zone_has() {
        let ours = rules(Part::Firewall, &hosts());
        assert_eq!(status(&ours, &[]), Status::Off);

        // Cloudflare adds ids and versions; they don't count as changes.
        let mut stored = ours[0].clone();
        stored["id"] = json!("abc");
        stored["version"] = json!("1");
        assert_eq!(status(&ours, &[stored.clone()]), Status::Applied);

        // A new site changes the host list.
        let more = Hosts {
            sites: vec!["new.example.com".into()],
            nextjs: vec![],
        };
        assert_eq!(
            status(&rules(Part::Firewall, &more), &[stored.clone()]),
            Status::Outdated
        );
        assert_eq!(status(&[], &[stored]), Status::Outdated);
        assert_eq!(status(&[], &[]), Status::NotNeeded);
    }
}
