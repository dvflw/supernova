use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("name");
            table.string("email").unique();
            table.timestamp("email_verified_at").nullable();
            table.string("password");
            table.remember_token();
            table
                .foreign_id("current_team_id")
                .nullable()
                .references("teams")
                .null_on_delete();
            table.timestamps();
        })
        .await
}
