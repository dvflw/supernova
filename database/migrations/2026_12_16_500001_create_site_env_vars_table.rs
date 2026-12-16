use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_env_vars", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            table.string("key");
            // Encrypted with APP_KEY.
            table.text("value");
            table.timestamps();
            table.unique(["site_id", "key"]);
        })
        .await
}
