use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("github_apps", |table| {
            table.id();
            // GitHub's numeric app ID, the JWT issuer.
            table.big_integer("app_id").unique();
            table.string("slug");
            table.string("name");
            table.string("owner");
            table.string("html_url");
            table.string("client_id");
            // Encrypted with APP_KEY.
            table.text("client_secret");
            table.text("private_key");
            table.text("webhook_secret");
            table.timestamps();
        })
        .await
}
