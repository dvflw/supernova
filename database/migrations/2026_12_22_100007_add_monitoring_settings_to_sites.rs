use laravel::db::Transaction;

/// How each site is watched. Empty means the defaults: the home page, five
/// times the usual traffic, and 5% server errors.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("sites", |table| {
            table.string("uptime_path").nullable();
            // What the page has to contain to count as up.
            table.string("uptime_text").nullable();
            // Requests in 15 minutes, and a percentage.
            table.integer("alert_requests").nullable();
            table.integer("alert_error_percent").nullable();
        })
        .await
}
