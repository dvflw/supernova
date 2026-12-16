use laravel::db::Transaction;

// Expand only: a nullable column the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("deployments", |table| {
            // The matching deployment on GitHub, for its status updates.
            table.big_integer("github_deployment_id").nullable();
        })
        .await
}
