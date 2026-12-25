//! The build bucket: S3-compatible object storage at Cloudflare R2,
//! DigitalOcean Spaces, Amazon S3 or anything else that speaks the S3 API.
//!
//! Build machines have no credentials of their own: Supernova hands each one
//! a link to download its source bundle and a link to upload its output,
//! both valid for an hour. The links are S3 presigned URLs (AWS Signature
//! Version 4, query-string form), which every provider here accepts.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use laravel::http::client;
use laravel::prelude::*;
use laravel::stream::TryStreamExt;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;

/// Who stores the bucket, and what it takes to find it there.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "provider", rename_all = "lowercase")]
pub enum Provider {
    R2 {
        /// The Cloudflare account ID that owns the bucket.
        account_id: String,
    },
    Spaces {
        /// A datacenter such as `nyc3`.
        region: String,
    },
    S3 {
        /// An AWS region such as `us-east-1`.
        region: String,
    },
    /// Any other S3-compatible service (Backblaze B2, Wasabi, MinIO).
    Other {
        /// The endpoint's host, with its port if it isn't 443.
        endpoint: String,
        region: String,
    },
}

impl Provider {
    /// The provider's name, for people.
    pub fn label(&self) -> &str {
        match self {
            Self::R2 { .. } => "Cloudflare R2",
            Self::Spaces { .. } => "DigitalOcean Spaces",
            Self::S3 { .. } => "Amazon S3",
            Self::Other { endpoint, .. } => endpoint,
        }
    }

    /// The region links are signed for.
    fn region(&self) -> &str {
        match self {
            Self::R2 { .. } => "auto",
            Self::Spaces { region } | Self::S3 { region } | Self::Other { region, .. } => region,
        }
    }
}

/// The bucket that carries build bundles and outputs between the droplet and
/// the build machines, and keeps build caches and database backups. Bundles
/// and outputs are deleted after each build.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(from = "Stored")]
pub struct Bucket {
    #[serde(flatten)]
    pub provider: Provider,
    pub name: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

/// A bucket as it's stored. Ones saved when R2 was the only choice don't
/// name a provider.
#[derive(Deserialize)]
struct Stored {
    #[serde(flatten)]
    provider: StoredProvider,
    name: String,
    access_key_id: String,
    secret_access_key: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredProvider {
    Named(Provider),
    R2 { account_id: String },
}

impl From<Stored> for Bucket {
    fn from(stored: Stored) -> Self {
        Self {
            provider: match stored.provider {
                StoredProvider::Named(provider) => provider,
                StoredProvider::R2 { account_id } => Provider::R2 { account_id },
            },
            name: stored.name,
            access_key_id: stored.access_key_id,
            secret_access_key: stored.secret_access_key,
        }
    }
}

/// How long a link stays valid. Builds time out well before this.
const LINK_SECONDS: u64 = 60 * 60;

/// How long a brand-new key may take to work everywhere at its provider.
const NEW_KEY_TRIES: u32 = 10;

impl Bucket {
    /// The bucket's own address, without a scheme. The same bucket has the
    /// same place whatever keys it's used with.
    pub fn place(&self) -> String {
        let (host, base) = self.address();
        format!("{host}{base}")
    }

    /// The host requests go to, and the path the bucket starts at. S3 and
    /// Spaces want the bucket in the host name; R2 and most self-hosted
    /// services take it in the path.
    fn address(&self) -> (String, String) {
        let name = &self.name;
        match &self.provider {
            Provider::R2 { account_id } => (
                format!("{account_id}.r2.cloudflarestorage.com"),
                format!("/{name}"),
            ),
            Provider::Spaces { region } => (
                format!("{name}.{region}.digitaloceanspaces.com"),
                String::new(),
            ),
            Provider::S3 { region } => (format!("{name}.s3.{region}.amazonaws.com"), String::new()),
            Provider::Other { endpoint, .. } => (endpoint.clone(), format!("/{name}")),
        }
    }

    /// A signed URL for `method` (`GET`, `PUT` or `DELETE`) on `key`. An
    /// empty key is the bucket itself.
    pub fn link(&self, method: &str, key: &str) -> String {
        self.link_with(method, key, &[])
    }

