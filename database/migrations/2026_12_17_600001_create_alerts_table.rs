use laravel::db::Transaction;

/// Something past its threshold: a traffic spike, a high error rate, a
/// container near its limits, or the droplet running out of room. Opened
/// when the five-minute check first sees it and resolved when it clears.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("alerts", |table| {
            table.id();
            // Null for the droplet's own alerts.
            table
                .foreign_id("site_id")
                .nullable()
                .constrained()
                .cascade_on_delete();
            // What fired and for what, such as `site:12:traffic` or
            // `host:disk`. At most one open alert per key.
            table.string("key").length(64);
            table.string("kind").length(32);
            table.string("title");
            table.text("summary");
            table.timestamp("opened_at");
            table.timestamp("resolved_at").nullable();
            // The worst value seen while open, in the alert's own unit.
            table.double("peak");
            // Whether the opening and resolving emails were queued; a failed
            // queue is retried on the next check.
            table.boolean("open_notified").default(false);
            table.boolean("resolve_notified").default(false);
            table.index(["key", "resolved_at"]);
            table.index(["site_id", "opened_at"]);
        })
        .await
}
