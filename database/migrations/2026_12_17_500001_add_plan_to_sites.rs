use laravel::db::Transaction;

// Expand only: a column with a default, which the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("sites", |table| {
            // A Next.js site's container size: small, medium or large.
            table.string("plan").length(16).default("small");
        })
        .await
}
