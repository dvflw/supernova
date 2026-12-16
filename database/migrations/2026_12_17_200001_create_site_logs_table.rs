use laravel::db::Transaction;

/// What Next.js site containers wrote to stdout and stderr, copied by the
/// `logs` service. Kept for 7 days.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_logs", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            // The container's name, such as sn-site-4-12 or sn-site-4-pr-7.
            table.string("container").index();
            // Set for a pull request preview's container.
            table.integer("pull_request").nullable();
            table.string("stream").length(6);
            table.timestamp("logged_at").index();
            table.text("line");
            table.index(["site_id", "pull_request", "id"]);
        })
        .await
}
