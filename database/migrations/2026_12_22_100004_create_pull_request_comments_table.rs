use laravel::db::Transaction;

/// The one comment Supernova keeps up to date on each pull request.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("pull_request_comments", |table| {
            table.id();
            table.string("repository").length(200);
            table.integer("pull_request");
            table.big_integer("comment_id");
            table.unique(["repository", "pull_request"]);
        })
        .await
}
