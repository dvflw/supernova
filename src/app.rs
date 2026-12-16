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
            // Builds run in MicroVMs once a DigitalOcean token and an R2
            // bucket are set (deploy/setup-builds.sh asks for them).
            let microvm = set("MICROVM_TOKEN").map(|token| crate::microvm::Settings {
                token,
                region: set("MICROVM_REGION").unwrap_or_else(|| "mkc1".into()),
                image: set("MICROVM_IMAGE")
                    .unwrap_or_else(|| "ghcr.io/dvflw/supernova:builder".into()),
                cpu: set("MICROVM_CPU").and_then(|v| v.parse().ok()).unwrap_or(2),
                memory: set("MICROVM_MEMORY")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(4096),
            });
            let bucket = match (
                set("R2_ACCOUNT_ID"),
                set("R2_BUCKET"),
                set("R2_ACCESS_KEY_ID"),
                set("R2_SECRET_ACCESS_KEY"),
            ) {
                (Some(account_id), Some(name), Some(access_key_id), Some(secret_access_key)) => {
                    Some(crate::r2::Bucket {
                        account_id,
                        name,
                        access_key_id,
                        secret_access_key,
                    })
                }
                _ => None,
            };
            config.set(crate::build::BuildConfig {
                microvm,
                bucket,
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
