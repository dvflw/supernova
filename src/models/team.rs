use laravel::auth::{Access, policy};
use laravel::model::{BelongsToMany, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{
    CloudAccount, GithubInstallation, Invitation, Membership, Project, Role, User,
};

#[model(route_key = "slug")]
pub struct Team {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[has_many]
    pub memberships: HasMany<Membership>,
    #[has_many]
    pub invitations: HasMany<Invitation>,
    #[has_many]
    pub projects: HasMany<Project>,
    #[belongs_to_many(
        table = "cloudflare_account_team",
        related_join_key = "cloudflare_account_id"
    )]
    pub cloud_accounts: BelongsToMany<CloudAccount>,
    #[belongs_to_many]
    pub github_installations: BelongsToMany<GithubInstallation>,
}

impl Team {
    /// A URL-safe slug from the team's name that no other team uses yet.
    pub async fn unique_slug(name: &str) -> laravel::Result<String> {
        let mut base = crate::support::slugify(name, "team");
        // `/teams/create` is the new-team form, so no team may take that slug.
        if base == "create" {
            base.push_str("-team");
        }
        let mut slug = base.clone();
        let mut n = 2;

        while Team::query().filter(Team::slug.eq(&slug)).exists().await? {
            slug = format!("{base}-{n}");
            n += 1;
        }

        Ok(slug)
    }
}

#[factory(Team)]
pub struct TeamFactory;

impl TeamFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Team> {
        create!(Team {
            name: fake.company(),
            slug: fake.unique().slug(),
        })
    }
}

/// Every route under `/teams/{team}` checks one of these abilities. Projects
/// and sites are scoped to the team in the URL, so checking the team is
/// enough to protect them.
pub struct TeamPolicy;

#[policy]
impl TeamPolicy {
    /// Any member, including viewers, may see the team and its projects and sites.
    pub async fn view(user: &User, team: &Team) -> laravel::Result<Access> {
        Ok(match Membership::role_of(user.id, team.id).await? {
            Some(_) => Access::allow(),
            None => Access::deny_as_not_found(),
        })
    }

    /// Members, admins and owners may create and change projects and sites.
    pub async fn edit_content(user: &User, team: &Team) -> laravel::Result<Access> {
        Self::require(
            user,
            team,
            Role::edits_content,
            "Viewers can't change projects or sites.",
        )
        .await
    }

    /// Admins and owners may delete projects and sites, manage members and
    /// invitations, rename the team and read its audit log.
    pub async fn manage(user: &User, team: &Team) -> laravel::Result<Access> {
        Self::require(
            user,
            team,
            Role::manages_team,
            "Only team admins can do that.",
        )
        .await
    }

    /// Only owners may delete the team or change another owner's role.
    pub async fn own(user: &User, team: &Team) -> laravel::Result<Access> {
        Self::require(
            user,
            team,
            |role| role == Role::Owner,
            "Only team owners can do that.",
        )
        .await
    }
}

impl TeamPolicy {
    async fn require(
        user: &User,
        team: &Team,
        allowed: impl Fn(Role) -> bool,
        message: &'static str,
    ) -> laravel::Result<Access> {
        Ok(match Membership::role_of(user.id, team.id).await? {
            Some(role) if allowed(role) => Access::allow(),
            Some(_) => Access::deny(message),
            None => Access::deny_as_not_found(),
        })
    }
}
