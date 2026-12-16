use laravel::db::Transaction;

// Expand only: the previous release inserts without the column (so gets
// "all", which is what it meant) and never relied on the old unique index
// (it looks a key up before saving).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("site_env_vars", |table| {
            // all, production or preview.
            table.string("environment").length(16).default("all");
            table.drop_unique(["site_id", "key"]);
            table.unique(["site_id", "key", "environment"]);
        })
        .await
}
