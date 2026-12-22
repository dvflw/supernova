use laravel::db::Transaction;

/// How serious each line is (`src/logs.rs`). Lines stored before this, or by
/// the previous release, have none.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("site_logs", |table| {
            table.string("level").length(5).nullable();
            table.index(["site_id", "level", "id"]);
            table.index(["site_id", "logged_at"]);
        })
        .await
}
