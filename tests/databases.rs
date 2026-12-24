mod support;

use std::sync::Arc;

use app::databases::{self, DatabaseHost, FakeDatabases, backups};
use app::models::{
    AuditLog, DatabaseKind, DatabaseStatus, Deployment, DeploymentStatus, Framework, Plan, Project,
    ProjectDatabase, Role, Site, SiteEnvVar, Team, User,
};
use app::workflows::{BackUpProjectDatabase, RemoveDatabase, RestoreDatabase, StartDatabase};
use laravel::db::{self, values};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel::workflow;
use serde_json::json;

const KEEP: usize = backups::keep(DatabaseKind::Postgres);

/// A server with this much memory for sites and databases, after 1 GB for the
/// platform and 512 MB for previews.
async fn room_for(mb: i64) -> laravel::Result<()> {
    db::table("host_metrics")
        .insert(values! {
            sampled_at: Timestamp::now(), cpu: 0.1, cores: 1,
            memory_used: 1_i64, memory_total: (1536 + mb) << 20,
            disk_used: 1_i64, disk_total: 2_i64, load1: 0.1,
        })
        .await?;
    Ok(())
}

async fn site(project: &Project, name: &str, framework: Framework) -> laravel::Result<Site> {
    create!(Site::factory() {
        project_id: project.id,
        name: name,
        framework,
    })
    .await
}

async fn new_project() -> laravel::Result<(Team, User, Project, String)> {
    let (team, user) = support::member(Role::Admin).await?;
    let project = create!(Project::factory() { team_id: team.id, name: "Acme" }).await?;
    let url = format!("/teams/{}/projects/{}", team.slug, project.slug);
    Ok((team, user, project, url))
}

fn fake(app: &Application) -> Arc<FakeDatabases> {
    let host = Arc::new(FakeDatabases::default());
    app.swap_as(Arc::clone(&host) as Arc<dyn DatabaseHost>);
    host
}

async fn only() -> laravel::Result<ProjectDatabase> {
    Ok(ProjectDatabase::query().first().await?.expect("a database"))
}

async fn database_url(site: &Site, preview: bool) -> laravel::Result<Option<String>> {
    let pairs = SiteEnvVar::pairs(site, preview).await?;
    Ok(pairs
        .into_iter()
        .find(|(key, _)| key == "DATABASE_URL")
        .map(|(_, value)| value))
}

#[laravel::test]
async fn a_site_gets_its_database_without_anyone_copying_a_password(
    app: Application,
) -> laravel::Result<()> {
    let host = fake(&app);
    let workflows = workflow::fake();
    let (_, user, project, url) = new_project().await?;
    let shop = site(&project, "Shop", Framework::Nextjs).await?;
    let blog = site(&project, "Blog", Framework::Astro).await?;
    create!(Deployment {
        site_id: shop.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "0123456789abcdef0123456789abcdef01234567",
        started_at: Timestamp::now(),
        finished_at: Timestamp::now(),
    })
    .await?;

    app.post(format!("{url}/databases"))
        .acting_as(&user)
        .json(json!({ "site_id": null, "kind": "postgres", "plan": "small" }))
        .await
        .assert_redirect_to(&url);
    let database = only().await?;
    workflows.assert_started_where::<StartDatabase>(|run| run.database_id == database.id);
    // Not before it's there.
    assert_eq!(database_url(&shop, false).await?, None);

    databases::start(database.id).await?;
    assert_eq!(host.calls(), [format!("ensure {} 256MB", database.id)]);
    let production = database_url(&shop, false).await?.expect("an address");
    let preview = database_url(&shop, true).await?.expect("an address");
    assert!(production.starts_with("postgresql://app:"), "{production}");
    assert!(preview.starts_with("postgresql://preview:"), "{preview}");
    assert_eq!(database_url(&blog, false).await?, None);

    // The page offers the restart, and never shows a password.
    let page = app.get(&url).acting_as(&user).await;
    page.assert_dont_see(database.password.as_str());
    page.assert_inertia()
        .equals("databases.rows.0.status", "ready")
        .equals("databases.rows.0.restart.0.name", "Shop")
        .equals("databases.off_site", false);

    // One of the site's own comes first, and so does a variable someone set.
    app.post(format!("{url}/databases"))
        .acting_as(&user)
        .json(json!({ "site_id": shop.id, "kind": "postgres", "plan": "medium" }))
        .await
        .assert_redirect_to(&url);
    let own = ProjectDatabase::first_where(ProjectDatabase::site_id.eq(shop.id))
        .await?
        .expect("the site's own");
    databases::start(own.id).await?;
    assert_eq!(
        database_url(&shop, false).await?,
        Some(own.env(false)[0].1.clone())
    );
    app.put(format!("{url}/env"))
        .acting_as(&user)
        .json(
            json!({ "key": "DATABASE_URL", "value": "postgres://elsewhere", "environment": "all" }),
        )
        .await;
    assert_eq!(
        database_url(&shop, false).await?.as_deref(),
        Some("postgres://elsewhere")
    );
    Ok(())
}

