//! DigitalOcean droplets as build machines.

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};

use super::Vm;
use super::ssh::KeyPair;

const API: &str = "https://api.digitalocean.com/v2";

/// Ubuntu with Docker installed, from DigitalOcean's marketplace.
const IMAGE: &str = "docker-20-04";

/// Creates and deletes droplets of one size in one region.
#[derive(Clone)]
pub struct Droplets {
    token: String,
    region: String,
    size: String,
}

impl Droplets {
    pub fn new(token: String, region: &str, size: &str) -> Self {
        Self {
            token,
            region: region.into(),
            size: size.into(),
        }
    }

    fn request(&self) -> PendingRequest {
        client::base_url(API)
            .token(&self.token)
            .accept_json()
            .timeout(30.seconds())
    }

    fn fail(action: &str, response: &client::Response) -> laravel::Error {
        let message = response
            .json::<Value>()
            .ok()
            .and_then(|body| body["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| format!("HTTP {}", response.status()));
        laravel::Error::msg(format!("DigitalOcean couldn't {action}: {message}"))
    }

    /// Supernova's SSH key in the DigitalOcean account, added if it isn't
    /// there. Without one, DigitalOcean emails a root password for every
    /// droplet.
    async fn ssh_key(&self) -> laravel::Result<String> {
        let key = KeyPair::ours().await?;
        let fingerprint = key.md5_fingerprint()?;
        let known = self
            .request()
            .get("/account/keys/{fingerprint}")
            .url_parameters([("fingerprint", fingerprint.as_str())])
            .await?;
        if known.successful() {
            return Ok(fingerprint);
        }
        if known.status().as_u16() != 404 {
            return Err(Self::fail("look up Supernova's SSH key", &known));
        }
        let added = self
            .request()
            .post("/account/keys")
            .json(json!({ "name": "supernova-builds", "public_key": key.public }))
            .await?;
        // 422: another build added it just now.
        if !added.successful() && added.status().as_u16() != 422 {
            return Err(Self::fail("add Supernova's SSH key", &added));
        }
        Ok(fingerprint)
    }

    pub async fn create(&self, name: &str, tag: &str, user_data: &str) -> laravel::Result<String> {
        let response = self
            .request()
            .post("/droplets")
            .json(json!({
                "name": name,
                "region": self.region,
                "size": self.size,
                "image": IMAGE,
                "ssh_keys": [self.ssh_key().await?],
                "tags": [tag],
                "user_data": user_data,
                "with_droplet_agent": false,
            }))
            .await?;
        if !response.successful() {
            return Err(Self::fail("start a build machine", &response));
        }
        parse(&response.json::<Value>()?["droplet"])
            .map(|vm| vm.id)
            .ok_or_else(|| laravel::Error::msg("DigitalOcean's answer had no droplet in it."))
    }

    pub async fn find(&self, id: &str) -> laravel::Result<Option<Vm>> {
        let response = self
            .request()
            .get("/droplets/{id}")
            .url_parameters([("id", id)])
            .await?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        if !response.successful() {
            return Err(Self::fail("find the build machine", &response));
        }
        Ok(parse(&response.json::<Value>()?["droplet"]))
    }

    pub async fn tagged(&self, tag: &str) -> laravel::Result<Vec<Vm>> {
        let response = self
            .request()
            .get("/droplets")
            .query([("tag_name", tag), ("per_page", "100")])
            .await?;
        if !response.successful() {
            return Err(Self::fail("list build machines", &response));
        }
        let body: Value = response.json()?;
        Ok(body["droplets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse)
            .collect())
    }

    pub async fn delete(&self, id: &str) -> laravel::Result<()> {
        let response = self
            .request()
            .delete("/droplets/{id}")
            .url_parameters([("id", id)])
            .await?;
        if !response.successful() && response.status().as_u16() != 404 {
            return Err(Self::fail("delete the build machine", &response));
        }
        Ok(())
    }

    /// Checks that the token may use droplets, and that the size exists in
    /// the region.
    pub async fn verify(&self) -> Result<(), String> {
        let reach = |error| format!("Couldn't reach DigitalOcean: {error}");
        for path in ["/droplets?per_page=1", "/account/keys?per_page=1"] {
            let response = self.request().get(path).await.map_err(reach)?;
            if !response.successful() {
                return Err(
                    "The DigitalOcean token can't use droplets. Give it the droplet and ssh_key create, read and delete scopes, and tag create and read."
                        .into(),
                );
            }
        }
        let response = self
            .request()
            .get("/sizes")
            .query([("per_page", "200")])
            .await
            .map_err(reach)?;
        let body: Value = response.json().unwrap_or_default();
        let Some(size) = body["sizes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|size| size["slug"] == self.size.as_str())
        else {
            return Err(format!(
                "DigitalOcean has no droplet size called {}.",
                self.size
            ));
        };
        let regions = size["regions"].as_array();
        if !regions
            .into_iter()
            .flatten()
            .any(|region| region == self.region.as_str())
        {
            return Err(format!(
                "DigitalOcean doesn't offer {} in {}.",
                self.size, self.region
            ));
        }
        Ok(())
    }
}

fn parse(droplet: &Value) -> Option<Vm> {
    let address = droplet["networks"]["v4"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|network| network["type"] == "public")
        .and_then(|network| network["ip_address"].as_str())
        .map(str::to_string);
    let created_at = droplet["created_at"]
        .as_str()
        .and_then(|at| at.parse::<Timestamp>().ok())
        .map(|at| at.as_second());
    Some(Vm {
        id: droplet["id"].as_i64()?.to_string(),
        address,
        created_at,
    })
}
