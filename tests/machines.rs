mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use app::integrations;
use app::machines::ec2::Aws;
use app::machines::ssh::Server;
use app::machines::{self, AlwaysOn, Choice, Machine};
use app::microvm::Settings;
use app::models::{Role, User};
use base64::Engine;
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::update;
use laravel::process::{self, Invocation};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn admin() -> laravel::Result<User> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        is_admin: true,
        current_team_id: Some(team.id),
    })
    .await?;
    Ok(user)
}

/// ssh-keygen writes a key, and ssh does what a machine with Docker would.
fn fake_ssh() -> process::ProcessFake {
    process::fake()
        .with("ssh-keygen *", |run: &Invocation| {
            let path = run.arguments().last().unwrap().to_str().unwrap();
            std::fs::write(path, "PRIVATE KEY\n").unwrap();
            std::fs::write(format!("{path}.pub"), "ssh-ed25519 AAAA supernova\n").unwrap();
            process::result()
        })
        .with("ssh-keyscan *", "build.example.com ssh-ed25519 HOSTKEY\n")
        .with("ssh *", |run: &Invocation| {
            assert!(!run.command().contains("signed-link"), "{}", run.command());
            let command = run.arguments().last().unwrap().to_str().unwrap();
            if command.contains("sn-poll") {
                process::result()
                    .output(base64::engine::general_purpose::STANDARD.encode("0\nBuild finished\n"))
            } else {
                process::result()
            }
        })
        .prevent_stray_processes()
}

/// A DigitalOcean account whose droplets get an address on the second look.
fn fake_droplets(log: &Arc<Mutex<Vec<String>>>) -> client::HttpFake {
    let log = Arc::clone(log);
    let looks = Mutex::new(0);
    client::fake()
        .with("api.digitalocean.com/v2/*", move |request: &Request| {
            let path = request
                .url()
                .trim_start_matches("https://api.digitalocean.com/v2")
                .to_string();
            log.lock()
                .unwrap()
                .push(format!("{} {path}", request.method()));
            match (request.method(), path.as_str()) {
                (&Method::GET, "/sizes?per_page=200") => client::response().json(json!({
                    "sizes": [{ "slug": "s-2vcpu-4gb", "regions": ["nyc3"] }],
                })),
                (&Method::GET, path) if path.starts_with("/account/keys/") => {
                    client::response().status(404)
                }
                (&Method::POST, "/account/keys") => client::response().status(201),
                (&Method::POST, "/droplets") => {
                    let body: Value = request.json().expect("JSON body");
                    assert_eq!(body["size"], "s-2vcpu-4gb");
                    let user_data = body["user_data"].as_str().unwrap();
                    assert!(user_data.contains("- ssh-ed25519 AAAA supernova"));
                    client::response()
                        .status(202)
                        .json(json!({ "droplet": { "id": 7 } }))
                }
                (&Method::GET, "/droplets/7") => {
                    let mut looks = looks.lock().unwrap();
                    *looks += 1;
                    let networks = match *looks {
                        1 => json!([]),
                        _ => json!([
                            { "type": "private", "ip_address": "10.0.0.2" },
                            { "type": "public", "ip_address": "203.0.113.7" },
                        ]),
                    };
                    client::response()
                        .json(json!({ "droplet": { "id": 7, "networks": { "v4": networks } } }))
                }
                (&Method::DELETE, "/droplets/7") => client::response().status(204),
                _ => client::response()
                    .json(json!({ "droplets": [], "ssh_keys": [], "microvms": [] })),
            }
        })
        .prevent_stray_requests()
}

fn droplet(always_on: bool) -> Choice {
    Choice::Droplet {
        region: "nyc3".into(),
        size: "s-2vcpu-4gb".into(),
        always_on,
    }
}

fn environment() -> BTreeMap<String, String> {
    BTreeMap::from([("SN_SOURCE_URL".into(), "https://bucket/signed-link".into())])
}

#[laravel::test]
async fn a_build_gets_a_droplet_that_is_deleted_after(_app: Application) -> laravel::Result<()> {
    integrations::save(&Settings::with_token("do-token"), None).await?;
    let processes = fake_ssh();
    let calls = Arc::default();
    let _http = fake_droplets(&calls);

    let mut machine = Machine::create(&droplet(false), "sn-build-1", &environment()).await?;
    assert!(!machine.start_build().await?, "no address yet");
    assert!(machine.start_build().await?);
    let progress = machine.poll(0).await?;
    assert_eq!(progress.exit_code, Some(0));
    assert_eq!(progress.log, b"Build finished\n");
    machine.finish().await?;

    let calls = calls.lock().unwrap();
    assert!(calls.contains(&"POST /account/keys".to_string()));
    assert_eq!(calls.last().unwrap(), "DELETE /droplets/7");
    // Signed links reach the machine on standard input, never on a command
    // line, and the connection checks the host key we gave it.
    processes.assert_ran_where(|run: &Invocation| {
        run.command().contains("docker run")
            && run.command().contains("203.0.113.7")
            && run.command().contains("StrictHostKeyChecking=yes")
            && String::from_utf8_lossy(run.input().unwrap_or_default()).contains("signed-link")
    });

    Ok(())
}

