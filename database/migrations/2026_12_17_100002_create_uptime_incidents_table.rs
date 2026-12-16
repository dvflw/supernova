use laravel::db::Transaction;

/// A stretch of downtime: opened after two failed checks in a row, closed by
/// the next good one.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("uptime_incidents", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            table.string("kind");
            table.string("host");
            table.timestamp("started_at");
            table.timestamp("ended_at").nullable();
            table.string("reason");
            // Whether the down and recovery emails were queued; a failed
            // queue is retried on the next check.
            table.boolean("down_notified").default(false);
            table.boolean("up_notified").default(false);
            table.index(["site_id", "kind", "host", "ended_at"]);
        })
        .await
}
