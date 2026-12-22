use laravel::db::Transaction;

/// Variables every site of a project gets, unless it sets its own.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("project_env_vars", |table| {
            table.id();
            table
                .foreign_id("project_id")
                .constrained()
                .cascade_on_delete();
            table.string("key");
            // Encrypted with APP_KEY.
            table.text("value");
            // all, production or preview.
            table.string("environment").length(16).default("all");
            table.timestamps();
            table.unique(["project_id", "key", "environment"]);
        })
        .await
}
