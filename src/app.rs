use laravel::Application;
use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::inertia;
use laravel::model;

use crate::http::middleware::HandleInertiaRequests;
use crate::models::User;
use crate::routes;
use crate::sendgrid::{SendGridConfig, SendGridTransport};

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_config(|config, env| {
            config.set(SendGridConfig {
                key: env.get("SENDGRID_API_KEY").unwrap_or_default(),
            });
            config
                .mail
                .add_mailer("sendgrid", MailerConfig::custom("sendgrid"));
        })
        .with_services(|app| {
            app.mail().extend("sendgrid", async |app, _mailer| {
                let key = app.config().section::<SendGridConfig>().key.clone();
                Ok(SendGridTransport { key })
            });
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .health("/up");
        })
        .with_middleware(|middleware, _| {
            // Requests arrive from cloudflared on the droplet's private Docker
            // network, which is the only way in, so trust private addresses.
            middleware.trust_proxies([
                "10.0.0.0/8",
                "172.16.0.0/12",
                "192.168.0.0/16",
                "127.0.0.0/8",
            ]);
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests));
            });
        })
}
