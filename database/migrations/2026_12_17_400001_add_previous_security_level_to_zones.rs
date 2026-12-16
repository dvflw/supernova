use laravel::db::Transaction;

// Expand only: a nullable column the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("zones", |table| {
            // The security level the zone had before Under Attack mode was
            // turned on from Supernova, so turning it off puts it back.
            table.string("previous_security_level").length(32).nullable();
        })
        .await
}
