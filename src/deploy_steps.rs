//! How long each step of a deployment took. The worker and the build machine
//! mark when a step starts; it ends when the next one does.

use laravel::db::{self, FromRow, col};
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
    label(step)?;
    Some((step, at.parse().ok()?))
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
        "scan" => "Check for vulnerabilities",
        "upload" => "Upload the output",
        "cache" => "Save the cache",
        "transfer" => "Fetch the output",
        "publish" => "Publish",
        "live" => "Go live",
        _ => return None,
    })
}

/// Marks that `step` starts now, at the end of the log so far.
pub async fn start(deployment_id: i64, step: &str) -> laravel::Result<()> {
    start_at(deployment_id, step, laravel::now().timestamp()).await
}

pub async fn start_at(deployment_id: i64, step: &str, at: Timestamp) -> laravel::Result<()> {
    db::query!(
        "INSERT INTO deployment_steps (deployment_id, name, started_at, log_at)
         SELECT id, {step}, {at}, greatest(log_length, char_length(coalesce(log, '')))
           FROM deployments
          WHERE id = {deployment_id}"
    )
    .update()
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
    log_at: Option<i64>,
}

/// A step's name, when it started in Unix seconds, and where in the log.
type Mark = (String, i64, Option<i64>);

/// One step as the deployment page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub label: &'static str,
    /// When it started, in seconds since the deployment was created.
    pub start: i64,
    /// How long it took, or `None` while it runs.
    pub seconds: Option<i64>,
    /// How many characters the log had when it started. `None` for the wait
    /// in the queue and for steps from before this was noted.
    pub log_at: Option<i64>,
}

/// The deployment's steps so far, starting with its wait in the queue.
pub async fn of(deployment: &Deployment) -> laravel::Result<Vec<Step>> {
    let rows: Vec<Row> = db::table("deployment_steps")
        .select(["name", "started_at", "log_at"])
        .filter(col("deployment_id").eq(deployment.id))
        .order_by(col("id").asc())
        .get()
        .await?;
    let marks: Vec<Mark> = rows
        .into_iter()
        .map(|row| (row.name, row.started_at.as_second(), row.log_at))
        .collect();
    let created = deployment.created_at.as_second();
    Ok(steps(
        created,
        deployment.started_at.map(|at| at.as_second()),
        &marks,
        deployment.finished_at.map(|at| at.as_second()),
    ))
}

/// Seconds from the deployment's creation until it finished, or until now
/// while it runs. The timeline is this long.
pub fn elapsed(deployment: &Deployment) -> i64 {
    let end = deployment
        .finished_at
        .unwrap_or_else(|| laravel::now().timestamp());
    (end.as_second() - deployment.created_at.as_second()).max(0)
}

fn steps(created: i64, started: Option<i64>, marks: &[Mark], finished: Option<i64>) -> Vec<Step> {
    // The build machine's clock may be a little off, so no step goes back
    // in time or starts after the end.
    let mut starts: Vec<i64> = Vec::with_capacity(marks.len());
    let mut after = started.unwrap_or(created).max(created);
    for (_, at, _) in marks {
        after = finished.map_or(*at, |end| end.min(*at)).max(after);
        starts.push(after);
    }
    let mut steps = Vec::new();
    if let Some(started) = started {
        steps.push(Step {
            label: "Wait in the queue",
            start: 0,
            seconds: Some((started - created).max(0)),
            log_at: None,
        });
    }
    for (index, (name, _, log_at)) in marks.iter().enumerate() {
        let Some(label) = label(name) else { continue };
        let end = starts.get(index + 1).copied().or(finished);
        steps.push(Step {
            label,
            start: starts[index] - created,
            seconds: end.map(|end| (end - starts[index]).max(0)),
            log_at: *log_at,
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
            ("source".to_string(), 100, None),
            ("machine".to_string(), 104, None),
            // The build machine's clock is behind.
            ("install".to_string(), 103, None),
            ("build".to_string(), 120, None),
        ];
        let seconds = |finished| {
            steps(96, Some(99), &marks, finished)
                .into_iter()
                .map(|step| step.seconds)
                .collect::<Vec<_>>()
        };
        assert_eq!(seconds(None), [Some(3), Some(4), Some(0), Some(16), None]);
        assert_eq!(seconds(Some(150)).last(), Some(&Some(30)));

        let starts = |finished| {
            steps(96, Some(99), &marks, finished)
                .into_iter()
                .map(|step| step.start)
                .collect::<Vec<_>>()
        };
        assert_eq!(starts(None), [0, 4, 8, 8, 24]);
        // The build machine's clock is ahead: nothing starts after the end.
        assert_eq!(starts(Some(110)), [0, 4, 8, 8, 14]);
    }
}
