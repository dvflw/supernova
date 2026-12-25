mod support;

use std::sync::Arc;

use app::databases::{self, DatabaseHost, FakeDatabases, backups};
use app::models::{
    AuditLog, DatabaseStatus, Deployment, DeploymentStatus, Framework, PersonalAccessToken,
    Project, ProjectDatabase, Role, Scope, Site, Team, User,
};
use app::workflows::{BackUpProjectDatabase, RemoveDatabase, RestoreDatabase, StartDatabase};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel::workflow;
use serde_json::{Value, json};

/// A team with someone in `role`, and the project Acme with the live Next.js
/// site Shop and the Astro site Blog. The token can do everything.
async fn setup(app: &Application, role: Role) -> laravel::Result<(Team, User, String)> {
    app.swap_as(Arc::new(FakeDatabases::default()) as Arc<dyn DatabaseHost>);
    let (team, user) = support::member(role).await?;
    let project =
        create!(Project::factory() { team_id: team.id, name: "Acme", slug: "acme" }).await?;
    let shop = create!(Site::factory() {
        project_id: project.id,
        name: "Shop",
        slug: "shop",
        framework: Framework::Nextjs,
    })
    .await?;
    create!(Site::factory() {
        project_id: project.id,
        name: "Blog",
        slug: "blog",
        framework: Framework::Astro,
    })
    .await?;
    create!(Deployment {
        site_id: shop.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "0123456789abcdef",
        started_at: Timestamp::now(),
        finished_at: Timestamp::now(),
    })
    .await?;
    let token = token(&team, &user, &Scope::ALL).await?;
    Ok((team, user, token))
}

async fn token(team: &Team, user: &User, scopes: &[Scope]) -> laravel::Result<String> {
    Ok(
        PersonalAccessToken::issue(user, team, "Claude", scopes, None)
            .await?
            .1,
    )
}

/// The tool's answer, or its message if it couldn't.
async fn call(
    app: &Application,
    token: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    let answer = app
        .post("/mcp")
        .token(token)
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } }))
        .await
        .json();
    let result = &answer["result"];
    if result["isError"] == false {
        Ok(result["structuredContent"].clone())
    } else {
        Err(result["content"][0]["text"]
            .as_str()
            .or(answer["error"]["message"].as_str())
            .unwrap_or_default()
            .to_string())
    }
}

