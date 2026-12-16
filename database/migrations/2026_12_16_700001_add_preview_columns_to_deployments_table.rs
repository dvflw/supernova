use laravel::db::Transaction;

// Expand only: nullable columns the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("deployments", |table| {
            // Set for a pull request preview; production deployments leave it
            // empty.
            table.integer("pull_request").nullable();
            // Where a preview is served, on the account's workers.dev subdomain.
            table.string("preview_url").nullable();
            // When a closed pull request stopped this preview.
            table.timestamp("cancelled_at").nullable();
        })
        .await
}
