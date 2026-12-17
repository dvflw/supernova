use laravel::db::Transaction;

/// Where alerts go besides email: a Slack incoming webhook or any HTTPS
/// endpoint. A team's channels hear about its sites' alerts; channels with
/// no team hear about the droplet's own.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("alert_channels", |table| {
            table.id();
            // Null for the droplet's channels (Settings → Server).
            table
                .foreign_id("team_id")
                .nullable()
                .constrained()
                .cascade_on_delete();
            // slack or webhook.
            table.string("kind").length(16);
            table.string("name");
            // Encrypted with APP_KEY: the URL is the credential for Slack.
            table.text("url");
            // Encrypted; signs webhook bodies. Empty for Slack.
            table.text("secret");
            table.timestamp("last_sent_at").nullable();
            // Why the last send failed, cleared by the next that works.
            table.text("last_error").nullable();
            table.timestamps();
            table.index(["team_id"]);
        })
        .await
}
