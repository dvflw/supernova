//! The part of setup that comes before there's a database: `deploy/setup.sh`
//! runs this program with `SETUP_DIR` set, and it then only serves the
//! installer's pages. They take the one-time code, the dashboard's address,
//! and where Supernova keeps its data and jobs.
//!
//! Nothing here can change the server. An answer is a small file in
//! `requests/`, which the script on the server checks again, acts on, and
//! reports about in `status/`, which this program can only read.

use std::net::IpAddr;
use std::path::PathBuf;

use laravel::config::database::ConnectionConfig;
use laravel::db::{self, DatabaseManager};
use laravel::prelude::*;
use ring::digest;
use serde::Serialize;

/// The folder shared with `setup.sh`, on a server that isn't set up yet.
#[derive(Clone, Debug, Default)]
pub struct SetupDir(pub Option<PathBuf>);

/// The code that the first account needs, from `.env`. Servers set up before
/// it existed have none.
#[derive(Clone, Debug, Default)]
pub struct SetupCode(pub Option<String>);

impl SetupCode {
    pub fn accepts(&self, code: &str) -> bool {
        self.0
            .as_ref()
            .is_none_or(|ours| fingerprint(ours) == fingerprint(code))
    }
}

/// A code's SHA-256, without the dashes and case that people may lose.
/// Comparing these says nothing about how close a guess was.
pub fn fingerprint(code: &str) -> String {
    let code: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    hex::encode(digest::digest(&digest::SHA256, code.as_bytes()))
}

/// The newest Postgres that the `pg_dump` in our image can back up.
const NEWEST_POSTGRES: i32 = 17;
const OLDEST_POSTGRES: i32 = 14;

pub struct Installer {
    dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Address {
    pub host: String,
    /// `working`, `ready` or `failed`.
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub name: String,
    /// `running`, `done` or `failed`.
    pub state: String,
}

impl Installer {
    pub fn current() -> Option<Self> {
        let dir = laravel::config().section::<SetupDir>().0.clone()?;
        Some(Self { dir })
    }

    /// One of the script's files, or nothing while it isn't there.
    async fn status(&self, name: &str) -> String {
        tokio::fs::read_to_string(self.dir.join("status").join(name))
            .await
            .unwrap_or_default()
    }

    pub async fn accepts(&self, code: &str) -> bool {
        let ours = self.status("code").await;
        !ours.trim().is_empty() && ours.trim() == fingerprint(code)
    }

    /// The server's own address, which the domain has to point at.
    pub async fn server(&self) -> Option<IpAddr> {
        self.status("server").await.trim().parse().ok()
    }

    pub async fn address(&self) -> Option<Address> {
        let file = self.status("address").await;
        let (host, state) = file.trim().split_once(' ')?;
        Some(Address {
            host: host.into(),
            state: state.into(),
        })
    }

    /// Whether an earlier launch began to fill the database at `url`, so it
    /// may have our tables by now.
    pub async fn began_with(&self, url: &str) -> bool {
        let place = place(url);
        let databases = self.status("databases").await;
        databases.lines().any(|line| line == place)
    }

    /// What the launch has done so far, in order.
    pub async fn steps(&self) -> Vec<Step> {
        steps(&self.status("progress").await)
    }

    /// Why the launch stopped.
    pub async fn error(&self) -> Option<String> {
        let error = self.status("error").await;
        let error = error.trim();
        (!error.is_empty()).then(|| error.to_string())
    }

    /// The answer the script hasn't finished with yet: `address` or `launch`.
    pub async fn asked(&self) -> Option<&'static str> {
        for name in ["launch", "address"] {
            let file = self.dir.join("requests").join(name);
            if tokio::fs::try_exists(file).await.unwrap_or(false) {
                return Some(name);
            }
        }
        None
    }

    /// Hands an answer to the script, all of it at once.
    async fn ask(&self, name: &str, answer: &str) -> laravel::Result<()> {
        let requests = self.dir.join("requests");
        let partial = requests.join(format!(".{name}"));
        tokio::fs::write(&partial, answer).await?;
        tokio::fs::rename(&partial, requests.join(name)).await?;
        Ok(())
    }

    pub async fn use_address(&self, host: &str) -> laravel::Result<()> {
        self.ask("address", &format!("{host}\n")).await
    }

    pub async fn launch(&self, answers: &Answers) -> laravel::Result<()> {
        self.ask("launch", &answers.to_file()).await
    }
}

/// A database URL's host and name, as `place` in `setup.sh` has it.
fn place(url: &str) -> &str {
    let place = url.rsplit_once('@').map_or(url, |(_, place)| place);
    place.split_once('?').map_or(place, |(place, _)| place)
}

fn steps(file: &str) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    for line in file.lines() {
        let Some((name, state)) = line.split_once(' ') else {
            continue;
        };
        match steps.iter_mut().find(|step| step.name == name) {
            Some(step) => step.state = state.into(),
            None => steps.push(Step {
                name: name.into(),
                state: state.into(),
            }),
        }
    }
    steps
}

