use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("deployments", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            // queued, building, deploying, ready, failed or cancelled.
            table.string("status").length(16).index();
            // push, redeploy or rollback.
            table.string("trigger").length(16);
            table.string("branch");
            table.string("commit_sha").length(40);
            table.text("commit_message").nullable();
            table.string("author").nullable();
            table.timestamps();
        })
        .await
}
