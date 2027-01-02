use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{Deployment, Project, Team, Zone};

/// How a site is built and served. Static and Astro sites go to Workers static
/// assets; Next.js sites run in a container on the droplet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Framework {
    Nextjs,
    Astro,
    Static,
}

/// How much of the droplet a Next.js site's production container may use.
/// Previews always run on the small plan, so they never crowd out
/// production.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    #[default]
    Small,
    Medium,
    Large,
}

impl Plan {
    pub const ALL: [Plan; 3] = [Plan::Small, Plan::Medium, Plan::Large];

    pub fn label(self) -> &'static str {
        match self {
            Plan::Small => "Small",
            Plan::Medium => "Medium",
            Plan::Large => "Large",
        }
    }

    /// The container limits. CPUs are capped at the droplet's cores when
    /// the container starts.
    pub fn resources(self) -> crate::runtime::ResourcePlan {
        let (memory_mb, cpus, pids) = match self {
            Plan::Small => (256, 0.5, 256),
            Plan::Medium => (512, 1.0, 512),
            Plan::Large => (1024, 2.0, 1024),
        };
        crate::runtime::ResourcePlan {
            memory_mb,
            cpus,
            pids,
        }
    }
}

#[model(route_key = "slug")]
pub struct Site {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub slug: String,
    pub framework: Framework,
    #[default]
    pub plan: Plan,
    /// It runs on another host, and Supernova only watches it: no builds,
    /// deploys or memory. `framework` then says nothing.
    #[default]
    pub hosted_elsewhere: bool,
    /// It was hosted elsewhere, and its old host may still serve it: it's
    /// watched as before until its first deploy.
    #[default]
    pub moving_here: bool,
    pub repository: Option<String>,
    #[default]
    pub production_branch: String,
    pub domain: Option<String>,
    /// The Cloudflare zone that serves `domain`, from one of the team's
    /// linked accounts. It decides which account the site deploys into.
    pub zone_id: Option<i64>,
    /// A subdirectory of the repository to build, for monorepos.
    pub root_directory: Option<String>,
    /// Replaces the detected `<package manager> run build`.
    pub build_command: Option<String>,
    /// Where the build writes the site, such as `dist`.
    pub output_directory: Option<String>,
    /// Folders and patterns, one per line. A push that changes none of them
    /// doesn't deploy the site (`crate::watch_paths`).
    pub watch_paths: Option<String>,
    /// The page the uptime check asks for; the home page without one.
    pub uptime_path: Option<String>,
    /// What that page has to contain to count as up.
    pub uptime_text: Option<String>,
    /// Requests in 15 minutes that open a traffic alert, instead of a
    /// multiple of the usual.
    pub alert_requests: Option<i32>,
    /// The percentage of requests failing with a 5xx error that opens one.
    pub alert_error_percent: Option<i32>,
    /// Asked of visitors to the site's pull request previews. Stored
    /// encrypted, and never sent to the browser with the site.
    #[serde(skip)]
    pub preview_password: Option<Encrypted<String>>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub project: BelongsTo<Project>,
    #[belongs_to]
    pub zone: BelongsTo<Option<Zone>>,
    #[has_many]
    pub deployments: HasMany<Deployment>,
}

impl Site {
    /// Whether another host answers for the domain. It can be any domain
    /// someone typed, so checks then only connect to public addresses.
    pub fn answered_elsewhere(&self) -> bool {
        self.hosted_elsewhere || self.moving_here
    }

    /// Points every site in the team at the zone that serves its domain, or
    /// at none. Run it after a site's domain or the team's zones change.
    pub async fn match_zones(team: &Team) -> laravel::Result<()> {
        let zones = Zone::for_team(team).await?;
        let projects: Vec<i64> = team.projects().get().await?.iter().map(|p| p.id).collect();
        let sites = Site::query()
            .filter(Site::project_id.is_in(&projects))
            .get()
            .await?;

        for mut site in sites {
            let zone_id = site
                .domain
                .as_deref()
                .and_then(|domain| Zone::best_match(&zones, domain))
                .map(|zone| zone.id);

            if site.zone_id != zone_id {
                update!(site { zone_id }).await?;
            }
        }

        Ok(())
    }

    /// A slug from the site's name that no other site uses. Site slugs are
    /// global because they name Workers, containers and preview hostnames.
    pub async fn unique_slug(name: &str) -> laravel::Result<String> {
        let mut base = crate::support::slugify(name, "site");
        if base == "create" {
            base.push_str("-site");
        }
        let mut slug = base.clone();
        let mut n = 2;

        while Site::query().filter(Site::slug.eq(&slug)).exists().await? {
            slug = format!("{base}-{n}");
            n += 1;
        }

        Ok(slug)
    }
}

#[factory(Site)]
pub struct SiteFactory;

impl SiteFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Site> {
        create!(Site {
            project: Project::factory(),
            name: fake.words(2),
            slug: fake.unique().slug(),
            framework: Framework::Astro,
        })
    }
}
