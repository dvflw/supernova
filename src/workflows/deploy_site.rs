//! `DeploySite`: builds a commit and puts it live.
//!
//! 1. **build**: download the commit, build it in a MicroVM, and upload
//!    the output to Workers static assets as a new version.
//! 2. **go live**: send all traffic to that version and attach the site's
//!    domain.
//!
//! On a domain this server answers for itself, a static site's files become a
//! release on its disk instead (`runtime::files`), which then goes live like
//! a Next.js one.
//!
//! Next.js sites build into a Docker image instead, which the droplet loads
//! and runs as a locked-down container through the `RuntimeDriver`. Caddy
//! routes the site's hostname to it, and the account's Cloudflare Tunnel
//! brings traffic to Caddy.

use laravel::model::update;
use laravel::prelude::*;
use laravel::queue::Queueable;
use laravel::time::Timestamp;
use laravel::workflow::{self, Run};

use crate::build::{self, BuildConfig, BuildLog};
use crate::cloud::{self, StaticHost};
use crate::deploy_status;
use crate::hosting::{self, Host, Kind};
use crate::models::{
    CloudAccount, Deployment, DeploymentStatus, Framework, GithubApp, GithubInstallation,
    ProjectDatabase, Site, SiteEnvVar, Zone,
};
use crate::runtime::{self, ReleaseSpec, RuntimeDriver};
use crate::support::exclusive;

/// Where every tunnel sends a site's hostname: Caddy, whose network alias is
/// `app`. Caddy routes each Next.js hostname to its live container.
pub const TUNNEL_SERVICE: &str = "http://app:8000";

#[derive(Queueable)]
pub struct DeploySite {
    pub deployment_id: i64,
}

/// The name of a site's Worker. It includes the site's ID, which is never
/// reused, so a new site that takes a deleted site's slug can't deploy into
/// the deleted site's Worker (and its domains). Workers names are at most 63
/// characters.
pub fn worker_name(site: &Site) -> String {
    let name = format!("sn-{}-{}", site.id, site.slug);
    name.chars()
        .take(63)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

/// The Workers version alias of a pull request's preview, which names its
/// address: `pr-<n>-<worker>.<subdomain>.workers.dev`.
pub fn preview_alias(pull_request: i32) -> String {
    format!("pr-{pull_request}")
}

/// The first label of the hostname of a preview on this server, such as
/// `pr-7-www`.
fn preview_label(site: &Site, pull_request: i32) -> String {
    format!("{}-{}", preview_alias(pull_request), site.slug)
}

/// Where a preview on this server is served: right under the zone of the site's
/// domain (so Cloudflare's Universal SSL covers it), such as
/// `pr-7-www.acme.com`.
pub fn preview_hostname(site: &Site, zone: &Zone, pull_request: i32) -> String {
    format!("{}.{}", preview_label(site, pull_request), zone.name)
}

/// Where a site deploys: its Cloudflare account and the zone of its domain.
pub struct Target {
    pub account: CloudAccount,
    pub zone: Zone,
    pub hostname: String,
}

impl Target {
    pub async fn of(site: &Site) -> laravel::Result<Self> {
        let missing = || {
            laravel::Error::msg(
                "The site needs a domain in one of the team's domains before it can deploy. Add the domain under Domains first.",
            )
        };
        let hostname = site.domain.clone().ok_or_else(missing)?;
        // A site there would take the dashboard's visitors, and their logins.
        if runtime::dashboard_host(&laravel::config().app.url).as_ref() == Some(&hostname) {
            return Err(laravel::Error::msg(format!(
                "{hostname} is Supernova's own address, so a site can't use it."
            )));
        }
        let zone = match site.zone_id {
            Some(id) => Zone::find(id).await?.ok_or_else(missing)?,
            None => return Err(missing()),
        };
        let account = CloudAccount::find_or_fail(zone.account_id).await?;

        Ok(Self {
            account,
            zone,
            hostname,
        })
    }

    /// The site's Worker at its domain.
    fn worker<'a>(&'a self, site: &Site, script: &'a str) -> Host<'a> {
        Host {
            site_id: site.id,
            kind: Kind::Worker,
            target: script,
            hostname: &self.hostname,
            pull_request: None,
            account_id: self.account.id,
            zone_id: &self.zone.external_id,
        }
    }

    /// Where a static site is uploaded to, or `None` when this server serves
    /// its files.
    pub fn host(&self) -> Option<StaticHost> {
        self.account.static_host()
    }
}

#[laravel::workflow::workflow(name = "deployments.deploy_site", queue = "builds")]
impl DeploySite {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        let version = run
            .step("build", Box::pin(self.build()))
            .tries(2)
            // On this server, up to 20 minutes of waiting for another build,
            // then 15 of building, plus the transfers.
            .timeout(45.minutes())
            .await?;
        run.step("go live", Box::pin(self.go_live(version))).await?;

        Ok(())
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        let Some(mut deployment) = Deployment::find(self.deployment_id).await? else {
            return Ok(());
        };
        if deployment.cancelled_at.is_some() {
            return cancel(deployment).await;
        }
        let error = deployment.error.clone().unwrap_or_else(|| reason(error));
        update!(deployment {
            status: DeploymentStatus::Failed,
            error: Some(error.clone()),
            finished_at: Some(Timestamp::now()),
        })
        .await?;
        deploy_status::report(deployment.id, deploy_status::State::Failure, &error).await;
        crate::alerts::deploy_failed(&deployment, &error).await;

        Ok(())
    }
}

