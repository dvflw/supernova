//! Where site builds run. An admin picks a build machine under Settings →
//! Integrations: a DigitalOcean MicroVM, a droplet, an EC2 instance, a
//! server they already have, or the one Supernova itself is on ([`local`]).
//!
//! Droplets and EC2 instances can be fresh for every build, or one machine
//! that's always on and starts builds without waiting for a boot. All of
//! them run the same builder image (`deploy/builder`). A MicroVM boots
//! straight from it; the others run it with Docker, over SSH ([`ssh`]).

pub mod droplet;
pub mod ec2;
pub mod local;
pub mod ssh;

use std::collections::BTreeMap;

use laravel::container::Inject;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::integrations::{self, FromEnv, Service};
use crate::microvm::{self, MicroVms, Progress};
use crate::models::User;
use local::{Build, BuildHost};
use ssh::{Host, HostKey, KeyPair, Session};

/// The build machine an admin picked.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Choice {
    /// A fresh DigitalOcean MicroVM per build. What a server gets when
    /// nobody picked anything.
    #[default]
    MicroVm,
    Droplet {
        region: String,
        /// A size slug such as `s-2vcpu-4gb-intel`.
        size: String,
        always_on: bool,
    },
    Ec2 {
        /// An instance type such as `c7i.large`.
        size: String,
        always_on: bool,
    },
    /// Someone's own server, which has Docker.
    Server(ssh::Server),
    /// The server Supernova is on.
    Local,
}

impl Service for Choice {
    const NAME: &'static str = "build_machine";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// The always-on machine Supernova created, if there is one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AlwaysOn {
    /// What it was created for. When the choice changes, it goes.
    pub choice: Choice,
    /// The provider's ID for it.
    pub id: String,
    /// Its SSH host key, as in `known_hosts`.
    pub host_key: String,
    /// Unix time.
    pub created_at: i64,
}

impl Service for AlwaysOn {
    const NAME: &'static str = "build_machine_always_on";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// Machines for one build carry this tag, so leftovers can be deleted.
/// The same one MicroVMs have.
const ONE_BUILD: &str = microvm::TAG;
/// The always-on machine carries this one.
const ALWAYS_ON: &str = "supernova-build-host";

/// The lock around creating or deleting the always-on machine.
const LOCK: &str = "build-machine";

/// A provider of virtual machines.
#[derive(Clone)]
pub enum Cloud {
    Droplets(droplet::Droplets),
    Ec2(ec2::Ec2),
}

/// A virtual machine as its provider sees it.
#[derive(Debug, PartialEq)]
pub struct Vm {
    pub id: String,
    /// Known once it has booted far enough to have one.
    pub address: Option<String>,
    /// Unix time.
    pub created_at: Option<i64>,
}

impl Cloud {
    async fn create(&self, name: &str, tag: &str, user_data: &str) -> laravel::Result<String> {
        match self {
            Self::Droplets(droplets) => droplets.create(name, tag, user_data).await,
            Self::Ec2(ec2) => ec2.create(name, tag, user_data).await,
        }
    }

    /// `None` when the machine is gone.
    async fn find(&self, id: &str) -> laravel::Result<Option<Vm>> {
        match self {
            Self::Droplets(droplets) => droplets.find(id).await,
            Self::Ec2(ec2) => ec2.find(id).await,
        }
    }

    async fn tagged(&self, tag: &str) -> laravel::Result<Vec<Vm>> {
        match self {
            Self::Droplets(droplets) => droplets.tagged(tag).await,
            Self::Ec2(ec2) => ec2.tagged(tag).await,
        }
    }

    async fn delete(&self, id: &str) -> laravel::Result<()> {
        match self {
            Self::Droplets(droplets) => droplets.delete(id).await,
            Self::Ec2(ec2) => ec2.delete(id).await,
        }
    }

