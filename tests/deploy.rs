mod support;

use std::sync::{Arc, Mutex};

use app::http::handlers::teams::projects::deployments;
use app::machines::local::{BuildHost, FakeBuilds};
use app::models::{
    AuditLog, CloudAccount, CloudProvider, Deployment, DeploymentStatus, Framework, GithubApp,
    GithubInstallation, Project, Role, Site, SiteEnvVar, Team, User, Zone,
};
use app::runtime::{FakeDriver, RuntimeDriver};
use app::workflows::{DeploySite, RunRelease};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::process::{self, Invocation};
use laravel::testing::prelude::*;
use laravel::workflow;
use serde_json::json;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn with_builds() -> Application {
    app::testing::configure()
        .with_env("BUILDKIT_HOST", "tcp://buildkitd:1234")
        .create()
}

fn with_microvms() -> Application {
    app::testing::configure()
        .with_env("MICROVM_TOKEN", "do-token")
        .with_env("R2_ACCOUNT_ID", "r2acct")
        .with_env("R2_BUCKET", "builds")
        .with_env("R2_ACCESS_KEY_ID", "r2-key")
        .with_env("R2_SECRET_ACCESS_KEY", "r2-secret")
        .create()
}

/// A throwaway RSA key made with openssl, once per test run, so no private
/// key lives in the repository.
fn test_key() -> String {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let path =
            std::env::temp_dir().join(format!("supernova-deploy-key-{}.pem", std::process::id()));
        let status = std::process::Command::new("openssl")
            .args(["genrsa", "-traditional", "-out"])
            .arg(&path)
            .arg("2048")
            .stderr(std::process::Stdio::null())
            .status()
            .expect("openssl");
        assert!(status.success(), "openssl genrsa failed");
        let key = std::fs::read_to_string(&path).expect("key");
        let _ = std::fs::remove_file(&path);
        key
    })
    .clone()
}

/// A static site at www.acme.test in a connected zone, deploying
/// `dvflw/acme-www` through installation 42.
async fn deployable_site(
    framework: Framework,
) -> laravel::Result<(Team, Project, Site, Deployment)> {
    let (team, _) = support::member(Role::Owner).await?;
    let private_key = test_key();
    create!(GithubApp::factory() { app_id: 9001, private_key: &private_key }).await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    installation.teams().attach(&team).await?;

    let account = create!(CloudAccount::factory() {
        external_id: "acct1",
        api_token: "good-token",
    })
    .await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        account_id: account.id,
        external_id: "zone1",
        name: "acme.test",
    })
    .await?;

    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        slug: "acme-www",
        framework,
        repository: "dvflw/acme-www",
        production_branch: "main",
        domain: "www.acme.test",
        zone_id: zone.id,
    })
    .await?;
    let deployment = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "push",
        branch: "main",
        commit_sha: SHA,
        commit_message: "Fix the footer",
        github_installation_id: installation.id,
    })
    .await?;

    Ok((team, project, site, deployment))
}

/// What the fake Cloudflare was asked to do, in order.
type Calls = Arc<Mutex<Vec<String>>>;

/// What Trivy reports on a Next.js image in these tests.
const SCAN_REPORT: &str = r#"{"Results":[{"Target":"Node.js","Vulnerabilities":[
    {"VulnerabilityID":"CVE-2025-29927","PkgName":"next","InstalledVersion":"15.0.0",
     "FixedVersion":"15.2.3","Severity":"CRITICAL","Title":"Middleware bypass",
     "PrimaryURL":"https://avd.aquasec.com/nvd/cve-2025-29927"}]}]}"#;

