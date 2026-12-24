use laravel::prelude::*;

use crate::http::handlers::{setup, teams};
use crate::models::{Membership, Team, User};

/// Sends a new server's admin to its setup, and anyone else to the team they last used, or to their first team, or to
/// the form to create one.
#[laravel::auth::page(home)]
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    if user.is_admin && crate::setup::pending().await?.is_some() {
        return Ok(redirect!(setup::show));
    }

    if let Some(team_id) = user.current_team_id
        && Membership::role_of(user.id, team_id).await?.is_some()
        && let Some(team) = Team::find(team_id).await?
    {
        return Ok(redirect!(teams::projects::index, &team));
    }

    let first = Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .order_by(Membership::created_at.asc())
        .value(Membership::team_id)
        .await?;

    match first {
        Some(team_id) => {
            let team = Team::find_or_fail(team_id).await?;
            Ok(redirect!(teams::projects::index, &team))
        }
        None => Ok(redirect!(teams::create)),
    }
}
