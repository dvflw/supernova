use laravel::inertia::{self, Props, props};
use laravel::prelude::*;
use serde_json::json;

use crate::models::{Membership, User};

pub struct HandleInertiaRequests;

impl inertia::Middleware for HandleInertiaRequests {
    async fn share(&self, request: &Request) -> laravel::Result<Props> {
        let user: Option<User> = request.user().await?;

        // The team switcher needs every team the user belongs to.
        let teams = match &user {
            Some(user) => Membership::query()
                .filter(Membership::user_id.eq(user.id))
                .with(Membership::team)
                .get()
                .await?
                .into_iter()
                .map(|membership| {
                    json!({
                        "id": membership.team.id,
                        "name": membership.team.name,
                        "slug": membership.team.slug,
                        "role": membership.role,
                    })
                })
                .collect(),
            None => Vec::new(),
        };

        // Only signed-in pages show the version, so guests never trigger the
        // GitHub lookup.
        let version = match &user {
            Some(_) => crate::version::summary().await,
            None => serde_json::Value::Null,
        };

        Ok(props! {
            name => laravel::config().app.name.clone(),
            version,
            auth => json!({ "user": user, "teams": teams }),
        })
    }

    fn configure(&self, config: inertia::Config) -> inertia::Config {
        config.encrypt_history(true)
    }

    fn error_page(&self) -> Option<&str> {
        Some("Error")
    }
}
