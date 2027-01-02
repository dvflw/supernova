use laravel::db::Transaction;

/// Sites that run on another host, which Supernova only watches.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("sites", |table| {
            table.boolean("hosted_elsewhere").default(false);
        })
        .await
}
