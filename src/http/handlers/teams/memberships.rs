//! The members page: change roles, remove members, and leave a team.

use laravel::inertia::{self, Page, props};
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use laravel::validation::invalid;
use serde_json::json;

use crate::http::handlers::dashboard;
use crate::models::{AuditLog, Invitation, Membership, Role, Team, TeamPolicy, User};

pub async fn index(Authenticated(user): Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let members = Membership::query()
        .filter(Membership::team_id.eq(team.id))
        .with(Membership::user)
        .order_by(Membership::created_at.asc())
        .get()
        .await?;

    let manage = user.can(TeamPolicy::manage, &team).await?;

    let invitations = if manage {
        Invitation::query()
            .filter(Invitation::team_id.eq(team.id))
            .order_by(Invitation::created_at.desc())
            .get()
            .await?
    } else {
        Vec::new()
    };

    let can = json!({
        "manage": manage,
        "own": user.can(TeamPolicy::own, &team).await?,
    });

    Ok(inertia::render(
        "teams/Members",
        props! { team, members, invitations, can, "currentUserId" => user.id },
    ))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct UpdateRole {
    role: Role,
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    membership: Membership,
    input: ValidRequest<UpdateRole>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    if membership.role == form.role {
        return Ok(Redirect::back());
    }

    // Only owners may make someone an owner, or change an owner's role.
    if form.role == Role::Owner || membership.role == Role::Owner {
        user.authorize(TeamPolicy::own, &team).await?;
    }

    let member = User::find_or_fail(membership.user_id).await?;
    let role = form.role;

    laravel::db::transaction(async |_| {
        // Hold the team's row so two owners can't demote themselves at once.
        lock_team(team.id).await?;
        let mut membership = Membership::find_or_fail(membership.id).await?;

        if membership.role == Role::Owner && owner_count(team.id).await? == 1 {
            invalid!(role => "A team needs at least one owner. Make someone else an owner first.");
        }

        update!(membership { role }).await?;

        Ok(())
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "member.role_changed",
        format!("Changed {}'s role to {}", member.name, role_name(role)),
    )
    .await?;

    inertia::flash("toast", "Role updated.")?;

    Ok(Redirect::back())
}

/// Removes a member. Admins may remove anyone but an owner (only owners may
/// remove owners), and every member may remove themselves to leave the team.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    membership: Membership,
    request: Request,
) -> laravel::Result<Redirect> {
    let leaving = membership.user_id == user.id;

    if !leaving {
        user.authorize(TeamPolicy::manage, &team).await?;

        if membership.role == Role::Owner {
            user.authorize(TeamPolicy::own, &team).await?;
        }
    }

    let member = User::find_or_fail(membership.user_id).await?;

    laravel::db::transaction(async |_| {
        // Hold the team's row so two owners can't leave at once.
        lock_team(team.id).await?;
        let membership = Membership::find_or_fail(membership.id).await?;

        if membership.role == Role::Owner && owner_count(team.id).await? == 1 {
            laravel::abort!(
                422,
                "A team needs at least one owner. Make someone else an owner first."
            );
        }

        membership.delete().await?;

        Ok(())
    })
    .await?;

    if leaving {
        AuditLog::record(
            &request,
            team.id,
            &user,
            "member.left",
            format!("{} left the team", user.name),
        )
        .await?;
        inertia::flash("toast", format!("You left {}.", team.name))?;

        return Ok(redirect!(dashboard::index));
    }

    AuditLog::record(
        &request,
        team.id,
        &user,
        "member.removed",
        format!("Removed {} from the team", member.name),
    )
    .await?;
    inertia::flash("toast", format!("{} was removed.", member.name))?;

    Ok(Redirect::back())
}

/// Locks the team's row until the surrounding transaction ends, so owner
/// checks and the membership change they guard run one at a time per team.
async fn lock_team(team_id: i64) -> laravel::Result<()> {
    Team::query()
        .filter(Team::id.eq(team_id))
        .lock_for_update()
        .first()
        .await?;

    Ok(())
}

async fn owner_count(team_id: i64) -> laravel::Result<i64> {
    let count = Membership::query()
        .filter(Membership::team_id.eq(team_id) & Membership::role.eq(Role::Owner))
        .count()
        .await?;

    Ok(count as i64)
}

pub(crate) fn role_name(role: Role) -> &'static str {
    match role {
        Role::Owner => "owner",
        Role::Admin => "admin",
        Role::Member => "member",
        Role::Viewer => "viewer",
    }
}
