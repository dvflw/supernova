use laravel::db::{self, Transaction};

pub async fn migrate(_: &mut Transaction<'_>) -> laravel::Result<()> {
    // DigitalOcean's domains have no ID but their name, which can be longer
    // than Cloudflare's IDs, and its account IDs are longer too. Raising a
    // limit doesn't rewrite the table.
    db::query!("alter table zones alter column cloudflare_id type varchar(255)")
        .statement()
        .await?;
    db::query!("alter table cloudflare_accounts alter column cloudflare_id type varchar(64)")
        .statement()
        .await?;
    Ok(())
}
