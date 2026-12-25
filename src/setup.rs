//! First-run setup: the pages at `/setup` that a new server's first account
//! sees before the dashboard. They pick a starting point, connect what it
//! needs with the same forms as Settings → Integrations, and then start it.
//!
//! The answers are the integrations themselves. What's kept here is only how
//! far setup got. Servers from before this existed have no row, and count
//! as set up.

use std::time::Duration;

use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::integrations::{self, FromEnv, Service};
use crate::machines::{self, Choice, local};
use crate::mailer;
use crate::models::User;
use crate::storage::Bucket;

const LOCK: &str = "setup";

/// How long one part may take. The longest is downloading the builder image.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Where someone starts from. Everything can be changed afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// No cloud account: sites are built and served here.
    Server,
    /// Sites on Cloudflare, builds on DigitalOcean.
    Cloud,
    /// DNS and builds at DigitalOcean, sites on this server.
    DigitalOcean,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The background worker that runs all of this.
    Worker,
    Builds,
    Bucket,
    Email,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Waiting,
    Running,
    Done,
    Failed,
}

/// One thing to start or check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub kind: Kind,
    /// What's really happening, in words.
    pub title: String,
    pub status: Status,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub finished: bool,
    pub preset: Option<Preset>,
    /// When the latest launch began, in milliseconds. A new launch takes
    /// over from one that got stuck.
    pub launch: Option<i64>,
    pub parts: Vec<Part>,
}

