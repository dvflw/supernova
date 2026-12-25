//! Builds on a machine with Docker, over SSH.
//!
//! The builder image runs in a container per build. Supernova starts it,
//! then reads the log and exit code with the image's own `sn-start` and
//! `sn-poll`, just as in a MicroVM. One SSH connection is kept open for the
//! whole build, so each poll takes a round trip instead of a handshake.

use std::collections::BTreeMap;
use std::path::PathBuf;

use base64::Engine;
use laravel::prelude::*;
use laravel::process::Process;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::integrations::{self, FromEnv, Service};
use crate::microvm::{BUILDER_IMAGE, Progress, parse_poll};

/// The user cloud machines get, who may use Docker.
const USER: &str = "supernova";

/// Exists once a cloud machine has finished setting itself up.
const READY: &str = "/var/lib/supernova-ready";

/// What `ssh` exits with when the connection itself failed.
const NO_CONNECTION: i32 = 255;
/// What our own command exits with while a cloud machine isn't ready.
const NOT_READY: i32 = 75;

/// Buildah makes a user namespace and mounts things in it, which Docker's
/// default syscall filter and AppArmor profile block. The container gets no capabilities beyond Docker's usual ones,
/// and removes itself after 40 minutes if nobody else does.
const RUN: &str = "docker run --rm --init --security-opt seccomp=unconfined --security-opt apparmor=unconfined --pids-limit 8192";

/// Supernova's own SSH key, made the first time it's needed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct KeyPair {
    pub private: String,
    /// As in `authorized_keys`.
    pub public: String,
}

impl Service for KeyPair {
    const NAME: &'static str = "build_ssh_key";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// A cloud machine's host key. Supernova makes it and passes it along, so
/// it knows the machine it reaches is the one it created.
pub type HostKey = KeyPair;

impl KeyPair {
    pub async fn generate() -> laravel::Result<Self> {
        let dir = Scratch::new()?;
        let path = dir.0.join("key");
        let file = path.display().to_string();
        let result = Process::new([
            "ssh-keygen",
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "supernova",
            "-f",
            &file,
        ])
        .run()
        .await?;
        if result.failed() {
            return Err(laravel::Error::msg(format!(
                "Couldn't make an SSH key: {}",
                result.error_output().trim()
            )));
        }
        Ok(Self {
            private: std::fs::read_to_string(&path)?,
            public: std::fs::read_to_string(path.with_extension("pub"))?
                .trim()
                .to_string(),
        })
    }

    /// The key Supernova signs in with.
    pub async fn ours() -> laravel::Result<Self> {
        if let Some(key) = integrations::get::<Self>().await? {
            return Ok(key);
        }
        crate::support::exclusive("build-ssh-key", async {
            if let Some(key) = integrations::get::<Self>().await? {
                return Ok(key);
            }
            let key = Self::generate().await?;
            integrations::save(&key, None).await?;
            Ok(key)
        })
        .await
    }

    /// The fingerprint DigitalOcean knows the key by.
    pub fn md5_fingerprint(&self) -> laravel::Result<String> {
        let blob = self.public.split(' ').nth(1).unwrap_or_default();
        let blob = base64::engine::general_purpose::STANDARD
            .decode(blob)
            .map_err(|_| laravel::Error::msg("Supernova's SSH key is unreadable."))?;
        Ok(Md5::digest(blob)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(":"))
    }
}

/// Someone's own server.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Server {
    pub address: String,
    pub port: u16,
    pub user: String,
    /// Its host key when it was added, as in `known_hosts`. It must stay
    /// the same.
    pub host_key: String,
}