fn fake_apis() -> (client::HttpFake, Calls) {
    let calls: Calls = Arc::default();
    let seen = calls.clone();

    let fake = client::fake()
        .with(
            "api.github.com/app/installations/42/access_tokens",
            json!({ "token": "ghs_test" }),
        )
        .with("api.github.com/repos/dvflw/acme-www/deployments*", {
            let seen = seen.clone();
            move |request: &Request| {
                assert!(request.has_header("authorization", "Bearer ghs_test"));
                let url = request.url().to_string();
                let data = request.data();
                if url.ends_with("/deployments") {
                    assert_eq!(data["ref"], SHA);
                    match data["environment"].as_str().unwrap_or_default() {
                        "production" => seen.lock().unwrap().push("github deployment".into()),
                        other => seen
                            .lock()
                            .unwrap()
                            .push(format!("github deployment {other}")),
                    }
                    return client::response().status(201).json(json!({ "id": 777 }));
                }
                assert!(url.ends_with("/statuses"), "{url}");
                if !url.ends_with("/deployments/777/statuses") {
                    let id = url.rsplit('/').nth(1).unwrap_or_default().to_string();
                    let state = data["state"].as_str().unwrap_or_default().to_string();
                    seen.lock().unwrap().push(format!("github {state} {id}"));
                    return client::response().status(201).json(json!({ "id": 2 }));
                }
                assert!(
                    data["log_url"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("/deployments/"),
                );
                let state = data["state"].as_str().unwrap_or_default().to_string();
                let link = data["environment_url"].as_str().unwrap_or_default();
                seen.lock()
                    .unwrap()
                    .push(format!("github {state} {link}").trim_end().to_string());
                client::response().status(201).json(json!({ "id": 1 }))
            }
        })
        .with(
            "api.github.com/repos/dvflw/acme-www/tarball/*",
            |request: &Request| {
                assert!(request.has_header("authorization", "Bearer ghs_test"));
                client::response().body("not really a tarball")
            },
        )
        .with("api.digitalocean.com/*", {
            let seen = seen.clone();
            move |request: &Request| {
                assert!(request.has_header("authorization", "Bearer do-token"));
                let url = request.url().to_string();
                let method = request.method();
                if url.ends_with("/v2/microvms") && method == Method::POST {
                    let data = request.data();
                    assert_eq!(data["source"]["oci_ref"], "ghcr.io/dvflw/supernova:builder");
                    assert_eq!(data["region"], "mkc1");
                    let mode = data["environment"]["SN_MODE"].as_str().unwrap_or_default();
                    if mode == "image" {
                        assert!(
                            data["environment"]["SN_IMAGE"]
                                .as_str()
                                .unwrap_or_default()
                                .starts_with("supernova/site-")
                        );
                    }
                    // Signed too, so the machine never sees the bucket's keys.
                    for key in ["SN_CACHE_PUT_URL", "SN_CACHE_GET_URL"] {
                        let url = data["environment"][key].as_str().unwrap();
                        assert!(url.contains("/build-caches/"), "{url}");
                    }
                    for key in ["SN_SOURCE_URL", "SN_OUTPUT_URL"] {
                        assert!(
                            data["environment"][key]
                                .as_str()
                                .unwrap_or_default()
                                .starts_with(
                                    "https://r2acct.r2.cloudflarestorage.com/builds/deployments/"
                                ),
                            "{key} is a signed R2 link"
                        );
                    }
                    seen.lock().unwrap().push(format!("vm create {mode}"));
                    return client::response()
                        .status(201)
                        .json(json!({ "microvm": { "id": "vm-1", "state": "creating" } }));
                }
                if url.ends_with("/microvms/vm-1/exec") {
                    let argv = request.data()["argv"].clone();
                    let stdout = match argv[0].as_str() {
                        Some("sn-start") => "started\n",
                        Some("sn-poll") => "0\nSTEP 1/2: FROM node\nBuild finished\n",
                        other => panic!("unexpected command {other:?}"),
                    };
                    seen.lock()
                        .unwrap()
                        .push(format!("vm {}", argv[0].as_str().unwrap()));
                    use base64::Engine;
                    return client::response().json(json!({
                        "exit_code": 0,
                        "output_encoding": "base64",
                        "stdout": base64::engine::general_purpose::STANDARD.encode(stdout),
                        "stderr": "",
                    }));
                }
                if url.ends_with("/microvms/vm-1") && method == Method::DELETE {
                    seen.lock().unwrap().push("vm delete".into());
                    return client::response().status(204);
                }
                panic!("unexpected DigitalOcean call: {method} {url}");
            }
        })
        .with("r2acct.r2.cloudflarestorage.com/*", {
            let seen = seen.clone();
            move |request: &Request| {
                let url = request.url().to_string();
                assert!(url.contains("X-Amz-Signature="));
                let file = url
                    .split('?')
                    .next()
                    .unwrap_or_default()
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                seen.lock()
                    .unwrap()
                    .push(format!("r2 {} {file}", request.method()));
                if file == "scan.json" {
                    return client::response().body(SCAN_REPORT);
                }
                client::response().body("archive bytes")
            }
        })
        .with("api.cloudflare.com/*", move |request: &Request| {
            let url = request.url().to_string();
            let method = request.method();
            let ok = |result: serde_json::Value| {
                client::response().json(json!({ "success": true, "errors": [], "result": result }))
            };

            if url.contains("/assets-upload-session") {
                assert!(request.has_header("authorization", "Bearer good-token"));
                seen.lock().unwrap().push("session".into());
                let hash = request.data()["manifest"]["/index.html"]["hash"].clone();
                return ok(json!({ "jwt": "upload-jwt", "buckets": [[hash]] }));
            }
            if url.contains("/workers/assets/upload") {
                assert!(request.has_header("authorization", "Bearer upload-jwt"));
                seen.lock().unwrap().push("upload".into());
                return client::response().status(201).json(
                    json!({ "success": true, "errors": [], "result": { "jwt": "done-jwt" } }),
                );
            }
            if url.contains("/workers/scripts/")
                && url.ends_with("/versions")
                && method == Method::POST
            {
                let script = url
                    .split("/workers/scripts/")
                    .nth(1)
                    .unwrap_or_default()
                    .trim_end_matches("/versions")
                    .to_string();
                let metadata: serde_json::Value = request
                    .files()
                    .iter()
                    .find(|file| file.name() == "metadata")
                    .map(|file| serde_json::from_slice(file.contents()).unwrap())
                    .unwrap_or_default();
                let code = request
                    .files()
                    .iter()
                    .find(|file| file.name() == "worker.js")
                    .map(|file| String::from_utf8_lossy(file.contents()).to_string())
                    .unwrap_or_default();
                let preview = metadata["annotations"]["workers/alias"].is_string();
                // Only previews run the preview Worker before their assets.
                assert_eq!(
                    metadata["assets"]["config"]["run_worker_first"] == json!(true),
                    preview
                );
                assert_eq!(code.contains("PREVIEW_PASSWORD"), preview);
                let password = metadata["bindings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|binding| binding["name"] == "PREVIEW_PASSWORD")
                    .map(|binding| {
                        assert_eq!(binding["type"], "secret_text");
                        binding["text"].as_str().unwrap_or_default().to_string()
                    });
                let label = match (preview, password) {
                    (false, _) => format!("version {script}"),
                    (true, None) => format!("version {script} preview"),
                    (true, Some(password)) => format!("version {script} preview {password}"),
                };
                seen.lock().unwrap().push(label);
                return ok(json!({ "id": "version-1" }));
            }
            if url.contains("/workers/scripts/") && url.ends_with("/deployments") {
                let version = request.data()["versions"][0]["version_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                seen.lock().unwrap().push(format!("deploy {version}"));
                return ok(json!({ "id": "dep-1" }));
            }
            if url.contains("/workers/domains") && method == Method::PUT {
                let data = request.data();
                seen.lock().unwrap().push(format!(
                    "domain {} {}",
                    data["hostname"].as_str().unwrap_or_default(),
                    data["zone_id"].as_str().unwrap_or_default()
                ));
                return ok(json!({ "id": "d1" }));
            }
            if url.ends_with("/workers/subdomain") {
                return ok(json!({ "subdomain": "acme" }));
            }
            if url.ends_with("/subdomain") {
                if method == Method::POST {
                    let data = request.data();
                    assert_eq!(data["previews_enabled"], true);
                    assert_eq!(data["enabled"], false, "the workers.dev route stays off");
                    seen.lock().unwrap().push("version urls on".into());
                }
                return ok(json!({ "enabled": false, "previews_enabled": false }));
            }
            if url.ends_with("/purge_cache") {
                let host = request.data()["hosts"][0].as_str().unwrap_or_default().to_string();
                seen.lock().unwrap().push(format!("purge {host}"));
                return ok(json!({ "id": "p1" }));
            }
            if url.ends_with("/cfd_tunnel/tunnel-1/token") {
                seen.lock().unwrap().push("tunnel token".into());
                return ok(json!("tunnel-secret"));
            }
            if url.ends_with("/cfd_tunnel/tunnel-1/configurations") {
                if method == Method::PUT {
                    let ingress = &request.data()["config"]["ingress"];
                    seen.lock().unwrap().push(format!(
                        "ingress {} {}",
                        ingress[0]["hostname"].as_str().unwrap_or_default(),
                        ingress[0]["service"].as_str().unwrap_or_default()
                    ));
                    return ok(json!({}));
                }
                return ok(json!({ "config": { "ingress": [{ "service": "http_status:404" }] } }));
            }
            if url.contains("/dns_records") && method == Method::POST {
                let data = request.data();
                seen.lock().unwrap().push(format!(
                    "dns {} {} {}",
                    data["type"].as_str().unwrap_or_default(),
                    data["name"].as_str().unwrap_or_default(),
                    data["content"].as_str().unwrap_or_default()
                ));
                return ok(json!({ "id": "r1", "type": "CNAME", "name": data["name"], "content": data["content"], "proxied": true, "ttl": 1 }));
            }
            if url.contains("/dns_records") {
                return ok(json!([]));
            }
            panic!("unexpected Cloudflare call: {method} {url}");
        })
        .prevent_stray_requests();

    (fake, calls)
}

/// tar does nothing; buildctl "builds" an index.html into its output folder.
fn fake_build() -> process::ProcessFake {
    process::fake()
        .with("tar *", "")
        .with("buildctl *", |invocation: &Invocation| {
            let dest = invocation
                .arguments()
                .iter()
                .filter_map(|argument| argument.to_str())
                .find_map(|argument| argument.strip_prefix("type=local,dest="))
                .expect("an output folder")
                .to_string();
            std::fs::create_dir_all(&dest).unwrap();
            std::fs::write(format!("{dest}/index.html"), "<head></head><h1>Acme</h1>").unwrap();
            process::result().output("#1 [internal] load build definition\n#5 DONE 0.4s\n")
        })
}

#[laravel::test(app = with_builds)]
async fn a_static_site_is_built_uploaded_and_put_live(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Static).await?;
    let (_http, calls) = fake_apis();
    let processes = fake_build();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    processes.assert_ran_where(|process| {
        process
            .command()
            .starts_with("buildctl --addr tcp://buildkitd:1234 build --frontend dockerfile.v0")
    });
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "github deployment".to_string(),
            "github in_progress".into(),
            "session".into(),
            "upload".into(),
            // The Worker's name includes the site's ID, which is never reused.
            format!("version sn-{}-acme-www", site.id),
            "deploy version-1".into(),
            "domain www.acme.test zone1".into(),
            "purge www.acme.test".into(),
            "github success https://www.acme.test".into(),
        ]
    );

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    assert_eq!(deployment.worker_version_id.as_deref(), Some("version-1"));
    assert!(deployment.started_at.is_some() && deployment.finished_at.is_some());
    let log = deployment.log.unwrap_or_default();
    assert!(
        log.contains("Downloading dvflw/acme-www at 0123456"),
        "{log}"
    );
    assert!(log.contains("#5 DONE"), "{log}");
    assert!(log.contains("Live at https://www.acme.test"), "{log}");

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn a_failed_build_stops_without_retrying_and_says_why(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Static).await?;
    let (_http, calls) = fake_apis();
    let _processes = process::fake().with("tar *", "").with(
        "buildctl *",
        process::result()
            .output("ERROR: npm ERR! missing script\n")
            .exit_code(1),
    );

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    // Nothing was uploaded, and GitHub hears that the deploy failed.
    assert_eq!(
        *calls.lock().unwrap(),
        ["github deployment", "github in_progress", "github failure"]
    );
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert_eq!(
        deployment.error.as_deref(),
        Some("The build failed. The log above shows where.")
    );
    assert!(
        deployment
            .log
            .unwrap_or_default()
            .contains("npm ERR! missing script")
    );

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn nextjs_sites_need_microvms(app: Application) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Nextjs).await?;
    let _processes = process::fake();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert!(
        deployment
            .error
            .unwrap_or_default()
            .starts_with("Next.js sites need a build machine")
    );

    Ok(())
}

