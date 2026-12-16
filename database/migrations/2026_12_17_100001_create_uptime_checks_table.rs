use laravel::db::Transaction;

/// One uptime check of a site's production domain: `edge` goes through
/// Cloudflare like a visitor, `origin` straight to a Next.js container on the
/// droplet. Kept for 30 days.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("uptime_checks", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            table.string("kind");
            // The domain checked; a site's new domain starts afresh.
            table.string("host");
            table.timestamp("checked_at").index();
            table.boolean("up");
            table.integer("status_code").nullable();
            table.integer("response_ms").nullable();
            table.string("error").nullable();
            table.index(["site_id", "kind", "host", "checked_at"]);
        })
        .await
}