impl Server {
    /// Asks the server for its host key.
    pub async fn scan(address: &str, port: u16) -> Result<String, String> {
        let unreachable = || format!("Couldn't reach an SSH server at {address}, port {port}.");
        let port = port.to_string();
        let command = [
            "ssh-keyscan",
            "-T",
            "10",
            "-t",
            "ed25519",
            "-p",
            &port,
            "--",
            address,
        ];
        let result = Process::new(command)
            .timeout(20.seconds())
            .run()
            .await
            .map_err(|_| unreachable())?;
        // `host ssh-ed25519 AAAA…`; comments start with #.
        result
            .output()
            .lines()
            .find(|line| !line.starts_with('#'))
            .and_then(|line| line.split_once(' '))
            .map(|(_, key)| key.trim().to_string())
            .ok_or_else(unreachable)
    }
}

/// Where to connect.
pub struct Host {
    /// Not known until a cloud machine has booted.
    pub address: Option<String>,
    port: u16,
    user: String,
    host_key: String,
    /// Supernova created it, so it says when it's ready.
    created: bool,
}

impl Host {
    pub fn of(server: &Server) -> Self {
        Self {
            address: Some(server.address.clone()),
            port: server.port,
            user: server.user.clone(),
            host_key: server.host_key.clone(),
            created: false,
        }
    }

    pub fn created(address: Option<String>, host_key: String) -> Self {
        Self {
            address,
            port: 22,
            user: USER.into(),
            host_key,
            created: true,
        }
    }
}

/// A private folder in the temporary folder, deleted when it's dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        // Short, because a socket's path has room for about 100 characters.
        let path = std::env::temp_dir().join(format!("sn-{}", laravel::str::random(16)));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One build's connection to its machine.
pub struct Session {
    pub host: Host,
    /// Holds the key, `known_hosts` and the shared connection's socket.
    files: Scratch,
    /// The build's container.
    container: String,
    environment: String,
    /// Why the last command couldn't run.
    trouble: std::sync::Mutex<String>,
}

