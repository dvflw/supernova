//! Inviting people to a team by email, and revoking invitations.

use laravel::inertia;
use laravel::mail;
use laravel::model::create;
use laravel::prelude::*;
use laravel::url;
use laravel::validation::ValidRequest;
use laravel::validation::invalid;

use crate::http::handlers::invites;
use crate::http::handlers::teams::memberships::role_name;
use crate::mail::TeamInvitation;
use crate::models::{AuditLog, Invitation, Membership, Role, Team, TeamPolicy, User};

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct InviteForm {
    #[transform(lowercase)]
    #[validate(required, email, max_length(255))]
    email: String,
    role: Role,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    input: ValidRequest<InviteForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    if form.role == Role::Owner {
        user.authorize(TeamPolicy::own, &team).await?;
    }

    if let Some(existing) = User::first_where(User::email.eq(&form.email)).await?
        && Membership::role_of(existing.id, team.id).await?.is_some()
    {
        invalid!(email => "That person is already on this team.");
    }

    let invitation = laravel::db::transaction(async |_| {
        // A new invitation replaces any earlier one, which also revokes its link.
        Invitation::query()
            .filter(Invitation::team_id.eq(team.id) & Invitation::email.eq(&form.email))
            .delete()
            .await?;

        create!(Invitation {
            team_id: team.id,
            email: &form.email,
            role: form.role,
            invited_by_id: user.id,
            expires_at: laravel::now().plus(Invitation::VALID_FOR_DAYS.days()),
        })
        .await
    })
    .await?;

    let url = url::temporary_signed_route(
        invites::show,
        Invitation::VALID_FOR_DAYS.days(),
        &invitation,
    )?;

    mail::to(invitation.email.as_str())
        .queue(TeamInvitation {
            team_name: team.name.clone(),
            inviter_name: user.name.clone(),
            role: role_name(invitation.role).to_owned(),
            url,
            days: Invitation::VALID_FOR_DAYS,
        })
        .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "invitation.sent",
        format!(
            "Invited {} as {}",
            invitation.email,
            role_name(invitation.role)
        ),
    )
    .await?;

    inertia::flash("toast", format!("Invitation sent to {}.", invitation.email))?;

    Ok(Redirect::back())
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    invitation: Invitation,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let email = invitation.email.clone();
    invitation.delete().await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "invitation.revoked",
        format!("Revoked the invitation for {email}"),
    )
    .await?;

    inertia::flash("toast", "Invitation revoked.")?;

    Ok(Redirect::back())
}
