mod support;

use std::sync::{Arc, Mutex};

use app::logs::{self, Batch, Collector, Container, Line, LogSource};
use app::models::{Framework, Project, Role, Site, Team, User};
use async_trait::async_trait;
use laravel::db::{self, col};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;

const NOW: &str = "2026-12-16T20:00:30Z";

fn at(time: &str) -> Timestamp {
    time.parse().unwrap()
}

fn line(time: &str, stream: &'static str, text: &str) -> Line {
    Line {
        at: at(time),
        stream,
        text: text.to_string(),
    }
}

/// Containers and what they printed, shared so a test can add lines between
/// passes. Like Docker, it filters by whole seconds.
#[derive(Clone, Default)]
struct FakeDocker(Arc<Mutex<Vec<Printed>>>);

type Printed = (Container, Vec<Line>);

impl FakeDocker {
    fn print(&self, container: &Container, line: Line) {
        let mut all = self.0.lock().unwrap();
        match all.iter_mut().find(|(c, _)| c.id == container.id) {
            Some((_, lines)) => lines.push(line),
            None => all.push((container.clone(), vec![line])),
        }
    }

    fn remove(&self, container: &Container) {
        self.0.lock().unwrap().retain(|(c, _)| c.id != container.id);
    }
}

#[async_trait]
impl LogSource for FakeDocker {
    async fn containers(&self) -> laravel::Result<Vec<Container>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(c, _)| c.clone())
            .collect())
    }

    async fn read(&self, container: &str, since: i64, batch: &mut Batch) -> laravel::Result<()> {
        let all = self.0.lock().unwrap();
        if let Some((_, lines)) = all.iter().find(|(c, _)| c.id == container) {
            for line in lines.iter().filter(|line| line.at.as_second() >= since) {
                batch.push(line.clone());
            }
        }
        Ok(())
    }
}

async fn nextjs_site(role: Role) -> laravel::Result<(Team, User, Project, Site)> {
    let (team, user) = support::member(role).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        framework: Framework::Nextjs,
    })
    .await?;
    Ok((team, user, project, site))
}

fn production(site: &Site) -> Container {
    Container {
        id: "c0ffee".into(),
        name: format!("sn-site-{}", site.id),
        site_id: site.id,
        pull_request: None,
    }
}

fn preview(site: &Site, pr: i32) -> Container {
    Container {
        id: format!("beef{pr}"),
        name: format!("sn-site-{}-pr-{pr}", site.id),
        site_id: site.id,
        pull_request: Some(pr),
    }
}

async fn stored(site_id: i64) -> laravel::Result<Vec<String>> {
    db::table("site_logs")
        .filter(col("site_id").eq(site_id))
        .order_by(col("id").asc())
        .pluck("line")
        .await
}

#[laravel::test]
async fn each_line_is_stored_once_even_across_restarts(app: Application) -> laravel::Result<()> {
    app.travel_to(at(NOW));
    let (_, _, _, site) = nextjs_site(Role::Member).await?;
    let docker = FakeDocker::default();
    let live = production(&site);
    docker.print(
        &live,
        line("2026-12-16T20:00:01.100Z", "stdout", "ready on :3000\n"),
    );
    docker.print(
        &live,
        line("2026-12-16T20:00:01.200Z", "stderr", "warn: slow query"),
    );

    // A deleted site's container is skipped rather than failing.
    let gone = Container {
        id: "dead".into(),
        name: "sn-site-gone-1".into(),
        site_id: site.id + 1_000,
        pull_request: None,
    };
    docker.print(&gone, line("2026-12-16T20:00:01Z", "stdout", "orphan"));

    let mut collector = Collector::new(docker.clone());
    assert_eq!(collector.collect().await?, 2);
    // Nothing new: nothing stored, though Docker repeats the same second.
    assert_eq!(collector.collect().await?, 0);

    docker.print(
        &live,
        line("2026-12-16T20:00:01.300Z", "stdout", "GET / 200"),
    );
    assert_eq!(collector.collect().await?, 1);

    // A restarted collector carries on from the last stored line.
    let mut restarted = Collector::new(docker.clone());
    docker.print(
        &live,
        line("2026-12-16T20:00:02Z", "stdout", "GET /about 200"),
    );
    assert_eq!(restarted.collect().await?, 1);

    assert_eq!(
        stored(site.id).await?,
        [
            "ready on :3000",
            "warn: slow query",
            "GET / 200",
            "GET /about 200"
        ]
    );

    // A removed container is forgotten without errors.
    docker.remove(&live);
    assert_eq!(restarted.collect().await?, 0);
    Ok(())
}