impl DeploySite {
    /// Queues a deployment. Previews wait behind every production deploy.
    pub async fn queue(deployment: &Deployment) -> laravel::Result<()> {
        let queue = match deployment.pull_request {
            Some(_) => "previews",
            None => "builds",
        };
        DeploySite {
            deployment_id: deployment.id,
        }
        .start()
        .on_queue(queue)
        .await?;
        Ok(())
    }

    /// Builds the commit and uploads it. Returns the Workers version ID, or
    /// for a Next.js site, the tag of the image the droplet loaded.
    async fn build(&self) -> laravel::Result<String> {
        let mut deployment = Deployment::find_or_fail(self.deployment_id).await?;
        if deployment.cancelled_at.is_some() {
            return Err(workflow::fatal(laravel::Error::msg(CLOSED)));
        }
        let site = Site::find_or_fail(deployment.site_id).await?;
        if let Some(why) = nothing_changed(&site, &deployment).await {
            crate::stopping::stop(deployment.id, &why).await?;
            return Err(workflow::fatal(laravel::Error::msg(why)));
        }
        crate::deploy_steps::reset(deployment.id).await?;
        let mut log = BuildLog::new(deployment.id);

        // Unless it was stopped just now: `stop` must have the last word.
        let begun = laravel::db::table("deployments")
            .filter(laravel::db::col("id").eq(deployment.id))
            .filter(laravel::db::col("cancelled_at").is_null())
            .update(laravel::db::values! {
                status: DeploymentStatus::Building,
                started_at: Timestamp::now(),
                error: None::<String>,
            })
            .await?;
        if begun == 0 {
            return Err(workflow::fatal(laravel::Error::msg(CLOSED)));
        }
        deployment = Deployment::find_or_fail(deployment.id).await?;
        deploy_status::report(deployment.id, deploy_status::State::InProgress, "Building").await;

        let work = laravel::config().section::<BuildConfig>().clone();
        // A fresh folder per attempt, so a retry never sees a half-built one.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let dir = work.work_dir.join(format!("{}-{nanos}", deployment.id));
        let result = self
            .build_in(&mut deployment, &site, &work, &dir, &mut log)
            .await;
        let _ = std::fs::remove_dir_all(&dir);

        match result {
            Ok(version) => Ok(version),
            // Its page already says who or what stopped it.
            Err(_) if crate::stopping::stopped(deployment.id).await? => {
                log.flush().await?;
                Err(workflow::fatal(laravel::Error::msg(CLOSED)))
            }
            Err(Failure::Fatal(message)) => {
                log.line(format!("\n{message}")).await?;
                update!(deployment {
                    error: Some(message.clone())
                })
                .await?;
                Err(workflow::fatal(laravel::Error::msg(message)))
            }
            Err(Failure::Retry(error)) => {
                log.line(format!("\n{}", reason(&error))).await?;
                Err(error)
            }
        }
    }

