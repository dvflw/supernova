use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("invitations", |table| {
            table.id();
            table.foreign_id("team_id").constrained().cascade_on_delete();
            table.string("email");
            table.string("role").length(16);
            table
                .foreign_id("invited_by_id")
                .nullable()
                .references("users")
                .null_on_delete();
            table.timestamp("expires_at");
            table.timestamps();
            table.unique(["team_id", "email"]);
        })
        .await
}
