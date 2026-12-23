use laravel::db::Transaction;

/// Tokens can also come from an app that signed in with OAuth. `expires_at`
/// is then its short-lived access token's, and the refresh token renews it.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("personal_access_tokens", |table| {
            // The app's client ID (a URL); empty for a token someone made.
            table.string("client_id").nullable();
            table
                .string("refresh_token_hash")
                .length(64)
                .nullable()
                .unique();
            // The one before, to notice a stolen refresh token being replayed.
            table
                .string("previous_refresh_hash")
                .length(64)
                .nullable()
                .index();
            table.timestamp("refresh_expires_at").nullable();
        })
        .await
}
