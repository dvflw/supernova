use laravel::db::Transaction;

// Expand only: nullable columns the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("zones", |table| {
            // The zone's DNS records as of the last drift check or Supernova
            // change, to spot changes made outside Supernova.
            table.jsonb("dns_snapshot").nullable();
            table.timestamp("dns_checked_at").nullable();
        })
        .await
}