    async fn build_in(
        &self,
        deployment: &mut Deployment,
        site: &Site,
        work: &BuildConfig,
        dir: &std::path::Path,
        log: &mut BuildLog,
    ) -> Result<String, Failure> {
        let nextjs = site.framework == Framework::Nextjs;
        let machine = crate::machines::current().await?;
        let bucket = crate::integrations::get::<crate::storage::Bucket>().await?;
        let builder = match (&machine, &bucket, &work.buildkit_host) {
            (Some(crate::machines::Choice::Local), ..) => Builder::Local,
            (Some(machine), Some(bucket), _) => Builder::Machine(machine, bucket),
            (_, _, Some(_)) if nextjs => {
                return Err(Failure::Fatal(
                    "Next.js sites need a build machine. An admin can pick one under Settings → Integrations."
                        .into(),
                ));
            }
            (_, _, Some(buildkit)) => Builder::BuildKit(buildkit),
            _ => {
                return Err(Failure::Fatal(
                    "Builds aren't set up yet. An admin can pick a build machine under Settings → Integrations. All but this server also need a build bucket."
                        .into(),
                ));
            }
        };
        let Some(repository) = site.repository.clone() else {
            return Err(Failure::Fatal("The site has no GitHub repository.".into()));
        };

        let target = Target::of(site).await.map_err(fatal)?;
        let host = target.host();
        if nextjs && target.account.tunnel_id.is_none() {
            return Err(Failure::Fatal(no_tunnel(&target.account)));
        }
        // A preview's address is one DNS label: at most 63 characters.
        let label = |number| match nextjs || host.is_none() {
            true => preview_label(site, number),
            false => format!("{}-{}", preview_alias(number), worker_name(site)),
        };
        if let Some(number) = deployment.pull_request
            && label(number).len() > 63
        {
            return Err(Failure::Fatal(
                "The site's slug is too long for a preview address. Shorten it to get previews."
                    .into(),
            ));
        }

        let installation = match deployment.github_installation_id {
            Some(id) => GithubInstallation::find(id).await?,
            None => None,
        }
        .ok_or_else(|| {
            Failure::Fatal("The GitHub App that sent this commit is no longer installed.".into())
        })?;
        if !installation.serves(site).await? {
            return Err(Failure::Fatal(
                "The GitHub App installation isn't linked to this team anymore, or it's suspended."
                    .into(),
            ));
        }
        let app = GithubApp::current()
            .await?
            .ok_or_else(|| Failure::Fatal("Supernova's GitHub App is missing.".into()))?;

        let short: String = deployment.commit_sha.chars().take(7).collect();
        log.step("source").await?;
        log.line(format!("Downloading {repository} at {short}"))
            .await?;
        let token = crate::github::installation_token(&app, installation.installation_id).await?;
        let tarball = crate::github::tarball(&token, &repository, &deployment.commit_sha).await?;

        let source = dir.join("source");
        build::unpack(&tarball, &source).await?;
        drop(tarball);

        let root = match site.root_directory.as_deref() {
            Some(root) if build::is_safe_path(root) => source.join(root),
            Some(root) => {
                return Err(Failure::Fatal(format!(
                    "The root directory \"{root}\" isn't a plain relative path."
                )));
            }
            None => source.clone(),
        };
        if !root.is_dir() {
            return Err(Failure::Fatal(
                "The site's root directory isn't in the repository.".into(),
            ));
        }
        let env = SiteEnvVar::pairs(site, deployment.pull_request.is_some()).await?;
        let settings = build::Settings {
            build_env: !env.is_empty(),
            cache: !matches!(builder, Builder::BuildKit(_)),
            ..build::Settings::of(site)
        };
        let recipe = build::recipe(&settings, &root).map_err(Failure::Fatal)?;
        // Only builds with install and build steps load (and then delete)
        // the variables; a plain static site is copied as it is.
        if recipe.dockerfile.contains(build::ENV_FILE) {
            build::write_env_file(&source, &env).map_err(retry)?;
            log.line(format!("With {} environment variables", env.len()))
                .await?;
        }
        log.line(format!("Building: {}", recipe.summary)).await?;
        if let Some(folder) = &recipe.copies {
            let hidden = build::remove_hidden(&source, folder).map_err(retry)?;
            if hidden > 0 {
                log.line(format!(
                    "Left out {hidden} hidden files and folders (names starting with a dot)"
                ))
                .await?;
            }
        }
        let cache = match recipe.cached {
            true => Some(crate::build_cache::of(deployment).await?),
            false => None,
        };
        if deployment.no_cache {
            log.line("Without the saved cache, as asked").await?;
        }

        let recipe_dir = dir.join("recipe");
        let output = dir.join("output");
        std::fs::create_dir_all(&recipe_dir).map_err(retry)?;
        std::fs::write(recipe_dir.join("Dockerfile"), &recipe.dockerfile).map_err(retry)?;

        if nextjs {
            let tag = runtime::image_name(site.id, deployment.id);
            let archive = dir.join("image.tar.gz");
            let scan = dir.join("scan.json");
            let output = build::Output::Image {
                tag: &tag,
                archive: &archive,
                scan: &scan,
            };
            let cache = cache.as_ref();
            match builder {
                Builder::Machine(machine, bucket) => {
                    build::run_remotely(machine, bucket, deployment.id, dir, output, cache, log)
                        .await?
                }
                Builder::Local => build::run_here(deployment.id, dir, output, cache, log).await?,
                Builder::BuildKit(_) => unreachable!("Next.js builds need a build machine"),
            }
            .map_err(Failure::Fatal)?;
            record_scan(deployment.id, &scan, log).await?;

            begin_publishing(deployment).await?;
            log.step("publish").await?;
            log.line("Loading the image on the server").await?;
            let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
            driver.load_image(&archive).await?;
            update!(deployment {
                image: Some(tag.clone())
            })
            .await?;

            return Ok(tag);
        }

        match builder {
            Builder::Machine(machine, bucket) => {
                build::run_remotely(
                    machine,
                    bucket,
                    deployment.id,
                    dir,
                    build::Output::Files(&output),
                    cache.as_ref(),
                    log,
                )
                .await?
                .map_err(Failure::Fatal)?;
            }
            Builder::Local => {
                let output = build::Output::Files(&output);
                build::run_here(deployment.id, dir, output, cache.as_ref(), log)
                    .await?
                    .map_err(Failure::Fatal)?;
            }
            Builder::BuildKit(buildkit) => {
                build::run_buildkit(buildkit, &source, &recipe_dir, &output, log)
                    .await
                    .map_err(|error| Failure::Fatal(reason(&error)))?;
            }
        }

        let output = match (site.framework, &site.output_directory) {
            (Framework::Astro, None) => crate::static_host::astro_pages(&output),
            _ => output,
        };

        begin_publishing(deployment).await?;
        log.step("publish").await?;
        if deployment.pull_request.is_none()
            && let Some((id, tag)) = crate::umami::tag_for(site).await?
        {
            // Visitors go uncounted, but the site is fine without it.
            log.line(match crate::umami::add_tag(&output, &id, &tag) {
                Ok(1) => "Added Umami's tag to 1 page".into(),
                Ok(added) => format!("Added Umami's tag to {added} pages"),
                Err(why) => format!("Warning: couldn't add Umami's tag: {why}"),
            })
            .await?;
        }
        let Some(host) = host else {
            log.line("Copying the files to the server").await?;
            let name = runtime::files::name(site.id, deployment.id, deployment.pull_request);
            for warning in keep_files(&output, dir, &name).await? {
                log.line(format!("Warning: {warning}")).await?;
            }
            update!(deployment {
                image: Some(name.clone())
            })
            .await?;
            return Ok(name);
        };
        log.line("Uploading to Cloudflare").await?;
        for warning in crate::static_host::warnings(&output) {
            log.line(format!("Warning: {warning}")).await?;
        }
        let uploaded = match deployment.pull_request {
            Some(number) => {
                let alias = preview_alias(number);
                let password = site.preview_password.as_deref().map(String::as_str);
                let preview = crate::static_host::Preview {
                    alias: &alias,
                    password,
                };
                host.upload_preview(&worker_name(site), &output, &short, &preview)
                    .await
            }
            None => {
                // The first upload already creates the Worker.
                let script = worker_name(site);
                hosting::record(&target.worker(site, &script)).await?;
                host.upload(&script, &output, &short).await
            }
        };
        let version = uploaded.map_err(|error| match &error {
            crate::static_host::Error::Cloud(cloud::Error::Refused {
                status: 404,
                message,
                ..
            }) => Failure::Fatal(message.clone()),
            _ => Failure::Retry(laravel::Error::msg(error.to_string())),
        })?;
        log.line(format!("Uploaded as version {version}")).await?;

        Ok(version)
    }