#[laravel::test]
async fn a_flood_of_lines_keeps_the_newest_and_says_how_many_it_skipped(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(at(NOW));
    let (_, _, _, site) = nextjs_site(Role::Member).await?;
    let docker = FakeDocker::default();
    let live = production(&site);
    let total = logs::MAX_LINES_PER_PASS + 3;
    for n in 0..total {
        docker.print(
            &live,
            line(
                &format!("2026-12-16T20:00:{:02}.{:06}Z", n / 1000, n % 1000),
                "stdout",
                &format!("line {n}"),
            ),
        );
    }

    let mut collector = Collector::new(docker);
    assert_eq!(collector.collect().await?, logs::MAX_LINES_PER_PASS + 1);
    let lines = stored(site.id).await?;
    assert_eq!(
        lines[0],
        "[Supernova skipped 3 lines written too quickly to keep]"
    );
    assert_eq!(lines[1], "line 3");
    assert_eq!(lines.last().unwrap(), &format!("line {}", total - 1));
    Ok(())
}

#[laravel::test]
async fn lines_older_than_7_days_are_pruned(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-12-01T12:00:00Z"));
    let (_, _, _, site) = nextjs_site(Role::Member).await?;
    let docker = FakeDocker::default();
    let live = production(&site);
    docker.print(&live, line("2026-12-01T11:59:00Z", "stdout", "old"));
    Collector::new(docker.clone()).collect().await?;

    app.travel_to(at(NOW));
    docker.print(&live, line("2026-12-16T20:00:00Z", "stdout", "new"));
    Collector::new(docker).collect().await?;

    assert_eq!(logs::prune().await?, 1);
    assert_eq!(stored(site.id).await?, ["new"]);
    Ok(())
}

#[laravel::test]
async fn members_search_and_tail_production_and_preview_logs(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(at(NOW));
    let (team, member, project, site) = nextjs_site(Role::Member).await?;
    let docker = FakeDocker::default();
    let live = production(&site);
    docker.print(&live, line("2026-12-16T20:00:01Z", "stdout", "GET / 200"));
    docker.print(
        &live,
        line(
            "2026-12-16T20:00:02Z",
            "stderr",
            "Error: 50% of_requests failed",
        ),
    );
    docker.print(
        &preview(&site, 7),
        line("2026-12-16T20:00:03Z", "stdout", "preview ready"),
    );
    let mut collector = Collector::new(docker.clone());
    collector.collect().await?;

    let url = format!(
        "/teams/{}/projects/{}/sites/{}/logs",
        team.slug, project.slug, site.slug
    );
    app.get(&url)
        .acting_as(&member)
        .await
        .assert_inertia()
        .component("sites/Logs")
        .has_count("lines", 2)
        .equals("lines.0.line", "GET / 200")
        .equals("lines.1.stream", "stderr")
        .equals("lines.0.level", "info")
        .equals("lines.1.level", "error")
        .equals("previews", json!([7]));

    // Search ignores case, and `%` and `_` are plain characters.
    app.get(format!("{url}?q=50%25%20OF_"))
        .acting_as(&member)
        .await
        .assert_inertia()
        .has_count("lines", 1)
        .equals("lines.0.line", "Error: 50% of_requests failed");
    app.get(format!("{url}?q=5_%25"))
        .acting_as(&member)
        .await
        .assert_inertia()
        .has_count("lines", 0);

    app.get(format!("{url}?pr=7"))
        .acting_as(&member)
        .await
        .assert_inertia()
        .has_count("lines", 1)
        .equals("lines.0.line", "preview ready");

    // By level, and around a moment.
    app.get(format!("{url}?level=warn"))
        .acting_as(&member)
        .await
        .assert_inertia()
        .has_count("lines", 1)
        .equals("lines.0.stream", "stderr");
    for (at, count) in [("2026-12-16T20:04:00Z", 2), ("2026-12-16T20:06:00Z", 0)] {
        app.get(format!("{url}?at={at}"))
            .acting_as(&member)
            .await
            .assert_inertia()
            .has_count("lines", count);
    }

    // The live tail asks only for what's new.
    let last: i64 = db::table("site_logs")
        .filter(col("pull_request").is_null())
        .max("id")
        .await?
        .unwrap();
    docker.print(
        &live,
        line("2026-12-16T20:00:04Z", "stdout", "GET /contact 200"),
    );
    collector.collect().await?;
    app.get(format!("{url}/tail?after={last}"))
        .acting_as(&member)
        .await
        .assert_ok()
        .assert_json_count_at("lines", 1)
        .assert_json_path("lines.0.line", "GET /contact 200");
    Ok(())
}

#[laravel::test]
async fn viewers_and_other_teams_cannot_read_logs(app: Application) -> laravel::Result<()> {
    let (team, viewer, project, site) = nextjs_site(Role::Viewer).await?;
    let (_, outsider) = support::member(Role::Owner).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}/logs",
        team.slug, project.slug, site.slug
    );
    for path in [url.clone(), format!("{url}/tail?after=0")] {
        app.get(&path).acting_as(&viewer).await.assert_forbidden();
        // Another team's site doesn't exist as far as outsiders can tell.
        app.get(&path).acting_as(&outsider).await.assert_not_found();
    }
    Ok(())
}
