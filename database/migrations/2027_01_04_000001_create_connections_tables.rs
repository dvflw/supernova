use laravel::db::Transaction;

/// Apps connected to a team, such as Tradehall, and the events they still
/// have to be told about.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("connections", |table| {
            table.id();
            table.foreign_id("team_id").constrained().cascade_on_delete();
            // What the app calls itself, and the address it was approved for.
            table.string("name");
            table.string("host");
            table.string("token_hash").unique();
            // Where events go, and what signs them. Encrypted with APP_KEY.
            table.text("webhook_url").nullable();
            table.text("secret");
            table.timestamp("last_used_at").nullable();
            table.timestamp("last_sent_at").nullable();
            // Why the last event didn't arrive, cleared by the next that does.
            table.text("last_error").nullable();
            table.timestamps();
            table.index(["team_id"]);
        })
        .await?;
    // A row goes away once its event arrives.
    tx.schema()
        .create("connection_events", |table| {
            table.id();
            table
                .foreign_id("connection_id")
                .constrained()
                .cascade_on_delete();
            table.text("body");
            table.integer("attempts").default(0);
            table.timestamp("next_attempt_at");
            table.timestamp("created_at");
            table.index(["connection_id", "id"]);
        })
        .await?;
    // When each address was first and last checked, since checks are only kept
    // for 30 days and a report can ask about last year.
    tx.schema()
        .create("uptime_spans", |table| {
            table.foreign_id("site_id").constrained().cascade_on_delete();
            table.string("host");
            table.timestamp("first_at");
            table.timestamp("last_at");
            table.primary(["site_id", "host"]);
        })
        .await
}
