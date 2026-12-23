//! Amazon EC2 instances as build machines, through EC2's Query API.

use base64::Engine;
use laravel::http::client;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Vm;
use crate::integrations::{FromEnv, Service};
use crate::storage::{amz_date, encode, sign};

/// Amazon Linux with Docker installed: the image AWS keeps for ECS, looked
/// up in Systems Manager when an instance starts.
const IMAGE: &str =
    "resolve:ssm:/aws/service/ecs/optimized-ami/amazon-linux-2023/recommended/image_id";

/// The security group that lets Supernova reach its machines over SSH.
const GROUP: &str = "supernova-build";

/// The AWS integration: an IAM user's key, and where to start instances.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Aws {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub region: String,
}

impl Service for Aws {
    const NAME: &'static str = "aws";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// An error EC2 answered with.
#[derive(Debug)]
struct Refused {
    code: String,
    message: String,
}

/// Creates and deletes instances of one type.
#[derive(Clone)]
pub struct Ec2 {
    aws: Aws,
    size: String,
}

impl Ec2 {
    pub fn new(aws: Aws, size: &str) -> Self {
        Self {
            aws,
            size: size.into(),
        }
    }

    /// Calls `action` and returns its XML answer.
    async fn call(
        &self,
        action: &str,
        params: &[(&str, &str)],
    ) -> laravel::Result<Result<String, Refused>> {
        let host = format!("ec2.{}.amazonaws.com", self.aws.region);
        let body = [("Action", action), ("Version", "2016-11-15")]
            .iter()
            .chain(params)
            .map(|(name, value)| format!("{}={}", encode(name, true), encode(value, true)))
            .collect::<Vec<_>>()
            .join("&");
        let now = amz_date(laravel::now().timestamp().as_second().unsigned_abs());
        let response = client::post(format!("https://{host}/"))
            .header("x-amz-date", &now)
            .header(
                "authorization",
                authorization(&self.aws, &host, &now, &body),
            )
            .body(body, "application/x-www-form-urlencoded; charset=utf-8")
            .timeout(30.seconds())
            .await?;
        let text = response.text().into_owned();
        if response.successful() {
            return Ok(Ok(text));
        }
        Ok(Err(Refused {
            code: tag(&text, "Code").unwrap_or_else(|| format!("HTTP {}", response.status())),
            message: tag(&text, "Message").unwrap_or_default(),
        }))
    }

    /// `call`, where being refused is an error.
    async fn must(&self, action: &str, params: &[(&str, &str)]) -> laravel::Result<String> {
        self.call(action, params).await?.map_err(|refused| {
            laravel::Error::msg(format!(
                "EC2 refused {action} ({}): {}",
                refused.code, refused.message
            ))
        })
    }

    /// The security group's ID, creating the group the first time.
    async fn group(&self) -> laravel::Result<String> {
        let find = [("Filter.1.Name", "group-name"), ("Filter.1.Value.1", GROUP)];
        let found = self.must("DescribeSecurityGroups", &find).await?;
        if let Some(id) = tag(&found, "groupId") {
            return Ok(id);
        }
        let created = self
            .call(
                "CreateSecurityGroup",
                &[
                    ("GroupName", GROUP),
                    ("GroupDescription", "SSH to Supernova build machines"),
                ],
            )
            .await?;
        let id = match created {
            Ok(xml) => tag(&xml, "groupId"),
            // Another build was first.
            Err(refused) if refused.code == "InvalidGroup.Duplicate" => tag(
                &self.must("DescribeSecurityGroups", &find).await?,
                "groupId",
            ),
            Err(refused) => {
                return Err(laravel::Error::msg(format!(
                    "EC2 couldn't create a security group: {}",
                    refused.message
                )));
            }
        }
        .ok_or_else(|| laravel::Error::msg("EC2's answer had no security group in it."))?;
        let allowed = self
            .call(
                "AuthorizeSecurityGroupIngress",
                &[
                    ("GroupId", &id),
                    ("IpPermissions.1.IpProtocol", "tcp"),
                    ("IpPermissions.1.FromPort", "22"),
                    ("IpPermissions.1.ToPort", "22"),
                    ("IpPermissions.1.IpRanges.1.CidrIp", "0.0.0.0/0"),
                ],
            )
            .await?;
        match allowed {
            Err(refused) if refused.code != "InvalidPermission.Duplicate" => {
                Err(laravel::Error::msg(format!(
                    "EC2 couldn't allow SSH to build machines: {}",
                    refused.message
                )))
            }
            _ => Ok(id),
        }
    }

