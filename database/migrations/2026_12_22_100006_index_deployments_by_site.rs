use laravel::db::Transaction;

/// Every page that lists sites asks for each one's latest deployment.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("deployments", |table| {
            table.index(["site_id", "id"]);
        })
        .await
}
