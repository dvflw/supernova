//! Sites on another host, which Supernova only watches.

mod support;

use app::models::{
    CloudAccount, Deployment, DeploymentStatus, Framework, PersonalAccessToken, Project, Role,
    Scope, Site, Team, User, Zone,
};
use app::uptime;
use laravel::db::{self, col};
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const OLD_HOST: [(&str, &str); 6] = [
    ("name", "Bakery"),
    ("framework", "nextjs"),
    ("hosted_elsewhere", "true"),
    // Left over in the form, and not to be deployed.
    ("repository", "acme/bakery"),
    ("production_branch", "main"),
    ("domain", "www.acme.test"),
];

async fn team() -> laravel::Result<(Team, User, Zone, String)> {
    let (team, user) = support::member(Role::Admin).await?;
    let account = CloudAccount::factory().create().await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() { account_id: account.id, name: "acme.test" }).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let sites = format!("/teams/{}/projects/{}/sites", team.slug, project.slug);
    Ok((team, user, zone, sites))
}

async fn kinds_checked(site: &Site) -> laravel::Result<Vec<String>> {
    db::table("uptime_checks")
        .filter(col("site_id").eq(site.id))
        .pluck("kind")
        .await
}

#[laravel::test]
async fn it_is_watched_without_a_deploy_and_stays_watched_while_it_moves_here(
    app: Application,
) -> laravel::Result<()> {
    let _http = client::fake()
        .with("www.acme.test/*", client::response().status(200))
        .with("app:8000/*", client::response().status(200))
        .prevent_stray_requests();
    let (_, user, zone, sites) = team().await?;

    app.post(&sites)
        .acting_as(&user)
        .form(OLD_HOST)
        .await
        .assert_redirect_to(format!("{sites}/bakery"));
    let site = Site::query().sole().await?;
    assert!(site.hosted_elsewhere);
    assert_eq!(site.framework, Framework::Static);
    assert_eq!(site.repository, None);
    assert_eq!(site.zone_id, Some(zone.id), "its traffic comes from there");
    assert_eq!(Deployment::query().count().await?, 0);

    let other = create!(Site::factory() { domain: "www.acme.test" }).await?;
    uptime::check_all().await?;
    assert_eq!(kinds_checked(&site).await?, ["edge"]);
    assert!(kinds_checked(&other).await?.is_empty(), "never deployed");
    other.delete().await?;
    db::table("uptime_checks").delete().await?;

    // A rule against scanners would lock people out of a WordPress site.
    let hosts = app::edge_policy::hosts_for(&zone).await?;
    assert!(hosts.sites.is_empty());

    // Moving here: the old host answers until the first deploy, and there's
    // no container to ask yet.
    let mut here = OLD_HOST;
    here[2] = ("hosted_elsewhere", "false");
    app.put(format!("{sites}/bakery"))
        .acting_as(&user)
        .form(here)
        .await
        .assert_redirect();
    let site = Site::query().sole().await?;
    assert!(!site.hosted_elsewhere);
    assert!(site.answered_elsewhere(), "still only public addresses");
    assert_eq!(site.framework, Framework::Nextjs);
    uptime::check_all().await?;
    assert_eq!(kinds_checked(&site).await?, ["edge"]);

    // Saving it again changes nothing about that.
    app.put(format!("{sites}/bakery"))
        .acting_as(&user)
        .form(here)
        .await
        .assert_redirect();
    assert!(Site::query().sole().await?.answered_elsewhere());
    let hosts = app::edge_policy::hosts_for(&zone).await?;
    assert!(hosts.sites.is_empty(), "its old host still serves it");

    // Its first deploy went live.
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "a1",
    })
    .await?;
    uptime::check_all().await?;
    assert!(!Site::query().sole().await?.answered_elsewhere());
    let hosts = app::edge_policy::hosts_for(&zone).await?;
    assert_eq!(hosts.nextjs, ["www.acme.test"]);
    Ok(())
}

#[laravel::test]
async fn it_needs_a_domain_and_a_site_that_runs_here_cant_become_one(
    app: Application,
) -> laravel::Result<()> {
    let (_, user, _, sites) = team().await?;
    let mut nameless = OLD_HOST;
    nameless[5] = ("domain", "");
    app.post(&sites)
        .acting_as(&user)
        .form(nameless)
        .await
        .assert_invalid(&["domain"]);
    assert_eq!(Site::query().count().await?, 0);

    let mut here = OLD_HOST;
    here[2] = ("hosted_elsewhere", "false");
    app.post(&sites).acting_as(&user).form(here).await;
    let site = Site::query().sole().await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "a1",
    })
    .await?;
    app.put(format!("{sites}/bakery"))
        .acting_as(&user)
        .form(OLD_HOST)
        .await
        .assert_invalid(&["hosted_elsewhere"]);
    assert!(!Site::query().sole().await?.hosted_elsewhere);
    Ok(())
}

#[laravel::test]
async fn redirects_are_refused_and_an_outage_doesnt_mention_cloudflare(
    app: Application,
) -> laravel::Result<()> {
    let _mail = laravel::mail::fake();
    let _http = client::fake()
        .with("www.acme.test/*", client::response().status(503))
        .prevent_stray_requests();
    let (_, user, _, sites) = team().await?;
    app.post(&sites).acting_as(&user).form(OLD_HOST).await;

    app.post(format!("{sites}/bakery/redirects"))
        .acting_as(&user)
        .form([("hostname", "acme.test")])
        .await
        .assert_invalid(&["hostname"]);

    uptime::check_all().await?;
    app.travel(1.minutes());
    uptime::check_all().await?;
    let summary: Option<String> = db::table("alerts").value("summary").await?;
    assert_eq!(
        summary.as_deref(),
        Some("www.acme.test failed two checks in a row: HTTP 503")
    );
    Ok(())
}

#[laravel::test]
async fn agents_add_one_and_move_it_here(app: Application) -> laravel::Result<()> {
    let (team, user, _, _) = team().await?;
    let project = Project::query().sole().await?;
    let token = PersonalAccessToken::issue(&user, &team, "Claude", &[Scope::Write], None)
        .await?
        .1;
    let call = async |tool: &str, arguments: Value| -> Value {
        app.post("/mcp")
            .token(&token)
            .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } }))
            .await
            .json()
    };

    let added = call(
        "create_site",
        json!({ "project": project.slug, "name": "Bakery", "hosted_elsewhere": true, "domain": "www.acme.test" }),
    )
    .await;
    let site = &added["result"]["structuredContent"]["site"];
    assert_eq!(site["hosted_elsewhere"], true, "{added}");
    assert_eq!(site["framework"], Value::Null);

    let deploy = call("deploy_site", json!({ "site": "bakery" })).await;
    assert_eq!(deploy["result"]["isError"], true);
    assert!(deploy.to_string().contains("hosted elsewhere"), "{deploy}");

    // Changing something else leaves it where it is.
    call(
        "update_site",
        json!({ "site": "bakery", "name": "The Bakery" }),
    )
    .await;
    assert!(Site::query().sole().await?.hosted_elsewhere);

    // Supernova has to know what to build.
    let moved = call(
        "update_site",
        json!({ "site": "bakery", "hosted_elsewhere": false }),
    )
    .await;
    assert_eq!(moved["result"]["isError"], true, "{moved}");
    call(
        "update_site",
        json!({ "site": "bakery", "hosted_elsewhere": false, "framework": "astro" }),
    )
    .await;
    let site = Site::query().sole().await?;
    assert!(!site.hosted_elsewhere);
    assert_eq!(site.framework, Framework::Astro);
    Ok(())
}