impl Session {
    pub fn new(
        host: Host,
        key: &KeyPair,
        name: &str,
        environment: &BTreeMap<String, String>,
    ) -> laravel::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let files = Scratch::new()?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(files.0.join("key"))?
            .write_all(key.private.as_bytes())?;
        std::fs::write(
            files.0.join("known_hosts"),
            format!("build-machine {}\n", host.host_key),
        )?;
        Ok(Self {
            host,
            files,
            // A retry of the same deployment gets a container of its own.
            container: format!("{name}-{}", laravel::str::random(8).to_lowercase()),
            environment: environment
                .iter()
                .map(|(name, value)| format!("{name}={value}\n"))
                .collect(),
            trouble: Default::default(),
        })
    }

    /// `ssh` with this session's options, then `arguments`.
    fn ssh(&self, arguments: &[&str]) -> Process {
        let option = |name: &str, value: &str| ["-o".to_string(), format!("{name}={value}")];
        let file = |name: &str| self.files.0.join(name).display().to_string();
        let mut command = vec!["ssh".to_string(), "-F".into(), "/dev/null".into()];
        command.extend(
            [
                option("IdentityFile", &file("key")),
                option("IdentitiesOnly", "yes"),
                option("BatchMode", "yes"),
                option("UserKnownHostsFile", &file("known_hosts")),
                option("GlobalKnownHostsFile", "/dev/null"),
                option("StrictHostKeyChecking", "yes"),
                option("HostKeyAlias", "build-machine"),
                option("ConnectTimeout", "5"),
                option("ServerAliveInterval", "10"),
                option("LogLevel", "ERROR"),
                option("ControlMaster", "auto"),
                option("ControlPath", &file("s")),
                option("ControlPersist", "60"),
                option("Port", &self.host.port.to_string()),
                option("User", &self.host.user),
            ]
            .into_iter()
            .flatten(),
        );
        command.extend(arguments.iter().map(|argument| argument.to_string()));
        Process::new(command)
            // It needs nothing of Supernova's environment.
            .without_inheriting_env()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            // The first build on a server may wait for the builder image.
            .timeout(90.seconds())
    }

    /// Runs a shell command on the machine. Returns its exit code, output
    /// and errors.
    async fn run(&self, command: &str, input: &str) -> laravel::Result<(i32, String, String)> {
        let address = self.host.address.as_deref().unwrap_or_default();
        let result = self
            .ssh(&["--", address, command])
            .input(input.as_bytes().to_vec())
            .run()
            .await?;
        // The last line says what went wrong; ssh can put a banner before it.
        let errors = result
            .error_output()
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .unwrap_or_default()
            .to_string();
        Ok((
            result.exit_code().unwrap_or(NO_CONNECTION),
            result.output().to_string(),
            errors,
        ))
    }

    fn note(&self, trouble: String) {
        if let Ok(mut last) = self.trouble.lock() {
            *last = trouble;
        }
    }

    pub fn trouble(&self) -> String {
        let last = self.trouble.lock().map(|last| last.clone());
        match last {
            Ok(last) if !last.is_empty() => last,
            _ => "it never answered".into(),
        }
    }

    /// Starts the build's container and the build in it. Returns `false`
    /// while the machine can't be reached or is still setting itself up.
    pub async fn start_build(&self) -> laravel::Result<bool> {
        let name = &self.container;
        let ready = match self.host.created {
            true => format!("test -e {READY} || exit {NOT_READY}; "),
            false => String::new(),
        };
        // The environment goes through standard input: a command line would
        // show the signed links to everyone on the machine.
        let command = format!(
            "{ready}{RUN} -d --name {name} --label supernova-build --env-file /dev/stdin {BUILDER_IMAGE} sleep 2400 >/dev/null && docker exec {name} sn-start"
        );
        match self.run(&command, &self.environment).await? {
            (0, ..) => Ok(true),
            (NO_CONNECTION, _, errors) => {
                self.note(errors);
                Ok(false)
            }
            (NOT_READY, ..) => {
                self.note("it's still setting itself up".into());
                Ok(false)
            }
            (code, _, errors) => Err(laravel::Error::msg(format!(
                "The build machine couldn't start the build (exit {code}): {errors}"
            ))),
        }
    }

    pub async fn poll(&self, offset: usize) -> laravel::Result<Progress> {
        // Base64, because a log can stop in the middle of a character.
        let command = format!(
            "docker exec {} sh -c 'sn-poll {offset} | base64'",
            self.container
        );
        match self.run(&command, "").await? {
            (0, output, _) => {
                let encoded: String = output.split_whitespace().collect();
                let output = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|_| {
                        laravel::Error::msg("The build machine sent unreadable output.")
                    })?;
                Ok(parse_poll(&output))
            }
            // The next poll connects again. The build's own time limit ends
            // this if the machine never comes back.
            (NO_CONNECTION, ..) => Ok(Progress {
                exit_code: None,
                log: Vec::new(),
            }),
            (_, _, errors) => Err(laravel::Error::msg(format!(
                "The build machine lost the build: {errors}"
            ))),
        }
    }

    /// Removes the build's container, then fetches the newest builder image
    /// in the background, so no build waits for it.
    pub async fn remove_build(&self) {
        let command = format!(
            "docker rm -f {} >/dev/null 2>&1; (docker pull -q {BUILDER_IMAGE}; docker image prune -f) </dev/null >/dev/null 2>&1 &",
            self.container
        );
        if let Err(error) = self.run(&command, "").await {
            tracing::warn!(container = self.container, %error, "couldn't remove a build's container");
        }
    }

    /// Closes the shared connection.
    pub async fn close(&self) {
        let address = self.host.address.as_deref().unwrap_or_default();
        let _ = self.ssh(&["-O", "exit", "--", address]).run().await;
    }
}

