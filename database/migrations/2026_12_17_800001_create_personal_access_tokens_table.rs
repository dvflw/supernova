use laravel::db::Transaction;

/// Tokens that let MCP clients act as a user within one team. Only a
/// SHA-256 hash of each token is kept; the token itself is shown once.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("personal_access_tokens", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.foreign_id("team_id").constrained().cascade_on_delete();
            table.string("name");
            table.string("token_hash").length(64).unique();
            // Comma-separated: read, write, write:destructive.
            table.string("scopes");
            table.timestamp("last_used_at").nullable();
            table.timestamp("expires_at").nullable();
            table.timestamps();
            table.index(["user_id"]);
        })
        .await
}
