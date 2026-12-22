use laravel::db::Transaction;

// Expand only: a nullable column the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("sites", |table| {
            // Folders and patterns, one per line. A push that changes none
            // of them doesn't deploy the site.
            table.text("watch_paths").nullable();
        })
        .await
}
