use laravel::db::Transaction;

/// The build caches kept in R2, so they can be deleted once their site is
/// gone or stops building. No foreign key: a deleted site's caches still
/// have to be found.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("build_caches", |table| {
            table.id();
            table.big_integer("site_id").index();
            table.string("key").length(100).unique();
            table.timestamp("used_at");
        })
        .await
}
