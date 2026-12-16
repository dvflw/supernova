use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("github_installations", |table| {
            table.id();
            table.big_integer("installation_id").unique();
            // The GitHub user or organization the app is installed on.
            table.string("account_login");
            table.string("account_type").length(32);
            table.timestamp("suspended_at").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("github_installation_team", |table| {
            table
                .foreign_id("github_installation_id")
                .constrained()
                .cascade_on_delete();
            table.foreign_id("team_id").constrained().cascade_on_delete();

            table.unique(["github_installation_id", "team_id"]);
        })
        .await
}
