use laravel::db::Transaction;

/// One sample a minute of each running container's CPU and memory, taken
/// by the `monitor` service. Kept for 14 days.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("container_metrics", |table| {
            table.id();
            // Empty for Supernova's own containers (the dashboard, Postgres…).
            table
                .foreign_id("site_id")
                .nullable()
                .constrained()
                .cascade_on_delete();
            table.integer("pull_request").nullable();
            table.string("container");
            table.timestamp("sampled_at").index();
            // CPU cores in use (1.0 = one whole core), and the limit if set.
            table.double("cpu");
            table.double("cpu_limit").nullable();
            table.big_integer("memory");
            table.big_integer("memory_limit").nullable();
            table.integer("restarts");
            table.index(["site_id", "pull_request", "sampled_at"]);
        })
        .await
}