impl Service for Setup {
    const NAME: &'static str = "setup";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// Setup's state while it isn't finished.
pub async fn pending() -> laravel::Result<Option<Setup>> {
    Ok(integrations::get::<Setup>()
        .await?
        .filter(|setup| !setup.finished))
}

/// Marks a new server as not set up yet.
pub async fn begin(by: &User) -> laravel::Result<()> {
    integrations::save(&Setup::default(), Some(by)).await
}

/// Changes the state, unless setup is over. Returns what it is now.
async fn change(change: impl FnOnce(&mut Setup)) -> laravel::Result<Option<Setup>> {
    crate::support::exclusive(LOCK, async {
        let Some(mut setup) = pending().await? else {
            return Ok(None);
        };
        change(&mut setup);
        integrations::save(&setup, None).await?;
        Ok(Some(setup))
    })
    .await
}

/// Ends setup, whether or not everything got connected.
pub async fn finish() -> laravel::Result<()> {
    change(|setup| setup.finished = true).await.map(|_| ())
}

/// Picks the starting point, or says why this server can't have it.
pub async fn choose(preset: Preset, by: &User) -> laravel::Result<Result<(), String>> {
    let current = integrations::get::<Choice>().await?;
    match preset {
        Preset::Server => {
            if let Err(why) = Choice::Local.verify().await {
                return Ok(Err(why));
            }
            machines::switch(&Choice::Local, Some(by)).await?;
        }
        // Undoes the choice above, for someone who went back.
        Preset::Cloud | Preset::DigitalOcean if current == Some(Choice::Local) => {
            machines::switch(&Choice::MicroVm, Some(by)).await?;
        }
        _ => {}
    }
    change(|setup| {
        setup.preset = Some(preset);
        setup.launch = None;
        setup.parts.clear();
    })
    .await?;
    Ok(Ok(()))
}

fn part(kind: Kind, title: impl Into<String>) -> Part {
    Part {
        kind,
        title: title.into(),
        status: Status::Waiting,
        error: None,
    }
}

/// What there is to start, from what's connected.
async fn parts() -> laravel::Result<Vec<Part>> {
    let choice = machines::current().await?;
    let mut parts = vec![
        part(Kind::Worker, "Starting the background worker"),
        part(
            Kind::Builds,
            match &choice {
                Some(Choice::Local) => "Downloading the build tools",
                Some(Choice::MicroVm) => "Checking DigitalOcean MicroVMs",
                Some(Choice::Droplet { .. }) => "Checking DigitalOcean droplets",
                Some(Choice::Ec2 { .. }) => "Checking AWS EC2",
                Some(Choice::Server(_)) => "Checking your build server",
                None => "Checking the build machine",
            },
        ),
    ];
    let bucket = integrations::get::<Bucket>().await?;
    if bucket.is_some() || choice != Some(Choice::Local) {
        parts.push(part(
            Kind::Bucket,
            match &bucket {
                Some(bucket) => format!("Checking the bucket on {}", bucket.provider.label()),
                None => "Checking the build bucket".into(),
            },
        ));
    }
    if let Some(email) = integrations::get::<mailer::Settings>().await? {
        let title = format!("Checking email through {}", email.provider.label());
        parts.push(part(Kind::Email, title));
    }
    Ok(parts)
}

/// Starts everything that isn't running yet, in the background.
pub async fn launch() -> laravel::Result<()> {
    let mut parts = parts().await?;
    let id = Timestamp::now().as_millisecond();
    let started = change(|setup| {
        // What worked before stays done, unless it's a different thing now.
        for part in &mut parts {
            if setup.parts.iter().any(|old| {
                old.kind == part.kind && old.title == part.title && old.status == Status::Done
            }) {
                part.status = Status::Done;
            }
        }
        setup.launch = Some(id);
        setup.parts = parts;
    })
    .await?;
    if started.is_some() {
        crate::workflows::SetUpServer { launch: id }.start().await?;
    }
    Ok(())
}

/// Works through launch `id`'s parts. One failing doesn't stop the others,
/// so everything that needs fixing shows at once.
pub async fn run(id: i64) -> laravel::Result<()> {
    let ours = |setup: &Setup| setup.launch == Some(id);
    let Some(setup) = pending().await?.filter(ours) else {
        return Ok(());
    };
    for (index, part) in setup.parts.iter().enumerate() {
        if part.status == Status::Done {
            continue;
        }
        report(id, index, Status::Running, None).await?;
        let result = match tokio::time::timeout(PATIENCE, start(part.kind)).await {
            Ok(result) => result,
            Err(_) => Err("This took more than 10 minutes, so it was stopped.".into()),
        };
        let (status, error) = match result {
            Ok(()) => (Status::Done, None),
            Err(error) => (Status::Failed, Some(error)),
        };
        if !report(id, index, status, error).await? {
            return Ok(());
        }
    }
    Ok(())
}

/// Records how a part is doing. Returns `false` when another launch took
/// over or setup ended.
async fn report(
    id: i64,
    index: usize,
    status: Status,
    error: Option<String>,
) -> laravel::Result<bool> {
    let mut reported = false;
    change(|setup| {
        if setup.launch == Some(id)
            && let Some(part) = setup.parts.get_mut(index)
        {
            part.status = status;
            part.error = error;
            reported = true;
        }
    })
    .await?;
    Ok(reported)
}

async fn start(kind: Kind) -> Result<(), String> {
    let text = |error: laravel::Error| error.to_string();
    match kind {
        // Getting here is the proof.
        Kind::Worker => Ok(()),
        Kind::Builds => match machines::current().await.map_err(text)? {
            Some(Choice::Local) => {
                Choice::Local.verify().await?;
                let host = laravel::resolve::<dyn local::BuildHost>()
                    .await
                    .map_err(|error| {
                        tracing::warn!(%error, "setup couldn't reach Docker");
                        "The background worker can't reach Docker on this server."
                    })?;
                host.prepare().await.map_err(text)
            }
            Some(choice) => choice.verify().await,
            None => Err("Nothing builds sites yet. Go back and connect a build machine.".into()),
        },
        Kind::Bucket => match integrations::get::<Bucket>().await.map_err(text)? {
            Some(bucket) => bucket.verify().await,
            None => Err("Builds away from this server need a bucket. Go back and add one.".into()),
        },
        Kind::Email => match integrations::get::<mailer::Settings>()
            .await
            .map_err(text)?
        {
            Some(settings) => settings.provider.verify().await,
            None => Ok(()),
        },
    }
}

/// Where this server's memory goes, in MB.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Memory {
    pub total: i64,
    /// Supernova itself, with its database.
    pub platform: i64,
    /// What a build may use, when they run here.
    pub builds: i64,
}

pub async fn memory() -> laravel::Result<Memory> {
    let total = crate::metrics::read_host().await?.memory_total;
    let here = machines::current().await? == Some(Choice::Local);
    let mb = |bytes: i64| bytes / (1024 * 1024);
    Ok(Memory {
        total: mb(total),
        platform: crate::capacity::PLATFORM_RESERVE_MB,
        builds: if here {
            mb(local::memory_limit(total))
        } else {
            0
        },
    })
}