/// Gives the site's Cloudflare account a tunnel, as connecting it does.
async fn with_tunnel() -> laravel::Result<CloudAccount> {
    let mut account = CloudAccount::query().first().await?.unwrap();
    laravel::model::update!(account {
        tunnel_id: Some("tunnel-1".to_string())
    })
    .await?;
    Ok(account)
}

fn fake_driver(app: &Application) -> Arc<FakeDriver> {
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    driver
}

#[laravel::test(app = with_microvms)]
async fn nextjs_sites_build_an_image_and_run_as_a_container(
    app: Application,
) -> laravel::Result<()> {
    let (team, project, site, deployment) = deployable_site(Framework::Nextjs).await?;
    let account = with_tunnel().await?;
    let driver = fake_driver(&app);
    let (_http, calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let image = format!("supernova/site-{}:{}", site.id, deployment.id);
    let container = format!("sn-site-{}-{}", site.id, deployment.id);
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "github deployment".to_string(),
            "github in_progress".into(),
            "r2 PUT bundle.tar.gz".into(),
            "vm create image".into(),
            "vm sn-start".into(),
            "vm sn-poll".into(),
            "vm delete".into(),
            "r2 GET output.tar.gz".into(),
            "r2 GET scan.json".into(),
            "r2 DELETE bundle.tar.gz".into(),
            "r2 DELETE output.tar.gz".into(),
            "r2 DELETE scan.json".into(),
            "tunnel token".into(),
            // The hostname goes to Caddy, ahead of the catch-all rule.
            "dns CNAME www.acme.test tunnel-1.cfargotunnel.com".into(),
            "ingress www.acme.test http://app:8000".into(),
            "purge www.acme.test".into(),
            "github success https://www.acme.test".into(),
        ]
    );
    assert_eq!(
        driver.calls(),
        [
            "load".to_string(),
            format!("connector {} tunnel-secret", account.id),
            format!("start {container} {image}"),
            format!("promote www.acme.test {container}"),
            format!("stop all but {container}"),
        ]
    );

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    assert_eq!(deployment.image.as_deref(), Some(image.as_str()));
    assert!(deployment.worker_version_id.is_none());

    // The image's security scan is kept and noted, and never stops it.
    let scan = app::image_scans::for_deployment(deployment.id)
        .await?
        .expect("the scan is kept");
    assert_eq!((scan.critical, scan.high), (1, 0));
    assert_eq!(scan.findings.0[0].fixed.as_deref(), Some("15.2.3"));
    let log = deployment.log.unwrap_or_default();
    assert!(log.contains("Security scan: 1 critical, 0 high"), "{log}");

    // Team members see it on the deployment page.
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    app.get(format!(
        "/teams/{}/projects/{}/sites/{}/deployments/{}",
        team.slug, project.slug, site.slug, deployment.id
    ))
    .acting_as(&viewer)
    .await
    .assert_ok()
    .assert_inertia()
    .component("deployments/Show")
    .equals("scan.critical", 1)
    .equals("scan.findings.0.package", "next")
    .etc();

    Ok(())
}

#[laravel::test(app = with_microvms)]
async fn a_nextjs_site_that_never_starts_fails_and_keeps_its_route(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let driver = fake_driver(&app);
    *driver.fail_start.lock().unwrap() =
        Some("The site didn't start listening on port 3000 within 60 seconds.".into());
    let (_http, calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    // Neither Caddy nor the tunnel moved off the live release.
    assert!(
        !driver
            .calls()
            .iter()
            .any(|call| call.starts_with("promote"))
    );
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.starts_with("ingress"))
    );
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert!(
        deployment
            .error
            .unwrap_or_default()
            .contains("didn't start listening on port 3000")
    );

    Ok(())
}

#[laravel::test(app = with_microvms)]
async fn a_nextjs_site_needs_its_accounts_tunnel(app: Application) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Nextjs).await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    // It says so before spending a build on it.
    assert!(driver.calls().is_empty(), "{:?}", driver.calls());
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert!(
        deployment
            .error
            .unwrap_or_default()
            .contains("has no tunnel yet")
    );

    Ok(())
}

