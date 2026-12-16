use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("integrations", |table| {
            table.id();
            // Which service: sendgrid, digitalocean or r2.
            table.string("name").unique();
            // The service's settings as JSON, encrypted with APP_KEY.
            table.text("settings");
            table
                .foreign_id("updated_by")
                .nullable()
                .references("users")
                .null_on_delete();
            table.timestamps();
        })
        .await
}
