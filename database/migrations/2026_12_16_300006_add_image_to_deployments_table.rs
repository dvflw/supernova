use laravel::db::Transaction;

// Expand only: a nullable column the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("deployments", |table| {
            // The Docker image a Next.js deployment built. Rolling back starts
            // a container from an earlier one.
            table.string("image").nullable();
        })
        .await
}
