use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("cloudflare_account_team", |table| {
            table
                .foreign_id("cloudflare_account_id")
                .constrained()
                .cascade_on_delete();
            table.foreign_id("team_id").constrained().cascade_on_delete();

            table.unique(["cloudflare_account_id", "team_id"]);
        })
        .await
}
