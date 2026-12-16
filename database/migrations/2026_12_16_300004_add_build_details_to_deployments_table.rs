use laravel::db::Transaction;

// Expand only: nullable columns the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("deployments", |table| {
            // The installation whose token fetches the source.
            table
                .foreign_id("github_installation_id")
                .nullable()
                .references("github_installations")
                .null_on_delete();
            // The build output, trimmed to its last 200 KB.
            table.long_text("log").nullable();
            // Why the deployment failed, in words for the dashboard.
            table.text("error").nullable();
            // The Workers version this deployment uploaded. Rolling back
            // deploys an earlier one again.
            table.string("worker_version_id").length(64).nullable();
            table.timestamp("started_at").nullable();
            table.timestamp("finished_at").nullable();
        })
        .await
}