#[laravel::test]
async fn a_nextjs_rollback_runs_the_earlier_image_on_the_builder(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (team, project, site, first) = deployable_site(Framework::Nextjs).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );

    let mut first = first;
    let old_image = format!("supernova/site-{}:{}", site.id, first.id);
    laravel::model::update!(first {
        status: DeploymentStatus::Ready,
        image: Some(old_image.clone()),
        finished_at: Some(laravel::time::Timestamp::now()),
    })
    .await?;
    let live = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "fedcba9876543210fedcba9876543210fedcba98",
        github_installation_id: first.github_installation_id,
        image: "supernova/site-1:99",
        finished_at: laravel::time::Timestamp::now(),
    })
    .await?;

    app.get(&url)
        .acting_as(&member)
        .await
        .assert_inertia()
        .equals("releases", json!([live.id, first.id]));

    // Commits that changed nothing the site watches don't push releases off
    // the list, and aren't the site's status.
    for n in 0..12 {
        create!(Deployment {
            site_id: site.id,
            status: DeploymentStatus::Cancelled,
            trigger: "push",
            branch: "main",
            commit_sha: format!("{n:040}"),
            error: "Skipped: nothing this site watches changed since fedcba9.",
        })
        .await?;
    }
    // Nor do failed deploys.
    let mut failed = Vec::new();
    for n in 0..10 {
        let deployment = create!(Deployment {
            site_id: site.id,
            status: DeploymentStatus::Failed,
            trigger: "push",
            branch: "main",
            commit_sha: format!("{n:040}"),
            error: "The build failed.",
        })
        .await?;
        failed.insert(0, deployment.id);
    }
    let page = app.get(&url).acting_as(&member).await.assert_inertia();
    let ids = |prop: &str| -> Vec<i64> {
        let list = page.prop(prop);
        let list = list.and_then(|l| l.as_array()).expect("a list");
        list.iter().filter_map(|d| d["id"].as_i64()).collect()
    };
    assert_eq!(
        ids("deployments"),
        [failed, vec![live.id, first.id]].concat()
    );
    assert_eq!(ids("skipped").len(), 10);
    page.equals("older", true);
    app.get(format!("{url}?listed=30"))
        .acting_as(&member)
        .await
        .assert_inertia()
        .equals("older", false);
    app.get(format!("/teams/{}/projects/{}", team.slug, project.slug))
        .acting_as(&member)
        .await
        .assert_inertia()
        .equals("sites.0.deployment_status", "failed");

    app.post(format!("{url}/deployments/{}/rollback", first.id))
        .acting_as(&member)
        .await
        .assert_redirect();

    let rollback = Deployment::query()
        .order_by(Deployment::id.desc())
        .first()
        .await?
        .unwrap();
    assert_eq!(rollback.trigger, "rollback");
    assert_eq!(rollback.status, DeploymentStatus::Queued);
    assert_eq!(rollback.image.as_deref(), Some(old_image.as_str()));
    workflows.assert_started_where::<RunRelease>(|run| run.deployment_id == rollback.id);

    Ok(())
}

#[laravel::test]
async fn run_release_puts_an_earlier_image_live(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    let account = with_tunnel().await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "rollback".to_string(),
        image: Some("supernova/site-1:7".to_string()),
    })
    .await?;

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let container = format!("sn-site-{}-{}", site.id, deployment.id);
    assert_eq!(
        driver.calls(),
        [
            format!("connector {} tunnel-secret", account.id),
            format!("start {container} supernova/site-1:7"),
            format!("promote www.acme.test {container}"),
            format!("stop all but {container}"),
        ]
    );
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);

    Ok(())
}

#[laravel::test]
async fn a_restart_runs_what_is_live_when_its_turn_comes(app: Application) -> laravel::Result<()> {
    let (_, _, site, mut deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();
    laravel::model::update!(deployment {
        trigger: "variables".to_string(),
        image: Some("supernova/site-1:7".to_string()),
    })
    .await?;
    // A build that was already running went live in the meantime.
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "8888888888888888888888888888888888888888",
        image: "supernova/site-1:8",
        finished_at: laravel::now().timestamp(),
    })
    .await?;
    // It was asked for first, so its id is lower than the restart's.
    laravel::db::table("deployments")
        .filter(laravel::db::col("image").eq("supernova/site-1:8"))
        .update(laravel::db::values! { id: -1 })
        .await?;

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let container = format!("sn-site-{}-{}", site.id, deployment.id);
    assert!(
        driver
            .calls()
            .contains(&format!("start {container} supernova/site-1:8"))
    );
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    assert_eq!(deployment.image.as_deref(), Some("supernova/site-1:8"));
    assert!(deployment.commit_sha.starts_with("8888"));

    Ok(())
}

#[laravel::test]
async fn without_buildkit_the_deployment_fails_with_a_reason(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Static).await?;

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(
        deployment.error.as_deref(),
        Some(
            "Builds aren't set up yet. An admin can pick a build machine under Settings → Integrations. All but this server also need a build bucket."
        )
    );

    Ok(())
}

#[laravel::test]
async fn members_redeploy_a_commit_and_roll_back_to_an_earlier_release(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (team, project, site, first) = deployable_site(Framework::Static).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );

    // Two releases: the first one, then the live one.
    let mut first = first;
    laravel::model::update!(first {
        status: DeploymentStatus::Ready,
        worker_version_id: Some("version-1".to_string()),
        finished_at: Some(laravel::time::Timestamp::now()),
    })
    .await?;
    let live = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "fedcba9876543210fedcba9876543210fedcba98",
        github_installation_id: first.github_installation_id,
        worker_version_id: "version-2",
        github_deployment_id: 555_i64,
        finished_at: laravel::time::Timestamp::now(),
    })
    .await?;

    app.get(&url)
        .acting_as(&member)
        .await
        .assert_inertia()
        .equals("releases", json!([live.id, first.id]));

    app.post(format!("{url}/deployments/{}/redeploy", live.id))
        .acting_as(&member)
        .await
        .assert_redirect();
    let again = Deployment::query()
        .order_by(Deployment::id.desc())
        .first()
        .await?
        .unwrap();
    assert_eq!(again.trigger, "redeploy");
    assert_eq!(again.status, DeploymentStatus::Queued);
    assert_eq!(again.commit_sha, live.commit_sha);
    workflows.assert_started_where::<DeploySite>(|run| run.deployment_id == again.id);

    // The live release can't be rolled back to; the earlier one can.
    let (_http, calls) = fake_apis();
    app.post(format!("{url}/deployments/{}/rollback", live.id))
        .acting_as(&member)
        .await
        .assert_redirect();
    assert!(calls.lock().unwrap().is_empty());

    app.post(format!("{url}/deployments/{}/rollback", first.id))
        .acting_as(&member)
        .await
        .assert_redirect();
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "deploy version-1",
            "purge www.acme.test",
            "github deployment",
            "github success https://www.acme.test",
            // GitHub doesn't retire production deployments by itself.
            "github inactive 555",
        ]
    );

    let rollback = Deployment::query()
        .order_by(Deployment::id.desc())
        .first()
        .await?
        .unwrap();
    assert_eq!(rollback.trigger, "rollback");
    assert_eq!(rollback.status, DeploymentStatus::Ready);
    assert_eq!(rollback.worker_version_id.as_deref(), Some("version-1"));
    assert!(
        AuditLog::query()
            .filter(AuditLog::action.eq("deployment.rolled_back"))
            .exists()
            .await?
    );

    // Viewers can read the log but not deploy.
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    app.get(format!("{url}/deployments/{}", live.id))
        .acting_as(&viewer)
        .await
        .assert_ok();
    app.post(format!("{url}/deployments/{}/redeploy", live.id))
        .acting_as(&viewer)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn an_unlinked_installation_cannot_supply_source(app: Application) -> laravel::Result<()> {
    let (team, project, site, deployment) = deployable_site(Framework::Static).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let installation =
        GithubInstallation::find_or_fail(deployment.github_installation_id.unwrap()).await?;
    installation.teams().detach(&team).await?;
    let (_http, calls) = fake_apis();
    let _processes = process::fake().with("*", "");

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    // Nothing was uploaded, and an installation the team no longer has
    // doesn't get to post deployment statuses either.
    assert!(calls.lock().unwrap().is_empty());
    let failed = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(failed.status, DeploymentStatus::Failed);
    assert!(failed.error.unwrap_or_default().contains("isn't linked"));
    assert!(!failed.log.unwrap_or_default().contains("Downloading"));

    // Redeploying the old commit is refused too, and queues nothing.
    app.post(format!(
        "/teams/{}/projects/{}/sites/{}/deployments/{}/redeploy",
        team.slug, project.slug, site.slug, deployment.id
    ))
    .acting_as(&member)
    .await
    .assert_redirect();
    assert_eq!(
        Deployment::query()
            .filter(Deployment::site_id.eq(site.id))
            .count()
            .await?,
        1
    );

    Ok(())
}