    /// Sends all traffic to `version` and serves the site's domain from it.
    async fn go_live(&self, version: String) -> laravel::Result<()> {
        let mut deployment = Deployment::find_or_fail(self.deployment_id).await?;
        let site = Site::find_or_fail(deployment.site_id).await?;
        // What the build made says how it's served, whatever the site's
        // settings say by now.
        if deployment.image.as_ref() == Some(&version) {
            return run_release(deployment.id, version).await;
        }
        let target = Target::of(&site).await?;
        let host = target.host().ok_or_else(|| {
            workflow::fatal(laravel::Error::msg(
                "The site's domain moved to this server while it was building. Redeploy it.",
            ))
        })?;
        let script = worker_name(&site);
        let mut log = BuildLog::new(deployment.id);

        // A preview only needs its address: production stays as it is.
        if let Some(number) = deployment.pull_request {
            if deployment.cancelled_at.is_some() {
                return cancel(deployment).await;
            }
            let url = host
                .preview_url(&script, &preview_alias(number))
                .await
                .map_err(|e| laravel::Error::msg(e.to_string()))?;
            log.line(format!("Preview at {url}")).await?;
            update!(deployment {
                status: DeploymentStatus::Ready,
                worker_version_id: Some(version),
                preview_url: Some(url),
                finished_at: Some(Timestamp::now()),
            })
            .await?;
            deploy_status::report(
                deployment.id,
                deploy_status::State::Success,
                "Preview ready",
            )
            .await;
            // The pull request may have closed while this one finished.
            let deployment = Deployment::find_or_fail(self.deployment_id).await?;
            if deployment.cancelled_at.is_some() {
                return cancel(deployment).await;
            }
            return Ok(());
        }

        let live = target.worker(&site, &script);
        log.step("live").await?;
        let overtaken = exclusive(&hosting::site_lock(site.id), async {
            if crate::stopping::overtaken(&deployment).await? {
                return Ok(true);
            }
            hosting::record(&live).await?;
            host.promote(&script, &version)
                .await
                .map_err(|e| laravel::Error::msg(e.to_string()))?;
            hosting::make_way(&live).await?;
            host.attach_domain(&script, &target.zone.external_id, &target.hostname)
                .await
                .map_err(|e| laravel::Error::msg(e.to_string()))?;
            hosting::retire_others(&live).await?;
            // Still under the lock, so a build finishing right after this
            // one sees that it's live, and `finished_at` puts releases in
            // the order they went live.
            update!(deployment {
                status: DeploymentStatus::Ready,
                worker_version_id: Some(version),
                finished_at: Some(Timestamp::now()),
            })
            .await?;
            Ok(false)
        })
        .await?;
        if overtaken {
            return overtake(deployment).await;
        }
        // Cloudflare made the domain's DNS record; that isn't drift.
        crate::dns_drift::refresh(&target.zone, &target.account, &[&target.hostname]).await;
        purge(&target, &mut log).await?;
        log.line(format!("Live at https://{}", target.hostname))
            .await?;
        deploy_status::report(deployment.id, deploy_status::State::Success, "Live").await;
        crate::alerts::deploy_worked(site.id).await;
        follow_domain(site.id).await;
        hosting::sweep_soon().await;

        Ok(())
    }
}

