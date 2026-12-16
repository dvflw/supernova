use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("zones", |table| {
            table.id();
            table
                .foreign_id("cloudflare_account_id")
                .constrained()
                .cascade_on_delete();
            // Cloudflare's zone ID: 32 hex characters.
            table.string("cloudflare_id").length(32).unique();
            table.string("name").index();
            table.string("status").length(32);
            table.timestamps();
        })
        .await
}