    fn link_with(&self, method: &str, key: &str, query: &[(&str, &str)]) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or_default();
        let (host, base) = self.address();
        presign(&Presign {
            method,
            host: &host,
            path: &format!("{base}/{}", encode(key, false)),
            query,
            region: self.provider.region(),
            access_key_id: &self.access_key_id,
            secret_access_key: &self.secret_access_key,
            unix_time: now,
            expires: LINK_SECONDS,
        })
    }

    /// Uploads the file at `path` to `key`.
    pub async fn upload(&self, key: &str, path: &Path) -> laravel::Result<()> {
        client::put(self.link("PUT", key))
            .body_file(path, "application/gzip")
            .timeout(10.minutes())
            .ensure_successful()
            .await?;
        Ok(())
    }

    /// Downloads `key` into the file at `path`, without holding it in memory.
    pub async fn download(&self, key: &str, path: &Path) -> laravel::Result<()> {
        let mut chunks = client::get(self.link("GET", key))
            .timeout(10.minutes())
            .ensure_successful()
            .stream()
            .await?
            .chunks();
        let mut file = std::fs::File::create(path)?;
        while let Some(chunk) = chunks.try_next().await? {
            file.write_all(&chunk)?;
        }
        file.flush()?;
        Ok(())
    }

    /// Up to 1,000 objects under `prefix`, in key order, after the key
    /// `after` (empty for the first page).
    pub async fn list(&self, prefix: &str, after: &str) -> Result<Vec<Object>, String> {
        let provider = self.provider.label();
        let mut query = vec![("list-type", "2"), ("prefix", prefix)];
        if !after.is_empty() {
            query.push(("start-after", after));
        }
        let response = client::get(self.link_with("GET", "", &query))
            .timeout(30.seconds())
            .await
            .map_err(|error| format!("Couldn't reach {provider}: {error}"))?;
        match response.status().as_u16() {
            200..=299 => Ok(objects(&response.text())),
            403 => Err(format!(
                "{provider} doesn't let those keys list the bucket."
            )),
            status => Err(format!("{provider} answered with HTTP {status}.")),
        }
    }

    /// Checks the bucket and keys by writing, reading and deleting a small
    /// file: a key may be allowed only some of those.
    pub async fn verify(&self) -> Result<(), String> {
        let key = "supernova-check.txt";
        let provider = self.provider.label();
        let response = client::put(self.link("PUT", key))
            .body("Supernova checks it can write here.", "text/plain")
            .timeout(20.seconds())
            .await
            .map_err(|error| format!("Couldn't reach {provider}: {error}"))?;
        match response.status().as_u16() {
            200..=299 => {}
            403 => {
                return Err(format!(
                    "{provider} refused those keys. Check them, and that they can read, write and delete objects in this bucket."
                ));
            }
            301 | 307 => return Err("That bucket is in another region.".into()),
            404 => return Err(format!("{provider} has no bucket with that name there.")),
            status => return Err(format!("{provider} answered with HTTP {status}.")),
        }
        let response = client::get(self.link("GET", key))
            .timeout(20.seconds())
            .await
            .map_err(|error| format!("Couldn't reach {provider}: {error}"))?;
        if !response.successful() {
            let _ = self.delete(key).await;
            return Err(format!(
                "Those keys can write but not read: {provider} answered with HTTP {}.",
                response.status().as_u16()
            ));
        }
        // Without permission to delete, clients' source would pile up here.
        self.delete_confirmed(key)
            .await
            .map_err(|error| format!("Those keys can write but not delete: {error}"))
    }

    /// [`verify`](Self::verify) for a key made a moment ago, which may be
    /// refused until it has spread through the provider.
    pub async fn verify_new_key(&self) -> Result<(), String> {
        let mut result = self.verify().await;
        for _ in 1..NEW_KEY_TRIES {
            if result.is_ok() {
                break;
            }
            laravel::task::sleep(1.seconds()).await;
            result = self.verify().await;
        }
        result
    }

