use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("users", |table| {
            // Encrypted with APP_KEY, so text rather than varchar.
            table.text("two_factor_secret").nullable();
            table.text("two_factor_recovery_codes").nullable();
            table.timestamp("two_factor_confirmed_at").nullable();
            // The last TOTP time step accepted, so a code works only once.
            table.big_integer("two_factor_last_step").nullable();
        })
        .await
}