/// Where Supernova keeps its own data and jobs.
#[derive(Clone, Debug, PartialEq)]
pub struct Answers {
    /// An existing Postgres, or `None` to run one here.
    pub database: Option<String>,
    pub redis: bool,
}

impl Answers {
    fn to_file(&self) -> String {
        format!(
            "database={}\nqueue={}\n",
            self.database.as_deref().unwrap_or("local"),
            if self.redis { "redis" } else { "database" }
        )
    }
}

/// Checks the form of a Postgres URL. It ends up in `.env`, where quotes,
/// spaces and `$` mean something else, so those have to be percent-encoded.
pub fn check_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))
        .ok_or("Start with postgres://, then user:password@host/database.")?;
    if !rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._~%:/?@&=+,!*()[]".contains(c))
    {
        return Err(
            "Percent-encode the special characters in the password, such as %24 for $.".into(),
        );
    }
    let (login, place) = rest
        .rsplit_once('@')
        .ok_or("Add the user and password, as in user:password@host.")?;
    let (host, database) = place
        .split_once('/')
        .ok_or("Add the database's name after the host, as in host/supernova.")?;
    if login.is_empty() || host.is_empty() || database.split('?').next() == Some("") {
        return Err("Use the form postgres://user:password@host/database.".into());
    }
    Ok(())
}

/// Checks that Supernova can use the Postgres at `url`. It has to be empty,
/// unless this install already `began` to fill it.
pub async fn check_database(url: &str, began: bool) -> laravel::Result<Result<(), String>> {
    if let Err(why) = check_url(url) {
        return Ok(Err(why));
    }
    let manager = laravel::resolve::<DatabaseManager>().await?;
    let config = ConnectionConfig::new(url)
        .max_connections(1)
        .acquire_timeout(10.seconds());
    let database = match manager.connect(config) {
        Ok(database) => database,
        Err(error) => return Ok(Err(format!("Couldn't connect: {error}"))),
    };
    let version = db::query!(
        database,
        "SELECT current_setting('server_version_num')::int"
    )
    .scalar::<i32>()
    .await;
    let version = match version {
        Ok(version) => version.unwrap_or_default() / 10_000,
        Err(error) => return Ok(Err(format!("Couldn't connect: {error}"))),
    };
    if !(OLDEST_POSTGRES..=NEWEST_POSTGRES).contains(&version) {
        return Ok(Err(format!(
            "This is Postgres {version}. Supernova works with {OLDEST_POSTGRES} to {NEWEST_POSTGRES}."
        )));
    }
    let may_create = db::query!(
        database,
        "SELECT has_schema_privilege(current_schema(), 'CREATE')"
    )
    .scalar::<bool>()
    .await?;
    if may_create != Some(true) {
        return Ok(Err(
            "This user can't create tables. Make it the database's owner.".into(),
        ));
    }
    if began {
        return Ok(Ok(()));
    }
    let tables = db::query!(
        database,
        "SELECT count(*) FROM information_schema.tables WHERE table_schema = current_schema()"
    )
    .scalar::<i64>()
    .await?;
    if tables != Some(0) {
        return Ok(Err(
            "This database already has tables. Give Supernova an empty one of its own.".into(),
        ));
    }
    Ok(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_survive_retyping() {
        let ours = SetupCode(Some("k7pm-x2qd-9wrt".into()));
        assert!(ours.accepts("K7PM X2QD 9WRT"));
        assert!(!ours.accepts("k7pm-x2qd-9wrs"));
        assert!(!ours.accepts(""));
        assert!(SetupCode(None).accepts(""));
    }

    #[test]
    fn urls_are_safe_in_an_env_file() {
        for good in [
            "postgres://supernova:s%24cret@db.example.com/supernova",
            "postgresql://u:p@db.example.com:5432/app?sslmode=require",
        ] {
            assert_eq!(check_url(good), Ok(()), "{good}");
        }
        for bad in [
            "mysql://u:p@h/db",
            "postgres://u:p$x@h/db",
            "postgres://u:p@h/db\nAPP_KEY=x",
            "postgres://u:p'@h/db",
            "postgres://h/db",
            "postgres://u:p@h",
            "postgres://u:p@h/?sslmode=require",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_database_is_known_by_its_place() {
        for url in [
            "postgres://u:old@db.example.com:5432/app",
            "postgres://u:n%40w@db.example.com:5432/app?sslmode=require",
        ] {
            assert_eq!(place(url), "db.example.com:5432/app");
        }
    }

    #[test]
    fn the_last_line_about_a_step_counts() {
        let steps = steps("images running\nimages done\ntables running\n");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].state, "done");
        assert_eq!(steps[1].state, "running");
    }
}
