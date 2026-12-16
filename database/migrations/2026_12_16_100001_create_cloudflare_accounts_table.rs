use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("cloudflare_accounts", |table| {
            table.id();
            table.string("name");
            // Cloudflare's account ID: 32 hex characters.
            table.string("cloudflare_id").length(32).unique();
            // Encrypted with APP_KEY.
            table.text("api_token");
            // The token's last four characters, so people can tell tokens apart.
            table.string("token_hint").length(8);
            table.jsonb("checks");
            table.timestamp("checked_at").nullable();
            table.timestamps();
        })
        .await
}
