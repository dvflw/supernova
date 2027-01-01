use laravel::db::Transaction;

/// The certificate each site's domain last answered with.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_certificates", |table| {
            table.id();
            table.foreign_id("site_id").unique().constrained().cascade_on_delete();
            table.string("host");
            table.timestamp("starts_at");
            table.timestamp("expires_at");
            table.string("issuer").nullable();
            // Why a browser would refuse it.
            table.string("problem").nullable();
            table.timestamp("checked_at");
        })
        .await
}