/// Checks that builds can run on `server`: Supernova can sign in, and the
/// user can run the builder image the way a build does. Downloads the image.
pub async fn verify(server: &Server, key: &KeyPair) -> Result<(), String> {
    let session = Session::new(Host::of(server), key, "sn-check", &BTreeMap::new())
        .map_err(|error| error.to_string())?;
    let command = format!("{RUN} {BUILDER_IMAGE} unshare -Urm true");
    let result = session.run(&command, "").await;
    session.close().await;
    match result {
        Ok((0, ..)) => Ok(()),
        Ok((NO_CONNECTION, _, errors)) => Err(format!(
            "Couldn't sign in as {} ({errors}). Is Supernova's public key in that user's ~/.ssh/authorized_keys?",
            server.user
        )),
        Ok((_, _, errors)) => Err(format!(
            "Signed in, but {} can't run builds with Docker there: {errors}",
            server.user
        )),
        Err(error) => Err(format!("The server took too long to answer: {error}")),
    }
}

/// The cloud-init configuration of a machine Supernova creates: a user with
/// Supernova's key who may use Docker, the host key, and the builder image.
/// With `one_build`, it shuts itself down after 45 minutes.
pub fn cloud_config(key: &KeyPair, host_key: &HostKey, one_build: bool) -> String {
    let indented = host_key
        .private
        .lines()
        .map(|line| format!("    {line}\n"))
        .collect::<String>();
    let expire = if one_build {
        "  - shutdown -P +45\n"
    } else {
        ""
    };
    format!(
        "#cloud-config\n\
         groups: [docker]\n\
         users:\n\
         \x20 - name: {USER}\n\
         \x20   groups: [docker]\n\
         \x20   shell: /bin/sh\n\
         \x20   ssh_authorized_keys:\n\
         \x20     - {public}\n\
         ssh_deletekeys: true\n\
         ssh_keys:\n\
         \x20 ed25519_private: |\n\
         {indented}\
         \x20 ed25519_public: {host_public}\n\
         write_files:\n\
         # Builds have no business with the machine's metadata, which has its host key.\n\
         \x20 - path: /etc/systemd/system/supernova-metadata.service\n\
         \x20   content: |\n\
         \x20     [Unit]\n\
         \x20     After=docker.service\n\
         \x20     PartOf=docker.service\n\
         \x20     [Service]\n\
         \x20     Type=oneshot\n\
         \x20     RemainAfterExit=yes\n\
         \x20     ExecStart=/bin/sh -c 'iptables -I DOCKER-USER -d 169.254.169.254 -j DROP'\n\
         \x20     [Install]\n\
         \x20     WantedBy=docker.service\n\
         runcmd:\n\
         {expire}\
         # DigitalOcean's Docker image drops connections that come too often.\n\
         \x20 - sh -c 'ufw delete limit ssh; ufw delete limit 22/tcp; ufw allow 22/tcp; true'\n\
         # Ubuntu keeps ordinary processes from making the namespaces Buildah needs.\n\
         \x20 - sh -c 'echo kernel.apparmor_restrict_unprivileged_userns=0 > /etc/sysctl.d/60-supernova.conf; sysctl -p /etc/sysctl.d/60-supernova.conf; true'\n\
         # Amazon's image runs an ECS agent, which builds don't use.\n\
         \x20 - sh -c 'systemctl disable --now --no-block ecs; true'\n\
         \x20 - systemctl enable --now docker supernova-metadata\n\
         \x20 - docker pull -q {BUILDER_IMAGE}\n\
         \x20 - touch {READY}\n",
        public = key.public,
        host_public = host_key.public,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_config_is_yaml_with_both_keys() {
        let key = |name: &str| KeyPair {
            private: format!("-----BEGIN-----\n{name}\n-----END-----\n"),
            public: format!("ssh-ed25519 {name} supernova"),
        };
        let config = cloud_config(&key("OURS"), &key("HOST"), true);
        assert!(config.contains("      - ssh-ed25519 OURS supernova\n"));
        assert!(config.contains(
            "  ed25519_private: |\n    -----BEGIN-----\n    HOST\n    -----END-----\n  ed25519_public: ssh-ed25519 HOST supernova\n"
        ));
        assert!(!config.contains("-----\n    OURS"), "never our private key");
        assert!(config.contains("shutdown -P +45"));
        assert!(!cloud_config(&key("OURS"), &key("HOST"), false).contains("shutdown"));
    }
}