/// tar packs and unpacks for real only in production: here packing writes a
/// placeholder file and unpacking the build output writes an index.html.
fn fake_tar() -> process::ProcessFake {
    process::fake().with("tar *", |invocation: &Invocation| {
        let args: Vec<String> = invocation
            .arguments()
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        if args[0] == "-czf" {
            std::fs::write(&args[1], "bundle").unwrap();
        } else if args[1].ends_with("source.tar.gz") {
            let dest = &args[args.iter().position(|a| a == "-C").unwrap() + 1];
            std::fs::write(
                format!("{dest}/package.json"),
                r#"{"scripts":{"build":"next build"}}"#,
            )
            .unwrap();
            std::fs::write(format!("{dest}/package-lock.json"), "").unwrap();
        } else if args[1].ends_with("output.tar.gz") {
            let dest = &args[args.iter().position(|a| a == "-C").unwrap() + 1];
            std::fs::write(format!("{dest}/index.html"), "<h1>Acme</h1>").unwrap();
        }
        process::result()
    })
}

#[laravel::test(app = with_microvms)]
async fn builds_run_in_a_fresh_microvm_that_is_deleted_after(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Static).await?;
    let (_http, calls) = fake_apis();
    let processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    processes.assert_ran_where(|process| process.command().contains("-czf"));
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "github deployment".to_string(),
            "github in_progress".into(),
            "r2 PUT bundle.tar.gz".into(),
            "vm create files".into(),
            "vm sn-start".into(),
            "vm sn-poll".into(),
            "vm delete".into(),
            "r2 GET output.tar.gz".into(),
            // Both objects are deleted after every build, even a failed one.
            "r2 DELETE bundle.tar.gz".into(),
            "r2 DELETE output.tar.gz".into(),
            "session".into(),
            "upload".into(),
            format!("version sn-{}-acme-www", site.id),
            "deploy version-1".into(),
            "domain www.acme.test zone1".into(),
            "purge www.acme.test".into(),
            "github success https://www.acme.test".into(),
        ]
    );

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    let log = deployment.log.unwrap_or_default();
    assert!(log.contains("Starting a build machine"), "{log}");
    assert!(log.contains("STEP 1/2: FROM node"), "{log}");
    assert!(log.contains("Build finished"), "{log}");

    Ok(())
}

/// Builds go to this server's own Docker, with nothing else set up.
async fn builds_here(app: &Application) -> laravel::Result<Arc<FakeBuilds>> {
    app::integrations::save(&app::machines::Choice::Local, None).await?;
    let builds = Arc::new(FakeBuilds::default());
    app.swap_as(Arc::clone(&builds) as Arc<dyn BuildHost>);
    Ok(builds)
}

/// The calls so far, without the clearing up that nothing waits for.
fn build_calls(builds: &FakeBuilds) -> Vec<String> {
    let calls = builds.calls.lock().unwrap().clone();
    calls
        .into_iter()
        .filter(|call| !call.starts_with("keep"))
        .collect()
}

#[laravel::test]
async fn static_sites_build_on_this_server_without_a_bucket(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Static).await?;
    let builds = builds_here(&app).await?;
    *builds.busy.lock().unwrap() = 1;
    let (_http, calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    assert_eq!(
        build_calls(&builds),
        [
            format!("start build-caches/{}/production.tar.zst", site.id),
            "fetch /sn/output.tar.gz".into(),
            "remove".into(),
        ]
    );
    let environment = builds.environments.lock().unwrap()[0].clone();
    assert_eq!(environment["SN_MODE"], "files");
    assert_eq!(environment["SN_SOURCE_URL"], "file:///sn/bundle.tar.gz");
    assert!(environment.values().all(|value| !value.contains("https:")));
    let calls = calls.lock().unwrap().clone();
    assert!(
        !calls.iter().any(|call| call.starts_with("r2")),
        "{calls:?}"
    );

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    let log = deployment.log.unwrap_or_default();
    assert!(log.contains("Waiting for the builds"), "{log}");
    assert!(log.contains("Build finished"), "{log}");
    Ok(())
}

#[laravel::test]
async fn nextjs_sites_build_on_this_server(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let driver = fake_driver(&app);
    let builds = builds_here(&app).await?;
    let (_http, _calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    assert_eq!(
        build_calls(&builds),
        [
            format!("start build-caches/{}/production.tar.zst", site.id),
            "fetch /sn/output.tar.gz".into(),
            "fetch /sn/scan.json".into(),
            "remove".into(),
        ]
    );
    let environment = builds.environments.lock().unwrap()[0].clone();
    assert_eq!(
        environment["SN_IMAGE"],
        format!("supernova/site-{}:{}", site.id, deployment.id)
    );
    assert_eq!(driver.calls()[0], "load");
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    Ok(())
}

#[laravel::test]
async fn a_refused_tunnel_route_restores_the_live_release(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let driver = fake_driver(&app);
    let live = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "fedcba9876543210fedcba9876543210fedcba98",
        github_installation_id: deployment.github_installation_id,
        image: "supernova/site-1:5",
        finished_at: laravel::time::Timestamp::now(),
    })
    .await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "rollback".to_string(),
        image: Some("supernova/site-1:3".to_string()),
    })
    .await?;
    // The hostname already points somewhere else, so Cloudflare's route is refused.
    let _http = client::fake()
        .with("api.cloudflare.com/*", |request: &Request| {
            let url = request.url().to_string();
            let ok = |result: serde_json::Value| {
                client::response().json(json!({ "success": true, "errors": [], "result": result }))
            };
            if url.ends_with("/token") {
                return ok(json!("tunnel-secret"));
            }
            if url.ends_with("/configurations") {
                return ok(json!({ "config": { "ingress": [] } }));
            }
            ok(json!([{ "id": "r9", "type": "A", "name": "www.acme.test", "content": "192.0.2.1", "proxied": true, "ttl": 1 }]))
        })
        .prevent_stray_requests();

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    let new = format!("sn-site-{}-{}", site.id, deployment.id);
    let old = format!("sn-site-{}-{}", site.id, live.id);
    assert_eq!(
        driver.calls()[1..],
        [
            format!("start {new} supernova/site-1:3"),
            format!("promote www.acme.test {new}"),
            format!("start {old} supernova/site-1:5"),
            format!("promote www.acme.test {old}"),
            // The refused one doesn't keep running.
            format!("stop all but {old}"),
        ]
    );
    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);

    Ok(())
}