#[laravel::test]
async fn databases_have_to_fit_and_belong(app: Application) -> laravel::Result<()> {
    fake(&app);
    let _workflows = workflow::fake();
    let (team, user, project, url) = new_project().await?;
    let shop = site(&project, "Shop", Framework::Nextjs).await?;
    let blog = site(&project, "Blog", Framework::Astro).await?;
    let store = format!("{url}/databases");
    // Each Next.js site claims 256 MB of it.
    room_for(768).await?;

    for (site_id, plan) in [(Some(shop.id), "large"), (Some(blog.id), "small")] {
        app.post(&store)
            .acting_as(&user)
            .json(json!({ "site_id": site_id, "kind": "postgres", "plan": plan }))
            .await
            .assert_invalid(&["plan"]);
    }
    let (_, stranger, other_project, _) = new_project().await?;
    let theirs = site(&other_project, "Theirs", Framework::Nextjs).await?;
    app.post(&store)
        .acting_as(&user)
        .json(json!({ "site_id": theirs.id, "kind": "postgres", "plan": "small" }))
        .await
        .assert_status(404);
    app.post(&store)
        .acting_as(&stranger)
        .json(json!({ "site_id": null, "kind": "postgres", "plan": "small" }))
        .await
        .assert_status(404);
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Member).await?;
    app.post(&store)
        .acting_as(&viewer)
        .json(json!({ "site_id": null, "kind": "postgres", "plan": "small" }))
        .await
        .assert_forbidden();
    assert_eq!(ProjectDatabase::query().count().await?, 0);

    app.post(&store)
        .acting_as(&user)
        .json(json!({ "site_id": shop.id, "kind": "postgres", "plan": "small" }))
        .await
        .assert_redirect_to(&url);
    // Now the server is full, and another team can't reach this one.
    let database = only().await?;
    databases::start(database.id).await?;
    app.put(format!("{store}/{}", database.id))
        .acting_as(&user)
        .json(json!({ "plan": "large" }))
        .await
        .assert_invalid(&["plan"]);
    app.put(format!(
        "/teams/{}/projects/{}/sites/{}/plan",
        team.slug, project.slug, shop.slug
    ))
    .acting_as(&user)
    .json(json!({ "plan": "medium" }))
    .await
    .assert_invalid(&["plan"]);
    app.delete(format!("{store}/{}", database.id))
        .acting_as(&stranger)
        .json(json!({ "name": "Shop" }))
        .await
        .assert_status(404);
    Ok(())
}

