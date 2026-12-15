//! The page an invitation email links to. The link is a signed URL, so only
//! the person we emailed can open it, and deleting the invitation revokes it.

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;

use crate::http::handlers::teams;
use crate::http::handlers::teams::memberships::role_name;
use crate::models::{AuditLog, Invitation, Membership, Team, User};

pub async fn show(
    auth: Auth<User>,
    invitation: Invitation,
    request: Request,
) -> laravel::Result<Page> {
    let team = Team::find_or_fail(invitation.team_id).await?;
    let user = auth.user().await?;

    let state = if invitation.is_expired() {
        "expired"
    } else if let Some(user) = &user {
        if user.email == invitation.email {
            "accept"
        } else {
            "wrong_account"
        }
    } else if User::query()
        .filter(User::email.eq(&invitation.email))
        .exists()
        .await?
    {
        "login"
    } else {
        "register"
    };

    Ok(inertia::render(
        "invites/Show",
        props! {
            "teamName" => team.name,
            "email" => invitation.email,
            "role" => role_name(invitation.role),
            "state" => state,
            "acceptUrl" => request.full_url(),
        },
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct NewAccount {
    #[validate(required, max_length(255))]
    name: String,
    #[validate(required, password, confirmed)]
    password: Password,
}

pub async fn accept(
    auth: Auth<User>,
    invitation: Invitation,
    request: Request,
) -> laravel::Result<Redirect> {
    laravel::abort_if(invitation.is_expired(), 410)?;

    let user = match auth.user().await? {
        Some(user) => {
            laravel::abort_unless(user.email == invitation.email, 403)?;
            user
        }
        None => {
            // Someone with an account logs in first, then comes back here.
            if User::query()
                .filter(User::email.eq(&invitation.email))
                .exists()
                .await?
            {
                laravel::abort!(403, "Log in to accept this invitation.");
            }

            let form: NewAccount = request.validate().await?;

            let user = create!(User {
                name: &form.name,
                email: &invitation.email,
                password: &form.password,
                // The signed link proves they can read mail at this address.
                email_verified_at: laravel::now(),
            })
            .await?;

            auth.login(&user).await?;
            user
        }
    };

    let team = Team::find_or_fail(invitation.team_id).await?;

    laravel::db::transaction(async |_| {
        if Membership::role_of(user.id, team.id).await?.is_none() {
            create!(Membership {
                team_id: team.id,
                user_id: user.id,
                role: invitation.role,
            })
            .await?;
        }

        let mut user = user.clone();
        update!(user {
            current_team_id: team.id
        })
        .await?;

        AuditLog::record(
            &request,
            team.id,
            &user,
            "member.joined",
            format!("{} joined as {}", user.name, role_name(invitation.role)),
        )
        .await?;

        invitation.clone().delete().await?;

        Ok(())
    })
    .await?;

    inertia::flash("toast", format!("Welcome to {}.", team.name))?;

    Ok(redirect!(teams::projects::index, &team))
}
