use laravel::db::Transaction;

/// Alerts someone muted for a while. Keyed like alerts (`site:12:traffic`),
/// so an alert that clears and fires again inside the window stays quiet.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("alert_mutes", |table| {
            table.id();
            table.string("key").length(64).unique();
            table.timestamp("muted_until");
            table
                .foreign_id("muted_by")
                .nullable()
                .references("users")
                .null_on_delete();
            table.timestamps();
        })
        .await
}