    /// Deletes `key`, and says whether the provider confirmed it: a 2xx,
    /// or a 404 for an object that's already gone.
    pub async fn delete_confirmed(&self, key: &str) -> Result<(), String> {
        let provider = self.provider.label();
        let response = client::delete(self.link("DELETE", key))
            .timeout(30.seconds())
            .await
            .map_err(|error| format!("Couldn't reach {provider}: {error}"))?;
        match response.status().as_u16() {
            200..=299 | 404 => Ok(()),
            status => Err(format!("{provider} answered with HTTP {status}.")),
        }
    }

    /// Deletes `key`. A missing key isn't an error.
    pub async fn delete(&self, key: &str) -> laravel::Result<()> {
        client::delete(self.link("DELETE", key))
            .timeout(30.seconds())
            .await?;
        Ok(())
    }
}

/// An object in the bucket.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub key: String,
    pub modified: Timestamp,
}

/// The objects in a ListObjectsV2 answer. Supernova's own keys need no XML
/// unescaping, and an entry that doesn't parse is left out, so nothing is
/// deleted on a guess.
fn objects(xml: &str) -> Vec<Object> {
    let tag = |entry: &str, name: &str| {
        let (_, rest) = entry.split_once(&format!("<{name}>"))?;
        let (value, _) = rest.split_once(&format!("</{name}>"))?;
        Some(value.to_string())
    };
    xml.split("<Contents>")
        .skip(1)
        .filter_map(|entry| {
            Some(Object {
                key: tag(entry, "Key")?,
                modified: tag(entry, "LastModified")?.parse().ok()?,
            })
        })
        .collect()
}

/// What to sign.
pub struct Presign<'a> {
    pub method: &'a str,
    pub host: &'a str,
    /// Already URI-encoded, starting with `/`.
    pub path: &'a str,
    /// Extra query parameters, not encoded.
    pub query: &'a [(&'a str, &'a str)],
    pub region: &'a str,
    pub access_key_id: &'a str,
    pub secret_access_key: &'a str,
    pub unix_time: u64,
    pub expires: u64,
}

/// An S3 presigned URL (Signature Version 4, signed `host` header only, with
/// an unsigned payload).
pub fn presign(request: &Presign) -> String {
    let amz_date = amz_date(request.unix_time);
    let date = &amz_date[..8];
    let scope = format!("{date}/{}/s3/aws4_request", request.region);

    let mut query = vec![
        ("X-Amz-Algorithm", "AWS4-HMAC-SHA256".to_string()),
        (
            "X-Amz-Credential",
            format!("{}/{scope}", request.access_key_id),
        ),
        ("X-Amz-Date", amz_date.clone()),
        ("X-Amz-Expires", request.expires.to_string()),
        ("X-Amz-SignedHeaders", "host".to_string()),
    ];
    query.extend(
        request
            .query
            .iter()
            .map(|(key, value)| (*key, value.to_string())),
    );
    let mut query: Vec<String> = query
        .into_iter()
        .map(|(key, value)| format!("{}={}", encode(key, true), encode(&value, true)))
        .collect();
    query.sort();
    let query = query.join("&");

    let canonical = format!(
        "{}\n{}\n{query}\nhost:{}\n\nhost\nUNSIGNED-PAYLOAD",
        request.method, request.path, request.host
    );
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );

    let signature = sign(
        request.secret_access_key,
        date,
        request.region,
        "s3",
        &to_sign,
    );

    format!(
        "https://{}{}?{query}&X-Amz-Signature={signature}",
        request.host, request.path
    )
}

