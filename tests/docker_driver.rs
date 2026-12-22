//! `DockerDriver` against a real Docker Engine: what a fake can't show.
//!
//! Ignored by default. With Docker running:
//! `cargo test --test docker_driver -- --ignored`

use std::process::Command;

use app::runtime::{DockerDriver, ReleaseSpec, ResourcePlan, RuntimeDriver, container_name};
use laravel::testing::prelude::*;

const CADDY: &str = "sn-driver-test-caddy";
const SITE: i64 = 990_001;
const REGISTRY: &str = "public.ecr.aws/docker/library";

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
        .args(["network", "rm", &format!("sn-site-{SITE}")])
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
        preview: None,
    }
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
    docker(&[
        "run",
        "-d",
        "--name",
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
    driver.start(&good).await?;
    driver.promote(&good).await?;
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
    assert!(!docker(&["network", "ls"]).contains(&format!("sn-site-{SITE}")));
    // Removing what's already gone is fine.
    driver.remove_releases(SITE).await?;

    clean_up();
    Ok(())
}
