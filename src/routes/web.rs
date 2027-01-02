use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::http::middleware::ValidateSignature;
use laravel::prelude::*;
use laravel::routing::resource;

use crate::http::handlers::{
    auth, connect, dashboard, integrations, invites, oauth, passwords, server, settings, setup,
    teams, tokens, two_factor_challenge,
};

pub fn routes(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
        route.get("/register", auth::show_register);
        route.post("/register", auth::register);
        route.get("/forgot-password", passwords::show_forgot_password);
        route.post("/forgot-password", passwords::send_reset_link);
        route.get("/reset-password/{token}", passwords::show_reset_password);
        route.post("/reset-password", passwords::reset_password);
        route.get("/two-factor-challenge", two_factor_challenge::show);
        route.post("/two-factor-challenge", two_factor_challenge::verify);
    });

    // Invitation links work for guests and for logged-in users alike.
    route.middleware(ValidateSignature).group(|route| {
        route.get("/invitations/{invitation}", invites::show);
        route.post("/invitations/{invitation}", invites::accept);
    });

    route.middleware(Authenticate).group(|route| {
        route.get("/", dashboard::index);
        route.post("/logout", auth::logout);
        // What a new server's first account sees before the dashboard.
        route.get("/setup", setup::show);
        route.post("/setup", setup::choose);
        route.post("/setup/launch", setup::launch);
        route.post("/setup/finish", setup::finish);
        // An app asking to use the MCP server.
        route.get("/connect", connect::show);
        route.post("/connect", connect::decide);
        route.get("/oauth/authorize", oauth::show);
        route.post("/oauth/authorize", oauth::decide);

        route.prefix("/settings").group(|route| {
            route.get("/security", settings::security);
            route.put("/password", settings::update_password);
            route.post("/two-factor", settings::enable_two_factor);
            route.post("/two-factor/confirm", settings::confirm_two_factor);
            route.post(
                "/two-factor/recovery-codes",
                settings::regenerate_recovery_codes,
            );
            route.delete("/two-factor", settings::disable_two_factor);
            // Server-wide services; admins only.
            route.get("/integrations", integrations::index);
            route.put("/integrations/email", integrations::save_email);
            route.put(
                "/integrations/digitalocean",
                integrations::save_digitalocean,
            );
            route.put("/integrations/aws", integrations::save_aws);
            route.put("/integrations/machine", integrations::save_machine);
            route.put("/integrations/storage", integrations::save_storage);
            route.put("/integrations/umami", integrations::save_umami);
            route.put("/integrations/bugsink", integrations::save_bugsink);
            route.put(
                "/integrations/build-caches",
                integrations::save_build_caches,
            );
            // Its own path: a PUT route above would hide a DELETE beside it.
            route.delete("/integrations/{service}/connection", integrations::remove);
            route.get("/tokens", tokens::index);
            route.post("/tokens", tokens::store);
            route.delete("/tokens/{token}", tokens::destroy);
            route.get("/server", server::show);
            route.post("/server/backups", server::back_up);
            route.post("/server/alert-channels", server::store_channel);
            route.post(
                "/server/alert-channels/{channel}/test",
                server::test_channel,
            );
            route.delete("/server/alert-channels/{channel}", server::destroy_channel);
            route.put("/server/alerts/{alert}/mute", server::mute);
        });

        // Every child is scoped to its parent, so another team's project
        // (or another project's site) is a 404.
        route.scope_bindings().group(|route| {
            resource!(teams::{create, store, show, edit, update, destroy});
            resource!(teams::projects);
            route.get("/teams/{team}/jump", teams::projects::jump);
            resource!(teams::projects::sites).except([laravel::routing::Action::Index]);
            route
                .prefix("/teams/{team}/projects/{project}/sites/{site}/deployments/{deployment}")
                .group(|route| {
                    route.get("/", teams::projects::deployments::show);
                    route.get("/progress", teams::projects::deployments::poll);
                    route.post("/cancel", teams::projects::deployments::cancel);
                    route.post("/redeploy", teams::projects::deployments::redeploy);
                    route.post("/rollback", teams::projects::deployments::rollback);
                });
            route.put(
                "/teams/{team}/projects/{project}/sites/{site}/env",
                teams::projects::env_vars::store,
            );
            route.post(
                "/teams/{team}/projects/{project}/sites/{site}/env/import",
                teams::projects::env_vars::import,
            );
            route.post(
                "/teams/{team}/projects/{project}/sites/{site}/env/apply",
                teams::projects::env_vars::apply,
            );
            route
                .prefix("/teams/{team}/projects/{project}/env")
                .group(|route| {
                    route.put("/", teams::projects::env_vars::store_shared);
                    route.delete("/", teams::projects::env_vars::destroy_shared);
                    route.post("/import", teams::projects::env_vars::import_shared);
                });
            route
                .prefix("/teams/{team}/projects/{project}/databases")
                .group(|route| {
                    route.post("/", teams::projects::databases::store);
                    route.put("/{project_database}", teams::projects::databases::update);
                    route.delete("/{project_database}", teams::projects::databases::destroy);
                    route.post(
                        "/{project_database}/backups",
                        teams::projects::databases::back_up,
                    );
                    route.post(
                        "/{project_database}/restore",
                        teams::projects::databases::restore,
                    );
                });
            route.delete(
                "/teams/{team}/projects/{project}/sites/{site}/env",
                teams::projects::env_vars::destroy,
            );
            route.post(
                "/teams/{team}/projects/{project}/sites/{site}/redirects",
                teams::projects::redirects::store,
            );
            route.delete(
                "/teams/{team}/projects/{project}/sites/{site}/redirects",
                teams::projects::redirects::destroy,
            );
            route.get(
                "/teams/{team}/projects/{project}/sites/{site}/logs",
                teams::projects::logs::show,
            );
            route.get(
                "/teams/{team}/projects/{project}/sites/{site}/logs/tail",
                teams::projects::logs::tail,
            );
            route.put(
                "/teams/{team}/projects/{project}/sites/{site}/plan",
                teams::projects::plan::update,
            );
            route.put(
                "/teams/{team}/projects/{project}/sites/{site}/monitoring",
                teams::projects::monitoring::update,
            );
            route.put(
                "/teams/{team}/projects/{project}/sites/{site}/web-analytics",
                teams::projects::monitoring::web_analytics,
            );
            route.put(
                "/teams/{team}/projects/{project}/sites/{site}/preview-password",
                teams::projects::preview_password::update,
            );
            route.post(
                "/teams/{team}/projects/{project}/sites/{site}/umami",
                teams::projects::services::link_umami,
            );
            route.delete(
                "/teams/{team}/projects/{project}/sites/{site}/umami",
                teams::projects::services::unlink_umami,
            );
            route.post(
                "/teams/{team}/projects/{project}/sites/{site}/bugsink",
                teams::projects::services::link_bugsink,
            );
            route.delete(
                "/teams/{team}/projects/{project}/sites/{site}/bugsink",
                teams::projects::services::unlink_bugsink,
            );
            resource!(teams::memberships::{index, update, destroy});
            resource!(teams::invitations::{store, destroy});
            resource!(teams::audit_logs::{index});
            route.delete("/teams/{team}/connections/{connection}", connect::destroy);
            route.get("/teams/{team}/alerts", teams::alerts::index);
            route.put("/teams/{team}/alerts/{alert}/mute", teams::alerts::mute);
            route.post("/teams/{team}/alert-channels", teams::alerts::store_channel);
            route.post(
                "/teams/{team}/alert-channels/{channel}/test",
                teams::alerts::test_channel,
            );
            route.delete(
                "/teams/{team}/alert-channels/{channel}",
                teams::alerts::destroy_channel,
            );
            resource!(teams::cloud_accounts::{index, store, update, destroy});
            route.post(
                "/teams/{team}/cloud-accounts/link",
                teams::cloud_accounts::link,
            );
            route.post(
                "/teams/{team}/cloud-accounts/{cloud_account}/sync",
                teams::cloud_accounts::sync,
            );
            route
                .prefix("/teams/{team}/cloud-accounts/{cloud_account}/tunnel")
                .group(|route| {
                    route.post("/", teams::cloud_accounts::set_tunnel);
                    route.delete("/", teams::cloud_accounts::forget_tunnel);
                    route.post("/routes", teams::cloud_accounts::add_route);
                    route.delete("/routes", teams::cloud_accounts::remove_route);
                });
        });

        resource_github(route);

        // A zone belongs to a team through its Cloudflare account, which the
        // handlers check, so these routes bind the zone on its own.
        route.post("/teams/{team}/server-domains", teams::server_domains::store);
        route.delete(
            "/teams/{team}/server-domains/{zone}",
            teams::server_domains::destroy,
        );
        route.prefix("/teams/{team}/zones/{zone}").group(|route| {
            route.get("/", teams::zones::show);
            route.post("/records", teams::zones::store_record);
            route.put("/records/{record}", teams::zones::update_record);
            route.delete("/records/{record}", teams::zones::destroy_record);
            route.put("/edge/under-attack", teams::zones::set_under_attack);
            route.put("/edge/bot-fight-mode", teams::zones::set_bot_fight_mode);
            route.put("/edge/rules/{part}", teams::zones::set_edge_part);
        });
    });

    // Unmatched URLs skip route middleware, so send them through the web group
    // to render 404s with the Inertia `Error` page.
    route.fallback(async || laravel::abort(404));
}

/// The team's GitHub page, and the two pages GitHub sends the browser back to.
fn resource_github(route: &mut Router) {
    route.get("/teams/{team}/github", teams::github::index);
    route.get("/teams/{team}/github/install", teams::github::install);
    route
        .delete(
            "/teams/{team}/github/installations/{github_installation}",
            teams::github::destroy,
        )
        .scope_bindings();
    route.get("/github/manifest", teams::github::manifest_callback);
    route.get("/github/setup", teams::github::setup_callback);
}
