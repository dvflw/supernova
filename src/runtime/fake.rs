//! A `RuntimeDriver` for tests: it records what it was asked to do.

use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;

use super::{ReleaseSpec, RuntimeDriver};

#[derive(Default)]
pub struct FakeDriver {
    calls: Mutex<Vec<String>>,
    /// When set, `start` fails with this message.
    pub fail_start: Mutex<Option<String>>,
}

impl FakeDriver {
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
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

    async fn start(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        if let Some(message) = self.fail_start.lock().unwrap().clone() {
            return Err(laravel::Error::msg(message));
        }
        self.record(format!("start {} {}", release.container(), release.image));
        Ok(())
    }

    async fn promote(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        self.record(format!(
            "promote {} {}",
            release.hostname,
            release.container()
        ));
        Ok(())
    }

    async fn ensure_connector(&self, account_id: i64, tunnel_token: &str) -> laravel::Result<()> {
        self.record(format!("connector {account_id} {tunnel_token}"));
        Ok(())
    }
}
