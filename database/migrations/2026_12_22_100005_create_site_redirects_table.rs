use laravel::db::Transaction;

/// Hostnames that send visitors to their site's domain (src/redirects.rs).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_redirects", |table| {
            table.id();
            table
                .foreign_id("site_id")
                .constrained()
                .cascade_on_delete();
            table.string("hostname").unique();
            // The domain it sends visitors to by now; null until it works.
            table.string("target").nullable();
            table.text("error").nullable();
            table.timestamps();
        })
        .await
}
