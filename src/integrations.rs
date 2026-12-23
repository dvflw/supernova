//! The server's third-party services, set up by an admin under Settings →
//! Integrations: SendGrid for email, DigitalOcean MicroVMs for builds, and a
//! bucket that carries build files. Each is one encrypted row in the
//! `integrations` table.
//!
//! Servers set up before this page existed had these in `.env`. The first
//! time Supernova needs one that isn't saved yet, it copies the `.env`
//! values into the database, so nothing breaks and the variables can go.

use laravel::model::{create, update};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::microvm;
use crate::models::{Integration, User};
use crate::storage::Bucket;

/// A service's settings as they're stored.
pub trait Service: Serialize + DeserializeOwned + Clone + Send + Sync + 'static {
    /// The `integrations.name` it's stored under.
    const NAME: &'static str;

    /// The same settings from `.env`, on servers set up before the
    /// Integrations page.
    fn from_env(env: &FromEnv) -> Option<Self>;
}

/// SendGrid, which sends Supernova's email (invitations, password resets).
#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq)]
pub struct SendGrid {
    /// A restricted key with only the Mail Send permission.
    pub api_key: String,
    pub from_address: String,
    pub from_name: String,
}

impl Service for SendGrid {
    const NAME: &'static str = "sendgrid";

    fn from_env(env: &FromEnv) -> Option<Self> {
        env.sendgrid.clone()
    }
}

impl Service for microvm::Settings {
    const NAME: &'static str = "digitalocean";

    fn from_env(env: &FromEnv) -> Option<Self> {
        env.digitalocean.clone()
    }
}

impl Service for Bucket {
    // The name it got when R2 was the only choice.
    const NAME: &'static str = "r2";

    fn from_env(env: &FromEnv) -> Option<Self> {
        env.r2.clone()
    }
}

/// Integration settings found in `.env` at boot, waiting to be copied into
/// the database.
#[derive(Clone, Debug, Default)]
pub struct FromEnv {
    pub sendgrid: Option<SendGrid>,
    pub digitalocean: Option<microvm::Settings>,
    pub r2: Option<Bucket>,
}

/// A service's saved settings, or `None` when it isn't set up.
pub async fn get<T: Service>() -> laravel::Result<Option<T>> {
    if let Some(row) = Integration::first_where(Integration::name.eq(T::NAME)).await? {
        // A removed integration keeps its row with null settings, so .env
        // values aren't imported again.
        if row.settings.is_null() {
            return Ok(None);
        }
        return Ok(Some(serde_json::from_value((*row.settings).clone())?));
    }
    let imported = T::from_env(laravel::config().section::<FromEnv>());
    if let Some(settings) = &imported {
        // Two workers can race to import the same settings; the loser finds
        // the winner's row.
        if let Err(error) = save(settings, None).await
            && Integration::first_where(Integration::name.eq(T::NAME))
                .await?
                .is_none()
        {
            return Err(error);
        }
        tracing::info!(
            integration = T::NAME,
            "moved integration settings from .env into the database"
        );
    }
    Ok(imported)
}

/// Saves a service's settings, replacing any saved before.
pub async fn save<T: Service>(settings: &T, by: Option<&User>) -> laravel::Result<()> {
    let value = serde_json::to_value(settings)?;
    let by = by.map(|user| user.id);
    match Integration::first_where(Integration::name.eq(T::NAME)).await? {
        Some(mut row) => {
            update!(row {
                settings: value.clone(),
                updated_by: by,
            })
            .await?;
        }
        None => {
            create!(Integration {
                name: T::NAME,
                settings: value.clone(),
                updated_by: by,
            })
            .await?;
        }
    }
    Ok(())
}

/// Forgets a service's settings. The row stays, with null settings, so the
/// service stays off even if `.env` still has old values for it.
pub async fn remove<T: Service>(by: Option<&User>) -> laravel::Result<()> {
    let by = by.map(|user| user.id);
    match Integration::first_where(Integration::name.eq(T::NAME)).await? {
        Some(mut row) => {
            update!(row {
                settings: serde_json::Value::Null,
                updated_by: by,
            })
            .await?;
        }
        None => {
            create!(Integration {
                name: T::NAME,
                settings: serde_json::Value::Null,
                updated_by: by,
            })
            .await?;
        }
    }
    Ok(())
}

/// The last four characters of a secret, to show which one is saved.
pub fn hint(secret: &str) -> String {
    let tail: String = secret
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("••••{tail}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn hints_show_only_the_end() {
        assert_eq!(super::hint("SG.abcdefgh"), "••••efgh");
        assert_eq!(super::hint("ab"), "••••ab");
    }
}
