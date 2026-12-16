use laravel::db::Transaction;

// Expand only: a column the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("users", |table| {
            // Admins manage the server's integrations (email, builds). The
            // first account is the admin.
            table.boolean("is_admin").default(false);
        })
        .await?;
    laravel::db::query!(
        tx,
        "UPDATE users SET is_admin = true WHERE id = (SELECT min(id) FROM users)"
    )
    .update()
    .await?;
    Ok(())
}
