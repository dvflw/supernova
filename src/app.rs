use laravel::Application;
use laravel::config::mail::MailerConfig;
use laravel::config::queue::RedisQueue;
use laravel::foundation::ApplicationBuilder;
use laravel::head::{Head, Icon, ImageType, OgImage, OgType, TwitterCard};
use laravel::inertia;
use laravel::model;
use laravel::prelude::*;
use std::sync::Arc;

use crate::http::middleware::HandleInertiaRequests;
use crate::mailer::{self, IntegrationTransport};
use crate::models::User;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_config(|config, env| {
            let set = |key: &str| env.get(key).filter(|value: &String| !value.is_empty());
            config.set(crate::version::Build {
                commit: set("SUPERNOVA_COMMIT"),
                built_at: set("SUPERNOVA_BUILT_AT"),
            });
            config.set(crate::this_server::PublicAddress(
                set("PUBLIC_IP").and_then(|ip| ip.trim().parse().ok()),
            ));
            config.set(crate::installer::SetupDir(set("SETUP_DIR").map(Into::into)));
            config.set(crate::installer::SetupCode(set("SETUP_CODE")));
            let defaults = crate::build::BuildConfig::default();
            // Integrations live in the database (Settings → Integrations).
            // Servers set up earlier had them in .env; these are copied
            // into the database the first time they're needed.
            let microvm = set("MICROVM_TOKEN").map(|token| {
                let defaults = crate::microvm::Settings::with_token(token);
                crate::microvm::Settings {
                    region: set("MICROVM_REGION").unwrap_or(defaults.region.clone()),
                    image: set("MICROVM_IMAGE").unwrap_or(defaults.image.clone()),
                    cpu: set("MICROVM_CPU")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(defaults.cpu),
                    memory: set("MICROVM_MEMORY")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(defaults.memory),
                    ..defaults
                }
            });
            let r2 = match (
                set("R2_ACCOUNT_ID"),
                set("R2_BUCKET"),
                set("R2_ACCESS_KEY_ID"),
                set("R2_SECRET_ACCESS_KEY"),
            ) {
                (Some(account_id), Some(name), Some(access_key_id), Some(secret_access_key)) => {
                    Some(crate::storage::Bucket {
                        provider: crate::storage::Provider::R2 { account_id },
                        name,
                        access_key_id,
                        secret_access_key,
                    })
                }
                _ => None,
            };
            let email = set("SENDGRID_API_KEY").map(|api_key| mailer::Settings {
                provider: mailer::Provider::SendGrid { api_key },
                from_address: set("MAIL_FROM_ADDRESS").unwrap_or_default(),
                from_name: set("MAIL_FROM_NAME").unwrap_or_else(|| "Supernova".into()),
                dkim_selector: None,
            });
            config.set(crate::integrations::FromEnv {
                email,
                digitalocean: microvm,
                r2,
            });
            config.set(crate::build::BuildConfig {
                buildkit_host: set("BUILDKIT_HOST"),
                work_dir: set("BUILD_PATH").map(Into::into).unwrap_or(defaults.work_dir),
            });
            // With Redis, waiting workers get a job the moment it arrives.
            config
                .queue
                .add_connection("redis", RedisQueue::from_env(env).block_for(5.seconds()));
            for name in [mailer::MAILER, mailer::OLD_MAILER] {
                config
                    .mail
                    .add_mailer(name, MailerConfig::custom(mailer::MAILER));
            }
            // In production, email always goes through the service set up
            // under Settings → Integrations, whatever MAIL_MAILER says.
            if set("APP_ENV").as_deref() == Some("production") {
                config.mail.default = mailer::MAILER.into();
            }
        })
        .with_services(|app| {
            app.mail().extend(mailer::MAILER, async |_app, _mailer| {
                Ok(IntegrationTransport)
            });
            // Next.js sites run as containers next to Supernova. Only the
            // builder container can reach Docker, so this connects lazily.
            app.singleton_as(async |_app| {
                Ok(Arc::new(crate::runtime::DockerDriver::connect("supernova")?)
                    as Arc<dyn crate::runtime::RuntimeDriver>)
            });
            app.singleton_as(async |_app| {
                Ok(Arc::new(crate::machines::local::DockerBuilds::connect()?)
                    as Arc<dyn crate::machines::local::BuildHost>)
            });
            app.singleton_as(async |_app| {
                Ok(Arc::new(crate::databases::DockerDatabases::connect()?)
                    as Arc<dyn crate::databases::DatabaseHost>)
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
        .with_routing(|routing, config| {
            // Until there's a database, only the installer works.
            if config.section::<crate::installer::SetupDir>().0.is_some() {
                routing.web(routes::installer::routes).health("/up");
                return;
            }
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
