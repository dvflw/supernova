use laravel::db::Transaction;

// Expand only: nullable columns the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("cloudflare_accounts", |table| {
            // The account's tunnel for sites on the droplet: a Cloudflare
            // tunnel UUID and its name.
            table.string("tunnel_id").length(36).nullable();
            table.string("tunnel_name").nullable();
        })
        .await
}
