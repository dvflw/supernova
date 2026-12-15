#![allow(dead_code)]

use app::models::{Membership, Role, Team, User};
use laravel::model::create;

/// A team with one member in `role`.
pub async fn member(role: Role) -> laravel::Result<(Team, User)> {
    let team = Team::factory().create().await?;
    let user = User::factory().create().await?;
    join(&team, &user, role).await?;
    Ok((team, user))
}

pub async fn join(team: &Team, user: &User, role: Role) -> laravel::Result<Membership> {
    create!(Membership {
        team_id: team.id,
        user_id: user.id,
        role,
    })
    .await
}
