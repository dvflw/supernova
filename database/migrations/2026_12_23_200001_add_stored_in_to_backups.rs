use laravel::db::Transaction;

/// Where a backup is when the build bucket has changed since it was made.
/// Null for the bucket in use now.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("backups", |table| {
            table.text("stored_in").nullable();
        })
        .await
}
