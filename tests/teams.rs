mod support;

use app::mail::TeamInvitation;
use app::models::{AuditLog, Invitation, Membership, Project, Role, Site, Team, User};
use laravel::mail;
use laravel::model::create;
use laravel::testing::prelude::*;

fn path_of(url: &str) -> String {
    let start = url.find("/invitations/").expect("invitation path");
    url[start..].to_owned()
}

#[laravel::test]
async fn members_see_their_projects_and_outsiders_get_a_404(
    app: Application,
) -> laravel::Result<()> {
    let (team, viewer) = support::member(Role::Viewer).await?;
    create!(Project::factory() { team_id: team.id, name: "Acme marketing", slug: "acme-marketing" }).await?;
    let outsider = User::factory().create().await?;

    app.get(format!("/teams/{}/projects", team.slug))
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_inertia()
        .component("projects/Index")
        .has_count("projects", 1)
        .equals("projects.0.name", "Acme marketing")
        .equals("can.create", false);

    app.get(format!("/teams/{}/projects", team.slug))
        .acting_as(&outsider)
        .await
        .assert_not_found();

    app.get(format!("/teams/{}/projects/acme-marketing", team.slug))
        .acting_as(&outsider)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn viewers_cannot_change_anything(app: Application) -> laravel::Result<()> {
    let (team, viewer) = support::member(Role::Viewer).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;

    app.post(format!("/teams/{}/projects", team.slug))
        .acting_as(&viewer)
        .form([("name", "Nope")])
        .await
        .assert_forbidden();

    app.put(format!("/teams/{}/projects/{}", team.slug, project.slug))
        .acting_as(&viewer)
        .form([("name", "Nope")])
        .await
        .assert_forbidden();

    app.delete(format!("/teams/{}/projects/{}", team.slug, project.slug))
        .acting_as(&viewer)
        .await
        .assert_forbidden();

    app.assert_model_exists(&project).await;

    Ok(())
}

#[laravel::test]
async fn members_create_projects_and_sites_and_the_audit_log_records_it(
    app: Application,
) -> laravel::Result<()> {
    let (team, member) = support::member(Role::Member).await?;

    app.post(format!("/teams/{}/projects", team.slug))
        .acting_as(&member)
        .form([("name", "Client A"), ("description", "Marketing sites")])
        .await
        .assert_redirect_to(format!("/teams/{}/projects/client-a", team.slug));

    let project = Project::first_where(Project::slug.eq("client-a"))
        .await?
        .expect("project");
    assert_eq!(project.team_id, team.id);

    app.post(format!("/teams/{}/projects/client-a/sites", team.slug))
        .acting_as(&member)
        .form([
            ("name", "Client A www"),
            ("framework", "nextjs"),
            ("repository", "acme/www"),
            ("production_branch", "main"),
            ("domain", "WWW.Example.com"),
        ])
        .await
        .assert_redirect_to(format!(
            "/teams/{}/projects/client-a/sites/client-a-www",
            team.slug
        ));

    let site = Site::first_where(Site::slug.eq("client-a-www"))
        .await?
        .expect("site");
    assert_eq!(site.project_id, project.id);
    assert_eq!(site.domain.as_deref(), Some("www.example.com"));

    let actions = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .order_by(AuditLog::id.asc())
        .pluck(AuditLog::action)
        .await?;
    assert_eq!(actions, ["project.created", "site.created"]);

    Ok(())
}

#[laravel::test]
async fn site_forms_reject_bad_repositories_and_domains(app: Application) -> laravel::Result<()> {
    let (team, member) = support::member(Role::Member).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;

    app.post(format!(
        "/teams/{}/projects/{}/sites",
        team.slug, project.slug
    ))
    .acting_as(&member)
    .form([
        ("name", "Bad"),
        ("framework", "rails"),
        ("repository", "https://github.com/acme/www"),
        ("production_branch", "main"),
        ("domain", "not a domain"),
    ])
    .await
    .assert_invalid(&["framework", "repository", "domain"]);

    Ok(())
}

#[laravel::test]
async fn projects_from_another_team_are_not_reachable_through_your_team(
    app: Application,
) -> laravel::Result<()> {
    let (mine, user) = support::member(Role::Owner).await?;
    let theirs = Team::factory().create().await?;
    let secret = create!(Project::factory() { team_id: theirs.id }).await?;

    app.get(format!("/teams/{}/projects/{}", mine.slug, secret.slug))
        .acting_as(&user)
        .await
        .assert_not_found();

    app.delete(format!("/teams/{}/projects/{}", mine.slug, secret.slug))
        .acting_as(&user)
        .await
        .assert_not_found();

    app.assert_model_exists(&secret).await;

    Ok(())
}

#[laravel::test]
async fn only_admins_delete_projects_and_read_the_audit_log(
    app: Application,
) -> laravel::Result<()> {
    let (team, member) = support::member(Role::Member).await?;
    let admin = User::factory().create().await?;
    support::join(&team, &admin, Role::Admin).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;

    app.get(format!("/teams/{}/audit-logs", team.slug))
        .acting_as(&member)
        .await
        .assert_forbidden();
    app.get(format!("/teams/{}/audit-logs", team.slug))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_inertia()
        .component("teams/AuditLog")
        .etc();

    app.delete(format!("/teams/{}/projects/{}", team.slug, project.slug))
        .acting_as(&member)
        .await
        .assert_forbidden();

    app.delete(format!("/teams/{}/projects/{}", team.slug, project.slug))
        .acting_as(&admin)
        .await
        .assert_redirect_to(format!("/teams/{}/projects", team.slug));

    app.assert_model_missing(&project).await;

    Ok(())
}

#[laravel::test]
async fn admins_cannot_promote_to_owner_and_the_last_owner_stays(
    app: Application,
) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let admin = User::factory().create().await?;
    let admin_membership = support::join(&team, &admin, Role::Admin).await?;
    let member = User::factory().create().await?;
    let membership = support::join(&team, &member, Role::Member).await?;
    let owner_membership = Membership::first_where(Membership::user_id.eq(owner.id))
        .await?
        .expect("owner");

    app.put(format!(
        "/teams/{}/memberships/{}",
        team.slug, membership.id
    ))
    .acting_as(&admin)
    .form([("role", "owner")])
    .await
    .assert_forbidden();

    app.put(format!(
        "/teams/{}/memberships/{}",
        team.slug, membership.id
    ))
    .acting_as(&admin)
    .form([("role", "viewer")])
    .await
    .assert_redirect();
    assert_eq!(
        Membership::role_of(member.id, team.id).await?,
        Some(Role::Viewer)
    );

    app.delete(format!(
        "/teams/{}/memberships/{}",
        team.slug, owner_membership.id
    ))
    .acting_as(&admin)
    .await
    .assert_forbidden();

    app.put(format!(
        "/teams/{}/memberships/{}",
        team.slug, owner_membership.id
    ))
    .acting_as(&owner)
    .from(&format!("/teams/{}/memberships", team.slug))
    .form([("role", "admin")])
    .await
    .assert_invalid(&["role"]);
    assert_eq!(
        Membership::role_of(owner.id, team.id).await?,
        Some(Role::Owner)
    );

    // Anyone may leave, and an admin may remove a member.
    app.delete(format!(
        "/teams/{}/memberships/{}",
        team.slug, membership.id
    ))
    .acting_as(&admin)
    .await
    .assert_redirect();
    app.delete(format!(
        "/teams/{}/memberships/{}",
        team.slug, admin_membership.id
    ))
    .acting_as(&admin)
    .await
    .assert_redirect_to("/");

    assert_eq!(
        Membership::query()
            .filter(Membership::team_id.eq(team.id))
            .count()
            .await?,
        1
    );

    Ok(())
}

