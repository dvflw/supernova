use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{ProjectDatabase, Site, Team};

#[model(route_key = "slug")]
pub struct Project {
    pub id: i64,
    pub team_id: i64,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub team: BelongsTo<Team>,
    #[has_many]
    pub sites: HasMany<Site>,
    #[has_many]
    pub databases: HasMany<ProjectDatabase>,
}

impl Project {
    /// A slug from the project's name that no other project in the team uses.
    pub async fn unique_slug(team_id: i64, name: &str) -> laravel::Result<String> {
        let mut base = crate::support::slugify(name, "project");
        if base == "create" {
            base.push_str("-project");
        }
        let mut slug = base.clone();
        let mut n = 2;

        while Project::query()
            .filter(Project::team_id.eq(team_id) & Project::slug.eq(&slug))
            .exists()
            .await?
        {
            slug = format!("{base}-{n}");
            n += 1;
        }

        Ok(slug)
    }
}

#[factory(Project)]
pub struct ProjectFactory;

impl ProjectFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Project> {
        create!(Project {
            team: Team::factory(),
            name: fake.words(2),
            slug: fake.unique().slug(),
        })
    }
}
