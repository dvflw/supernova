use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("audit_logs", |table| {
            table.id();
            table.foreign_id("team_id").constrained().cascade_on_delete();
            table
                .foreign_id("user_id")
                .nullable()
                .references("users")
                .null_on_delete();
            table.string("action");
            table.string("description");
            table.ip_address("ip").nullable();
            table.timestamps();
            table.index(["team_id", "created_at"]);
        })
        .await
}