    pub async fn create(
        &self,
        name: &str,
        machine_tag: &str,
        user_data: &str,
    ) -> laravel::Result<String> {
        let group = self.group().await?;
        let user_data = base64::engine::general_purpose::STANDARD.encode(user_data);
        let mut params = self.instance();
        params.extend([
            ("UserData", user_data.as_str()),
            ("NetworkInterface.1.DeviceIndex", "0"),
            ("NetworkInterface.1.AssociatePublicIpAddress", "true"),
            ("NetworkInterface.1.SecurityGroupId.1", group.as_str()),
            // An instance that shuts itself down is gone, not just stopped.
            ("InstanceInitiatedShutdownBehavior", "terminate"),
            // Builds run in containers, one hop further than this allows, so
            // they can't read the instance's metadata.
            ("MetadataOptions.HttpTokens", "required"),
            ("MetadataOptions.HttpPutResponseHopLimit", "1"),
            ("TagSpecification.1.ResourceType", "instance"),
            ("TagSpecification.1.Tag.1.Key", "Name"),
            ("TagSpecification.1.Tag.1.Value", name),
            ("TagSpecification.1.Tag.2.Key", machine_tag),
            ("TagSpecification.1.Tag.2.Value", "true"),
        ]);
        let xml = self.must("RunInstances", &params).await?;
        tag(&xml, "instanceId")
            .ok_or_else(|| laravel::Error::msg("EC2's answer had no instance in it."))
    }

    fn instance(&self) -> Vec<(&str, &str)> {
        vec![
            ("ImageId", IMAGE),
            ("InstanceType", &self.size),
            ("MinCount", "1"),
            ("MaxCount", "1"),
        ]
    }

    pub async fn find(&self, id: &str) -> laravel::Result<Option<Vm>> {
        let answer = self
            .call("DescribeInstances", &[("InstanceId.1", id)])
            .await?;
        match answer {
            Ok(xml) => Ok(instances(&xml).pop()),
            // Also for the first moments after it's created.
            Err(refused) if refused.code == "InvalidInstanceID.NotFound" => Ok(None),
            Err(refused) => Err(laravel::Error::msg(format!(
                "EC2 couldn't find the build machine: {}",
                refused.message
            ))),
        }
    }

    pub async fn tagged(&self, machine_tag: &str) -> laravel::Result<Vec<Vm>> {
        let xml = self
            .must(
                "DescribeInstances",
                &[
                    ("Filter.1.Name", "tag-key"),
                    ("Filter.1.Value.1", machine_tag),
                ],
            )
            .await?;
        Ok(instances(&xml))
    }

    pub async fn delete(&self, id: &str) -> laravel::Result<()> {
        match self
            .call("TerminateInstances", &[("InstanceId.1", id)])
            .await?
        {
            Err(refused) if refused.code != "InvalidInstanceID.NotFound" => {
                Err(laravel::Error::msg(format!(
                    "EC2 couldn't delete the build machine: {}",
                    refused.message
                )))
            }
            _ => Ok(()),
        }
    }

    /// Checks the key, and that it works in the region.
    pub async fn verify_key(&self) -> Result<(), String> {
        match self
            .call(
                "DescribeInstances",
                &[("Filter.1.Name", "tag-key"), ("Filter.1.Value.1", GROUP)],
            )
            .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(refused)) => Err(explain(&refused)),
            Err(error) => Err(format!("Couldn't reach EC2 in that region: {error}")),
        }
    }

    /// Asks EC2 whether it would start this instance, without starting it.
    pub async fn verify(&self) -> Result<(), String> {
        let mut params = self.instance();
        params.push(("DryRun", "true"));
        match self.call("RunInstances", &params).await {
            Ok(Err(refused)) if refused.code == "DryRunOperation" => Ok(()),
            Ok(Err(refused)) => Err(explain(&refused)),
            Ok(Ok(_)) => Err("EC2 gave an unexpected answer.".into()),
            Err(error) => Err(format!("Couldn't reach EC2: {error}")),
        }
    }
}