    /// Checks that the provider would create this machine.
    async fn verify(&self) -> Result<(), String> {
        match self {
            Self::Droplets(droplets) => droplets.verify().await,
            Self::Ec2(ec2) => ec2.verify().await,
        }
    }
}

impl Choice {
    /// The provider that makes this choice's machines. `None` for a MicroVM
    /// or a server, and an error when the provider isn't connected.
    async fn cloud(&self) -> Result<Option<Cloud>, laravel::Error> {
        let missing = |name: &str| {
            laravel::Error::msg(format!(
                "Builds run on {name}, which isn't connected. An admin can connect it under Settings → Integrations."
            ))
        };
        Ok(match self {
            Self::MicroVm | Self::Server(_) | Self::Local => None,
            Self::Droplet { region, size, .. } => {
                let settings = integrations::get::<microvm::Settings>()
                    .await?
                    .ok_or_else(|| missing("DigitalOcean droplets"))?;
                Some(Cloud::Droplets(droplet::Droplets::new(
                    settings.token,
                    region,
                    size,
                )))
            }
            Self::Ec2 { size, .. } => {
                let settings = integrations::get::<ec2::Aws>()
                    .await?
                    .ok_or_else(|| missing("Amazon EC2"))?;
                Some(Cloud::Ec2(ec2::Ec2::new(settings, size)))
            }
        })
    }

    /// The integration this choice's machines come from.
    fn provider(&self) -> Option<&'static str> {
        match self {
            Self::MicroVm | Self::Droplet { .. } => Some(microvm::Settings::NAME),
            Self::Ec2 { .. } => Some(ec2::Aws::NAME),
            Self::Server(_) | Self::Local => None,
        }
    }

    fn always_on(&self) -> bool {
        matches!(
            self,
            Self::Droplet {
                always_on: true,
                ..
            } | Self::Ec2 {
                always_on: true,
                ..
            }
        )
    }

    /// What the log says while a build waits for the machine.
    pub fn starting(&self) -> &'static str {
        match self {
            Self::Droplet {
                always_on: false, ..
            }
            | Self::Ec2 {
                always_on: false, ..
            } => "Starting a build machine (about a minute)",
            Self::Droplet { .. } | Self::Ec2 { .. } | Self::Server(_) => {
                "Connecting to the build machine"
            }
            Self::MicroVm => "Starting a build machine",
            Self::Local => "Starting a build container on this server",
        }
    }

    /// Checks that builds could run on this, before it's saved.
    pub async fn verify(&self) -> Result<(), String> {
        let cloud = self.cloud().await.map_err(|error| error.to_string())?;
        if let Some(cloud) = cloud {
            return cloud.verify().await;
        }
        match self {
            Self::Server(server) => {
                let key = KeyPair::ours().await.map_err(|error| error.to_string())?;
                ssh::verify(server, &key).await
            }
            Self::Local => {
                let host = crate::metrics::read_host()
                    .await
                    .map_err(|error| error.to_string())?;
                local::check(host.memory_total, std::env::consts::ARCH)
            }
            _ => match integrations::get::<microvm::Settings>().await {
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err("Connect DigitalOcean first.".into()),
                Err(error) => Err(error.to_string()),
            },
        }
    }
}

/// The machines builds run on now: what an admin picked, or MicroVMs when
/// DigitalOcean is connected. `None` when builds aren't set up.
pub async fn current() -> laravel::Result<Option<Choice>> {
    if let Some(choice) = integrations::get::<Choice>().await? {
        return Ok(Some(choice));
    }
    Ok(integrations::get::<microvm::Settings>()
        .await?
        .map(|_| Choice::MicroVm))
}

/// Switches builds to `choice`, deletes an always-on machine it no longer
/// needs, and starts one if it's to be always on, so the first build
/// doesn't wait.
pub async fn switch(choice: &Choice, by: Option<&User>) -> laravel::Result<()> {
    integrations::save(choice, by).await?;
    crate::support::exclusive(LOCK, async {
        retire(Some(choice)).await?;
        if choice.always_on() {
            always_on(choice).await?;
        }
        Ok(())
    })
    .await
}

/// Before the integration `T` goes: if builds run on its machines, deletes
/// the always-on one and goes back to the default.
pub async fn release<T: Service>(by: Option<&User>) -> laravel::Result<()> {
    let choice = integrations::get::<Choice>().await?;
    if choice.and_then(|choice| choice.provider()) != Some(T::NAME) {
        return Ok(());
    }
    crate::support::exclusive(LOCK, async {
        retire(None).await?;
        integrations::remove::<Choice>(by).await
    })
    .await
}

