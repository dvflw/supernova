use std::path::PathBuf;

use app::installer::{check_database, fingerprint};
use laravel::config::database::ConnectionConfig;
use laravel::db::DatabaseManager;
use laravel::testing::prelude::*;
use serde_json::json;

const CODE: &str = "k7pm-x2qd-9wrt";

/// A folder as `deploy/setup.sh` would make it. Each test has its own.
fn folder() -> PathBuf {
    let name = std::thread::current()
        .name()
        .unwrap_or("installer")
        .to_string();
    std::env::temp_dir().join(format!("sn-{}-{name}", std::process::id()))
}

fn status(name: &str, content: &str) {
    std::fs::write(folder().join("status").join(name), content).unwrap();
}

fn request(name: &str) -> Option<String> {
    std::fs::read_to_string(folder().join("requests").join(name)).ok()
}

fn installing() -> Application {
    let dir = folder();
    for part in ["status", "requests"] {
        std::fs::create_dir_all(dir.join(part)).unwrap();
    }
    status("code", &format!("{}\n", fingerprint(CODE)));
    app::testing::configure()
        .with_env("SETUP_DIR", dir.to_str().unwrap())
        .create()
}

fn with_code() -> Application {
    app::testing::configure()
        .with_env("SETUP_CODE", CODE)
        .create()
}

#[laravel::test(app = installing)]
async fn only_the_installer_answers_until_there_is_a_database(app: Application) {
    app.get("/").await.assert_redirect_to("/install");
    app.get("/install")
        .await
        .assert_inertia()
        .component("install/Unlock");
    app.get("/login").await.assert_status(404);
    app.get("/register").await.assert_status(404);
    app.get("/up").await.assert_ok();

    // Nothing works without the code.
    app.get("/install/progress").await.assert_forbidden();
    app.post("/install/address")
        .json(json!({ "host": "supernova.localhost" }))
        .await
        .assert_forbidden();
    app.post("/install/launch")
        .json(json!({ "database": "local", "queue": "redis" }))
        .await
        .assert_forbidden();
    app.post("/install/unlock")
        .json(json!({ "code": "aaaa-bbbb-cccc" }))
        .await
        .assert_invalid(&["code"]);
    app.post("/install/unlock")
        .json(json!({ "code": "K7PM X2QD 9WRT" }))
        .await
        .assert_redirect_to("/install");
}

#[laravel::test(app = installing)]
async fn answers_wait_for_https_and_reach_the_script(app: Application) {
    let unlocked = json!({ "installer_unlocked": true });
    let local = json!({ "database": "local", "queue": "redis" });

    app.post("/install/address")
        .with_session(unlocked.clone())
        .json(json!({ "host": "example.com; reboot" }))
        .await
        .assert_invalid(&["host"]);
    app.post("/install/address")
        .with_session(unlocked.clone())
        .json(json!({ "host": "Supernova.localhost" }))
        .await
        .assert_redirect_to("/install");
    assert_eq!(request("address").as_deref(), Some("supernova.localhost\n"));

    status("address", "supernova.localhost working\n");
    app.post("/install/launch")
        .with_session(unlocked.clone())
        .json(local.clone())
        .await
        .assert_status(409);
    assert_eq!(request("launch"), None);

    status("address", "supernova.localhost ready\n");
    app.post("/install/launch")
        .with_session(unlocked.clone())
        .json(local)
        .await
        .assert_redirect_to("/install");
    assert_eq!(
        request("launch").as_deref(),
        Some("database=local\nqueue=redis\n")
    );

    status("progress", "images running\nimages done\ntables failed\n");
    status("error", "disk full\n");
    app.get("/install")
        .with_session(unlocked.clone())
        .await
        .assert_inertia()
        .component("install/Index")
        .equals("steps.1.state", "failed")
        .equals("error", "disk full")
        .equals("asked", "launch");
}

#[laravel::test]
async fn supernova_wants_an_empty_postgres(_app: Application) -> laravel::Result<()> {
    let ours = laravel::db::query!("SELECT current_database()::text")
        .scalar::<String>()
        .await?
        .expect("a name");
    let server = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://supernova:supernova@127.0.0.1/supernova".into());
    let server = server.rsplit_once('/').expect("a database").0;

    let used = check_database(&format!("{server}/{ours}"), false).await?;
    assert!(used.unwrap_err().contains("already has tables"));
    // Unless they're from an earlier try of this install.
    let again = check_database(&format!("{server}/{ours}"), true).await?;
    assert_eq!(again, Ok(()));

    // Not on the test's own connection, which is in a transaction.
    let manager = laravel::resolve::<DatabaseManager>().await?;
    let admin = manager.connect(ConnectionConfig::new(format!("{server}/{ours}")))?;
    laravel::db::query!(admin, "DROP DATABASE IF EXISTS sn_installer_empty")
        .statement()
        .await?;
    laravel::db::query!(admin, "CREATE DATABASE sn_installer_empty")
        .statement()
        .await?;
    let fresh = check_database(&format!("{server}/sn_installer_empty"), false).await?;
    laravel::db::query!(admin, "DROP DATABASE sn_installer_empty WITH (FORCE)")
        .statement()
        .await?;
    assert_eq!(fresh, Ok(()));

    let nobody = check_database("postgres://u:p@127.0.0.1:1/none", false).await?;
    assert!(nobody.unwrap_err().contains("Couldn't connect"));
    Ok(())
}

#[laravel::test(app = with_code)]
async fn the_first_account_needs_the_code(app: Application) -> laravel::Result<()> {
    let account = |code: &str| {
        json!({
            "name": "Sam Example",
            "email": "sam@example.com",
            "password": "a-long-password",
            "password_confirmation": "a-long-password",
            "code": code,
        })
    };
    app.get("/register")
        .await
        .assert_inertia()
        .equals("needsCode", true);
    app.post("/register")
        .json(account(""))
        .await
        .assert_invalid(&["code"]);
    app.post("/register")
        .json(account(CODE))
        .await
        .assert_redirect_to("/");
    Ok(())
}