#[laravel::test]
async fn an_always_on_droplet_is_made_once_and_deleted_when_it_is_not_needed(
    app: Application,
) -> laravel::Result<()> {
    let user = admin().await?;
    integrations::save(&Settings::with_token("do-token"), None).await?;
    let _processes = fake_ssh();
    let calls = Arc::default();
    let _http = fake_droplets(&calls);
    let count = |call: &str| {
        let calls: &Mutex<Vec<String>> = &calls;
        calls.lock().unwrap().iter().filter(|c| *c == call).count()
    };

    let mut form = json!({
        "kind": "droplet", "region": "nyc3", "size": "s-2vcpu-4gb", "always_on": true,
    });
    app.put("/settings/integrations/machine")
        .acting_as(&user)
        .json(form.clone())
        .await
        .assert_redirect();
    assert_eq!(machines::current().await?, Some(droplet(true)));
    // It starts right away, and every build shares it.
    for name in ["sn-build-1", "sn-build-2"] {
        let machine = Machine::create(&droplet(true), name, &environment()).await?;
        machine.finish().await?;
    }
    assert_eq!(count("POST /droplets"), 1);
    assert_eq!(count("DELETE /droplets/7"), 0);

    form["region"] = json!("sfo3");
    app.put("/settings/integrations/machine")
        .acting_as(&user)
        .json(form)
        .await
        .assert_invalid(&["kind"]);

    // Removing DigitalOcean deletes the droplet while the token still can.
    app.delete("/settings/integrations/digitalocean/connection")
        .acting_as(&user)
        .await
        .assert_redirect();
    assert_eq!(count("DELETE /droplets/7"), 1);
    assert!(integrations::get::<AlwaysOn>().await?.is_none());
    assert_eq!(machines::current().await?, None);

    Ok(())
}

#[laravel::test]
async fn a_build_gets_an_ec2_instance_that_is_deleted_after(
    _app: Application,
) -> laravel::Result<()> {
    let aws = Aws {
        access_key_id: "AKIAEXAMPLE".into(),
        secret_access_key: "secret".into(),
        region: "us-east-1".into(),
    };
    integrations::save(&aws, None).await?;
    let _processes = fake_ssh();
    let actions: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&actions);
    let _http = client::fake()
        .with("ec2.us-east-1.amazonaws.com/*", move |request: &Request| {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let action = body["Action=".len()..].split('&').next().unwrap().to_string();
            seen.lock().unwrap().push(action.clone());
            let refuse = |code: &str| {
                client::response().status(412).body(format!(
                    "<Response><Errors><Error><Code>{code}</Code><Message>no</Message></Error></Errors></Response>"
                ))
            };
            match action.as_str() {
                "RunInstances" if body.contains("DryRun=true") => refuse("DryRunOperation"),
                "RunInstances" => {
                    assert!(body.contains("SecurityGroupId.1=sg-1"));
                    assert!(body.contains("InstanceInitiatedShutdownBehavior=terminate"));
                    client::response().body("<r><instanceId>i-1</instanceId></r>")
                }
                "CreateSecurityGroup" => client::response().body("<r><groupId>sg-1</groupId></r>"),
                "DescribeInstances" => client::response().body(
                    "<r><instanceId>i-1</instanceId><instanceState><name>running</name></instanceState><ipAddress>203.0.113.8</ipAddress></r>",
                ),
                _ => client::response().body("<r></r>"),
            }
        })
        .prevent_stray_requests();

    let choice = Choice::Ec2 {
        size: "c7i.large".into(),
        always_on: false,
    };
    assert_eq!(choice.verify().await, Ok(()));
    let mut machine = Machine::create(&choice, "sn-build-1", &environment()).await?;
    assert!(machine.start_build().await?);
    machine.finish().await?;

    assert_eq!(
        *actions.lock().unwrap(),
        [
            "RunInstances",
            "DescribeSecurityGroups",
            "CreateSecurityGroup",
            "AuthorizeSecurityGroupIngress",
            "RunInstances",
            "DescribeInstances",
            "TerminateInstances",
        ]
    );

    Ok(())
}

#[laravel::test]
async fn a_server_is_remembered_by_its_host_key(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let _processes = fake_ssh();

    app.put("/settings/integrations/machine")
        .acting_as(&user)
        .json(json!({
            "kind": "server", "address": "build.example.com", "user": "deploy", "always_on": false,
        }))
        .await
        .assert_redirect();
    assert_eq!(
        machines::current().await?,
        Some(Choice::Server(Server {
            address: "build.example.com".into(),
            port: 22,
            user: "deploy".into(),
            host_key: "ssh-ed25519 HOSTKEY".into(),
        }))
    );
    // Settings shows the key to authorize, never the private one.
    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("ssh-ed25519 AAAA supernova")
        .assert_dont_see("PRIVATE KEY");

    // Without its provider, a choice is refused.
    app.put("/settings/integrations/machine")
        .acting_as(&user)
        .json(json!({ "kind": "ec2", "size": "c7i.large", "always_on": false }))
        .await
        .assert_invalid(&["kind"]);

    Ok(())
}

#[laravel::test]
async fn an_admin_picks_this_server_for_builds(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    app.put("/settings/integrations/machine")
        .acting_as(&user)
        .json(json!({ "kind": "local", "always_on": true }))
        .await
        .assert_redirect();
    assert_eq!(machines::current().await?, Some(Choice::Local));
    Ok(())
}
