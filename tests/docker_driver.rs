//! `DockerDriver` against a real Docker Engine: what a fake can't show.
//!
//! Ignored by default. With Docker running:
//! `cargo test --test docker_driver -- --ignored --test-threads=1`

use std::process::Command;

use app::databases::{self, DatabaseHost, DatabaseSpec, DockerDatabases, Part};
use app::machines::local::{Build, BuildHost, CACHE, DockerBuilds};
use app::models::DatabaseKind;
use app::runtime::{
    DockerDriver, PreviewSpec, ReleaseSpec, ResourcePlan, RuntimeDriver, container_name, files,
};
use laravel::testing::prelude::*;

const CADDY: &str = "sn-driver-test-caddy";
const SITE: i64 = 990_001;
const REGISTRY: &str = "mirror.gcr.io/library";

fn docker(args: &[&str]) -> String {
    let output = Command::new("docker").args(args).output().expect("docker");
    assert!(
        output.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn clean_up() {
    let ids = Command::new("docker")
        .args(["ps", "-aq", "--filter"])
        .arg(format!("label=dev.supernova.site={SITE}"))
        .output()
        .expect("docker");
    for id in String::from_utf8_lossy(&ids.stdout).split_whitespace() {
        let _ = Command::new("docker").args(["rm", "-fv", id]).output();
    }
    let _ = Command::new("docker").args(["rm", "-fv", CADDY]).output();
    let _ = Command::new("docker")
        .args(["network", "rm", &format!("sn-site-{SITE}"), CADDY])
        .output();
}

/// A stand-in for a Next.js app in a monorepo: it "refreshes" a page into
/// `.next/server` on each request, and answers with what's on disk.
fn build_image(tag: &str) {
    let dir = std::env::temp_dir().join(format!("sn-driver-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".next/server")).unwrap();
    std::fs::write(dir.join(".next/server/page"), "built").unwrap();
    std::fs::write(
        dir.join("server.js"),
        r#"const fs = require('fs');
console.log('starting up');
require('http').createServer((req, res) => {
  if (process.env.BROKEN) { console.error('no database'); res.statusCode = 500; return res.end('no'); }
  if (req.url === '/database') {
    const { hostname, port } = new URL(process.env.DATABASE_URL);
    const socket = require('net').connect(port, hostname, () => { socket.destroy(); res.end('reached'); });
    socket.setTimeout(2000, () => { socket.destroy(); res.end('no route'); });
    return socket.on('error', (e) => res.end(String(e)));
  }
  if (req.url === '/lookup') return require('dns').lookup('example.com', (e) => res.end(e ? String(e) : 'found'));
  const page = fs.readFileSync('.next/server/page', 'utf8');
  if (req.url === '/refresh') fs.writeFileSync('.next/server/page', 'refreshed');
  try { fs.writeFileSync('/app/outside', 'x'); console.log('root is writable'); } catch {}
  res.end(page);
}).listen(3000, '0.0.0.0');"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("Dockerfile"),
        format!(
            "FROM {REGISTRY}/node:22-alpine\nCOPY --chown=node:node . /app/apps/web\nWORKDIR /app/apps/web\nUSER node\nCMD [\"node\", \"server.js\"]\n"
        ),
    )
    .unwrap();
    docker(&["build", "-q", "-t", tag, dir.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
}

fn release(deployment_id: i64, image: &str) -> ReleaseSpec {
    ReleaseSpec {
        site_id: SITE,
        deployment_id,
        hostname: "www.acme.test".into(),
        image: image.into(),
        env: Vec::new(),
        plan: ResourcePlan::default(),
        check_page: true,
        databases: Vec::new(),
        preview: None,
    }
}

fn start_caddy() {
    // On a network of its own, as Compose does. Docker's DNS server only
    // answers there, and Caddy would notice it seconds after joining a site.
    docker(&["network", "create", CADDY]);
    docker(&[
        "run",
        "-d",
        // As the `sites` volume of deploy/direct.yml.
        "-v",
        files::ROOT,
        "--name",
        CADDY,
        "--network",
        CADDY,
        "--label",
        "com.docker.compose.project=sn-driver-test",
        "--label",
        "com.docker.compose.service=caddy",
        &format!("{REGISTRY}/caddy:2.11.9"),
        "sh",
        "-c",
        "mkdir -p /etc/caddy/sites && printf '{\\n admin localhost:2019\\n auto_https off\\n}\\n:8000 {\\n import /etc/caddy/sites/*.caddy\\n respond nothing 404\\n}\\n' > /etc/caddy/Caddyfile && caddy run --config /etc/caddy/Caddyfile",
    ]);
}

fn get(path: &str) -> String {
    docker(&[
        "exec",
        CADDY,
        "wget",
        "-qO-",
        "--header",
        "Host: www.acme.test",
        &format!("http://localhost:8000{path}"),
    ])
}

#[laravel::test]
#[ignore = "needs a Docker Engine"]
async fn a_release_is_checked_keeps_its_pages_and_goes_away(
    _app: Application,
) -> laravel::Result<()> {
    clean_up();
    let image = format!("supernova/site-{SITE}:1");
    build_image(&image);
    // Builds used to give their image a second name.
    docker(&["tag", &image, &format!("localhost/{image}")]);
    start_caddy();
    let driver = DockerDriver::connect("sn-driver-test")?;

    // A home page that answers 500 never goes live, and says why.
    let mut broken = release(2, &image);
    broken.env = vec![("BROKEN".into(), "1".into())];
    let error = driver.start(&broken).await.unwrap_err().to_string();
    assert!(error.contains("answered HTTP 500"), "{error}");
    assert!(error.contains("no database"), "{error}");
    // Someone rolling back to it gets it anyway.
    broken.check_page = false;
    driver.start(&broken).await?;

    let good = release(1, &image);
    let started = std::time::Instant::now();
    driver.start(&good).await?;
    // It goes on as soon as the home page answers.
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(8), "{took:?}");
    // Asking for the page leaves nothing behind in Caddy's container.
    let left = docker(&["exec", CADDY, "ps", "-o", "comm"]);
    for command in ["nc", "sleep", "sh", "timeout"] {
        assert!(!left.lines().any(|line| line == command), "{left}");
    }
    driver.promote(&good).await?;
    // The one before keeps running until it's asked to stop.
    let earlier = container_name(SITE, 2);
    let running = || docker(&["inspect", "-f", "{{.State.Running}}", &earlier]);
    assert_eq!(running(), "true");
    driver.stop_others(&good).await?;
    assert_eq!(running(), "false");
    // Sites can look up other hosts, such as an API's.
    assert_eq!(get("/lookup"), "found");
    assert_eq!(get("/refresh"), "built");
    assert_eq!(get("/"), "refreshed");

    // The refreshed page is still there after a restart, and the rest of
    // the container is still read-only.
    let name = container_name(SITE, 1);
    docker(&["restart", "-t", "1", &name]);
    for _ in 0..20 {
        if docker(&["logs", &name]).matches("starting up").count() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(get("/"), "refreshed");
    assert!(!docker(&["logs", &name]).contains("root is writable"));

    let volume = docker(&["inspect", "-f", "{{range .Mounts}}{{.Name}}{{end}}", &name]);
    assert!(!volume.is_empty());
    driver.remove_releases(SITE).await?;
    let left = docker(&[
        "ps",
        "-aq",
        "--filter",
        &format!("label=dev.supernova.site={SITE}"),
    ]);
    assert_eq!(left, "");
    assert!(!docker(&["volume", "ls", "-q"]).contains(&volume));
    let names = docker(&["images", "--format", "{{.Repository}}"]);
    assert!(
        !names.contains(&format!("supernova/site-{SITE}")),
        "{names}"
    );
    assert!(!docker(&["network", "ls"]).contains(&format!("sn-site-{SITE}")));
    // Removing what's already gone is fine.
    driver.remove_releases(SITE).await?;

    clean_up();
    Ok(())
}

/// What `ls` shows in Caddy's container.
fn list(dir: &str) -> Vec<String> {
    let names = docker(&["exec", CADDY, "ls", dir]);
    names.lines().map(String::from).collect()
}

/// Copies a static release whose home page is `text` into Caddy.
async fn copy_files(
    driver: &DockerDriver,
    deployment_id: i64,
    pull_request: Option<i32>,
    text: &str,
) -> laravel::Result<ReleaseSpec> {
    // Folders' times, which say what was live last, count in seconds.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let name = files::name(SITE, deployment_id, pull_request);
    let dir = std::env::temp_dir().join(format!("sn-driver-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(site.join("about"))?;
    std::fs::write(site.join("index.html"), text)?;
    std::fs::write(site.join("about/index.html"), "about")?;
    files::stage(&site, &dir.join("stage"), &name).expect("the files are staged");
    let archive = dir.join("files.tar");
    files::pack(&dir.join("stage"), &archive).await?;
    driver.load_files(&archive).await?;
    std::fs::remove_dir_all(&dir)?;

    let mut spec = release(deployment_id, &name);
    if let Some(pull_request) = pull_request {
        spec.hostname = "pr-7.acme.test".into();
        spec.preview = Some(PreviewSpec {
            pull_request,
            password_hash: None,
        });
    }
    Ok(spec)
}

/// Copies a static release in, and puts it live.
async fn deploy_files(
    driver: &DockerDriver,
    deployment_id: i64,
    pull_request: Option<i32>,
    text: &str,
) -> laravel::Result<ReleaseSpec> {
    let spec = copy_files(driver, deployment_id, pull_request, text).await?;
    driver.start(&spec).await?;
    driver.promote(&spec).await?;
    Ok(spec)
}

#[laravel::test]
#[ignore = "needs a Docker Engine"]
async fn static_releases_are_copied_in_and_old_ones_deleted(
    _app: Application,
) -> laravel::Result<()> {
    clean_up();
    start_caddy();
    let driver = DockerDriver::connect("sn-driver-test")?;
    // Another site, whose ID starts with this one's.
    let neighbour = format!("{}/site-{SITE}1/1", files::ROOT);
    docker(&["exec", CADDY, "mkdir", "-p", &neighbour]);
    let folder = files::parent(SITE, None);

    let mut specs = Vec::new();
    for id in 1..=8 {
        specs.push(deploy_files(&driver, id, None, &format!("release {id}")).await?);
        assert_eq!(get("/"), format!("release {id}"));
    }
    assert_eq!(get("/about/"), "about");
    // The live one and five to roll back to.
    assert_eq!(list(&folder), ["3", "4", "5", "6", "7", "8"]);

    // Rolling back to the oldest makes it the one used last.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    driver.start(&specs[2]).await?;
    driver.promote(&specs[2]).await?;
    assert_eq!(get("/"), "release 3");
    deploy_files(&driver, 9, None, "release 9").await?;
    assert_eq!(list(&folder), ["3", "5", "6", "7", "8", "9"]);
    // A build that never went live takes no release's place, and goes once a
    // newer one is live.
    copy_files(&driver, 10, None, "never live").await?;
    deploy_files(&driver, 11, None, "release 11").await?;
    assert_eq!(list(&folder), ["11", "3", "6", "7", "8", "9"]);
    // One whose files are gone can't go live.
    let error = driver.start(&specs[0]).await.unwrap_err().to_string();
    assert!(error.contains("aren't on the server"), "{error}");

    for id in 21..=23 {
        deploy_files(&driver, id, Some(7), "preview").await?;
    }
    assert_eq!(list(&files::parent(SITE, Some(7))), ["22", "23"]);
    driver.remove_preview(SITE, 7).await?;
    assert_eq!(
        list(files::ROOT),
        [format!("site-{SITE}"), format!("site-{SITE}1")]
    );
    assert_eq!(get("/"), "release 11");

    driver.remove_releases(SITE).await?;
    assert_eq!(list(files::ROOT), [format!("site-{SITE}1")]);
    assert!(list("/etc/caddy/sites").is_empty());

    clean_up();
    Ok(())
}

#[laravel::test]
#[ignore = "needs a Docker Engine"]
async fn a_route_caddy_refuses_is_undone(_app: Application) -> laravel::Result<()> {
    clean_up();
    start_caddy();
    let driver = DockerDriver::connect("sn-driver-test")?;
    deploy_files(&driver, 1, None, "still here").await?;
    driver
        .redirect("old.acme.test", Some("www.acme.test"))
        .await?;
    let routes = list("/etc/caddy/sites");
    let file = "/etc/caddy/sites/redirect-old.acme.test.caddy";
    let before = docker(&["exec", CADDY, "cat", file]);

    // One route that was there, and one that wasn't.
    for hostname in ["old.acme.test", "new.acme.test"] {
        let refused = driver.redirect(hostname, Some("x\n}\nnonsense {")).await;
        let error = refused.unwrap_err().to_string();
        assert!(error.contains("Caddy refused the route"), "{error}");
        assert_eq!(list("/etc/caddy/sites"), routes);
        assert_eq!(docker(&["exec", CADDY, "cat", file]), before);
    }

    // So Caddy still starts after a reboot, with every site.
    docker(&["restart", "-t", "1", CADDY]);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(get("/"), "still here");

    clean_up();
    Ok(())
}

/// Runs a build whose only step is `step` on this machine's Docker. Returns
/// its log and its output's file names.
async fn build_here(
    builds: &DockerBuilds,
    deployment_id: i64,
    step: &str,
) -> laravel::Result<(String, String)> {
    let dir = std::env::temp_dir().join(format!("sn-driver-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("source"))?;
    std::fs::create_dir_all(dir.join("recipe"))?;
    std::fs::write(dir.join("source/index.html"), "built here")?;
    std::fs::write(
        dir.join("recipe/Dockerfile"),
        format!(
            "FROM {REGISTRY}/alpine:3.22 AS build\nCOPY . /site\nRUN {step}\nFROM scratch\nCOPY --from=build /site /\n"
        ),
    )?;
    let tar = |args: &[&str]| {
        let status = Command::new("tar").args(args).status().expect("tar");
        assert!(status.success(), "tar {args:?}");
    };
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    tar(&[
        "-czf",
        &path("bundle.tar.gz"),
        "-C",
        &path(""),
        "source",
        "recipe",
    ]);
    tar(&[
        "-czf",
        &path("input.tar.gz"),
        "-C",
        &path(""),
        "bundle.tar.gz",
    ]);

    let build = Build {
        deployment_id,
        name: format!("sn-build-{deployment_id}-test"),
        environment: [
            ("SN_SOURCE_URL", "file:///sn/bundle.tar.gz".to_string()),
            ("SN_OUTPUT_URL", "file:///sn/output.tar.gz".into()),
            ("SN_CACHE_PUT_URL", format!("file://{CACHE}/cache.tar.zst")),
            ("SN_CACHE_GET_URL", format!("file://{CACHE}/cache.tar.zst")),
            ("SN_MODE", "files".into()),
        ]
        .map(|(key, value)| (key.to_string(), value))
        .into(),
        input: dir.join("input.tar.gz"),
        cache: Some(format!("build-caches/{SITE}/production.tar.zst")),
        fallback: None,
    };
    let started = std::time::Instant::now();
    assert!(builds.start(&build).await?, "there's room for it");
    let mut log = Vec::new();
    let code = loop {
        let progress = builds.poll(&build.name, log.len()).await?;
        log.extend(progress.log);
        if let Some(code) = progress.exit_code {
            break code;
        }
        assert!(started.elapsed().as_secs() < 300, "it takes too long");
        std::thread::sleep(std::time::Duration::from_millis(250));
    };
    let log = String::from_utf8_lossy(&log).into_owned();
    println!("built in {:.1}s\n{log}", started.elapsed().as_secs_f32());
    assert_eq!(code, 0, "{log}");

    // While it's there: it can't take over the machine it's on.
    let limits = docker(&[
        "inspect",
        "-f",
        "{{.HostConfig.Privileged}} {{.HostConfig.NetworkMode}} {{len .HostConfig.CapAdd}} {{len .HostConfig.SecurityOpt}} {{.HostConfig.Runtime}}",
        &build.name,
    ]);
    assert_eq!(limits, "false sn-builds 0 1 runsc");

    let output = dir.join("output.tar.gz");
    builds
        .fetch(&build.name, "/sn/output.tar.gz", &output)
        .await?;
    let files = Command::new("tar")
        .arg("-tzf")
        .arg(&output)
        .output()
        .expect("tar");
    builds.remove(&build.name).await;
    std::fs::remove_dir_all(&dir)?;
    Ok((log, String::from_utf8_lossy(&files.stdout).into_owned()))
}

#[laravel::test]
#[ignore = "needs a Docker Engine"]
async fn sites_build_in_a_container_here(_app: Application) -> laravel::Result<()> {
    let volume = format!("sn-build-caches-{SITE}-production");
    let builds = DockerBuilds::connect()?;
    // What the generated recipes do to restore and save the cache.
    let (log, files) = build_here(
        &builds,
        SITE,
        "echo saved > /tmp/kept && tar -c -C /tmp kept | nc -w 5 127.0.0.1 9102; touch /site/done",
    )
    .await?;
    assert!(log.contains("Build finished"), "{log}");
    assert!(log.contains("Saved the cache"), "{log}");
    assert!(
        files.contains("index.html") && files.contains("done"),
        "{files}"
    );

    let (log, _) = build_here(
        &builds,
        SITE + 1,
        "nc -w 5 127.0.0.1 9101 < /dev/null | tar -x -C /tmp && cat /tmp/kept",
    )
    .await?;
    assert!(log.contains("saved"), "{log}");

    let exists = || {
        docker(&["volume", "ls", "-q"])
            .lines()
            .any(|name| name == volume)
    };
    let key = format!("build-caches/{SITE}/production.tar.zst");
    builds.tidy(&[key]).await;
    assert!(exists(), "a cache in use stays");
    builds.tidy(&[]).await;
    assert!(!exists(), "an unused cache goes");
    Ok(())
}

/// Runs SQL over the network, as a site would, and returns the answer or
/// the error.
fn query(url: &str, sql: &str) -> Result<String, String> {
    let output = Command::new("docker")
        .args([
            "exec",
            &databases::name(DATABASE),
            "psql",
            url,
            "-qtAc",
            sql,
        ])
        .output()
        .expect("docker");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        Err(text(&output.stderr))
    }
}

const DATABASE: i64 = 990;

#[laravel::test]
#[ignore = "needs a Docker Engine"]
async fn a_database_keeps_its_data_to_itself(_app: Application) -> laravel::Result<()> {
    clean_up();
    let host = DockerDatabases::connect()?;
    host.remove(DATABASE).await?;
    let mut spec = DatabaseSpec {
        id: DATABASE,
        kind: DatabaseKind::Postgres,
        files_mb: 0,
        plan: ResourcePlan::default(),
        password: databases::new_password(),
        preview_password: databases::new_password(),
    };
    let app = databases::url(DATABASE, Part::App, &spec.password);
    let preview = databases::url(DATABASE, Part::Preview, &spec.preview_password);

    host.ensure(&spec).await?;
    query(&app, "CREATE TABLE notes (text text)").unwrap();
    query(&app, "INSERT INTO notes VALUES ('first')").unwrap();
    // It owns its database and nothing more.
    query(&app, "CREATE EXTENSION pgcrypto").unwrap();
    assert!(query(&app, "COPY notes TO PROGRAM 'cat'").is_err());
    // Previews don't see it, whichever way they ask.
    assert!(query(&preview, "SELECT * FROM notes").is_err());
    let across = app.replace(
        &format!("app:{}", spec.password),
        &format!("preview:{}", spec.preview_password),
    );
    let refused = query(&across, "SELECT 1").unwrap_err();
    assert!(refused.contains("permission denied"), "{refused}");
    let wrong = databases::url(DATABASE, Part::App, "wrong");
    assert!(query(&wrong, "SELECT 1").is_err());

    // Only its own sites reach it, and they still reach the internet.
    let image = format!("supernova/site-{SITE}:1");
    build_image(&image);
    start_caddy();
    let driver = DockerDriver::connect("sn-driver-test")?;
    let mut stranger = release(1, &image);
    stranger.env = vec![("DATABASE_URL".into(), app.clone())];
    driver.start(&stranger).await?;
    driver.promote(&stranger).await?;
    assert_ne!(get("/database"), "reached");
    let mut site = release(2, &image);
    site.databases = vec![DATABASE];
    site.env = stranger.env.clone();
    driver.start(&site).await?;
    driver.promote(&site).await?;
    assert_eq!(get("/database"), "reached");
    assert_eq!(get("/lookup"), "found");
    let network = docker(&[
        "network",
        "inspect",
        "-f",
        "{{.Internal}}",
        &databases::name(DATABASE),
    ]);
    assert_eq!(network, "true");

    // Another plan replaces the container and keeps the data and the address.
    let before = docker(&["inspect", "-f", "{{.Id}}", &databases::name(DATABASE)]);
    host.ensure(&spec).await?;
    let same = docker(&["inspect", "-f", "{{.Id}}", &databases::name(DATABASE)]);
    assert_eq!(before, same);
    spec.plan.memory_mb = 512;
    host.ensure(&spec).await?;
    assert_ne!(
        before,
        docker(&["inspect", "-f", "{{.Id}}", &databases::name(DATABASE)])
    );
    assert_eq!(query(&app, "SELECT text FROM notes").unwrap(), "first");
    assert_eq!(query(&app, "SHOW shared_buffers").unwrap(), "128MB");
    // The site finds it again by itself.
    let found = (0..10).any(|_| get("/database") == "reached");
    assert!(found, "{}", get("/database"));

    // A restore puts back exactly what was there, and a bad one nothing.
    let dump = std::env::temp_dir().join(format!("sn-database-{}.dump", std::process::id()));
    host.dump(&spec, &dump).await?;
    query(
        &app,
        "INSERT INTO notes VALUES ('second'); CREATE TABLE later (id int)",
    )
    .unwrap();
    let broken = dump.with_extension("broken");
    std::fs::write(&broken, "not a dump")?;
    assert!(host.restore(&spec, &broken).await.is_err());
    assert_eq!(query(&app, "SELECT count(*) FROM notes").unwrap(), "2");
    host.restore(&spec, &dump).await?;
    assert_eq!(query(&app, "SELECT text FROM notes").unwrap(), "first");
    assert!(query(&app, "SELECT * FROM later").is_err());
    query(&app, "INSERT INTO notes VALUES ('still ours')").unwrap();
    assert!(query(&preview.replace("/preview", "/app"), "SELECT 1").is_err());
    assert!(host.size(&spec).await? > 1 << 20);
    std::fs::remove_file(&dump)?;
    std::fs::remove_file(&broken)?;

    // It goes with everything it had, though a site still uses it.
    host.remove(DATABASE).await?;
    for kind in ["volume", "network"] {
        let left = docker(&[
            kind,
            "ls",
            "-q",
            "--filter",
            &format!("name=sn-db-{DATABASE}"),
        ]);
        assert_eq!(left, "", "{kind}");
    }
    host.remove(DATABASE).await?;
    driver.remove_releases(SITE).await?;
    clean_up();
    Ok(())
}

const FILES: i64 = 991;

/// Asks file storage for something as one of its users, from inside its own
/// container.
fn rc(user: &str, password: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new("docker")
        .args(["exec", "-e", "RC_CONFIG_DIR=/tmp/test", "-e"])
        .arg(format!("RC_HOST_t=http://{user}:{password}@127.0.0.1:9000"))
        .args([&databases::name(FILES), "rc"])
        .args(args)
        .output()
        .expect("docker");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        Err(text(&output.stderr))
    }
}

#[laravel::test]
#[ignore = "needs a Docker Engine"]
async fn file_storage_keeps_previews_apart_and_restores(_app: Application) -> laravel::Result<()> {
    let host = DockerDatabases::connect()?;
    host.remove(FILES).await?;
    let mut spec = DatabaseSpec {
        id: FILES,
        kind: DatabaseKind::Files,
        files_mb: 1024,
        plan: ResourcePlan::default(),
        password: databases::new_password(),
        preview_password: databases::new_password(),
    };
    host.ensure(&spec).await?;
    // 20 MB at a time, well past its memory in all.
    let inside = |script: &str| docker(&["exec", &databases::name(FILES), "sh", "-c", script]);
    inside("head -c 12000000 /dev/urandom > /tmp/photo; echo first > /tmp/note");
    let password = spec.password.clone();
    let app = |args: &[&str]| rc("app", &password, args);
    app(&["object", "copy", "/tmp/note", "t/app/note"]).unwrap();
    for n in 0..40 {
        app(&["object", "copy", "/tmp/photo", &format!("t/app/photos/{n}")]).unwrap();
    }
    assert_eq!(app(&["object", "show", "t/app/note"]).unwrap(), "first");
    let killed = docker(&[
        "inspect",
        "-f",
        "{{.State.OOMKilled}} {{.RestartCount}}",
        &databases::name(FILES),
    ]);
    assert_eq!(killed, "false 0");

    // Previews have a bucket of their own, and no way into this one.
    let preview = |args: &[&str]| rc("preview", &spec.preview_password, args);
    preview(&["object", "copy", "/tmp/note", "t/preview/note"]).unwrap();
    assert!(preview(&["object", "show", "t/app/note"]).is_err());
    assert!(preview(&["object", "copy", "/tmp/note", "t/app/note"]).is_err());
    assert!(rc("app", "wrong-password", &["object", "show", "t/app/note"]).is_err());

    // A backup, a file replaced and one deleted, and back.
    let dump = std::env::temp_dir().join(format!("sn-files-{}.tar", std::process::id()));
    host.dump(&spec, &dump).await?;
    inside("echo second > /tmp/note");
    app(&["object", "copy", "/tmp/note", "t/app/note"]).unwrap();
    app(&["object", "remove", "t/app/photos/7"]).unwrap();
    let broken = dump.with_extension("broken");
    std::fs::write(&broken, "not a backup")?;
    assert!(host.restore(&spec, &broken).await.is_err());
    assert_eq!(app(&["object", "show", "t/app/note"]).unwrap(), "second");
    host.restore(&spec, &dump).await?;
    assert_eq!(app(&["object", "show", "t/app/note"]).unwrap(), "first");
    app(&["object", "stat", "t/app/photos/7"]).unwrap();

    // Another plan keeps the files.
    spec.plan.memory_mb = 512;
    spec.files_mb = 2048;
    host.ensure(&spec).await?;
    assert_eq!(app(&["object", "show", "t/app/note"]).unwrap(), "first");
    assert!(host.size(&spec).await? > 480_000_000);
    std::fs::remove_file(&dump)?;
    std::fs::remove_file(&broken)?;
    host.remove(FILES).await?;
    Ok(())
}