/// Lays the built site out as the release `name` and copies it to where Caddy
/// serves it. Returns warnings for the log.
async fn keep_files(
    output: &std::path::Path,
    dir: &std::path::Path,
    name: &str,
) -> Result<Vec<String>, Failure> {
    let stage = dir.join("stage");
    let warnings = runtime::files::stage(output, &stage, name)
        .map_err(|error| Failure::Fatal(error.to_string()))?;
    let archive = dir.join("files.tar");
    runtime::files::pack(&stage, &archive)
        .await
        .map_err(Failure::Retry)?;
    laravel::resolve::<dyn RuntimeDriver>()
        .await?
        .load_files(&archive)
        .await?;
    Ok(warnings)
}

/// Starts a release from `image` (or a static site's files) and sends the site's domain to it:
/// the account's tunnel connector, the container, Caddy's route, then the
/// tunnel's route and DNS. Rollbacks run this too, with an earlier image.
pub async fn run_release(deployment_id: i64, image: String) -> laravel::Result<()> {
    let site_id = Deployment::find_or_fail(deployment_id).await?.site_id;
    exclusive(
        &hosting::site_lock(site_id),
        Box::pin(release_container(deployment_id, image)),
    )
    .await?;
    follow_domain(site_id).await;
    hosting::sweep_soon().await;
    Ok(())
}

/// Points the hostnames that redirect to the site at its domain, if it
/// moved. The deploy is live by now, so a failure only goes on their list.
async fn follow_domain(site_id: i64) {
    if let Err(error) = crate::redirects::sync(site_id).await {
        tracing::warn!(site = site_id, %error, "couldn't update the site's redirects");
    }
}

fn no_tunnel(account: &CloudAccount) -> String {
    format!(
        "The Cloudflare account \"{}\" has no tunnel yet. An admin can set it up on the account's page.",
        account.name
    )
}

