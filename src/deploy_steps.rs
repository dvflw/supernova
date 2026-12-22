//! How long each step of a deployment took. The worker and the build machine
//! mark when a step starts; it ends when the next one does.

use laravel::db::{self, FromRow, col, values};
use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::Deployment;

/// Reads a line the build machine prints when a step starts:
/// `@sn <step> <unix seconds>`. BuildKit puts `#9 0.12 ` in front.
pub fn parse_mark(line: &str) -> Option<(&str, i64)> {
    let line = line.trim();
    let line = match line.strip_prefix('#') {
        Some(rest) => rest.splitn(3, ' ').nth(2)?,
        None => line,
    };
    let (step, at) = line.strip_prefix("@sn ")?.split_once(' ')?;
    let known = label(step).is_some();
    Some((step, at.parse().ok()?)).filter(|_| known)
}

/// What the dashboard calls a step. The steps are in the order they run.
fn label(step: &str) -> Option<&'static str> {
    Some(match step {
        "source" => "Get the source",
        "machine" => "Start the build machine",
        "prepare" => "Prepare",
        "install" => "Install dependencies",
        "build" => "Build",
        "package" => "Package",
        "upload" => "Upload the output",
        "cache" => "Save the cache",
        "transfer" => "Fetch the output",
        "publish" => "Publish",
        "live" => "Go live",
        _ => return None,
    })
}

/// Marks that `step` starts now.
pub async fn start(deployment_id: i64, step: &str) -> laravel::Result<()> {
    start_at(deployment_id, step, laravel::now().timestamp()).await
}

pub async fn start_at(deployment_id: i64, step: &str, at: Timestamp) -> laravel::Result<()> {
    db::table("deployment_steps")
        .insert(values! { deployment_id: deployment_id, name: step, started_at: at })
        .await?;
    Ok(())
}

/// Forgets the steps of an attempt that's being tried again.
pub async fn reset(deployment_id: i64) -> laravel::Result<()> {
    db::table("deployment_steps")
        .filter(col("deployment_id").eq(deployment_id))
        .delete()
        .await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
struct Row {
    name: String,
    started_at: Timestamp,
}

/// One step as the deployment page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub label: &'static str,
    /// How long it took, or `None` while it runs.
    pub seconds: Option<i64>,
}

/// The deployment's steps so far, starting with its wait in the queue.
pub async fn of(deployment: &Deployment) -> laravel::Result<Vec<Step>> {
    let rows: Vec<Row> = db::table("deployment_steps")
        .select(["name", "started_at"])
        .filter(col("deployment_id").eq(deployment.id))
        .order_by(col("id").asc())
        .get()
        .await?;
    let marks: Vec<(String, i64)> = rows
        .into_iter()
        .map(|row| (row.name, row.started_at.as_second()))
        .collect();
    let queued = deployment
        .started_at
        .map(|started| started.as_second() - deployment.created_at.as_second());
    Ok(steps(
        queued,
        &marks,
        deployment.finished_at.map(|at| at.as_second()),
    ))
}

fn steps(queued: Option<i64>, marks: &[(String, i64)], finished: Option<i64>) -> Vec<Step> {
    // The build machine's clock may be a little off, so no step goes back
    // in time.
    let mut starts: Vec<i64> = Vec::with_capacity(marks.len());
    for (_, at) in marks {
        let after = starts.last().copied().unwrap_or(i64::MIN);
        starts.push((*at).max(after));
    }
    let mut steps = Vec::new();
    if let Some(seconds) = queued {
        steps.push(Step {
            label: "Wait in the queue",
            seconds: Some(seconds.max(0)),
        });
    }
    for (index, (name, _)) in marks.iter().enumerate() {
        let Some(label) = label(name) else { continue };
        let end = starts.get(index + 1).copied().or(finished);
        steps.push(Step {
            label,
            seconds: end.map(|end| (end - starts[index]).max(0)),
        });
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_whole_lines_with_a_known_step() {
        assert_eq!(
            parse_mark("@sn install 1797916815"),
            Some(("install", 1797916815))
        );
        assert_eq!(
            parse_mark("#9 0.123 @sn build 1797916820\r"),
            Some(("build", 1797916820))
        );
        // Buildah echoes the command that prints the mark.
        assert_eq!(
            parse_mark("[1/2] STEP 9/13: RUN echo \"@sn install $(date +%s)\" && npm ci"),
            None
        );
        assert_eq!(parse_mark("@sn mine 1797916815"), None);
        assert_eq!(parse_mark("@sn build soon"), None);
    }

    #[test]
    fn a_step_lasts_until_the_next_or_the_end() {
        let marks = [
            ("source".to_string(), 100),
            ("machine".to_string(), 104),
            // The build machine's clock is behind.
            ("install".to_string(), 103),
            ("build".to_string(), 120),
        ];
        let seconds = |finished| {
            steps(Some(3), &marks, finished)
                .into_iter()
                .map(|step| step.seconds)
                .collect::<Vec<_>>()
        };
        assert_eq!(seconds(None), [Some(3), Some(4), Some(0), Some(16), None]);
        assert_eq!(seconds(Some(150)).last(), Some(&Some(30)));
    }
}
