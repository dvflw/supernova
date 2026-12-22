use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, BelongsToMany, Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{Project, Site, Team};

/// The GitHub App Supernova created for itself through the manifest flow.
/// There is at most one.
#[model]
pub struct GithubApp {
    pub id: i64,
    pub app_id: i64,
    pub slug: String,
    pub name: String,
    pub owner: String,
    pub html_url: String,
    pub client_id: String,
    #[serde(skip)]
    pub client_secret: Encrypted<String>,
    #[serde(skip)]
    pub private_key: Encrypted<String>,
    #[serde(skip)]
    pub webhook_secret: Encrypted<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl GithubApp {
    pub async fn current() -> laravel::Result<Option<GithubApp>> {
        GithubApp::query()
            .order_by(GithubApp::id.asc())
            .first()
            .await
    }
}

#[factory(GithubApp)]
pub struct GithubAppFactory;

impl GithubAppFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<GithubApp> {
        create!(GithubApp {
            app_id: fake.number(1000..999_999_i64),
            slug: "supernova-test",
            name: "Supernova (test)",
            owner: "dvflw",
            html_url: "https://github.com/apps/supernova-test",
            client_id: "Iv1.test",
            client_secret: "client-secret",
            private_key: "",
            webhook_secret: "webhook-secret",
        })
    }
}

/// Where the app is installed: a GitHub user or organization. Teams link to
/// installations many-to-many, like Cloudflare accounts.
#[model]
pub struct GithubInstallation {
    pub id: i64,
    pub installation_id: i64,
    pub account_login: String,
    pub account_type: String,
    pub suspended_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to_many]
    pub teams: BelongsToMany<Team>,
}

impl GithubInstallation {
    /// Whether this installation may still supply source for `site`: it isn't
    /// suspended and is still linked to the team that owns the site. Checked
    /// at build time too, because an admin can unlink it after a deployment
    /// was queued.
    pub async fn serves(&self, site: &Site) -> laravel::Result<bool> {
        if self.suspended_at.is_some() {
            return Ok(false);
        }
        let Some(project) = Project::find(site.project_id).await? else {
            return Ok(false);
        };
        self.teams()
            .query()
            .filter(Team::id.eq(project.team_id))
            .exists()
            .await
    }
}

#[factory(GithubInstallation)]
pub struct GithubInstallationFactory;

impl GithubInstallationFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<GithubInstallation> {
        create!(GithubInstallation {
            installation_id: fake.number(1000..999_999_i64),
            account_login: "dvflw",
            account_type: "Organization",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentStatus {
    Queued,
    Building,
    Deploying,
    Ready,
    Failed,
    Cancelled,
}

/// One attempt to put a commit live.
#[model]
pub struct Deployment {
    pub id: i64,
    pub site_id: i64,
    pub status: DeploymentStatus,
    /// push, redeploy or rollback.
    pub trigger: String,
    pub branch: String,
    pub commit_sha: String,
    pub commit_message: Option<String>,
    pub author: Option<String>,
    pub github_installation_id: Option<i64>,
    /// Build output. Left out of JSON so lists stay small; pages that show
    /// it pass it on its own.
    #[serde(skip)]
    pub log: Option<String>,
    /// How many characters the log has had in all; `log` keeps its end.
    #[default]
    #[serde(skip)]
    pub log_length: i64,
    /// Built without the site's saved cache.
    #[default]
    pub no_cache: bool,
    pub error: Option<String>,
    pub worker_version_id: Option<String>,
    /// The Docker image a Next.js deployment built.
    pub image: Option<String>,
    /// The matching deployment on GitHub, which gets its status updates.
    pub github_deployment_id: Option<i64>,
    /// The pull request a preview deployment builds; production deployments
    /// have none.
    pub pull_request: Option<i32>,
    /// Where a preview is served.
    pub preview_url: Option<String>,
    /// Set when a deployment is stopped (`crate::stopping`), and on every
    /// deployment of a pull request when it closes: a build still running
    /// stops and nothing more is reported to GitHub, and a
    /// finished preview counts as taken down (its status stays).
    pub cancelled_at: Option<Timestamp>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub site: BelongsTo<Site>,
}
