use laravel::Application;
use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::head::{Head, Icon, ImageType, OgImage, OgType, TwitterCard};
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
            let set = |key: &str| env.get(key).filter(|value: &String| !value.is_empty());
            config.set(crate::version::Build {
                commit: set("SUPERNOVA_COMMIT"),
                built_at: set("SUPERNOVA_BUILT_AT"),
            });
            let defaults = crate::build::BuildConfig::default();
            config.set(crate::build::BuildConfig {
                buildkit_host: set("BUILDKIT_HOST"),
                work_dir: set("BUILD_PATH").map(Into::into).unwrap_or(defaults.work_dir),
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
        .with_head(|head, config| {
            // Brand assets live in public/; see docs/brand for the sources.
            head.defaults(
                Head::new()
                    .description(
                        "Supernova is open-source software for deploying and managing websites on your own servers.",
                    )
                    .theme_color("#090812")
                    .icon(Icon::new("/favicon.svg").mime(ImageType::Svg))
                    .icon(Icon::new("/favicon.ico").sizes("48x48"))
                    .apple_touch_icon(Icon::new("/apple-touch-icon.png").sizes("180x180"))
                    .og_type(OgType::Website)
                    .og_site_name(&config.app.name)
                    .og_image(OgImage::new("/og-image.png").alt("Supernova").size(1280, 640))
                    .twitter_card(TwitterCard::SummaryLargeImage),
            );
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .routes(routes::webhooks::routes)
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
