use laravel::db::Transaction;

/// Sites that run on another host, which Supernova only watches.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("sites", |table| {
            table.boolean("hosted_elsewhere").default(false);
            // Set when such a site is switched to Supernova: the old host
            // serves it until the first deploy.
            table.boolean("moving_here").default(false);
        })
        .await
}
