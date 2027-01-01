use laravel::db::Transaction;

/// Each day's visitors and Core Web Vitals per site, copied from Cloudflare
/// Web Analytics. Percentiles can't be added up, so a day is the smallest
/// piece. Rows older than 13 months are pruned daily.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_vitals", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            // As in site_traffic: an old domain doesn't mix with a new one.
            table.string("host");
            // The start of the day, UTC.
            table.timestamp("day").index();
            table.big_integer("views");
            table.big_integer("visits");
            // How many page views reported a vital.
            table.big_integer("samples");
            // 75th percentiles. Empty when no browser reported one.
            table.integer("lcp_ms").nullable();
            table.integer("inp_ms").nullable();
            table.double("cls").nullable();
            table.unique(["site_id", "host", "day"]);
        })
        .await?;
    tx.schema()
        .alter("sites", |table| {
            // Copied up to here. Empty means fetch the last month.
            table.timestamp("vitals_synced_at").nullable();
        })
        .await
}
