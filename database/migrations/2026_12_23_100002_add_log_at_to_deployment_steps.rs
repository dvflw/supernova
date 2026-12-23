use laravel::db::Transaction;

/// Where in the build log each step begins, so the page can show the log
/// under its steps. Steps noted before this, or by the previous release,
/// have none.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("deployment_steps", |table| {
            table.big_integer("log_at").nullable();
        })
        .await
}
