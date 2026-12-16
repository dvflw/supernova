use laravel::db::Transaction;

// Expand only: nullable columns the previous release ignores.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("sites", |table| {
            // A subdirectory of the repository, for monorepos.
            table.string("root_directory").nullable();
            // Overrides the detected `<package manager> run build`.
            table.string("build_command").length(500).nullable();
            // Where the build writes the site, such as `dist`.
            table.string("output_directory").nullable();
        })
        .await
}