async fn release_container(deployment_id: i64, mut image: String) -> laravel::Result<()> {
    let mut deployment = Deployment::find_or_fail(deployment_id).await?;
    if deployment.cancelled_at.is_some() {
        return cancel(deployment).await;
    }
    if crate::stopping::overtaken(&deployment).await? {
        return overtake(deployment).await;
    }
    let site = Site::find_or_fail(deployment.site_id).await?;
    // A restart keeps whatever is live. Only here, under the site's lock, is
    // that certain: a build may have gone live since it was asked for.
    if deployment.trigger == "variables"
        && let Some(live) = live_release(&site, deployment.id).await?
        && let Some(live_image) = live.image.filter(|live| *live != image)
    {
        image = live_image.clone();
        update!(deployment {
            image: Some(live_image),
            branch: live.branch,
            commit_sha: live.commit_sha,
            commit_message: live.commit_message,
        })
        .await?;
    }
    let mut log = BuildLog::new(deployment.id);
    log.step("live").await?;
    // A missing or refused domain won't fix itself on a retry.
    let target = Target::of(&site).await.map_err(workflow::fatal)?;
    let account = &target.account;
    let Some(tunnel_id) = account.tunnel_id.clone() else {
        let message = no_tunnel(account);
        log.line(format!("\n{message}")).await?;
        update!(deployment {
            error: Some(message.clone())
        })
        .await?;
        return Err(workflow::fatal(laravel::Error::msg(message)));
    };
    let link = account.origin_link();

    update!(deployment {
        status: DeploymentStatus::Deploying
    })
    .await?;
    let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
    link.connect(&*driver, account.id, &tunnel_id).await?;

    let preview = match deployment.pull_request {
        Some(pull_request) => Some(runtime::PreviewSpec {
            pull_request,
            password_hash: match &site.preview_password {
                Some(password) => Some(laravel::hash::make(password.as_str()).await?.into()),
                None => None,
            },
        }),
        None => None,
    };
    let hostname = match deployment.pull_request {
        Some(number) => preview_hostname(&site, &target.zone, number),
        None => target.hostname.clone(),
    };
    if deployment.pull_request.is_some() && is_a_sites_domain(&hostname).await? {
        let message = format!(
            "{hostname} is a site's own domain, so this preview can't use it. Rename the site's slug to get previews."
        );
        log.line(format!("\n{message}")).await?;
        update!(deployment {
            error: Some(message.clone())
        })
        .await?;
        return Err(workflow::fatal(laravel::Error::msg(message)));
    }
    let place = Host {
        site_id: site.id,
        kind: Kind::Tunnel,
        target: &tunnel_id,
        hostname: &hostname,
        pull_request: deployment.pull_request,
        account_id: account.id,
        zone_id: &target.zone.external_id,
    };
    hosting::record(&place).await?;
    let release = ReleaseSpec {
        site_id: site.id,
        deployment_id: deployment.id,
        hostname: hostname.clone(),
        image: image.clone(),
        env: SiteEnvVar::pairs(&site, deployment.pull_request.is_some()).await?,
        // Previews always get the small plan.
        plan: if preview.is_some() {
            crate::models::Plan::Small.resources()
        } else {
            site.plan.resources()
        },
        // A fresh production build has to serve its home page to go live. A
        // rollback is someone's choice, and a broken preview is worth seeing.
        check_page: preview.is_none() && deployment.trigger != "rollback",
        databases: ProjectDatabase::for_site(&site)
            .await?
            .iter()
            .map(|database| database.id)
            .collect(),
        preview,
    };
    if runtime::files::dir(&image).is_none() {
        log.line(format!("Starting {}", release.container()))
            .await?;
    }
    // A site that doesn't come up won't on a retry either; the live release
    // keeps serving, since nothing has moved yet.
    if let Err(error) = driver.start(&release).await {
        let message = error.to_string();
        log.line(format!("\n{message}")).await?;
        update!(deployment {
            error: Some(message.clone())
        })
        .await?;
        return Err(workflow::fatal(laravel::Error::msg(message)));
    }
    // Caddy's route first, so the hostname never reaches Caddy without one.
    driver.promote(&release).await?;
    if deployment.pull_request.is_none() {
        hosting::make_way(&place).await?;
    }
    let routed = exclusive(&hosting::tunnel_lock(&tunnel_id), async {
        Ok(link
            .add_route(
                &tunnel_id,
                &target.zone.external_id,
                &hostname,
                TUNNEL_SERVICE,
            )
            .await)
    })
    .await?;
    if let Err(error) = routed {
        if release.preview.is_some() {
            // Nothing else served the preview's hostname, so there's nothing
            // to restore. The container stays: a retry replaces it, and needs
            // the image the build step already loaded.
        } else if let Some(previous) = live_release(&site, deployment.id).await? {
            // Put the release that was live back, so what serves the site
            // matches what the dashboard says is live.
            let image = previous.image.clone().unwrap_or_default();
            let previous = ReleaseSpec {
                deployment_id: previous.id,
                image,
                // It was live a moment ago; bring it back whatever it says.
                check_page: false,
                ..release.clone()
            };
            log.line("The route was refused; restoring the live release")
                .await?;
            driver.start(&previous).await?;
            driver.promote(&previous).await?;
            driver.stop_others(&previous).await?;
        }
        // A refusal (such as a DNS record in the way) won't pass on a retry.
        if error.is_final() {
            if let Some(number) = deployment.pull_request {
                driver.remove_preview(site.id, number).await?;
            }
            let message = error.to_string();
            log.line(format!("\n{message}")).await?;
            update!(deployment {
                error: Some(message.clone())
            })
            .await?;
            return Err(workflow::fatal(laravel::Error::msg(message)));
        }
        return Err(laravel::Error::msg(error.to_string()));
    }
    // Supernova made the hostname's CNAME to the tunnel; that isn't drift.
    crate::dns_drift::refresh(&target.zone, account, &[&hostname]).await;

    if let Some(number) = deployment.pull_request {
        let url = format!("https://{hostname}");
        log.line(format!("Preview at {url}")).await?;
        update!(deployment {
            status: DeploymentStatus::Ready,
            image: Some(image),
            preview_url: Some(url),
            finished_at: Some(Timestamp::now()),
        })
        .await?;
        deploy_status::report(
            deployment.id,
            deploy_status::State::Success,
            "Preview ready",
        )
        .await;
        // The pull request may have closed while this one started.
        let deployment = Deployment::find_or_fail(deployment_id).await?;
        if deployment.cancelled_at.is_some() {
            take_preview_down(&site, number).await?;
            return cancel(deployment).await;
        }
        return Ok(());
    }

    hosting::retire_others(&place).await?;
    purge(&target, &mut log).await?;
    log.line(format!("Live at https://{}", target.hostname))
        .await?;

    update!(deployment {
        status: DeploymentStatus::Ready,
        image: Some(image),
        finished_at: Some(Timestamp::now()),
    })
    .await?;
    deploy_status::report(deployment.id, deploy_status::State::Success, "Live").await;
    crate::alerts::deploy_worked(site.id).await;

    // Visitors get the new release by now, so nobody waits for this. The next
    // deploy stops whatever is left.
    if let Err(error) = driver.stop_others(&release).await {
        tracing::warn!(site = site.id, %error, "couldn't stop the site's earlier releases");
    }

    Ok(())
}

