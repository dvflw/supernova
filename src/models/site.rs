use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::Project;

/// How a site is built and served. Static and Astro sites go to Workers static
/// assets; Next.js sites run in a container on the droplet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Framework {
    Nextjs,
    Astro,
    Static,
}

#[model(route_key = "slug")]
pub struct Site {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub slug: String,
    pub framework: Framework,
    pub repository: Option<String>,
    #[default]
    pub production_branch: String,
    pub domain: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub project: BelongsTo<Project>,
}

impl Site {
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