#[laravel::test]
async fn deleting_takes_the_name_and_comes_before_the_site(
    app: Application,
) -> laravel::Result<()> {
    let host = fake(&app);
    let workflows = workflow::fake();
    let (team, user, project, url) = new_project().await?;
    let shop = site(&project, "Shop", Framework::Nextjs).await?;
    let database = databases::add(&project, Some(&shop), DatabaseKind::Postgres, Plan::Small)
        .await?
        .expect("room");
    databases::start(database.id).await?;
    backups::run(database.id).await?;

    // Nothing above it goes first and takes the data along.
    let owner = User::factory().create().await?;
    support::join(&team, &owner, Role::Owner).await?;
    for path in [
        format!("{url}/sites/{}", shop.slug),
        url.clone(),
        format!("/teams/{}", team.slug),
    ] {
        app.delete(&path).acting_as(&owner).await;
    }
    assert!(Site::find(shop.id).await?.is_some());
    assert!(Team::find(team.id).await?.is_some());

    let path = format!("{url}/databases/{}", database.id);
    app.delete(&path)
        .acting_as(&user)
        .json(json!({ "name": "shop?" }))
        .await
        .assert_invalid(&["name"]);
    app.delete(&path)
        .acting_as(&user)
        .json(json!({ "name": "Shop" }))
        .await
        .assert_redirect_to(&url);
    workflows.assert_started_where::<RemoveDatabase>(|run| run.database_id == database.id);
    assert_eq!(database_url(&shop, false).await?, None);

    databases::remove(database.id).await?;
    assert!(host.calls().contains(&format!("remove {}", database.id)));
    assert_eq!(ProjectDatabase::query().count().await?, 0);
    app.delete(format!("{url}/sites/{}", shop.slug))
        .acting_as(&owner)
        .await;
    assert!(Site::find(shop.id).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn a_restore_backs_up_first_and_keeps_what_it_restores(
    app: Application,
) -> laravel::Result<()> {
    let host = fake(&app);
    let (_, user, project, url) = new_project().await?;
    site(&project, "Shop", Framework::Nextjs).await?;
    let database = databases::add(&project, None, DatabaseKind::Postgres, Plan::Small)
        .await?
        .expect("room");
    let id = database.id;
    databases::start(id).await?;
    for _ in 0..KEEP + 2 {
        backups::run(id).await?;
    }
    let kept = backups::of(vec![id]).await?;
    assert_eq!(kept.len(), KEEP);
    // Each has a file of its own, though they started within a second or so.
    let mut keys: Vec<_> = kept.iter().map(|backup| backup.key.clone()).collect();
    keys.dedup();
    assert_eq!(keys.len(), KEEP);
    let file = |key: &str| laravel::config().app.storage_path(format!("app/{key}"));
    assert!(keys.iter().all(|key| file(key).exists()));

    let workflows = workflow::fake();
    let oldest = kept.last().expect("a backup");
    app.post(format!("{url}/databases/{id}/restore"))
        .acting_as(&user)
        .json(json!({ "backup": oldest.id }))
        .await
        .assert_redirect_to(&url);
    workflows.assert_started_where::<RestoreDatabase>(|run| run.backup_id == oldest.id);
    assert_eq!(only().await?.status, DatabaseStatus::Restoring);
    // Not twice at once.
    app.post(format!("{url}/databases/{id}/restore"))
        .acting_as(&user)
        .json(json!({ "backup": oldest.id }))
        .await
        .assert_invalid(&["backup"]);

    backups::before_restore(id, oldest.id).await?;
    let now = backups::of(vec![id]).await?;
    assert_eq!(now.len(), KEEP + 1);
    assert!(now.iter().any(|backup| backup.id == oldest.id));
    backups::restore(id, oldest.id).await?;
    assert_eq!(
        host.calls().last(),
        Some(&format!("restore {id} from dump of {id}"))
    );
    assert_eq!(only().await?.status, DatabaseStatus::Ready);

    databases::remove(id).await?;
    assert!(keys.iter().all(|key| !file(key).exists()));
    Ok(())
}

#[laravel::test]
async fn failures_are_shown_and_raise_an_alert(app: Application) -> laravel::Result<()> {
    let host = fake(&app);
    let (_, user, project, url) = new_project().await?;
    site(&project, "Shop", Framework::Nextjs).await?;
    let database = databases::add(&project, None, DatabaseKind::Postgres, Plan::Small)
        .await?
        .expect("room");
    databases::start(database.id).await?;
    assert!(backups::firing().await?.is_empty());

    *host.fail.lock().unwrap() = Some("disk full".into());
    assert!(backups::run(database.id).await.is_err());
    // Even on its first day.
    let firing = backups::firing().await?;
    assert_eq!(firing.len(), 1);
    assert!(firing[0].summary.contains("disk full"));

    let error = databases::start(database.id).await.unwrap_err();
    databases::failed(database.id, &error).await?;
    app.get(&url)
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals("databases.rows.0.status", "failed")
        .equals("databases.rows.0.error", "disk full")
        .equals("databases.rows.0.backups.0.error", "disk full");

    *host.fail.lock().unwrap() = None;
    backups::run(database.id).await?;
    assert!(backups::firing().await?.is_empty());

    let workflows = workflow::fake();
    app.put(format!("{url}/databases/{}", database.id))
        .acting_as(&user)
        .json(json!({ "plan": "small" }))
        .await
        .assert_redirect_to(&url);
    workflows.assert_started_where::<StartDatabase>(|run| run.database_id == database.id);
    app.post(format!("{url}/databases/{}/backups", database.id))
        .acting_as(&user)
        .await
        .assert_redirect_to(&url);
    workflows.assert_started_where::<BackUpProjectDatabase>(|run| !run.nightly);
    let logged = AuditLog::query().pluck(AuditLog::action).await?;
    assert_eq!(logged, ["database.plan_changed"]);
    Ok(())
}

#[laravel::test]
async fn file_storage_goes_with_a_database(app: Application) -> laravel::Result<()> {
    let _host = fake(&app);
    let workflows = workflow::fake();
    let (_, user, project, url) = new_project().await?;
    let shop = site(&project, "Shop", Framework::Nextjs).await?;
    let database = databases::add(&project, None, DatabaseKind::Postgres, Plan::Small)
        .await?
        .expect("room");
    databases::start(database.id).await?;
    let add = json!({ "site_id": null, "kind": "files", "plan": "small" });
    app.post(format!("{url}/databases"))
        .acting_as(&user)
        .json(add.clone())
        .await
        .assert_redirect_to(&url);
    let files = ProjectDatabase::query()
        .filter(ProjectDatabase::kind.eq(DatabaseKind::Files))
        .first()
        .await?
        .expect("file storage");
    workflows.assert_started_where::<StartDatabase>(|run| run.database_id == files.id);
    // One of each kind.
    app.post(format!("{url}/databases"))
        .acting_as(&user)
        .json(add)
        .await
        .assert_invalid(&["plan"]);

    databases::start(files.id).await?;
    assert_eq!(ProjectDatabase::for_site(&shop).await?.len(), 2);
    for (preview, bucket) in [(false, "app"), (true, "preview")] {
        let env = SiteEnvVar::pairs(&shop, preview).await?;
        let get = |key: &str| {
            let found = env.iter().find(|(own, _)| own == key);
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        assert!(get("DATABASE_URL").ends_with(&format!("/{bucket}")));
        assert_eq!(get("S3_BUCKET"), bucket);
        assert_eq!(get("S3_ACCESS_KEY_ID"), bucket);
        assert!(get("S3_ENDPOINT").starts_with("http://198.18."));
        assert_eq!(get("S3_SECRET_ACCESS_KEY").len(), 48);
    }

    // Fewer backups stay, because each has every file.
    for _ in 0..5 {
        backups::run(files.id).await?;
    }
    assert_eq!(backups::of(vec![files.id]).await?.len(), 3);
    app.get(&url)
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals("databases.rows.0.kind", "postgres")
        .equals("databases.rows.1.kind", "files")
        .equals("databases.rows.1.keep", 3);
    databases::remove(files.id).await?;
    Ok(())
}

#[laravel::test]
async fn a_change_of_plan_counts_from_the_plan_it_has_now(app: Application) -> laravel::Result<()> {
    let _host = fake(&app);
    let (_, _, project, _) = new_project().await?;
    let mut database = databases::add(&project, None, DatabaseKind::Postgres, Plan::Small)
        .await?
        .expect("room");
    // Loaded before someone else picked the medium plan, on a server where
    // the large one just fits.
    let mut stale = database.clone();
    room_for(1024).await?;
    databases::change_plan(&mut database, Plan::Medium)
        .await?
        .expect("room");
    databases::change_plan(&mut stale, Plan::Large)
        .await?
        .expect("room");
    assert_eq!(only().await?.plan, Plan::Large);
    Ok(())
}
