//! The comment on a pull request that links its previews: one per pull
//! request, listing every site built from it, edited as each one goes along.

use laravel::db::{self, FromRow, col, values};

use crate::models::{Deployment, DeploymentStatus, Site};
use crate::support::exclusive;

/// One site's line in the comment.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub site: String,
    pub status: DeploymentStatus,
    pub preview_url: Option<String>,
    pub log_url: String,
    pub commit: String,
    /// Why it failed, if it did.
    pub error: Option<String>,
}

/// Brings the pull request's comment up to date with its newest previews.
pub async fn refresh(
    token: &str,
    repository: &str,
    pull_request: i32,
    installation_id: i64,
) -> laravel::Result<()> {
    let repository = repository.to_ascii_lowercase();
    // Two previews finishing together must not post two comments.
    let lock = format!("pr-comment:{repository}:{pull_request}");
    exclusive(&lock, async {
        let lines = lines(&repository, pull_request, installation_id).await?;
        if lines.is_empty() {
            return Ok(());
        }
        let text = body(&lines);
        let known: Option<i64> = db::table("pull_request_comments")
            .filter(col("repository").eq(repository.as_str()))
            .filter(col("pull_request").eq(pull_request))
            .value("comment_id")
            .await?;
        if let Some(id) = known
            && crate::github::edit_comment(token, &repository, id, &text).await?
        {
            return Ok(());
        }
        // None yet, or someone deleted it.
        let id = crate::github::create_comment(token, &repository, pull_request, &text).await?;
        db::table("pull_request_comments")
            .upsert(
                values! {
                    repository: repository.as_str(),
                    pull_request: pull_request,
                    comment_id: id,
                },
                ["repository", "pull_request"],
                ["comment_id"],
            )
            .await?;
        Ok(())
    })
    .await
}

async fn lines(
    repository: &str,
    pull_request: i32,
    installation_id: i64,
) -> laravel::Result<Vec<Line>> {
    // The newest preview of each site, from this repository's installation:
    // another team's sites on it stay out of the comment.
    #[derive(FromRow)]
    struct Newest {
        id: i64,
    }
    let newest: Vec<Newest> = db::query!(
        "select max(d.id) as id from deployments d join sites s on s.id = d.site_id
          where lower(s.repository) = {repository} and d.pull_request = {pull_request}
            and d.github_installation_id = {installation_id}
          group by d.site_id order by d.site_id"
    )
    .select_as()
    .await?;

    let mut lines = Vec::new();
    for Newest { id } in newest {
        let Some(deployment) = Deployment::find(id).await? else {
            continue;
        };
        let site = Site::find_or_fail(deployment.site_id).await?;
        lines.push(Line {
            site: site.name.clone(),
            status: deployment.status,
            preview_url: deployment.preview_url.clone(),
            log_url: crate::deploy_status::log_url(&site, deployment.id).await?,
            commit: deployment.commit_sha.chars().take(7).collect(),
            error: deployment.error.clone(),
        });
    }
    Ok(lines)
}

/// The comment's Markdown.
pub fn body(lines: &[Line]) -> String {
    let mut text = String::from("| Site | Preview | Commit |\n| --- | --- | --- |\n");
    for line in lines {
        let log = &line.log_url;
        let preview = match (line.status, &line.preview_url) {
            (DeploymentStatus::Ready, Some(url)) => format!("[Open the preview]({url})"),
            (DeploymentStatus::Failed, _) => match line.error.as_deref().and_then(reason) {
                Some(reason) => format!("Failed: {reason} ([log]({log}))"),
                None => format!("Failed ([log]({log}))"),
            },
            (DeploymentStatus::Cancelled, _) => format!("Stopped ([log]({log}))"),
            _ => format!("Building ([log]({log}))"),
        };
        text.push_str(&format!(
            "| {} | {preview} | `{}` |\n",
            plain(&line.site),
            line.commit
        ));
    }
    text.push_str("\nSupernova updates this comment with every push.\n");
    text
}

/// The first line of an error, short enough for the table.
fn reason(error: &str) -> Option<String> {
    const LONGEST: usize = 200;
    let line = error.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut short: String = line.chars().take(LONGEST).collect();
    if line.chars().count() > LONGEST {
        short.push('…');
    }
    Some(plain(&short))
}

/// A name that can't format, link or mention anything.
fn plain(name: &str) -> String {
    let mut text = String::new();
    for c in name.chars() {
        match c {
            '@' => text.push_str("@\u{200b}"),
            c if c.is_ascii_punctuation() => {
                text.push('\\');
                text.push(c);
            }
            c if c.is_control() => text.push(' '),
            c => text.push(c),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_comment_links_each_preview() {
        let line = |site: &str, status, url: Option<&str>| Line {
            site: site.into(),
            status,
            preview_url: url.map(String::from),
            log_url: "https://sn.test/log".into(),
            commit: "0123456".into(),
            error: None,
        };
        let text = body(&[
            line("Shop", DeploymentStatus::Ready, Some("https://pr-7.test")),
            line("Docs | @all", DeploymentStatus::Building, None),
        ]);
        assert!(text.contains("| Shop | [Open the preview](https://pr-7.test) | `0123456` |"));
        assert!(text.contains(
            "| Docs \\| @\u{200b}all | Building ([log](https://sn.test/log)) | `0123456` |"
        ));
    }

    #[test]
    fn a_failed_preview_says_why() {
        let failed = |error: &str| {
            body(&[Line {
                site: "Shop".into(),
                status: DeploymentStatus::Failed,
                preview_url: None,
                log_url: "https://sn.test/log".into(),
                commit: "0123456".into(),
                error: Some(error.into()),
            }])
        };
        assert!(
            failed("\nIt broke\nwith a | stack trace")
                .contains("| Shop | Failed: It broke ([log](https://sn.test/log)) | `0123456` |")
        );
        // Nothing in it can end the table's cell or mention anyone.
        assert!(failed("a | b @all").contains("Failed: a \\| b @\u{200b}all ("));
        assert!(failed(&"x".repeat(300)).contains(&format!("Failed: {}… (", "x".repeat(200))));
        assert!(failed("").contains("| Failed ([log]("));
    }
}