/// Deletes the always-on machine unless it's the one `keep` needs. Its
/// provider must still be connected.
async fn retire(keep: Option<&Choice>) -> laravel::Result<()> {
    let Some(old) = integrations::get::<AlwaysOn>().await? else {
        return Ok(());
    };
    if keep == Some(&old.choice) {
        return Ok(());
    }
    if let Some(cloud) = old.choice.cloud().await? {
        cloud.delete(&old.id).await?;
    }
    integrations::remove::<AlwaysOn>(None).await
}

/// The always-on machine for `choice`, created if there isn't one. Call it
/// with `LOCK` held.
async fn always_on(choice: &Choice) -> laravel::Result<(AlwaysOn, Vm)> {
    let cloud = choice
        .cloud()
        .await?
        .ok_or_else(|| laravel::Error::msg("That build machine can't be always on."))?;
    if integrations::get::<Choice>().await?.as_ref() != Some(choice) {
        return Err(laravel::Error::msg(
            "The build machine was changed as this build started.",
        ));
    }
    let now = laravel::now().timestamp().as_second();
    if let Some(saved) = integrations::get::<AlwaysOn>().await?
        && saved.choice == *choice
    {
        match cloud.find(&saved.id).await? {
            Some(vm) => return Ok((saved, vm)),
            // A provider may not find a machine it has only just made.
            None if now - saved.created_at < 300 => {
                let vm = Vm {
                    id: saved.id.clone(),
                    address: None,
                    created_at: Some(saved.created_at),
                };
                return Ok((saved, vm));
            }
            // Someone deleted it, so make another.
            None => {}
        }
    }
    let host_key = HostKey::generate().await?;
    let user_data = ssh::cloud_config(&KeyPair::ours().await?, &host_key, false);
    let id = cloud.create(ALWAYS_ON, ALWAYS_ON, &user_data).await?;
    let machine = AlwaysOn {
        choice: choice.clone(),
        id: id.clone(),
        host_key: host_key.public,
        created_at: now,
    };
    if let Err(error) = integrations::save(&machine, None).await {
        // Unrecorded, it would run and cost money unnoticed.
        cloud.delete(&id).await?;
        return Err(error);
    }
    Ok((
        machine,
        Vm {
            id,
            address: None,
            created_at: Some(now),
        },
    ))
}

/// One build's machine.
pub enum Machine {
    MicroVm {
        vms: MicroVms,
        id: String,
    },
    Host {
        session: Box<Session>,
        /// The machine and its provider, when Supernova created it.
        vm: Option<(Cloud, String)>,
        always_on: bool,
    },
    Local {
        host: Inject<dyn BuildHost>,
        build: Box<Build>,
    },
}

impl Machine {
    /// A container on this server for `build`.
    pub async fn local(build: Build) -> laravel::Result<Self> {
        Ok(Self::Local {
            host: laravel::resolve::<dyn BuildHost>().await?,
            build: Box::new(build),
        })
    }

    /// Gets a machine for the build called `name`, which will see
    /// `environment`. It may still be booting.
    pub async fn create(
        choice: &Choice,
        name: &str,
        environment: &BTreeMap<String, String>,
    ) -> laravel::Result<Self> {
        if let Choice::MicroVm = choice {
            let settings = integrations::get::<microvm::Settings>()
                .await?
                .ok_or_else(|| laravel::Error::msg("DigitalOcean isn't connected."))?;
            let vms = MicroVms::new(settings);
            let id = vms.create(name, environment).await?.id;
            return Ok(Self::MicroVm { vms, id });
        }

        let key = KeyPair::ours().await?;
        if let Choice::Server(server) = choice {
            let host = Host::of(server);
            return Ok(Self::Host {
                session: Box::new(Session::new(host, &key, name, environment)?),
                vm: None,
                always_on: true,
            });
        }
        let cloud = choice
            .cloud()
            .await?
            .ok_or_else(|| laravel::Error::msg("That build machine has no provider."))?;
        if choice.always_on() {
            let (machine, vm) = crate::support::exclusive(LOCK, always_on(choice)).await?;
            let host = Host::created(vm.address, machine.host_key);
            return Ok(Self::Host {
                session: Box::new(Session::new(host, &key, name, environment)?),
                vm: Some((cloud, machine.id)),
                always_on: true,
            });
        }
        let host_key = HostKey::generate().await?;
        let host = Host::created(None, host_key.public.clone());
        let session = Box::new(Session::new(host, &key, name, environment)?);
        let id = cloud
            .create(name, ONE_BUILD, &ssh::cloud_config(&key, &host_key, true))
            .await?;
        Ok(Self::Host {
            session,
            vm: Some((cloud, id)),
            always_on: false,
        })
    }

