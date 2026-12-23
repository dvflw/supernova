mod support;

use app::backups::{self, KEEP};
use app::integrations;
use app::storage::{Bucket, Provider};
use app::workflows::BackUpDatabase;
use laravel::db::{self, col, values};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::process::{self, Invocation};
use laravel::testing::prelude::*;

fn bucket() -> Bucket {
    Bucket {
        provider: Provider::R2 {
            account_id: "acct".into(),
        },
        name: "supernova".into(),
        access_key_id: "key".into(),
        secret_access_key: "secret".into(),
    }
}

/// pg_dump writes a small file where it's told to; pg_restore --list reads it.
fn fake_pg_dump() -> process::ProcessFake {
    process::fake()
        .with("pg_dump *", |run: &Invocation| {
            let file = run
                .arguments()
                .iter()
                .filter_map(|arg| arg.to_str())
                .find_map(|arg| arg.strip_prefix("--file="))
                .expect("a --file argument");
            std::fs::write(file, b"PGDMP fake dump").unwrap();
            process::result()
        })
        .with("pg_restore --list *", "; Archive created\n")
        .prevent_stray_processes()
}

fn fake_r2() -> client::HttpFake {
    client::fake()
        .with("acct.r2.cloudflarestorage.com/*", |_: &Request| {
            client::response().status(200)
        })
        .prevent_stray_requests()
}

#[laravel::test]
async fn without_r2_nothing_is_backed_up(_app: Application) -> laravel::Result<()> {
    let processes = process::fake();
    assert!(backups::run_now().await?.is_none());
    processes.assert_nothing_ran();
    assert!(backups::firing().await?.is_none());
    Ok(())
}