#[laravel::test]
async fn members_manage_a_sites_environment_variables(app: Application) -> laravel::Result<()> {
    let (team, project, site, _) = deployable_site(Framework::Nextjs).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );

    app.put(format!("{url}/env"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "key": "API_URL", "value": "https://api.test" }))
        .await
        .assert_redirect();
    app.put(format!("{url}/env"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "key": "SECRET", "value": "one" }))
        .await
        .assert_redirect();
    // Saving the same key replaces its value.
    app.put(format!("{url}/env"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "key": "SECRET", "value": "two" }))
        .await
        .assert_redirect();
    assert_eq!(
        SiteEnvVar::pairs(&site, false).await?,
        [
            ("API_URL".to_string(), "https://api.test".to_string()),
            ("SECRET".to_string(), "two".to_string()),
        ]
    );

    for key in ["PORT", "1BAD", "has-dash", ""] {
        app.put(format!("{url}/env"))
            .acting_as(&member)
            .from(&url)
            .json(json!({ "key": key, "value": "x" }))
            .await
            .assert_invalid(&["key"]);
    }

    // Values are encrypted at rest and never in the audit log.
    let stored = laravel::db::query!("select value from site_env_vars where key = 'SECRET'")
        .scalar::<String>()
        .await?;
    assert!(!stored.unwrap_or_default().contains("two"));
    let logs = AuditLog::query().get().await?;
    assert!(logs.iter().all(|log| !log.description.contains("two")));

    // Members see values; viewers only keys, and can't change anything.
    app.get(&url)
        .acting_as(&member)
        .await
        .assert_inertia()
        .equals(
            "env.1",
            json!({ "key": "SECRET", "environment": "all", "value": "two" }),
        );
    app.get(&url)
        .acting_as(&viewer)
        .await
        .assert_inertia()
        .equals(
            "env.1",
            json!({ "key": "SECRET", "environment": "all", "value": null }),
        );
    app.put(format!("{url}/env"))
        .acting_as(&viewer)
        .json(json!({ "key": "X", "value": "y" }))
        .await
        .assert_forbidden();

    app.delete(format!("{url}/env"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "key": "SECRET" }))
        .await
        .assert_redirect();
    assert_eq!(SiteEnvVar::pairs(&site, false).await?.len(), 1);

    Ok(())
}

#[laravel::test(app = with_microvms)]
async fn a_nextjs_container_gets_the_sites_variables(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    create!(SiteEnvVar {
        site_id: site.id,
        key: "API_URL",
        value: "https://api.test".to_string(),
    })
    .await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    assert_eq!(
        driver.envs(),
        [vec![(
            "API_URL".to_string(),
            "https://api.test".to_string()
        )]]
    );
    let log = Deployment::find_or_fail(deployment.id)
        .await?
        .log
        .unwrap_or_default();
    assert!(log.contains("With 1 environment variables"), "{log}");
    assert!(!log.contains("https://api.test"), "{log}");

    Ok(())
}

#[laravel::test]
async fn cache_and_github_problems_do_not_fail_a_deploy(app: Application) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let _driver = fake_driver(&app);
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "rollback".to_string(),
        image: Some("supernova/site-1:3".to_string()),
    })
    .await?;
    let _http = client::fake()
        .with("api.github.com/*", client::response().status(500))
        .with("api.cloudflare.com/*", |request: &Request| {
            let url = request.url().to_string();
            let ok = |result: serde_json::Value| {
                client::response().json(json!({ "success": true, "errors": [], "result": result }))
            };
            if url.ends_with("/purge_cache") {
                return client::response().status(403).json(json!({
                    "success": false,
                    "errors": [{ "code": 10000, "message": "Authentication error" }],
                }));
            }
            if url.ends_with("/token") {
                return ok(json!("tunnel-secret"));
            }
            if url.ends_with("/configurations") {
                return ok(json!({ "config": { "ingress": [] } }));
            }
            if request.method() == Method::POST {
                return ok(json!({ "id": "r1", "type": "CNAME", "name": "www.acme.test", "content": "tunnel-1.cfargotunnel.com", "proxied": true, "ttl": 1 }));
            }
            ok(json!([]))
        })
        .prevent_stray_requests();

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Ready);
    let log = deployment.log.unwrap_or_default();
    assert!(log.contains("Couldn't clear Cloudflare's cache"), "{log}");
    assert!(log.contains("Cache Purge: Purge"), "{log}");

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn a_pull_request_preview_goes_to_its_own_address(app: Application) -> laravel::Result<()> {
    let (team, project, site, deployment) = deployable_site(Framework::Static).await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        branch: "pricing".to_string(),
    })
    .await?;
    let (_http, calls) = fake_apis();
    let _processes = fake_build();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let url = format!("https://pr-7-sn-{}-acme-www.acme.workers.dev", site.id);
    // Uploaded as a version, never deployed: production is untouched.
    assert_eq!(
        *calls.lock().unwrap(),
        [
            format!("github deployment preview-pr-7-site-{}", site.id),
            "github in_progress".into(),
            "session".into(),
            "upload".into(),
            format!("version sn-{}-acme-www preview", site.id),
            "version urls on".into(),
            format!("github success {url}"),
        ]
    );
    let preview = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(preview.status, DeploymentStatus::Ready);
    assert_eq!(preview.preview_url.as_deref(), Some(url.as_str()));

    // A preview is never the live release, or one to roll back to.
    let page = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    let owner = User::query().first().await?.unwrap();
    app.get(&page)
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("releases", json!([]));

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn a_preview_stops_when_its_pull_request_closes(app: Application) -> laravel::Result<()> {
    let (_, _, _, deployment) = deployable_site(Framework::Static).await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        status: DeploymentStatus::Cancelled,
        cancelled_at: Some(laravel::time::Timestamp::now()),
    })
    .await?;
    let (_http, calls) = fake_apis();
    let _processes = fake_build();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    // Nothing built, uploaded or reported to GitHub.
    assert!(
        calls.lock().unwrap().is_empty(),
        "{:?}",
        calls.lock().unwrap()
    );
    let preview = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(preview.status, DeploymentStatus::Cancelled);
    assert!(
        preview
            .log
            .unwrap_or_default()
            .contains("pull request closed")
    );

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn a_preview_asks_for_the_sites_preview_password(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Static).await?;
    let mut site = site;
    laravel::model::update!(site {
        preview_password: Some("open sesame".to_string()),
    })
    .await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
    })
    .await?;
    let (_http, calls) = fake_apis();
    let _processes = fake_build();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let calls = calls.lock().unwrap().clone();
    assert!(
        calls.contains(&format!(
            "version sn-{}-acme-www preview open sesame",
            site.id
        )),
        "{calls:?}"
    );
    let log = Deployment::find_or_fail(deployment.id)
        .await?
        .log
        .unwrap_or_default();
    assert!(!log.contains("open sesame"), "{log}");

    Ok(())
}

#[laravel::test]
async fn members_set_a_sites_preview_password(app: Application) -> laravel::Result<()> {
    let (team, project, site, _) = deployable_site(Framework::Static).await?;
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let viewer = User::factory().create().await?;
    support::join(&team, &viewer, Role::Viewer).await?;
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );

    app.put(format!("{url}/preview-password"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "password": "short" }))
        .await
        .assert_invalid(&["password"]);
    app.put(format!("{url}/preview-password"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "password": "open sesame" }))
        .await
        .assert_redirect();
    let saved = Site::find_or_fail(site.id).await?;
    assert_eq!(
        saved.preview_password.as_deref().map(String::as_str),
        Some("open sesame")
    );

    // Encrypted at rest, never in the audit log, never sent with the site.
    let stored = laravel::db::query!("select preview_password from sites")
        .scalar::<String>()
        .await?;
    assert!(!stored.unwrap_or_default().contains("sesame"));
    let logs = AuditLog::query().get().await?;
    assert!(
        logs.iter()
            .any(|log| log.action == "site.preview_password_set")
    );
    assert!(logs.iter().all(|log| !log.description.contains("sesame")));
    app.get(&url)
        .acting_as(&member)
        .await
        .assert_inertia()
        .equals(
            "preview_password",
            json!({ "set": true, "value": "open sesame" }),
        )
        .missing("site.preview_password");
    app.get(&url)
        .acting_as(&viewer)
        .await
        .assert_inertia()
        .equals("preview_password", json!({ "set": true, "value": null }));
    app.put(format!("{url}/preview-password"))
        .acting_as(&viewer)
        .json(json!({ "password": "let me in please" }))
        .await
        .assert_forbidden();

    // Empty removes it.
    app.put(format!("{url}/preview-password"))
        .acting_as(&member)
        .from(&url)
        .json(json!({ "password": "" }))
        .await
        .assert_redirect();
    assert!(
        Site::find_or_fail(site.id)
            .await?
            .preview_password
            .is_none()
    );

    Ok(())
}

