//! A site's first deployment, started as soon as the site has everything it
//! needs instead of waiting for someone to push. Previews of a static site
//! need one production deploy first, too.

use std::time::Duration;

use laravel::model::create;

use crate::models::{
    CloudAccount, Deployment, DeploymentStatus, GithubApp, GithubInstallation, Project, Site, Team,
    Zone,
};
use crate::workflows::DeploySite;

/// The deployment's `trigger`.
pub const TRIGGER: &str = "first";

/// Looking things up at GitHub and Cloudflare holds up saving a site for at
/// most this long. After that, the next push deploys it.
const PATIENCE: Duration = Duration::from_secs(8);

/// What came of it.
#[derive(Debug)]
pub enum Outcome {
    Started(Box<Deployment>),
    /// Something else serves the domain (it has DNS records). Taking it over
    /// has to be someone's choice, so the site waits for a push.
    DomainInUse(String),
    /// The site was deployed before, or something it needs is missing.
    NotNow,
}

impl Outcome {
    /// A sentence for the person who saved the site.
    pub fn note(&self) -> Option<String> {
        match self {
            Outcome::Started(_) => Some("Its first deployment has started.".into()),
            Outcome::DomainInUse(domain) => Some(format!(
                "{domain} already has DNS records, so the first deployment waits for a push."
            )),
            Outcome::NotNow => None,
        }
    }

    pub fn deployment_id(&self) -> Option<i64> {
        match self {
            Outcome::Started(deployment) => Some(deployment.id),
            _ => None,
        }
    }
}

/// Deploys the newest commit of the site's production branch if production
/// was never deployed. Never fails: the site is saved either way, and a push
/// deploys it too.
pub async fn start(site_id: i64) -> Outcome {
    match try_start(site_id).await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(site = site_id, %error, "couldn't start the first deployment");
            Outcome::NotNow
        }
    }
}

async fn try_start(site_id: i64) -> laravel::Result<Outcome> {
    // Read again: matching zones changes the row, not the caller's copy.
    let site = Site::find_or_fail(site_id).await?;
    let (Some(repository), Some(domain), Some(zone_id)) =
        (&site.repository, &site.domain, site.zone_id)
    else {
        return Ok(Outcome::NotNow);
    };
    if deployed_before(site.id).await? {
        return Ok(Outcome::NotNow);
    }
    let (Some(app), Some(installation)) = (
        GithubApp::current().await?,
        installation(&site, repository).await?,
    ) else {
        return Ok(Outcome::NotNow);
    };
    let zone = Zone::find_or_fail(zone_id).await?;
    let account = CloudAccount::find_or_fail(zone.account_id).await?;
    let dns = account.dns();
    // Only the lookups can run out of time. Stopping between saving the
    // deployment and queueing it would leave one that never runs.
    let lookups = async {
        let token = crate::github::installation_token(&app, installation.installation_id).await?;
        Ok::<_, laravel::Error>(futures_util::join!(
            crate::github::branch_head(&token, repository, &site.production_branch),
            async {
                // Pointing a domain kept elsewhere here is its owner's go-ahead.
                match dns.is_managed() {
                    true => dns.records_named(&zone.external_id, domain).await,
                    false => Ok(Vec::new()),
                }
            },
        ))
    };
    let (head, records) = tokio::time::timeout(PATIENCE, lookups)
        .await
        .map_err(|_| laravel::Error::msg("GitHub or Cloudflare took too long"))??;
    // No such repository or branch, or the app may not read it.
    let Some(head) = head? else {
        return Ok(Outcome::NotNow);
    };
    let records = records.map_err(|error| laravel::Error::msg(error.to_string()))?;
    if records
        .iter()
        .any(|record| matches!(record.kind.as_str(), "A" | "AAAA" | "CNAME"))
    {
        return Ok(Outcome::DomainInUse(domain.clone()));
    }

    // One at a time, so saving twice doesn't deploy twice. Someone may also
    // have pushed meanwhile.
    let lock = format!("first-deploy:{}", site.id);
    let deployment = crate::support::exclusive(&lock, async {
        if deployed_before(site.id).await? {
            return Ok(None);
        }
        let deployment = create!(Deployment {
            site_id: site.id,
            status: DeploymentStatus::Queued,
            trigger: TRIGGER,
            branch: site.production_branch.clone(),
            commit_sha: head.sha,
            commit_message: head.message,
            author: head.author,
            github_installation_id: installation.id,
        })
        .await?;
        DeploySite::queue(&deployment).await?;
        Ok(Some(deployment))
    })
    .await?;
    Ok(match deployment {
        Some(deployment) => Outcome::Started(Box::new(deployment)),
        None => Outcome::NotNow,
    })
}

/// Whether production was ever deployed, or tried to: a failed one can be
/// redeployed from its page.
async fn deployed_before(site_id: i64) -> laravel::Result<bool> {
    Deployment::query()
        .filter(Deployment::site_id.eq(site_id))
        .filter(Deployment::pull_request.is_null())
        .exists()
        .await
}

/// The team's GitHub App installation on the account that owns `repository`.
async fn installation(
    site: &Site,
    repository: &str,
) -> laravel::Result<Option<GithubInstallation>> {
    let owner = repository.split('/').next().unwrap_or_default();
    let project = Project::find_or_fail(site.project_id).await?;
    let team = Team::find_or_fail(project.team_id).await?;
    for installation in GithubInstallation::query()
        .filter(GithubInstallation::suspended_at.is_null())
        .get()
        .await?
    {
        if installation.account_login.eq_ignore_ascii_case(owner)
            && installation
                .teams()
                .query()
                .filter(Team::id.eq(team.id))
                .exists()
                .await?
        {
            return Ok(Some(installation));
        }
    }
    Ok(None)
}
