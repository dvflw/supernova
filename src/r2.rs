//! Short-lived signed links to a Cloudflare R2 bucket.
//!
//! Build MicroVMs have no credentials of their own: Supernova hands each one
//! a link to download its source bundle and a link to upload its output,
//! both valid for an hour. R2 speaks the S3 API, so these are S3 presigned
//! URLs (AWS Signature Version 4, query-string form).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use laravel::http::client;
use laravel::prelude::*;
use laravel::stream::TryStreamExt;
use sha2::{Digest, Sha256};
use std::io::Write;

/// The bucket that carries build bundles and outputs between the droplet and
/// the MicroVMs. Objects are deleted after each build.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Bucket {
    /// The Cloudflare account ID that owns the bucket.
    pub account_id: String,
    pub name: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

/// How long a link stays valid. Builds time out well before this.
const LINK_SECONDS: u64 = 60 * 60;

impl Bucket {
    fn host(&self) -> String {
        format!("{}.r2.cloudflarestorage.com", self.account_id)
    }

    /// A signed URL for `method` (`GET`, `PUT` or `DELETE`) on `key`.
    pub fn link(&self, method: &str, key: &str) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or_default();
        presign(&Presign {
            method,
            host: &self.host(),
            path: &format!("/{}/{}", self.name, encode(key, false)),
            region: "auto",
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
            .timeout(2.minutes())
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

    /// Checks the bucket and keys by writing, reading and deleting a small
    /// file: everything a build does.
    pub async fn verify(&self) -> Result<(), String> {
        let key = "supernova-check.txt";
        let response = client::put(self.link("PUT", key))
            .body("Supernova checks it can write here.", "text/plain")
            .timeout(20.seconds())
            .await
            .map_err(|error| format!("Couldn't reach R2: {error}"))?;
        match response.status().as_u16() {
            200..=299 => {}
            403 => {
                return Err(
                    "R2 refused those keys. Check them, and that the token has Object Read & Write on this bucket."
                        .into(),
                );
            }
            404 => return Err("There's no bucket with that name in this account.".into()),
            status => return Err(format!("R2 answered with HTTP {status}.")),
        }

        let read = client::get(self.link("GET", key))
            .timeout(20.seconds())
            .await
            .map_err(|error| format!("Couldn't reach R2: {error}"))?
            .status()
            .as_u16();
        let deleted = self.delete_confirmed(key).await;
        if !(200..=299).contains(&read) {
            return Err(format!(
                "Those keys can write to the bucket but not read from it (HTTP {read}). Give the token Object Read & Write on this bucket."
            ));
        }
        deleted.map_err(|error| {
            format!(
                "Those keys can't delete files from the bucket. {error} Give the token Object Read & Write on this bucket."
            )
        })
    }

    /// Deletes `key`, and says whether R2 confirmed it: a 2xx, or a 404 for
    /// an object that's already gone.
    pub async fn delete_confirmed(&self, key: &str) -> Result<(), String> {
        let response = client::delete(self.link("DELETE", key))
            .timeout(30.seconds())
            .await
            .map_err(|error| format!("Couldn't reach R2: {error}"))?;
        match response.status().as_u16() {
            200..=299 | 404 => Ok(()),
            status => Err(format!("R2 answered with HTTP {status}.")),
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

/// What to sign.
pub struct Presign<'a> {
    pub method: &'a str,
    pub host: &'a str,
    /// Already URI-encoded, starting with `/`.
    pub path: &'a str,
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

    let mut query = [
        ("X-Amz-Algorithm", "AWS4-HMAC-SHA256".to_string()),
        (
            "X-Amz-Credential",
            format!("{}/{scope}", request.access_key_id),
        ),
        ("X-Amz-Date", amz_date.clone()),
        ("X-Amz-Expires", request.expires.to_string()),
        ("X-Amz-SignedHeaders", "host".to_string()),
    ]
    .map(|(key, value)| format!("{}={}", encode(key, true), encode(&value, true)));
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

    let mut key = hmac(
        format!("AWS4{}", request.secret_access_key).as_bytes(),
        date,
    );
    for part in [request.region, "s3", "aws4_request"] {
        key = hmac(&key, part);
    }
    let signature = hex::encode(hmac(&key, &to_sign));

    format!(
        "https://{}{}?{query}&X-Amz-Signature={signature}",
        request.host, request.path
    )
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// S3's URI encoding: everything but unreserved characters, and `/` too
/// when `slash` is set.
fn encode(value: &str, slash: bool) -> String {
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
fn amz_date(unix: u64) -> String {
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
    fn formats_dates() {
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(1_797_393_622), "20261216T040022Z");
        assert_eq!(amz_date(951_782_400), "20000229T000000Z");
    }

    #[test]
    fn keys_keep_their_slashes() {
        let bucket = Bucket {
            account_id: "acct".into(),
            name: "builds".into(),
            access_key_id: "key".into(),
            secret_access_key: "secret".into(),
        };
        assert!(
            bucket
                .link("PUT", "deployments/7/source.tar.gz")
                .starts_with(
                    "https://acct.r2.cloudflarestorage.com/builds/deployments/7/source.tar.gz?"
                )
        );
    }
}
