//! The password a site's pull request previews ask for. Members who can
//! deploy may set or remove it; it's stored encrypted and applies to previews
//! built afterwards.

use laravel::inertia;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::ValidRequest;

use crate::models::{AuditLog, Project, Site, Team, TeamPolicy, User};

#[laravel::input]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct PreviewPasswordForm {
    /// Empty removes the password.
    #[validate(min_length(8).message("Use at least 8 characters."), max_length(72).message("Use at most 72 characters."))]
    pub password: Option<String>,
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut site: Site,
    input: ValidRequest<PreviewPasswordForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let password = form.password.filter(|password| !password.is_empty());
    let removing = password.is_none();
    if removing && site.preview_password.is_none() {
        return Ok(redirect!(super::sites::show, &team, &project, &site));
    }

    update!(site {
        preview_password: password,
    })
    .await?;

    // The password never goes in the audit log.
    let (action, summary, toast) = if removing {
        (
            "site.preview_password_removed",
            format!("Removed the preview password from {}", site.name),
            "Preview password removed. New previews are public.",
        )
    } else {
        (
            "site.preview_password_set",
            format!("Set the preview password for {}", site.name),
            "Preview password saved. New previews ask for it.",
        )
    };
    AuditLog::record(&request, team.id, &user, action, summary).await?;
    inertia::flash("toast", toast)?;

    Ok(redirect!(super::sites::show, &team, &project, &site))
}
