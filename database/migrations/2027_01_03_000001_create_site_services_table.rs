use laravel::db::Transaction;

/// Which Umami site and which Bugsink project belong to a site.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_services", |table| {
            table.id();
            table.foreign_id("site_id").constrained().cascade_on_delete();
            // `umami` or `bugsink`.
            table.string("service");
            // Its ID there.
            table.string("external_id");
            table.string("name");
            // Bugsink's address for the site's errors. Browsers see it too,
            // so it's no secret.
            table.text("dsn").nullable();
            table.timestamps();
            table.unique(["site_id", "service"]);
        })
        .await
}
