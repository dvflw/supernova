//! Trivy's reports on Next.js images. The build MicroVM scans each image for
//! known critical and high vulnerabilities before it deploys
//! (`deploy/builder/sn-build`); the report is shown on the deployment page.
//! Report only: a finding never stops a deploy, and a scan that doesn't
//! finish just leaves the deployment without one.

use std::collections::BTreeSet;

use laravel::db::{self, FromRow, Json, col, values};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// The most findings kept per scan. The counts cover them all.
pub const MAX_FINDINGS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Such as CVE-2025-29927.
    pub id: String,
    pub package: String,
    pub installed: String,
    /// The first version with a fix, when there is one.
    pub fixed: Option<String>,
    /// CRITICAL or HIGH.
    pub severity: String,
    pub title: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub critical: i32,
    pub high: i32,
    pub findings: Vec<Finding>,
}

impl Summary {
    /// One line for the build log.
    pub fn line(&self) -> String {
        if self.critical == 0 && self.high == 0 {
            return "Security scan: no known critical or high vulnerabilities".into();
        }
        format!(
            "Security scan: {} critical, {} high. The deployment page lists them.",
            self.critical, self.high
        )
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ImageScan {
    pub id: i64,
    pub deployment_id: i64,
    pub critical: i32,
    pub high: i32,
    pub findings: Json<Vec<Finding>>,
    pub created_at: Timestamp,
}

#[derive(Deserialize)]
struct Report {
    #[serde(rename = "Results", default)]
    results: Vec<ReportResult>,
}

#[derive(Deserialize)]
struct ReportResult {
    #[serde(rename = "Vulnerabilities", default)]
    vulnerabilities: Vec<Vulnerability>,
}

#[derive(Deserialize)]
struct Vulnerability {
    #[serde(rename = "VulnerabilityID")]
    id: String,
    #[serde(rename = "PkgName")]
    package: String,
    #[serde(rename = "InstalledVersion", default)]
    installed: String,
    #[serde(rename = "FixedVersion")]
    fixed: Option<String>,
    #[serde(rename = "Severity")]
    severity: String,
    #[serde(rename = "Title")]
    title: Option<String>,
    #[serde(rename = "PrimaryURL")]
    url: Option<String>,
}

/// Reads Trivy's JSON report. The same vulnerability in the same package
/// version counts once, even where the image holds several copies (npm
/// bundles its own dependencies, for one).
pub fn summarize(report: &[u8]) -> Result<Summary, String> {
    let report: Report = serde_json::from_slice(report)
        .map_err(|error| format!("Couldn't read the scan report: {error}"))?;

    let mut seen = BTreeSet::new();
    let mut findings: Vec<Finding> = report
        .results
        .into_iter()
        .flat_map(|result| result.vulnerabilities)
        .filter(|v| matches!(v.severity.as_str(), "CRITICAL" | "HIGH"))
        .filter(|v| seen.insert((v.id.clone(), v.package.clone(), v.installed.clone())))
        .map(|v| Finding {
            id: v.id,
            package: v.package,
            installed: v.installed,
            fixed: v.fixed.filter(|fixed| !fixed.is_empty()),
            severity: v.severity,
            title: v.title,
            url: v.url.filter(|url| url.starts_with("https://")),
        })
        .collect();

    let critical = findings.iter().filter(|f| f.severity == "CRITICAL").count() as i32;
    let high = findings.len() as i32 - critical;

    // Critical first, then the ones a version bump fixes.
    findings.sort_by(|a, b| {
        (
            b.severity == "CRITICAL",
            b.fixed.is_some(),
            &a.package,
            &a.id,
        )
            .cmp(&(
                a.severity == "CRITICAL",
                a.fixed.is_some(),
                &b.package,
                &b.id,
            ))
    });
    findings.truncate(MAX_FINDINGS);

    Ok(Summary {
        critical,
        high,
        findings,
    })
}

/// Keeps a deployment's scan, replacing one from an earlier attempt.
pub async fn record(deployment_id: i64, summary: &Summary) -> laravel::Result<()> {
    let now = Timestamp::now();
    db::table("image_scans")
        .filter(col("deployment_id").eq(deployment_id))
        .delete()
        .await?;
    db::table("image_scans")
        .insert(values! {
            deployment_id: deployment_id,
            critical: summary.critical,
            high: summary.high,
            findings: Json(summary.findings.clone()),
            created_at: now,
            updated_at: now,
        })
        .await?;
    Ok(())
}

/// The scan of a deployment's image, if it has one.
pub async fn for_deployment(deployment_id: i64) -> laravel::Result<Option<ImageScan>> {
    db::table("image_scans")
        .filter(col("deployment_id").eq(deployment_id))
        .first()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vulnerability(id: &str, package: &str, severity: &str, fixed: &str) -> serde_json::Value {
        serde_json::json!({
            "VulnerabilityID": id,
            "PkgName": package,
            "InstalledVersion": "1.0.0",
            "FixedVersion": fixed,
            "Severity": severity,
            "Title": format!("{package} is broken"),
            "PrimaryURL": format!("https://avd.aquasec.com/nvd/{id}"),
        })
    }

    #[test]
    fn findings_are_counted_once_and_ordered_by_severity() {
        let report = serde_json::json!({
            "Results": [
                { "Target": "debian", "Vulnerabilities": [
                    vulnerability("CVE-1", "openssl", "HIGH", ""),
                ]},
                { "Target": "Node.js", "Vulnerabilities": [
                    vulnerability("CVE-2", "tar", "HIGH", "7.5.4"),
                    vulnerability("CVE-2", "tar", "HIGH", "7.5.4"),
                    vulnerability("CVE-3", "next", "CRITICAL", "15.2.3"),
                    vulnerability("CVE-4", "left-pad", "MEDIUM", "1.1.0"),
                ]},
                { "Target": "app/package.json" },
            ]
        });

        let summary = summarize(report.to_string().as_bytes()).unwrap();

        assert_eq!((summary.critical, summary.high), (1, 2));
        let order: Vec<_> = summary.findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(order, ["CVE-3", "CVE-2", "CVE-1"]);
        assert_eq!(summary.findings[2].fixed, None);
        assert_eq!(
            summary.line(),
            "Security scan: 1 critical, 2 high. The deployment page lists them."
        );
    }

    #[test]
    fn a_clean_image_says_so() {
        let summary = summarize(br#"{"Results":[{"Target":"debian"}]}"#).unwrap();
        assert_eq!(summary.findings.len(), 0);
        assert!(summary.line().contains("no known"));
    }

    #[test]
    fn only_https_links_are_kept() {
        let mut v = vulnerability("CVE-5", "x", "HIGH", "");
        v["PrimaryURL"] = "javascript:alert(1)".into();
        let report = serde_json::json!({ "Results": [{ "Vulnerabilities": [v] }] });
        let summary = summarize(report.to_string().as_bytes()).unwrap();
        assert_eq!(summary.findings[0].url, None);
    }

    #[test]
    fn a_broken_report_is_an_error() {
        assert!(summarize(b"not json").is_err());
    }
}