fn explain(refused: &Refused) -> String {
    match refused.code.as_str() {
        "AuthFailure" | "InvalidClientTokenId" | "SignatureDoesNotMatch" => {
            "AWS didn't accept that key.".into()
        }
        "UnauthorizedOperation" => {
            "That key isn't allowed to manage EC2 instances. The policy it needs is in Supernova's README."
                .into()
        }
        code => format!("EC2 refused ({code}): {}", refused.message),
    }
}

/// The `Authorization` header for a POST of `body` to `host` (Signature
/// Version 4).
fn authorization(aws: &Aws, host: &str, now: &str, body: &str) -> String {
    let date = &now[..8];
    let scope = format!("{date}/{}/ec2/aws4_request", aws.region);
    let canonical = format!(
        "POST\n/\n\nhost:{host}\nx-amz-date:{now}\n\nhost;x-amz-date\n{}",
        hex::encode(Sha256::digest(body.as_bytes()))
    );
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{now}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    let signature = sign(&aws.secret_access_key, date, &aws.region, "ec2", &to_sign);
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders=host;x-amz-date, Signature={signature}",
        aws.access_key_id
    )
}

/// The text of the first `<name>` in `xml`.
fn tag(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(xml[start..end].to_string())
}

/// The instances in a `DescribeInstances` answer that aren't gone.
fn instances(xml: &str) -> Vec<Vm> {
    // Each instance starts with its ID, which nothing else in the answer
    // comes before.
    let mut starts: Vec<usize> = xml
        .match_indices("<instanceId>")
        .map(|(at, _)| at)
        .collect();
    starts.push(xml.len());
    starts
        .windows(2)
        .map(|range| &xml[range[0]..range[1]])
        .filter(|one| {
            let state = tag(one, "instanceState").and_then(|state| tag(&state, "name"));
            !matches!(state.as_deref(), Some("shutting-down" | "terminated"))
        })
        .filter_map(|one| {
            Some(Vm {
                id: tag(one, "instanceId")?,
                address: tag(one, "ipAddress"),
                created_at: tag(one, "launchTime")
                    .and_then(|at| at.parse::<Timestamp>().ok())
                    .map(|at| at.as_second()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_instances_and_skips_ones_that_are_gone() {
        let xml = r#"<DescribeInstancesResponse><reservationSet><item><instancesSet><item>
            <instanceId>i-1</instanceId><instanceState><code>16</code><name>running</name></instanceState>
            <privateIpAddress>10.0.0.4</privateIpAddress><ipAddress>203.0.113.7</ipAddress>
            <launchTime>2026-12-23T08:00:00.000Z</launchTime></item></instancesSet></item>
            <item><instancesSet><item><instanceId>i-2</instanceId>
            <instanceState><code>48</code><name>terminated</name></instanceState>
            <launchTime>2026-12-23T07:00:00.000Z</launchTime></item></instancesSet></item>
            <item><instancesSet><item><instanceId>i-3</instanceId>
            <instanceState><code>0</code><name>pending</name></instanceState>
            </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"#;
        assert_eq!(
            instances(xml),
            [
                Vm {
                    id: "i-1".into(),
                    address: Some("203.0.113.7".into()),
                    created_at: Some(1_798_012_800),
                },
                Vm {
                    id: "i-3".into(),
                    address: None,
                    created_at: None,
                },
            ]
        );
    }

    /// The signature was computed by botocore for the same request.
    #[test]
    fn signs_requests_like_the_aws_sdk() {
        let aws = Aws {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            region: "us-east-1".into(),
        };
        assert_eq!(
            authorization(
                &aws,
                "ec2.us-east-1.amazonaws.com",
                "20261223T080000Z",
                "Action=DescribeInstances&Version=2016-11-15"
            ),
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261223/us-east-1/ec2/aws4_request, SignedHeaders=host;x-amz-date, Signature=62e96c8f8ccdef8bd2e250302415d624e71681d0588668167a81986a7f6280af"
        );
    }
}
