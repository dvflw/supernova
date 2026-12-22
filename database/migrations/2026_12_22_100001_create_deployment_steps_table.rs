use laravel::db::Transaction;

/// When each step of a deployment (install, build, upload...) began. A step
/// ends when the next one begins, or when the deployment finishes.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("deployment_steps", |table| {
            table.id();
            table
                .foreign_id("deployment_id")
                .constrained()
                .cascade_on_delete();
            table.string("name").length(32);
            table.timestamp("started_at");
            table.index(["deployment_id", "id"]);
        })
        .await?;
    // Expand only: the previous release ignores these.
    tx.schema()
        .alter("deployments", |table| {
            // How many characters the log has had in all; `log` keeps only
            // its end. The page asks for what it doesn't have yet.
            table.big_integer("log_length").default(0);
            // Build without the site's saved cache.
            table.boolean("no_cache").default(false);
        })
        .await
}