#[laravel::test(app = with_microvms)]
async fn a_nextjs_preview_runs_beside_the_live_release(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    let account = with_tunnel().await?;
    let mut site = site;
    laravel::model::update!(site {
        preview_password: Some("open sesame".to_string()),
    })
    .await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        branch: "pricing".to_string(),
    })
    .await?;
    let driver = fake_driver(&app);
    let (_http, calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let image = format!("supernova/site-{}:{}", site.id, deployment.id);
    let container = format!("sn-site-{}-pr-7", site.id);
    // Its own container and hostname; the live release isn't touched.
    assert_eq!(
        driver.calls(),
        [
            "load".to_string(),
            format!("connector {} tunnel-secret", account.id),
            format!("start {container} {image}"),
            format!("promote pr-7-acme-www.acme.test {container} with password"),
        ]
    );
    let calls = calls.lock().unwrap().clone();
    assert!(
        calls.contains(&format!("github deployment preview-pr-7-site-{}", site.id)),
        "{calls:?}"
    );
    assert!(
        calls.contains(&"ingress pr-7-acme-www.acme.test http://app:8000".to_string()),
        "{calls:?}"
    );
    assert!(
        calls.contains(&"github success https://pr-7-acme-www.acme.test".to_string()),
        "{calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call.starts_with("purge")),
        "{calls:?}"
    );

    let preview = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(preview.status, DeploymentStatus::Ready);
    assert_eq!(
        preview.preview_url.as_deref(),
        Some("https://pr-7-acme-www.acme.test")
    );
    let log = preview.log.unwrap_or_default();
    assert!(!log.contains("open sesame"), "{log}");

    Ok(())
}

#[laravel::test]
async fn removing_a_nextjs_preview_takes_its_container_and_route(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, site, _) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let driver = fake_driver(&app);
    let (_http, calls) = fake_apis();

    app.workflow(app::workflows::RemovePreview {
        site_id: site.id,
        pull_request: 7,
    })
    .await
    .assert_completed();

    assert_eq!(driver.calls(), [format!("remove preview {} 7", site.id)]);
    // The tunnel keeps only its catch-all rule.
    assert_eq!(*calls.lock().unwrap(), ["ingress  http_status:404"]);

    Ok(())
}

#[laravel::test(app = with_microvms)]
async fn a_preview_never_takes_a_sites_own_domain(app: Application) -> laravel::Result<()> {
    let (_, project, site, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    create!(Site::factory() {
        project_id: project.id,
        slug: "landing",
        framework: Framework::Nextjs,
        domain: "pr-7-acme-www.acme.test",
        zone_id: site.zone_id.unwrap(),
    })
    .await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
    })
    .await?;
    let driver = fake_driver(&app);
    let (_http, calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_failed();

    assert!(
        !driver.calls().iter().any(|call| call.starts_with("start")),
        "{:?}",
        driver.calls()
    );
    calls.lock().unwrap().clear();
    let preview = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(preview.status, DeploymentStatus::Failed);
    assert!(
        preview
            .error
            .unwrap_or_default()
            .contains("is a site's own domain")
    );

    // Closing the pull request leaves that site's route alone.
    app.workflow(app::workflows::RemovePreview {
        site_id: site.id,
        pull_request: 7,
    })
    .await
    .assert_completed();
    assert!(
        calls.lock().unwrap().is_empty(),
        "{:?}",
        calls.lock().unwrap()
    );

    Ok(())
}

#[laravel::test]
async fn variables_can_be_only_for_production_or_previews(app: Application) -> laravel::Result<()> {
    let (team, project, site, _) = deployable_site(Framework::Nextjs).await?;
    let owner = User::query().first().await?.unwrap();
    let url = format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    for (key, value, environment) in [
        ("API_URL", "https://api.test", "all"),
        ("API_URL", "https://staging.api.test", "preview"),
        ("STRIPE_KEY", "live", "production"),
        ("STRIPE_KEY", "test", "preview"),
        ("ANALYTICS", "on", "production"),
    ] {
        app.put(format!("{url}/env"))
            .acting_as(&owner)
            .from(&url)
            .json(json!({ "key": key, "value": value, "environment": environment }))
            .await
            .assert_redirect();
    }
    app.put(format!("{url}/env"))
        .acting_as(&owner)
        .from(&url)
        .json(json!({ "key": "X", "value": "y", "environment": "staging" }))
        .await
        .assert_invalid(&["environment"]);

    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    assert_eq!(
        SiteEnvVar::pairs(&site, false).await?,
        [
            pair("ANALYTICS", "on"),
            pair("API_URL", "https://api.test"),
            pair("STRIPE_KEY", "live"),
        ]
    );
    assert_eq!(
        SiteEnvVar::pairs(&site, true).await?,
        [
            pair("API_URL", "https://staging.api.test"),
            pair("STRIPE_KEY", "test"),
        ]
    );

    // Removing one scope's value leaves the others.
    app.delete(format!("{url}/env"))
        .acting_as(&owner)
        .from(&url)
        .json(json!({ "key": "API_URL", "environment": "preview" }))
        .await
        .assert_redirect();
    assert_eq!(
        SiteEnvVar::pairs(&site, true).await?,
        [
            pair("API_URL", "https://api.test"),
            pair("STRIPE_KEY", "test")
        ]
    );
    let logs = AuditLog::query().get().await?;
    assert!(
        logs.iter()
            .any(|log| log.description.contains("STRIPE_KEY (previews only)"))
    );
    assert!(logs.iter().all(|log| !log.description.contains("live")));

    Ok(())
}

#[laravel::test(app = with_microvms)]
async fn a_nextjs_preview_gets_the_preview_variables(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    create!(SiteEnvVar {
        site_id: site.id,
        key: "STRIPE_KEY",
        value: "live".to_string(),
        environment: app::models::EnvScope::Production,
    })
    .await?;
    create!(SiteEnvVar {
        site_id: site.id,
        key: "STRIPE_KEY",
        value: "test".to_string(),
        environment: app::models::EnvScope::Preview,
    })
    .await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
    })
    .await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();
    let _processes = fake_tar();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    assert_eq!(
        driver.envs(),
        [vec![("STRIPE_KEY".to_string(), "test".to_string())]]
    );

    Ok(())
}