#[laravel::test]
async fn invited_people_create_an_account_and_join(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let (team, admin) = support::member(Role::Admin).await?;

    app.post(format!("/teams/{}/invitations", team.slug))
        .acting_as(&admin)
        .form([("email", "New.Person@Example.com"), ("role", "member")])
        .await
        .assert_redirect();

    let invites = mail.queued::<TeamInvitation>();
    assert_eq!(invites.len(), 1);
    assert!(invites[0].has_to("new.person@example.com"));
    let path = path_of(&invites[0].mailable().url);

    app.get(&path)
        .await
        .assert_ok()
        .assert_inertia()
        .component("invites/Show")
        .equals("state", "register")
        .equals("teamName", team.name.as_str())
        .etc();

    // A link with a tampered signature is refused.
    app.get(format!("{path}x")).await.assert_forbidden();

    let response = app
        .post(&path)
        .form([
            ("name", "New Person"),
            ("password", "a-long-password"),
            ("password_confirmation", "a-long-password"),
        ])
        .await;
    response.assert_redirect_to(format!("/teams/{}/projects", team.slug));

    let user = User::first_where(User::email.eq("new.person@example.com"))
        .await?
        .expect("user");
    response.assert_authenticated_as(&user);
    assert_eq!(
        Membership::role_of(user.id, team.id).await?,
        Some(Role::Member)
    );
    assert_eq!(
        Invitation::query()
            .filter(Invitation::team_id.eq(team.id))
            .count()
            .await?,
        0
    );

    // The link is single-use.
    app.get(&path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn existing_users_accept_while_logged_in_and_only_the_invited_account_can(
    app: Application,
) -> laravel::Result<()> {
    let mail = mail::fake();
    let (team, owner) = support::member(Role::Owner).await?;
    let invitee = User::factory().create().await?;
    let someone_else = User::factory().create().await?;

    app.post(format!("/teams/{}/invitations", team.slug))
        .acting_as(&owner)
        .form([("email", invitee.email.as_str()), ("role", "viewer")])
        .await
        .assert_redirect();

    let path = path_of(&mail.queued::<TeamInvitation>()[0].mailable().url);

    app.get(&path)
        .await
        .assert_inertia()
        .equals("state", "login")
        .etc();
    app.get(&path)
        .acting_as(&someone_else)
        .await
        .assert_inertia()
        .equals("state", "wrong_account")
        .etc();
    app.post(&path)
        .acting_as(&someone_else)
        .await
        .assert_forbidden();

    app.post(&path)
        .acting_as(&invitee)
        .await
        .assert_redirect_to(format!("/teams/{}/projects", team.slug));

    assert_eq!(
        Membership::role_of(invitee.id, team.id).await?,
        Some(Role::Viewer)
    );
    assert_eq!(Membership::role_of(someone_else.id, team.id).await?, None);

    Ok(())
}

#[laravel::test]
async fn members_cannot_invite_and_admins_cannot_invite_owners(
    app: Application,
) -> laravel::Result<()> {
    let mail = mail::fake();
    let (team, member) = support::member(Role::Member).await?;
    let admin = User::factory().create().await?;
    support::join(&team, &admin, Role::Admin).await?;

    app.post(format!("/teams/{}/invitations", team.slug))
        .acting_as(&member)
        .form([("email", "a@example.com"), ("role", "member")])
        .await
        .assert_forbidden();

    app.post(format!("/teams/{}/invitations", team.slug))
        .acting_as(&admin)
        .form([("email", "a@example.com"), ("role", "owner")])
        .await
        .assert_forbidden();

    app.post(format!("/teams/{}/invitations", team.slug))
        .acting_as(&admin)
        .from(&format!("/teams/{}/memberships", team.slug))
        .form([("email", member.email.as_str()), ("role", "member")])
        .await
        .assert_invalid(&["email"]);

    mail.assert_nothing_sent();

    Ok(())
}

#[laravel::test]
async fn only_owners_delete_a_team(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let admin = User::factory().create().await?;
    support::join(&team, &admin, Role::Admin).await?;

    app.delete(format!("/teams/{}", team.slug))
        .acting_as(&admin)
        .await
        .assert_forbidden();
    app.delete(format!("/teams/{}", team.slug))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/");

    app.assert_model_missing(&team).await;

    Ok(())
}