#[laravel::test]
async fn a_backup_dumps_checks_and_uploads_without_the_password_on_the_command_line(
    _app: Application,
) -> laravel::Result<()> {
    integrations::save(&bucket(), None).await?;
    let processes = fake_pg_dump();
    let http = fake_r2();

    let backup = backups::run_now().await?.expect("a backup");
    assert_eq!(backup.status, "done");
    assert_eq!(backup.bytes, Some(15));
    assert!(backup.key.starts_with("backups/supernova-"));

    let url = backups::database_url().unwrap();
    let password = url::Url::parse(&url)
        .unwrap()
        .password()
        .unwrap_or("")
        .to_string();
    processes.assert_ran_where(|run| {
        run.command().starts_with("pg_dump")
            && run.command().contains("--exclude-table-data=site_logs")
            && run.command().contains("--format=custom")
            && !run.command().contains(&url)
            && !run.command().contains(&format!(":{password}@"))
            && run.env("PGPASSWORD").and_then(|value| value.to_str()) == Some(password.as_str())
    });
    processes.assert_ran_where(|run| run.command().starts_with("pg_restore --list "));
    http.assert_sent(|request| {
        request.method() == Method::PUT
            && request
                .url()
                .contains(&format!("/supernova/{}", backup.key))
    });
    assert!(backups::firing().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn only_the_newest_backups_are_kept(_app: Application) -> laravel::Result<()> {
    integrations::save(&bucket(), None).await?;
    let _processes = fake_pg_dump();
    let http = fake_r2();
    for day in 1..=KEEP as i64 {
        let at = laravel::now().minus((day * 24).hours()).timestamp();
        db::table("backups")
            .insert(values! {
                key: format!("backups/old-{day}.dump"), status: "done", bytes: 10,
                started_at: at, finished_at: at, created_at: at, updated_at: at,
            })
            .await?;
    }

    backups::run_now().await?.expect("a backup");

    assert_eq!(
        db::table("backups")
            .filter(col("status").eq("done"))
            .count()
            .await?,
        KEEP as u64
    );
    // The oldest one went, from R2 too.
    http.assert_sent(|request| {
        request.method() == Method::DELETE
            && request
                .url()
                .contains(&format!("/supernova/backups/old-{KEEP}.dump"))
    });
    http.assert_not_sent(|request| {
        request.method() == Method::DELETE && request.url().contains("/backups/old-1.dump")
    });

    Ok(())
}

#[laravel::test]
async fn an_old_backup_r2_wont_delete_is_kept_to_try_again(
    _app: Application,
) -> laravel::Result<()> {
    integrations::save(&bucket(), None).await?;
    let _processes = fake_pg_dump();
    let _http = client::fake()
        .with("acct.r2.cloudflarestorage.com/*", |request: &Request| {
            if request.method() == Method::DELETE {
                client::response().status(503)
            } else {
                client::response().status(200)
            }
        })
        .prevent_stray_requests();
    for day in 1..=KEEP as i64 {
        let at = laravel::now().minus((day * 24).hours()).timestamp();
        db::table("backups")
            .insert(values! {
                key: format!("backups/old-{day}.dump"), status: "done", bytes: 10,
                started_at: at, finished_at: at, created_at: at, updated_at: at,
            })
            .await?;
    }

    backups::run_now().await?.expect("a backup");

    assert_eq!(
        db::table("backups")
            .filter(col("status").eq("done"))
            .count()
            .await?,
        KEEP as u64 + 1
    );

    Ok(())
}

#[laravel::test]
async fn a_failed_backup_is_recorded_and_raises_an_alert(_app: Application) -> laravel::Result<()> {
    integrations::save(&bucket(), None).await?;
    let _processes = process::fake()
        .with(
            "pg_dump *",
            process::result()
                .error_output("pg_dump: error: connection refused\n")
                .exit_code(1),
        )
        .prevent_stray_processes();
    let http = client::fake().prevent_stray_requests();

    let backup = backups::run_now().await?.expect("a backup");
    assert_eq!(backup.status, "failed");
    assert_eq!(
        backup.error.as_deref(),
        Some("pg_dump failed: pg_dump: error: connection refused")
    );
    http.assert_nothing_sent();

    let alert = backups::firing().await?.expect("an alert");
    assert_eq!(alert.key, "host:backup");
    assert!(alert.summary.contains("connection refused"));

    Ok(())
}

#[laravel::test]
async fn restores_only_take_backup_keys(_app: Application) -> laravel::Result<()> {
    integrations::save(&bucket(), None).await?;
    let processes = process::fake();
    assert!(backups::restore("secrets/other.dump").await?.is_err());
    assert!(backups::restore("backups/../x.dump").await?.is_err());
    processes.assert_nothing_ran();
    Ok(())
}

/// Runs one statement with psql, outside the test's transaction.
async fn psql(url: &str, sql: &str) -> String {
    let result = process::Process::new(["psql", "-Atc", sql])
        .envs(backups::connection_env(url).unwrap())
        .run()
        .await
        .unwrap();
    assert!(result.successful(), "{}", result.error_output());
    result.output().trim().to_string()
}

/// The real tools, end to end: a dump restores into an empty database, with
/// telemetry tables' rows left out. It uses databases of its own, since the
/// test's own changes sit in an uncommitted transaction. CI installs the
/// client matching its server.
#[laravel::test]
async fn a_dump_restores_into_an_empty_database(_app: Application) -> laravel::Result<()> {
    let url = backups::database_url().unwrap();
    let with_name = |name: &str| {
        let mut url = url::Url::parse(&url).unwrap();
        url.set_path(&format!("/{name}"));
        url.to_string()
    };
    let id = std::process::id();
    let (source, target) = (
        format!("supernova_backup_{id}"),
        format!("supernova_restore_{id}"),
    );
    for name in [&source, &target] {
        psql(&url, &format!("drop database if exists {name}")).await;
        psql(&url, &format!("create database {name}")).await;
    }
    let (source_url, target_url) = (with_name(&source), with_name(&target));
    psql(
        &source_url,
        "create table sites (id bigint primary key, name text);
         insert into sites values (1, 'Shop'), (2, 'Blog');
         create table site_logs (id bigint primary key, line text);
         insert into site_logs values (1, 'GET /');",
    )
    .await;

    let path = std::env::temp_dir().join(format!("{source}.dump"));
    let dumped = backups::dump(&source_url, &path).await;
    let restored = match &dumped {
        Ok(()) => backups::restore_file(&target_url, &path).await,
        Err(error) => Err(error.clone()),
    };
    let _ = std::fs::remove_file(&path);
    let sites = psql(
        &target_url,
        "select string_agg(name, ',' order by id) from sites",
    )
    .await;
    let logs = psql(&target_url, "select count(*) from site_logs").await;
    for name in [&source, &target] {
        psql(&url, &format!("drop database if exists {name}")).await;
    }

    dumped.expect("pg_dump works");
    restored.expect("pg_restore works");
    assert_eq!(sites, "Shop,Blog");
    // The table comes back, without its rows.
    assert_eq!(logs, "0");

    Ok(())
}

#[laravel::test]
async fn admins_back_up_now_and_see_recent_backups(app: Application) -> laravel::Result<()> {
    let workflows = laravel::workflow::fake();
    integrations::save(&bucket(), None).await?;
    let (team, owner) = support::member(app::models::Role::Owner).await?;

    app.post("/settings/server/backups")
        .acting_as(&owner)
        .await
        .assert_forbidden();
    workflows.assert_nothing_started();

    let mut root = owner.clone();
    laravel::model::update!(root {
        is_admin: true,
        current_team_id: Some(team.id)
    })
    .await?;
    app.post("/settings/server/backups")
        .acting_as(&root)
        .await
        .assert_redirect();
    workflows.assert_started::<BackUpDatabase>();

    let at = laravel::now().timestamp();
    db::table("backups")
        .insert(values! {
            key: "backups/supernova-1.dump", status: "done", bytes: 2048,
            started_at: at, finished_at: at, created_at: at, updated_at: at,
        })
        .await?;
    app.get("/settings/server")
        .acting_as(&root)
        .await
        .assert_inertia()
        .has_count("backups", 1)
        .equals("backups.0.status", "done")
        .equals("backups_ready", true)
        .etc();

    Ok(())
}

#[laravel::test]
async fn backups_say_when_they_are_in_a_bucket_no_longer_used(
    _app: Application,
) -> laravel::Result<()> {
    let old = bucket();
    let mut new = bucket();
    new.provider = Provider::S3 {
        region: "us-east-1".into(),
    };
    let now = laravel::now().timestamp();
    db::table("backups")
        .insert(values! {
            key: "backups/old.dump", status: "done", started_at: now, created_at: now, updated_at: now,
        })
        .await?;
    let place = async || -> laravel::Result<Option<String>> {
        Ok(backups::latest(1).await?.remove(0).stored_in)
    };

    // Removing the bucket, then adding another, still says where it was.
    backups::bucket_changed(Some(&old), None).await?;
    backups::bucket_changed(None, Some(&new)).await?;
    assert_eq!(
        place().await?.as_deref(),
        Some("acct.r2.cloudflarestorage.com/supernova")
    );
    integrations::save(&new, None).await?;
    let error = backups::restore("backups/old.dump").await?.unwrap_err();
    assert!(error.contains("acct.r2.cloudflarestorage.com"), "{error}");

    backups::bucket_changed(Some(&new), Some(&old)).await?;
    assert_eq!(place().await?, None);

    Ok(())
}
