//! Makes the build bucket on DigitalOcean Spaces with the same API token
//! that runs builds, so a server can use DigitalOcean for everything.
//!
//! Only a key with access to every bucket can create one. Supernova makes
//! such a key, creates the bucket, deletes the key, and keeps one that can
//! only read and write objects in that bucket.

use laravel::http::client;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::storage::{Bucket, Provider};

const KEYS: &str = "https://api.digitalocean.com/v2/spaces/keys";

/// The name of the key that creates the bucket, gone again moments later.
const SETUP_KEY: &str = "supernova-setup";

/// How often to retry with a key DigitalOcean has only just made.
const NEW_KEY_TRIES: u32 = 10;

/// Creates the bucket `name` in `region`, or takes it over when the
/// account already has it, with a key of its own.
pub async fn create(token: &str, region: &str, name: &str) -> Result<Bucket, String> {
    let setup = create_key(token, SETUP_KEY, "", "fullaccess", region, name).await?;
    let created = create_bucket(&setup).await;
    let deleted = delete_key(token, &setup.access_key_id).await;
    created?;
    deleted?;

    let bucket = create_key(
        token,
        &format!("supernova-{name}"),
        name,
        "readwrite",
        region,
        name,
    )
    .await?;
    if let Err(error) = bucket.verify_new_key().await {
        let _ = delete_key(token, &bucket.access_key_id).await;
        return Err(error);
    }
    Ok(bucket)
}

/// Makes a Spaces key with `permission` on the bucket `on` (empty for all
/// of them), and returns the bucket `name` opened with it.
async fn create_key(
    token: &str,
    label: &str,
    on: &str,
    permission: &str,
    region: &str,
    name: &str,
) -> Result<Bucket, String> {
    let response = client::post(KEYS)
        .token(token)
        .accept_json()
        .json(json!({
            "name": label,
            "grants": [{ "bucket": on, "permission": permission }],
        }))
        .timeout(30.seconds())
        .await
        .map_err(|error| format!("Couldn't reach DigitalOcean: {error}"))?;
    match response.status().as_u16() {
        200..=299 => {}
        401 | 403 => {
            return Err(
                "The DigitalOcean token can't make Spaces keys. Give it the spaces_key create_credentials and delete scopes."
                    .into(),
            );
        }
        status => {
            return Err(format!(
                "DigitalOcean couldn't make a Spaces key (HTTP {status})."
            ));
        }
    }
    let body: Value = response.json().unwrap_or_default();
    let field = |field: &str| {
        body["key"][field]
            .as_str()
            .map(str::to_string)
            .ok_or("DigitalOcean's answer had no Spaces key in it.")
    };
    Ok(Bucket {
        provider: Provider::Spaces {
            region: region.into(),
        },
        name: name.into(),
        access_key_id: field("access_key")?,
        secret_access_key: field("secret_key")?,
    })
}

async fn delete_key(token: &str, access_key: &str) -> Result<(), String> {
    let status = client::delete(format!("{KEYS}/{access_key}"))
        .token(token)
        .timeout(30.seconds())
        .await
        .map(|response| response.status().as_u16());
    match status {
        Ok(200..=299 | 404) => Ok(()),
        _ => Err(format!(
            "Supernova couldn't delete the temporary Spaces key it made. Delete \"{SETUP_KEY}\" in DigitalOcean, and give the token the spaces_key delete scope."
        )),
    }
}

async fn create_bucket(bucket: &Bucket) -> Result<(), String> {
    let send = |method: &'static str| async move {
        let link = bucket.link(method, "");
        let request = match method {
            "PUT" => client::put(link),
            _ => client::get(link),
        };
        request
            .timeout(30.seconds())
            .await
            .map(|response| response.status().as_u16())
            .map_err(|error| format!("Couldn't reach Spaces: {error}"))
    };
    let mut status = send("PUT").await?;
    for _ in 1..NEW_KEY_TRIES {
        if status != 403 {
            break;
        }
        laravel::task::sleep(1.seconds()).await;
        status = send("PUT").await?;
    }
    match status {
        200..=299 => Ok(()),
        // Someone has that name. If it's this account, use the bucket.
        409 if send("GET").await? == 200 => Ok(()),
        409 => Err("Another DigitalOcean customer has a bucket with that name in this region. Pick another name.".into()),
        status => Err(format!("Spaces couldn't create the bucket (HTTP {status}).")),
    }
}