    /// Starts the build in the background. Returns `false` while the
    /// machine isn't ready yet.
    pub async fn start_build(&mut self) -> laravel::Result<bool> {
        match self {
            Self::MicroVm { vms, id } => vms.start_build(id).await,
            Self::Local { host, build } => host.start(build).await,
            Self::Host { session, vm, .. } => {
                if session.host.address.is_none()
                    && let Some((cloud, id)) = vm
                {
                    session.host.address = cloud.find(id).await?.and_then(|vm| vm.address);
                }
                match session.host.address {
                    Some(_) => session.start_build().await,
                    None => Ok(false),
                }
            }
        }
    }

    /// How long a machine may take to get ready.
    pub fn patience(&self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::MicroVm { .. } => 180,
            Self::Host { .. } => 300,
            // The build in front of it may take 15 minutes. The build step's
            // time limit leaves room for this.
            Self::Local { .. } => 20 * 60,
        })
    }

    /// How long to wait between polls. One over SSH is a round trip on an
    /// open connection; a MicroVM's goes through DigitalOcean's API.
    pub fn poll_every(&self) -> std::time::Duration {
        std::time::Duration::from_millis(match self {
            Self::MicroVm { .. } => 2000,
            Self::Host { .. } | Self::Local { .. } => 500,
        })
    }

    /// Why the machine isn't ready, as far as its provider knows.
    pub async fn trouble(&self) -> laravel::Result<String> {
        Ok(match self {
            Self::MicroVm { vms, id } => {
                let vm = vms.get(id).await?;
                vm.failure_reason.unwrap_or(vm.state)
            }
            Self::Host { session, .. } => session.trouble(),
            Self::Local { .. } => "other builds kept this server busy".into(),
        })
    }

    /// The build's state and its log from byte `offset` on.
    pub async fn poll(&self, offset: usize) -> laravel::Result<Progress> {
        match self {
            Self::MicroVm { vms, id } => vms.poll(id, offset).await,
            Self::Host { session, .. } => session.poll(offset).await,
            Self::Local { host, build } => host.poll(&build.name, offset).await,
        }
    }

    /// Deletes the machine, or on one that stays, what the build left.
    pub async fn finish(self) -> laravel::Result<()> {
        match self {
            Self::MicroVm { vms, id } => vms.delete(&id).await,
            Self::Host {
                session,
                vm: Some((cloud, id)),
                always_on: false,
            } => {
                let deleted = cloud.delete(&id).await;
                session.close().await;
                deleted
            }
            Self::Host { session, .. } => {
                session.remove_build().await;
                session.close().await;
                Ok(())
            }
            Self::Local { host, build } => {
                host.remove(&build.name).await;
                Ok(())
            }
        }
    }
}

/// Deletes machines made for one build that are older than `minutes`: their
/// worker died before it could. Returns how many it deleted.
pub async fn delete_stale(minutes: i64) -> laravel::Result<usize> {
    let mut deleted = 0;
    let cutoff = laravel::now().minus(minutes.minutes()).timestamp();
    let mut clouds = Vec::new();
    // Every connected provider, since the choice may have changed meanwhile.
    if let Some(settings) = integrations::get::<microvm::Settings>().await? {
        let vms = MicroVms::new(settings.clone());
        deleted += microvm::delete_stale(&vms, minutes).await?;
        clouds.push(Cloud::Droplets(droplet::Droplets::new(
            settings.token,
            "",
            "",
        )));
    }
    if let Some(settings) = integrations::get::<ec2::Aws>().await? {
        clouds.push(Cloud::Ec2(ec2::Ec2::new(settings, "")));
    }
    for cloud in clouds {
        // A token may have no permission for machines nobody asked it for.
        let vms = match cloud.tagged(ONE_BUILD).await {
            Ok(vms) => vms,
            Err(error) => {
                tracing::debug!(%error, "couldn't look for leftover build machines");
                continue;
            }
        };
        for vm in vms {
            if vm.created_at.is_some_and(|at| at < cutoff.as_second()) {
                cloud.delete(&vm.id).await?;
                deleted += 1;
            }
        }
    }
    Ok(deleted)
}
