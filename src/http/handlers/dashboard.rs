use laravel::prelude::*;

use crate::http::handlers::{setup, teams};
use crate::models::{Membership, Team, User};

/// The team the user last used, or else their first one.
pub async fn team(user: &User) -> laravel::Result<Option<Team>> {
    if let Some(team_id) = user.current_team_id
        && Membership::role_of(user.id, team_id).await?.is_some()
        && let Some(team) = Team::find(team_id).await?
    {
        return Ok(Some(team));
    }

    let first = Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .order_by(Membership::created_at.asc())
        .value(Membership::team_id)
        .await?;
    match first {
        Some(team_id) => Team::find(team_id).await,
        None => Ok(None),
    }
}

/// Sends the user to their team, or to the form to create one. A new
/// server's admin goes to its setup first, which needs a team too.
#[laravel::auth::page(home)]
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    let Some(team) = team(&user).await? else {
        return Ok(redirect!(teams::create));
    };
    if user.is_admin && crate::setup::pending().await?.is_some() {
        return Ok(redirect!(setup::show));
    }
    Ok(redirect!(teams::projects::index, &team))
}
