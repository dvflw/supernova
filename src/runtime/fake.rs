//! A `RuntimeDriver` for tests: it records what it was asked to do.

use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;

use super::{ReleaseSpec, ResourcePlan, RuntimeDriver};

#[derive(Default)]
pub struct FakeDriver {
    calls: Mutex<Vec<String>>,
    /// The environment of each release started.
    envs: Mutex<Vec<Vec<(String, String)>>>,
    /// Whether each started release had to serve its home page.
    pub page_checks: Mutex<Vec<bool>>,
    /// When set, `start` fails with this message.
    pub fail_start: Mutex<Option<String>>,
}

impl FakeDriver {
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// The environment each started release was given, in order.
    pub fn envs(&self) -> Vec<Vec<(String, String)>> {
        self.envs.lock().unwrap().clone()
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl RuntimeDriver for FakeDriver {
    async fn load_image(&self, _tarball: &Path) -> laravel::Result<()> {
        self.record("load".into());
        Ok(())
    }

    async fn load_files(&self, _tarball: &Path) -> laravel::Result<()> {
        self.record("load files".into());
        Ok(())
    }

    async fn redirect(&self, hostname: &str, domain: Option<&str>) -> laravel::Result<()> {
        self.record(format!("redirect {hostname} {}", domain.unwrap_or("off")));
        Ok(())
    }

    async fn start(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        if let Some(message) = self.fail_start.lock().unwrap().clone() {
            return Err(laravel::Error::msg(message));
        }
        self.envs.lock().unwrap().push(release.env.clone());
        self.record(format!("start {} {}", release.container(), release.image));
        self.page_checks.lock().unwrap().push(release.check_page);
        Ok(())
    }

    async fn promote(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        let auth = match &release.preview {
            Some(preview) if preview.password_hash.is_some() => " with password",
            _ => "",
        };
        self.record(format!(
            "promote {} {}{auth}",
            release.hostname,
            release.container()
        ));
        Ok(())
    }

    async fn stop_others(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        if release.preview.is_none() {
            self.record(format!("stop all but {}", release.container()));
        }
        Ok(())
    }

    async fn remove_preview(&self, site_id: i64, pull_request: i32) -> laravel::Result<()> {
        self.record(format!("remove preview {site_id} {pull_request}"));
        Ok(())
    }

    async fn remove_releases(&self, site_id: i64) -> laravel::Result<()> {
        self.record(format!("remove releases {site_id}"));
        Ok(())
    }

    async fn serve_https(&self, hostname: &str, on: bool) -> laravel::Result<()> {
        self.record(format!(
            "https {} {hostname}",
            if on { "on" } else { "off" }
        ));
        Ok(())
    }

    async fn ensure_connector(&self, account_id: i64, tunnel_token: &str) -> laravel::Result<()> {
        self.record(format!("connector {account_id} {tunnel_token}"));
        Ok(())
    }

    async fn resize(&self, site_id: i64, plan: &ResourcePlan) -> laravel::Result<bool> {
        self.record(format!(
            "resize {site_id} {}MB {} cpus",
            plan.memory_mb, plan.cpus
        ));
        Ok(true)
    }
}
