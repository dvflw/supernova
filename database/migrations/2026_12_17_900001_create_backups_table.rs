use laravel::db::Transaction;

/// Nightly database backups in R2. A row per attempt, so Settings → Server
/// can show the latest and a failure can raise an alert.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("backups", |table| {
            table.id();
            // The object's key in the R2 bucket, such as
            // backups/supernova-2026-12-17-0315.dump.
            table.string("key").length(128).unique();
            // running, done or failed.
            table.string("status").length(16);
            table.big_integer("bytes").nullable();
            table.text("error").nullable();
            table.timestamp("started_at");
            table.timestamp("finished_at").nullable();
            table.timestamps();
        })
        .await
}
