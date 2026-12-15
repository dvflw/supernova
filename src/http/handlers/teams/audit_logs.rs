use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::models::{AuditLog, Team, TeamPolicy, User};

pub async fn index(user: Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let entries = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .with(AuditLog::user)
        .order_by(AuditLog::id.desc())
        .paginate(50)
        .await?;

    Ok(inertia::render("teams/AuditLog", props! { team, entries }))
}