/// Signs `to_sign` the AWS way (Signature Version 4), for a day, region and
/// service.
pub(crate) fn sign(
    secret_access_key: &str,
    date: &str,
    region: &str,
    service: &str,
    to_sign: &str,
) -> String {
    let mut key = hmac(format!("AWS4{secret_access_key}").as_bytes(), date);
    for part in [region, service, "aws4_request"] {
        key = hmac(&key, part);
    }
    hex::encode(hmac(&key, to_sign))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// S3's URI encoding: everything but unreserved characters, and `/` too
/// when `slash` is set.
pub(crate) fn encode(value: &str, slash: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b'/' if !slash => out.push('/'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `YYYYMMDDTHHMMSSZ` for a Unix time.
pub(crate) fn amz_date(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let seconds = unix % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);

    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example from AWS's "Authenticating Requests: Using Query
    /// Parameters" documentation.
    #[test]
    fn matches_the_aws_presigned_url_example() {
        let url = presign(&Presign {
            method: "GET",
            host: "examplebucket.s3.amazonaws.com",
            path: "/test.txt",
            query: &[],
            region: "us-east-1",
            access_key_id: "AKIAIOSFODNN7EXAMPLE",
            secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            unix_time: 1_369_353_600, // 2013-05-24T00:00:00Z
            expires: 86_400,
        });

        assert!(url.starts_with(
            "https://examplebucket.s3.amazonaws.com/test.txt?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request&X-Amz-Date=20130524T000000Z&X-Amz-Expires=86400&X-Amz-SignedHeaders=host"
        ));
        assert!(url.ends_with(
            "&X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        ));
    }

    #[test]
    fn reads_a_listing() {
        let found = objects(
            "<?xml version=\"1.0\"?><ListBucketResult><Name>builds</Name><Prefix>deployments/</Prefix>\
             <Contents><Key>deployments/7/a/bundle.tar.gz</Key><LastModified>2026-12-20T10:00:00.123Z</LastModified><Size>5</Size></Contents>\
             <Contents><Key>deployments/8/b/scan.json</Key><LastModified>soon</LastModified></Contents>\
             </ListBucketResult>",
        );
        // The entry without a readable date is left out.
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "deployments/7/a/bundle.tar.gz");
        assert_eq!(
            found[0].modified,
            "2026-12-20T10:00:00.123Z".parse().unwrap()
        );
        assert!(objects("<ListBucketResult></ListBucketResult>").is_empty());
    }

    #[test]
    fn formats_dates() {
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(1_797_393_622), "20261216T040022Z");
        assert_eq!(amz_date(951_782_400), "20000229T000000Z");
    }

    fn bucket(provider: Provider) -> Bucket {
        Bucket {
            provider,
            name: "builds".into(),
            access_key_id: "key".into(),
            secret_access_key: "secret".into(),
        }
    }

    #[test]
    fn each_provider_has_its_own_address_and_region() {
        let link = |provider| bucket(provider).link("PUT", "deployments/7/source.tar.gz");
        let region = |link: &str, region: &str| {
            assert!(
                link.contains(&format!("%2F{region}%2Fs3%2Faws4_request")),
                "{link}"
            );
        };

        let r2 = link(Provider::R2 {
            account_id: "acct".into(),
        });
        assert!(r2.starts_with(
            "https://acct.r2.cloudflarestorage.com/builds/deployments/7/source.tar.gz?"
        ));
        region(&r2, "auto");

        let spaces = link(Provider::Spaces {
            region: "nyc3".into(),
        });
        assert!(spaces.starts_with(
            "https://builds.nyc3.digitaloceanspaces.com/deployments/7/source.tar.gz?"
        ));
        region(&spaces, "nyc3");

        let s3 = link(Provider::S3 {
            region: "eu-west-1".into(),
        });
        assert!(
            s3.starts_with(
                "https://builds.s3.eu-west-1.amazonaws.com/deployments/7/source.tar.gz?"
            )
        );
        region(&s3, "eu-west-1");

        let other = link(Provider::Other {
            endpoint: "minio.example.com:9000".into(),
            region: "us-east-1".into(),
        });
        assert!(
            other.starts_with("https://minio.example.com:9000/builds/deployments/7/source.tar.gz?")
        );
        region(&other, "us-east-1");
    }

    #[test]
    fn reads_buckets_saved_when_r2_was_the_only_choice() {
        let old = serde_json::json!({
            "account_id": "acct", "name": "builds",
            "access_key_id": "key", "secret_access_key": "secret",
        });
        let r2 = bucket(Provider::R2 {
            account_id: "acct".into(),
        });
        assert_eq!(serde_json::from_value::<Bucket>(old).unwrap(), r2);

        // And everything saved now reads back as it was.
        for bucket in [
            r2,
            bucket(Provider::Spaces {
                region: "nyc3".into(),
            }),
            bucket(Provider::Other {
                endpoint: "minio.example.com".into(),
                region: "us-east-1".into(),
            }),
        ] {
            let saved = serde_json::to_value(&bucket).unwrap();
            assert_eq!(serde_json::from_value::<Bucket>(saved).unwrap(), bucket);
        }
    }
}
