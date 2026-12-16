use laravel::db::Transaction;

/// One sample a minute of the droplet's CPU, memory, disk and load, taken
/// by the `monitor` service. Kept for 14 days.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("host_metrics", |table| {
            table.id();
            table.timestamp("sampled_at").index();
            // Share of all cores busy since the last sample, 0 to 1.
            table.double("cpu");
            table.integer("cores");
            table.big_integer("memory_used");
            table.big_integer("memory_total");
            table.big_integer("disk_used");
            table.big_integer("disk_total");
            table.double("load1");
        })
        .await
}
