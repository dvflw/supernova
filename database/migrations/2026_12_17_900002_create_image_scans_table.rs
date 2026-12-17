use laravel::db::Transaction;

/// Trivy's report on each Next.js image, made in the build MicroVM before
/// the image deploys. Report only: findings never stop a deploy.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("image_scans", |table| {
            table.id();
            table
                .foreign_id("deployment_id")
                .constrained()
                .cascade_on_delete();
            table.integer("critical");
            table.integer("high");
            // The findings, most severe first, capped (src/image_scans.rs).
            table.jsonb("findings");
            table.timestamps();
            table.unique(["deployment_id"]);
        })
        .await
}