#[laravel::test]
async fn visiting_a_sleeping_preview_wakes_it_once(app: Application) -> laravel::Result<()> {
    let workflows = laravel::workflow::fake();
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        status: DeploymentStatus::Ready,
        image: Some("supernova/site-1:3".to_string()),
    })
    .await?;
    let url = format!("/previews/{}/7/wake", site.id);

    let response = app.get(&url).await;
    response.assert_status(503);
    response.assert_header("retry-after", "10");
    response.assert_see("Waking this preview");
    // Reloads while it starts don't queue it again.
    app.get(&url).await.assert_status(503);
    workflows.assert_started_times::<app::workflows::WakePreview>(1);
    workflows.assert_started_where::<app::workflows::WakePreview>(|run| {
        run.deployment_id == deployment.id
    });

    // Nothing to wake for another pull request.
    app.get(format!("/previews/{}/8/wake", site.id))
        .await
        .assert_status(404);

    Ok(())
}

#[laravel::test]
async fn waking_a_preview_starts_it_from_its_image(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    let account = with_tunnel().await?;
    let image = format!("supernova/site-{}:{}", site.id, deployment.id);
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        status: DeploymentStatus::Ready,
        image: Some(image.clone()),
    })
    .await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();

    app.workflow(app::workflows::WakePreview {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let container = format!("sn-site-{}-pr-7", site.id);
    assert_eq!(
        driver.calls(),
        [
            format!("connector {} tunnel-secret", account.id),
            format!("start {container} {image}"),
            format!("promote pr-7-acme-www.acme.test {container}"),
        ]
    );
    let preview = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(preview.status, DeploymentStatus::Ready);

    Ok(())
}

#[laravel::test]
async fn a_preview_keeps_reloading_while_it_starts(app: Application) -> laravel::Result<()> {
    let workflows = laravel::workflow::fake();
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        status: DeploymentStatus::Deploying,
        image: Some("supernova/site-1:3".to_string()),
    })
    .await?;

    // Waking (or a new commit building): the page reloads, nothing queues.
    app.get(format!("/previews/{}/7/wake", site.id))
        .await
        .assert_status(503);
    workflows.assert_started_times::<app::workflows::WakePreview>(0);

    Ok(())
}

#[laravel::test]
async fn a_wake_queued_behind_a_newer_commit_does_nothing(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Nextjs).await?;
    with_tunnel().await?;
    let mut deployment = deployment;
    laravel::model::update!(deployment {
        trigger: "preview".to_string(),
        pull_request: Some(7),
        status: DeploymentStatus::Ready,
        image: Some("supernova/site-1:old".to_string()),
    })
    .await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "preview",
        pull_request: 7,
        branch: "pricing",
        commit_sha: SHA,
        image: "supernova/site-1:new",
    })
    .await?;
    let driver = fake_driver(&app);
    let (_http, _calls) = fake_apis();

    app.workflow(app::workflows::WakePreview {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    assert!(driver.calls().is_empty(), "{:?}", driver.calls());

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn a_linked_static_site_gets_umamis_tag_but_its_previews_dont(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Static).await?;
    let settings = app::umami::Settings {
        url: "https://stats.test".into(),
        api_key: "umami_key".into(),
        dashboard_url: None,
        script_url: None,
    };
    app::integrations::save(&settings, None).await?;
    let link = app::site_services::Link {
        external_id: "ab-12".into(),
        name: "Acme".into(),
        dsn: None,
        server: None,
    };
    app::site_services::save(site.id, app::site_services::Service::Umami, &link).await?;
    let (_http, _calls) = fake_apis();
    let _processes = fake_build();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();
    let log = Deployment::find_or_fail(deployment.id).await?.log;
    let log = log.unwrap_or_default();
    assert!(log.contains("Added Umami's tag to 1 page"), "{log}");

    let preview = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "pull_request",
        branch: "footer",
        pull_request: 7,
        commit_sha: SHA,
        commit_message: "Try a footer",
        github_installation_id: deployment.github_installation_id,
    })
    .await?;
    app.workflow(DeploySite {
        deployment_id: preview.id,
    })
    .await
    .assert_completed();
    let log = Deployment::find_or_fail(preview.id).await?.log;
    assert!(!log.unwrap_or_default().contains("Umami"));
    Ok(())
}

/// Has this server answer for the site's domain, with no cloud account.
async fn served_here() -> laravel::Result<Arc<FakeDriver>> {
    let mut account = CloudAccount::query().first().await?.unwrap();
    laravel::model::update!(account {
        provider: CloudProvider::ThisServer,
        tunnel_id: Some(app::this_server::LINK.to_string()),
    })
    .await?;
    Ok(Arc::new(FakeDriver::default()))
}

#[laravel::test(app = with_builds)]
async fn a_static_site_is_served_from_this_servers_disk(app: Application) -> laravel::Result<()> {
    let (_, _, site, deployment) = deployable_site(Framework::Static).await?;
    let driver = served_here().await?;
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    let (_http, calls) = fake_apis();
    let _processes = fake_build();

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let release = format!("static/site-{}:{}", site.id, deployment.id);
    let container = format!("sn-site-{}-{}", site.id, deployment.id);
    assert_eq!(
        driver.calls(),
        [
            "load files".to_string(),
            format!("start {container} {release}"),
            format!("promote www.acme.test {container}"),
            "https on www.acme.test".into(),
            format!("stop all but {container}"),
        ]
    );
    // Only GitHub was called.
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .all(|c| c.starts_with("github"))
    );
    let first = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(first.status, DeploymentStatus::Ready);
    assert_eq!(first.image.as_deref(), Some(release.as_str()));
    assert_eq!(first.worker_version_id, None);
    let log = first.log.clone().unwrap_or_default();
    assert!(log.contains("Copying the files to the server"), "{log}");
    assert!(!log.contains("Cloudflare"), "{log}");

    // A second release, then back to the first without building.
    let second = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "push",
        branch: "main",
        commit_sha: SHA,
        commit_message: "Again",
        github_installation_id: deployment.github_installation_id,
    })
    .await?;
    app.workflow(DeploySite {
        deployment_id: second.id,
    })
    .await
    .assert_completed();
    let user = User::query().first().await?.unwrap();
    let rolled_back = deployments::roll_back(&user, &site, &first).await?;
    let Ok(deployments::RolledBack::Started(rollback)) = rolled_back else {
        panic!("the rollback didn't start");
    };
    assert_eq!(rollback.image, first.image);

    Ok(())
}

#[laravel::test(app = with_builds)]
async fn a_static_preview_is_served_and_removed_here(app: Application) -> laravel::Result<()> {
    let (_, _, site, mut deployment) = deployable_site(Framework::Static).await?;
    let driver = served_here().await?;
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    let (_http, _calls) = fake_apis();
    let _processes = fake_build();
    laravel::model::update!(deployment {
        pull_request: Some(7),
        trigger: "preview"
    })
    .await?;

    app.workflow(DeploySite {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    assert_eq!(
        deployment.preview_url.as_deref(),
        Some("https://pr-7-acme-www.acme.test")
    );
    assert_eq!(
        deployment.image,
        Some(format!("static/site-{}-pr-7:{}", site.id, deployment.id))
    );
    app::workflows::deploy_site::remove_preview(&site, 7).await?;
    assert_eq!(
        driver.calls()[3..],
        [
            "https on pr-7-acme-www.acme.test".to_string(),
            format!("remove preview {} 7", site.id),
            "https off pr-7-acme-www.acme.test".into(),
        ]
    );

    Ok(())
}