/// Moves a built deployment on to publishing, unless it was stopped while
/// the build finished. From here on it can't be stopped.
async fn begin_publishing(deployment: &mut Deployment) -> Result<(), Failure> {
    let moved = laravel::db::table("deployments")
        .filter(laravel::db::col("id").eq(deployment.id))
        .filter(laravel::db::col("cancelled_at").is_null())
        .update(laravel::db::values! { status: DeploymentStatus::Deploying })
        .await?;
    if moved == 0 {
        return Err(Failure::Fatal("The build was stopped.".into()));
    }
    deployment.status = DeploymentStatus::Deploying;
    Ok(())
}

/// Leaves a build that finished after a newer commit went live.
async fn overtake(mut deployment: Deployment) -> laravel::Result<()> {
    update!(deployment {
        cancelled_at: Some(Timestamp::now()),
        error: Some("A newer commit was already live, so this one didn't replace it.".to_string()),
    })
    .await?;
    cancel(deployment).await
}

/// Why a push doesn't need this site deployed: it changed nothing the site
/// watches since the release that's live. `None` when it does, or when
/// there's any doubt.
async fn nothing_changed(site: &Site, deployment: &Deployment) -> Option<String> {
    use crate::stopping::SKIPPED;

    let patterns = crate::watch_paths::patterns(site.watch_paths.as_deref()?);
    // Someone asked for a redeploy, so it runs.
    if patterns.is_empty() || !matches!(deployment.trigger.as_str(), "push" | "preview") {
        return None;
    }
    match changed_since_last(site, deployment).await {
        Ok(Some((base, files))) if !crate::watch_paths::any_match(&patterns, &files) => {
            Some(match base {
                Some(commit) => {
                    let short: String = commit.chars().take(7).collect();
                    format!("{SKIPPED}nothing this site watches changed since {short}.")
                }
                None => format!("{SKIPPED}the pull request changes nothing this site watches."),
            })
        }
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(site = site.id, %error, "couldn't compare commits, so building");
            None
        }
    }
}

/// The files changed since the site's last release (or the pull request's
/// last preview), with that commit. A pull request's first preview has none.
async fn changed_since_last(
    site: &Site,
    deployment: &Deployment,
) -> laravel::Result<Option<(Option<String>, Vec<String>)>> {
    let last = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::id.lt(deployment.id))
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        .filter(match deployment.pull_request {
            Some(number) => Deployment::pull_request.eq(number),
            None => Deployment::pull_request.is_null(),
        })
        .order_by(Deployment::finished_at.desc())
        .order_by(Deployment::id.desc())
        .first()
        .await?;
    let last = last.map(|last| last.commit_sha);
    let (Some(repository), Some(id)) = (&site.repository, deployment.github_installation_id) else {
        return Ok(None);
    };
    let (Some(installation), Some(app)) = (
        GithubInstallation::find(id).await?,
        GithubApp::current().await?,
    ) else {
        return Ok(None);
    };
    if !installation.serves(site).await? {
        return Ok(None);
    }
    let token = crate::github::installation_token(&app, installation.installation_id).await?;
    let files = match (&last, deployment.pull_request) {
        (Some(commit), _) => {
            crate::github::changed_files(&token, repository, commit, &deployment.commit_sha).await?
        }
        // Not a comparison with a branch: the pull request may go into
        // another one than production's, or be behind it.
        (None, Some(number)) => {
            crate::github::pull_request_files(&token, repository, number).await?
        }
        (None, None) => None,
    };
    Ok(files.map(|files| (last, files)))
}

/// Clears Cloudflare's cache for the site's hostname, so visitors get the
/// new release at once. A failure (such as a token without Cache Purge) is
/// logged and doesn't stop the deploy.
pub async fn purge(target: &Target, log: &mut BuildLog) -> laravel::Result<()> {
    let edge = target.account.edge();
    if !edge.caches() {
        return Ok(());
    }
    match edge
        .purge(&target.zone.external_id, &target.hostname)
        .await
    {
        Ok(()) => log.line("Cleared Cloudflare's cache").await,
        Err(error) => {
            log.line(format!(
                "Couldn't clear Cloudflare's cache ({error}). Add Cache Purge: Purge to the account's API token."
            ))
            .await
        }
    }
}

