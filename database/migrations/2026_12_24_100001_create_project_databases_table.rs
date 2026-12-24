use laravel::db::Transaction;

/// Databases for projects, each in a container on this server
/// (src/databases). A project or site with one can't be deleted before it:
/// the row is what says there's data to remove.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("project_databases", |table| {
            table.id();
            table.foreign_id("project_id").constrained();
            // The site it belongs to; null for one its project's sites share.
            table.foreign_id("site_id").nullable().constrained();
            table.string("plan").length(16).default("small");
            // creating, ready, restoring, removing or failed.
            table.string("status").length(16).default("creating");
            table.text("error").nullable();
            // Encrypted with APP_KEY.
            table.text("password");
            table.text("preview_password");
            table.big_integer("size_bytes").nullable();
            // When it first worked. Sites get its address from then on.
            table.timestamp("ready_at").nullable();
            table.timestamps();
        })
        .await?;
    tx.schema()
        .create("project_database_backups", |table| {
            table.id();
            table
                .foreign_id("project_database_id")
                .constrained()
                .cascade_on_delete();
            table.string("key");
            // The bucket it's in; null for this server's own disk.
            table.string("stored_in").nullable();
            // running, done or failed.
            table.string("status").length(16);
            table.big_integer("bytes").nullable();
            table.text("error").nullable();
            table.timestamp("started_at");
            table.timestamp("finished_at").nullable();
            table.timestamps();
        })
        .await
}
