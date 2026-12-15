use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("sites", |table| {
            table.id();
            table.foreign_id("project_id").constrained().cascade_on_delete();
            table.string("name");
            // Globally unique: it names the site's Worker, container and preview hostnames.
            table.string("slug").unique();
            table.string("framework").length(16);
            table.string("repository").nullable();
            table.string("production_branch").default("main");
            table.string("domain").nullable();
            table.timestamps();
        })
        .await
}
