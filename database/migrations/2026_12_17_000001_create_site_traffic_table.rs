use laravel::db::Transaction;

/// Hourly visitor traffic per site, copied from Cloudflare's analytics, which
/// only keep 31 days. Rows older than 13 months are pruned daily.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_traffic", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            // The domain the traffic was for, so a site's old domain doesn't
            // mix with its new one.
            table.string("host");
            // The start of the hour, UTC.
            table.timestamp("hour").index();
            table.big_integer("requests");
            table.big_integer("visits");
            table.big_integer("bytes");
            table.big_integer("cached");
            table.big_integer("errors_4xx");
            table.big_integer("errors_5xx");
            table.unique(["site_id", "host", "hour"]);
        })
        .await
}
