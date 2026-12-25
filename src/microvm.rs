//! DigitalOcean MicroVMs, where site builds run.
//!
//! Each build gets a fresh MicroVM booted from Supernova's builder image
//! (`deploy/builder`), which holds Buildah and three small scripts. The
//! worker starts the build with `sn-start`, reads its log with `sn-poll`, and
//! deletes the MicroVM afterwards. A MicroVM runs its workload as an
//! unprivileged container, so client build code never touches the droplet.

use std::collections::BTreeMap;

use base64::Engine;
use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

const API: &str = "https://api.digitalocean.com/v2";

/// Every build MicroVM carries this tag, so leftovers can be found and
/// deleted.
pub const TAG: &str = "supernova-build";

/// The most log `sn-poll` returns at once (its `head -c`).
pub const POLL_LIMIT: usize = 262_144;

/// The image every build MicroVM boots from (`deploy/builder`).
pub const BUILDER_IMAGE: &str = "ghcr.io/dvflw/supernova:builder";

/// Where and how big build MicroVMs are: the DigitalOcean integration.
#[derive(Clone, Debug, serde::Serialize, Deserialize, PartialEq)]
pub struct Settings {
    /// A DigitalOcean API token with the `microvm:create`, `microvm:read`,
    /// `microvm:update` and `microvm:delete` scopes.
    pub token: String,
    /// MicroVMs are offered only in `mkc1` during the preview.
    #[serde(default = "default_region")]
    pub region: String,
    /// The builder image. Supernova's own unless a server overrides it.
    #[serde(default = "default_image")]
    pub image: String,
    #[serde(default = "default_cpu")]
    pub cpu: u32,
    /// In MiB.
    #[serde(default = "default_memory")]
    pub memory: u32,
}

impl Settings {
    /// A token with the default region and size.
    pub fn with_token(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            region: default_region(),
            image: default_image(),
            cpu: default_cpu(),
            memory: default_memory(),
        }
    }
}

pub fn default_region() -> String {
    "mkc1".into()
}

fn default_image() -> String {
    BUILDER_IMAGE.into()
}

pub fn default_cpu() -> u32 {
    2
}

pub fn default_memory() -> u32 {
    4096
}

#[derive(Debug, Deserialize)]
pub struct MicroVm {
    pub id: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub failure_reason: Option<String>,
}

/// What a build reported on a poll.
#[derive(Debug, PartialEq)]
pub struct Progress {
    /// `None` while the build runs, then its exit code.
    pub exit_code: Option<i32>,
    /// New log output since the offset asked for.
    pub log: Vec<u8>,
}

/// A DigitalOcean API client for MicroVMs.
#[derive(Clone)]
pub struct MicroVms {
    settings: Settings,
}

impl MicroVms {
    pub fn new(settings: Settings) -> Self {
        Self { settings }
    }

    fn request(&self) -> PendingRequest {
        client::base_url(API)
            .token(&self.settings.token)
            .accept_json()
            .timeout(30.seconds())
    }

