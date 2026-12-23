use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("cloudflare_accounts", |table| {
            // Every account so far is Cloudflare's, and so are the ones the
            // previous release adds during the deploy.
            table.string("provider").length(32).default("cloudflare");
        })
        .await
}