#[laravel::test]
async fn admins_add_databases_and_file_storage(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (team, _, token) = setup(&app, Role::Admin).await?;

    let added = call(
        &app,
        &token,
        "create_database",
        json!({ "kind": "postgres", "site": "shop" }),
    )
    .await
    .unwrap();
    assert_eq!(added["site"], "shop");
    assert_eq!(added["plan"], "small");
    assert_eq!(added["status"], "creating");
    let id = added["database"].as_i64().unwrap();
    workflows.assert_started_where::<StartDatabase>(|run| run.database_id == id);
    let shared = call(
        &app,
        &token,
        "create_database",
        json!({ "kind": "files", "project": "acme", "plan": "medium" }),
    )
    .await
    .unwrap();
    assert_eq!(shared["site"], Value::Null);
    assert_eq!(shared["plan"], "medium");

    databases::start(id).await?;
    let listed = call(&app, &token, "list_databases", json!({}))
        .await
        .unwrap();
    let rows = listed["databases"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let row = rows.iter().find(|row| row["id"] == id).unwrap();
    assert_eq!(row["project"], "acme");
    assert_eq!(row["site"], "Shop");
    assert_eq!(row["status"], "ready");
    assert_eq!(row["restart"][0]["slug"], "shop");
    let database = ProjectDatabase::find(id).await?.unwrap();
    assert!(!listed.to_string().contains(database.password.as_str()));

    for (arguments, why) in [
        (json!({ "kind": "postgres", "site": "shop" }), "already has"),
        (json!({ "kind": "postgres", "site": "blog" }), "Next.js"),
        // Never shared by accident.
        (
            json!({ "kind": "postgres", "site": "", "project": "acme" }),
            "site is empty",
        ),
        (json!({ "kind": "postgres" }), "Name the site"),
        (json!({ "kind": "mysql", "site": "shop" }), "postgres"),
        (
            json!({ "kind": "postgres", "project": "acme", "plan": "huge" }),
            "small",
        ),
        (
            json!({ "kind": "postgres", "project": "nope" }),
            "No project",
        ),
    ] {
        let message = call(&app, &token, "create_database", arguments.clone())
            .await
            .unwrap_err();
        assert!(message.contains(why), "{arguments}: {message}");
    }
    assert_eq!(ProjectDatabase::query().count().await?, 2);

    let logged: Vec<String> = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .filter(AuditLog::action.eq("database.created"))
        .order_by(AuditLog::id.asc())
        .pluck(AuditLog::description)
        .await?;
    assert_eq!(
        logged,
        [
            "Added a database for Shop through MCP",
            "Added file storage for Acme through MCP"
        ]
    );
    Ok(())
}

#[laravel::test]
async fn admins_resize_restore_and_delete(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let (_, _, token) = setup(&app, Role::Admin).await?;
    let added = call(
        &app,
        &token,
        "create_database",
        json!({ "kind": "postgres", "site": "shop" }),
    )
    .await
    .unwrap();
    let id = added["database"].as_i64().unwrap();

    // Not while it starts.
    let resize = json!({ "database": id, "plan": "medium" });
    call(&app, &token, "change_database_plan", resize.clone())
        .await
        .unwrap_err();
    call(&app, &token, "back_up_database", json!({ "database": id }))
        .await
        .unwrap_err();
    databases::start(id).await?;
    let resized = call(&app, &token, "change_database_plan", resize)
        .await
        .unwrap();
    assert_eq!(resized["status"], "creating");
    databases::start(id).await?;

    call(&app, &token, "back_up_database", json!({ "database": id }))
        .await
        .unwrap();
    workflows.assert_started_where::<BackUpProjectDatabase>(|run| run.database_id == id);
    backups::run(id).await?;
    let backup = backups::of(vec![id]).await?[0].id;
    call(
        &app,
        &token,
        "restore_database",
        json!({ "database": id, "backup": backup + 1 }),
    )
    .await
    .unwrap_err();
    let restored = call(
        &app,
        &token,
        "restore_database",
        json!({ "database": id, "backup": backup }),
    )
    .await
    .unwrap();
    assert_eq!(restored["status"], "restoring");
    workflows.assert_started_where::<RestoreDatabase>(|run| run.backup_id == backup);

    let message = call(
        &app,
        &token,
        "delete_database",
        json!({ "database": id, "name": "Acme" }),
    )
    .await
    .unwrap_err();
    assert!(message.contains("Shop"), "{message}");
    call(
        &app,
        &token,
        "delete_database",
        json!({ "database": id, "name": "Shop" }),
    )
    .await
    .unwrap();
    workflows.assert_started_where::<RemoveDatabase>(|run| run.database_id == id);
    let database = ProjectDatabase::find(id).await?.unwrap();
    assert_eq!(database.status, DatabaseStatus::Removing);
    databases::remove(id).await?;
    Ok(())
}

#[laravel::test]
async fn roles_scopes_and_teams_are_kept_apart(app: Application) -> laravel::Result<()> {
    let _workflows = workflow::fake();
    let (team, admin, all) = setup(&app, Role::Admin).await?;
    let added = call(
        &app,
        &all,
        "create_database",
        json!({ "kind": "postgres", "project": "acme" }),
    )
    .await
    .unwrap();
    let id = added["database"].as_i64().unwrap();
    databases::start(id).await?;
    backups::run(id).await?;
    let backup = backups::of(vec![id]).await?[0].id;

    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    let members = token(&team, &member, &Scope::ALL).await?;
    let (other_team, stranger) = support::member(Role::Owner).await?;
    let strangers = token(&other_team, &stranger, &Scope::ALL).await?;
    let write = token(&team, &admin, &[Scope::Write]).await?;

    let create = (
        "create_database",
        json!({ "kind": "files", "project": "acme" }),
    );
    let resize = (
        "change_database_plan",
        json!({ "database": id, "plan": "small" }),
    );
    let back_up = ("back_up_database", json!({ "database": id }));
    let restore = (
        "restore_database",
        json!({ "database": id, "backup": backup }),
    );
    let delete = ("delete_database", json!({ "database": id, "name": "Acme" }));
    for (who, calls) in [
        (&members, vec![&create, &resize, &restore, &delete]),
        (
            &strangers,
            vec![&create, &resize, &back_up, &restore, &delete],
        ),
        (&write, vec![&restore, &delete]),
    ] {
        for (tool, arguments) in calls {
            call(&app, who, tool, arguments.clone()).await.unwrap_err();
        }
    }
    // Members see them and back them up; other teams see nothing.
    call(&app, &members, back_up.0, back_up.1.clone())
        .await
        .unwrap();
    for (who, count) in [(&members, 1), (&strangers, 0)] {
        let listed = call(&app, who, "list_databases", json!({})).await.unwrap();
        assert_eq!(listed["databases"].as_array().unwrap().len(), count);
    }
    let database = ProjectDatabase::find(id).await?.unwrap();
    assert_eq!(database.status, DatabaseStatus::Ready);
    databases::remove(id).await?;
    Ok(())
}
