use laravel::db::{self, Transaction};

/// Every place a site is served from: its Worker and custom domain, or its
/// container and tunnel route. A row outlives its site (there's no foreign
/// key on purpose), so deleting a site, project or team still leaves behind
/// what to take down (src/hosting.rs).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("site_hosts", |table| {
            table.id();
            table.big_integer("site_id");
            // `worker` or `tunnel`.
            table.string("kind").length(16);
            // The Worker's name, or the tunnel's ID.
            table.string("target");
            table.string("hostname");
            // Set for a pull request preview.
            table.integer("pull_request").nullable();
            table.big_integer("cloudflare_account_id");
            // Cloudflare's ID, since the zone can be gone by then too.
            table.string("zone_id");
            // Set once another place serves the site instead.
            table.timestamp("retired_at").nullable();
            table.integer("attempts").default(0);
            table.text("last_error").nullable();
            table.unique(["site_id", "kind", "target", "hostname"]);
        })
        .await?;

    // Sites that are live already.
    db::query!(
        "insert into site_hosts (site_id, kind, target, hostname, cloudflare_account_id, zone_id)
         select s.id,
                case when s.framework = 'nextjs' then 'tunnel' else 'worker' end,
                case when s.framework = 'nextjs' then a.tunnel_id
                     else rtrim(left('sn-' || s.id || '-' || s.slug, 63), '-') end,
                lower(s.domain), a.id, z.cloudflare_id
           from sites s
           join zones z on z.id = s.zone_id
           join cloudflare_accounts a on a.id = z.cloudflare_account_id
          where s.domain is not null
            and (s.framework <> 'nextjs' or a.tunnel_id is not null)
            and exists (select 1 from deployments d
                         where d.site_id = s.id and d.status = 'ready'
                           and d.pull_request is null)
         on conflict do nothing"
    )
    .insert()
    .await?;
    // And their Next.js previews.
    db::query!(
        "insert into site_hosts
                (site_id, kind, target, hostname, pull_request, cloudflare_account_id, zone_id)
         select distinct s.id, 'tunnel', a.tunnel_id,
                replace(d.preview_url, 'https://', ''), d.pull_request, a.id, z.cloudflare_id
           from deployments d
           join sites s on s.id = d.site_id
           join zones z on z.id = s.zone_id
           join cloudflare_accounts a on a.id = z.cloudflare_account_id
          where s.framework = 'nextjs' and a.tunnel_id is not null
            and d.status = 'ready' and d.pull_request is not null
            and d.cancelled_at is null and d.preview_url is not null
         on conflict do nothing"
    )
    .insert()
    .await?;
    Ok(())
}