    fn fail(action: &str, response: &client::Response) -> laravel::Error {
        let message = response
            .json::<Value>()
            .ok()
            .and_then(|body| body["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| format!("HTTP {}", response.status()));
        laravel::Error::msg(format!("DigitalOcean couldn't {action}: {message}"))
    }

    /// Boots a builder MicroVM with `environment` and returns it while it's
    /// still being created.
    pub async fn create(
        &self,
        name: &str,
        environment: &BTreeMap<String, String>,
    ) -> laravel::Result<MicroVm> {
        let response = self
            .request()
            .post("/microvms")
            .json(json!({
                "name": name,
                "region": self.settings.region,
                "size": { "cpu": self.settings.cpu, "memory": self.settings.memory },
                "source": { "oci_ref": self.settings.image },
                "tags": [TAG],
                "environment": environment,
            }))
            .await?;
        if !response.successful() {
            return Err(Self::fail("start a build machine", &response));
        }
        Ok(serde_json::from_value(
            response.json::<Value>()?["microvm"].take(),
        )?)
    }

    /// Checks the token: it must be valid and have every scope builds use,
    /// and running commands in MicroVMs must be enabled for the team.
    ///
    /// The write scopes are tried on requests that can't do anything: a
    /// create without a name or image, and a command in and a delete of a
    /// MicroVM that doesn't exist. Without the scope, each is a 403.
    pub async fn verify(&self) -> Result<(), String> {
        const NOBODY: &str = "00000000-0000-4000-8000-000000000000";
        let one = |request: PendingRequest| request.url_parameters([("id", NOBODY)]);

        let (options, create, exec, delete) = futures_util::join!(
            async { self.request().get("/microvms/options").await },
            async { self.request().post("/microvms").json(json!({})).await },
            async {
                one(self.request().post("/microvms/{id}/exec"))
                    .json(json!({ "argv": ["true"] }))
                    .await
            },
            async { one(self.request().delete("/microvms/{id}")).await },
        );

        let mut missing = Vec::new();
        let mut options_body = Value::Null;
        for (scope, response) in [
            ("microvm:create", create),
            ("microvm:read", options),
            ("microvm:update", exec),
            ("microvm:delete", delete),
        ] {
            let response =
                response.map_err(|error| format!("Couldn't reach DigitalOcean: {error}"))?;
            match response.status().as_u16() {
                401 => return Err("DigitalOcean didn't accept that token.".into()),
                403 => missing.push(scope),
                status @ (429 | 500..) => {
                    return Err(format!(
                        "DigitalOcean answered with HTTP {status}, so the token couldn't be checked. Try again in a minute."
                    ));
                }
                200 if scope == "microvm:read" => {
                    options_body = response.json().unwrap_or_default();
                }
                status if scope == "microvm:read" => {
                    return Err(format!("DigitalOcean answered with HTTP {status}."));
                }
                _ => {}
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "That token is missing {}. A token's scopes can't be changed, so create a new one with microvm:create, microvm:read, microvm:update and microvm:delete.",
                missing.join(", ")
            ));
        }
        if !can_exec(&options_body) {
            return Err(
                "Running commands in MicroVMs isn't enabled for this DigitalOcean team yet.".into(),
            );
        }
        Ok(())
    }

    pub async fn get(&self, id: &str) -> laravel::Result<MicroVm> {
        let response = self
            .request()
            .get("/microvms/{id}")
            .url_parameters([("id", id)])
            .await?;
        if !response.successful() {
            return Err(Self::fail("find the build machine", &response));
        }
        Ok(serde_json::from_value(
            response.json::<Value>()?["microvm"].take(),
        )?)
    }

    /// Every build MicroVM, so leftovers can be cleaned up.
    pub async fn builders(&self) -> laravel::Result<Vec<MicroVm>> {
        let response = self
            .request()
            .get("/microvms")
            .query([("tag_name", TAG), ("per_page", "100")])
            .await?;
        if !response.successful() {
            return Err(Self::fail("list build machines", &response));
        }
        Ok(serde_json::from_value(
            response.json::<Value>()?["microvms"].take(),
        )?)
    }

    pub async fn delete(&self, id: &str) -> laravel::Result<()> {
        let response = self
            .request()
            .delete("/microvms/{id}")
            .url_parameters([("id", id)])
            .await?;
        if !response.successful() && response.status().as_u16() != 404 {
            return Err(Self::fail("delete the build machine", &response));
        }
        Ok(())
    }

    /// Runs `argv` in the MicroVM (at most 40 seconds) and returns its exit
    /// code and raw stdout. Returns `Ok(None)` while the MicroVM is still
    /// starting.
    async fn exec(&self, id: &str, argv: &[&str]) -> laravel::Result<Option<(i64, Vec<u8>)>> {
        let response = self
            .request()
            .post("/microvms/{id}/exec")
            .url_parameters([("id", id)])
            .json(json!({ "argv": argv, "output_encoding": "base64" }))
            .timeout(60.seconds())
            .await?;
        // 400 while provisioning; 502 when the workload isn't up yet.
        if matches!(response.status().as_u16(), 400 | 502) {
            return Ok(None);
        }
        if !response.successful() {
            return Err(Self::fail("run a command on the build machine", &response));
        }
        let body: Value = response.json()?;
        let stdout = base64::engine::general_purpose::STANDARD
            .decode(body["stdout"].as_str().unwrap_or_default())
            .map_err(|_| laravel::Error::msg("The build machine sent unreadable output."))?;
        Ok(Some((body["exit_code"].as_i64().unwrap_or(-1), stdout)))
    }

    /// Starts the build in the background. Returns `false` while the
    /// MicroVM isn't ready to run commands yet.
    pub async fn start_build(&self, id: &str) -> laravel::Result<bool> {
        match self.exec(id, &["sn-start"]).await? {
            None => Ok(false),
            Some((0, _)) => Ok(true),
            Some((code, output)) => Err(laravel::Error::msg(format!(
                "The build machine couldn't start the build (exit {code}): {}",
                String::from_utf8_lossy(&output).trim()
            ))),
        }
    }

    /// The build's state and its log from byte `offset` on.
    pub async fn poll(&self, id: &str, offset: usize) -> laravel::Result<Progress> {
        let offset = offset.to_string();
        let Some((_, output)) = self.exec(id, &["sn-poll", &offset]).await? else {
            return Ok(Progress {
                exit_code: None,
                log: Vec::new(),
            });
        };
        Ok(parse_poll(&output))
    }
}

/// Deletes build MicroVMs older than `minutes`, in case a worker died
/// mid-build and never deleted its own. Returns how many it deleted.
pub async fn delete_stale(vms: &MicroVms, minutes: i64) -> laravel::Result<usize> {
    let mut deleted = 0;
    for vm in vms.builders().await? {
        let created: Option<laravel::time::Timestamp> =
            vm.created_at.as_deref().and_then(|at| at.parse().ok());
        if created.is_some_and(|at| at.plus(minutes.minutes()).is_past()) {
            vms.delete(&vm.id).await?;
            deleted += 1;
        }
    }
    Ok(deleted)
}

/// Whether `/microvms/options` says the team can run commands in MicroVMs.
/// `features` lists `{name, enabled}` pairs. Only a clear "off" counts as no:
/// if the feature isn't listed, the first build finds out.
fn can_exec(options: &Value) -> bool {
    !options["features"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|feature| feature["name"] == "exec_pty" && feature["enabled"] == false)
}

/// Splits `sn-poll` output: a state line, then raw log bytes.
pub fn parse_poll(output: &[u8]) -> Progress {
    let (state, log) = match output.iter().position(|byte| *byte == b'\n') {
        Some(end) => (&output[..end], &output[end + 1..]),
        None => (output, &[][..]),
    };
    let state = String::from_utf8_lossy(state);
    Progress {
        exit_code: state.trim().parse().ok(),
        log: log.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_is_refused_only_when_the_feature_is_off() {
        let options = |enabled: bool| {
            json!({
                "default_region": "mkc1",
                "features": [
                    { "name": "microvm", "enabled": true },
                    { "name": "exec_pty", "enabled": enabled },
                ],
            })
        };
        assert!(can_exec(&options(true)));
        assert!(!can_exec(&options(false)));
        assert!(can_exec(&json!({ "features": [] })));
        assert!(can_exec(&json!({})));
    }

    #[test]
    fn polls_split_the_state_from_the_log() {
        assert_eq!(
            parse_poll(b"running\nSTEP 1/4\n"),
            Progress {
                exit_code: None,
                log: b"STEP 1/4\n".to_vec()
            }
        );
        assert_eq!(
            parse_poll(b"0\nBuild finished\n"),
            Progress {
                exit_code: Some(0),
                log: b"Build finished\n".to_vec()
            }
        );
        assert_eq!(parse_poll(b"1\n").exit_code, Some(1));
    }
}
