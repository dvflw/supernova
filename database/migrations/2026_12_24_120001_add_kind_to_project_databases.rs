use laravel::db::Transaction;

/// Project databases can hold files too (src/databases/files.rs).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("project_databases", |table| {
            // postgres or files.
            table.string("kind").length(16).default("postgres");
        })
        .await
}