/// The Next.js release that's live now, other than `deployment_id`.
async fn live_release(site: &Site, deployment_id: i64) -> laravel::Result<Option<Deployment>> {
    Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::id.ne(deployment_id))
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        // Previews never count as a site's release.
        .filter(Deployment::pull_request.is_null())
        .filter(Deployment::image.is_not_null())
        .filter(Deployment::finished_at.is_not_null())
        .order_by(Deployment::finished_at.desc())
        .order_by(Deployment::id.desc())
        .first()
        .await
}

/// Where a build runs.
enum Builder<'a> {
    Machine(&'a crate::machines::Choice, &'a crate::storage::Bucket),
    /// In a container on this server.
    Local,
    BuildKit(&'a str),
}

/// How a build stopped: for good (a broken build, a missing setting) or for
/// now (a network failure worth another try).
enum Failure {
    Fatal(String),
    Retry(laravel::Error),
}

impl From<laravel::Error> for Failure {
    fn from(error: laravel::Error) -> Self {
        Failure::Retry(error)
    }
}

/// Takes a preview on this server down: its container or files, its Caddy route, then its
/// tunnel route and DNS record.
pub async fn remove_preview(site: &Site, pull_request: i32) -> laravel::Result<()> {
    exclusive(
        &hosting::site_lock(site.id),
        take_preview_down(site, pull_request),
    )
    .await
}

/// `remove_preview`, with the site's lock already held.
async fn take_preview_down(site: &Site, pull_request: i32) -> laravel::Result<()> {
    let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
    driver.remove_preview(site.id, pull_request).await?;
    let target = Target::of(site).await?;
    let hostname = preview_hostname(site, &target.zone, pull_request);
    // A site that serves the same hostname keeps its route.
    if is_a_sites_domain(&hostname).await? {
        return hosting::forget_preview(site.id, pull_request).await;
    }
    if let Some(tunnel_id) = &target.account.tunnel_id {
        let link = target.account.origin_link();
        exclusive(&hosting::tunnel_lock(tunnel_id), async {
            link.remove_route(tunnel_id, &target.zone.external_id, &hostname)
                .await
                .map_err(|e| laravel::Error::msg(e.to_string()))
        })
        .await?;
        crate::dns_drift::refresh(&target.zone, &target.account, &[&hostname]).await;
    }
    hosting::forget_preview(site.id, pull_request).await
}

/// Whether a site serves `hostname` as its production domain, which a
/// preview must never take over or remove.
async fn is_a_sites_domain(hostname: &str) -> laravel::Result<bool> {
    Ok(Site::query()
        .filter(Site::domain.eq(hostname.to_ascii_lowercase()))
        .count()
        .await?
        > 0)
}

const CLOSED: &str = "The pull request closed, so the preview stopped.";

/// Leaves a deployment that was stopped, or whose pull request closed, as
/// cancelled, and retires it on GitHub if it got that far.
async fn cancel(mut deployment: Deployment) -> laravel::Result<()> {
    let why = deployment.error.clone().unwrap_or_else(|| CLOSED.into());
    BuildLog::new(deployment.id)
        .line(format!("\n{why}"))
        .await?;
    update!(deployment {
        status: DeploymentStatus::Cancelled,
        finished_at: Some(Timestamp::now()),
    })
    .await?;
    deploy_status::report(deployment.id, deploy_status::State::Inactive, &why).await;

    Ok(())
}

fn fatal(error: laravel::Error) -> Failure {
    Failure::Fatal(reason(&error))
}

fn retry(error: std::io::Error) -> Failure {
    Failure::Retry(error.into())
}

/// An error's message without the workflow's "step failed" wrapping.
pub(crate) fn reason(error: &laravel::Error) -> String {
    match error.downcast_ref::<workflow::StepFailed>() {
        Some(failed) => failed.error().to_string(),
        None => error.to_string(),
    }
}

/// Keeps the image's security scan, when the build machine made one, and
/// notes it in the log. Report only, so a bad report doesn't stop the
/// deploy either.
async fn record_scan(
    deployment_id: i64,
    scan: &std::path::Path,
    log: &mut BuildLog,
) -> laravel::Result<()> {
    let Ok(report) = std::fs::read(scan) else {
        return Ok(());
    };
    let _ = std::fs::remove_file(scan);
    match crate::image_scans::summarize(&report) {
        Ok(summary) => {
            crate::image_scans::record(deployment_id, &summary).await?;
            log.line(summary.line()).await?;
        }
        Err(error) => tracing::warn!(deployment_id, %error, "unreadable image scan"),
    }
    Ok(())
}
