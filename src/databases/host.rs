//! Runs project databases, Postgres or file storage: one container each, on
//! this server.

use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::models::DatabaseKind;
use crate::runtime::ResourcePlan;

/// One database to run.
#[derive(Clone, Debug, PartialEq)]
pub struct DatabaseSpec {
    pub id: i64,
    pub kind: DatabaseKind,
    pub plan: ResourcePlan,
    /// How much file storage holds.
    pub files_mb: i64,
    /// The password of `app`, which production uses.
    pub password: String,
    /// The password of `preview`, which pull request previews use.
    pub preview_password: String,
}

/// The database a container has for each kind of deploy. Its user has the
/// same name, owns it, and can't open the other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    App,
    Preview,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Preview => "preview",
        }
    }
}

/// The container, the volume and the network all have this name.
pub fn name(id: i64) -> String {
    format!("sn-db-{id}")
}

/// The first two numbers of every database network's addresses. They're from
/// the range set aside for benchmarks (RFC 2544), which clouds and offices
/// don't use, so they can't clash with the server's own network.
const RANGE: [u8; 2] = [198, 18];
/// Addresses per network. Docker's own choice is 65,536, and it runs out
/// after about 30 networks.
const NETWORK_SIZE: i64 = 64;

/// Where a database is on its network.
pub struct Addresses {
    pub subnet: String,
    /// The half that sites' containers get their addresses from, so none can
    /// take the database's while that's being replaced.
    pub sites: String,
    /// The database's own fixed address. Sites use it because names can't be
    /// looked up from gVisor (`runtime::sandbox`), and it has to outlive
    /// restarts.
    pub database: String,
    /// Fixed too: running sites remember which hardware address goes with
    /// the database's, and wouldn't find a new one.
    pub mac: String,
}

pub fn addresses(id: i64) -> Addresses {
    let [a, b] = RANGE;
    // 198.18.0.0/15, so the third number may carry into the second.
    let start = (id * NETWORK_SIZE) % (1 << 17);
    let at = |offset: i64| {
        let n = start + offset;
        [
            i64::from(a),
            i64::from(b) + (n >> 16),
            (n >> 8) & 255,
            n & 255,
        ]
    };
    let ip = |[a, b, c, d]: [i64; 4]| format!("{a}.{b}.{c}.{d}");
    let [m, n, o, p] = at(2);
    Addresses {
        subnet: format!("{}/26", ip(at(0))),
        sites: format!("{}/27", ip(at(32))),
        database: ip(at(2)),
        mac: format!("02:42:{m:02x}:{n:02x}:{o:02x}:{p:02x}"),
    }
}

/// Where a site finds its database.
pub fn url(id: i64, part: Part, password: &str) -> String {
    let user = part.name();
    let address = addresses(id).database;
    format!("postgresql://{user}:{password}@{address}:5432/{user}")
}

/// What a site needs to use its file storage. The names are Supernova's own,
/// because `AWS_*` would also redirect a site that uses AWS for something
/// else.
pub fn files_env(id: i64, part: Part, password: &str) -> [(&'static str, String); 5] {
    let name = part.name();
    let address = addresses(id).database;
    [
        ("S3_ENDPOINT", format!("http://{address}:9000")),
        ("S3_REGION", "us-east-1".into()),
        ("S3_BUCKET", name.into()),
        ("S3_ACCESS_KEY_ID", name.into()),
        ("S3_SECRET_ACCESS_KEY", password.into()),
    ]
}

#[async_trait]
pub trait DatabaseHost: Send + Sync {
    /// Starts the database, and creates what's missing. One that already
    /// runs this way is left alone; another plan or a newer image
    /// replaces the container and keeps the data.
    async fn ensure(&self, database: &DatabaseSpec) -> laravel::Result<()>;

    /// Removes the database and everything in it.
    async fn remove(&self, id: i64) -> laravel::Result<()>;

    /// Writes a dump of production's data to `path`.
    async fn dump(&self, database: &DatabaseSpec, path: &Path) -> laravel::Result<()>;

    /// Replaces production's data with the dump at `path`. The current data
    /// stays until the dump is in.
    async fn restore(&self, database: &DatabaseSpec, path: &Path) -> laravel::Result<()>;

    /// How many bytes the data takes, previews' included.
    async fn size(&self, database: &DatabaseSpec) -> laravel::Result<i64>;
}

/// A `DatabaseHost` for tests: it records what it was asked to do.
#[derive(Default)]
pub struct FakeDatabases {
    calls: Mutex<Vec<String>>,
    /// When set, everything but `remove` fails with this message.
    pub fail: Mutex<Option<String>>,
}

impl FakeDatabases {
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: String) -> laravel::Result<()> {
        self.calls.lock().unwrap().push(call);
        match self.fail.lock().unwrap().clone() {
            Some(message) => Err(laravel::Error::msg(message)),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl DatabaseHost for FakeDatabases {
    async fn ensure(&self, database: &DatabaseSpec) -> laravel::Result<()> {
        self.record(format!(
            "ensure {} {}MB",
            database.id, database.plan.memory_mb
        ))
    }

    async fn remove(&self, id: i64) -> laravel::Result<()> {
        self.calls.lock().unwrap().push(format!("remove {id}"));
        Ok(())
    }

    async fn dump(&self, database: &DatabaseSpec, path: &Path) -> laravel::Result<()> {
        let id = database.id;
        self.record(format!("dump {id}"))?;
        std::fs::write(path, format!("dump of {id}"))?;
        Ok(())
    }

    async fn restore(&self, database: &DatabaseSpec, path: &Path) -> laravel::Result<()> {
        let dump = std::fs::read_to_string(path)?;
        self.record(format!("restore {} from {dump}", database.id))
    }

    async fn size(&self, _database: &DatabaseSpec) -> laravel::Result<i64> {
        Ok(8 << 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_database_has_its_own_addresses() {
        let first = addresses(1);
        assert_eq!(first.subnet, "198.18.0.64/26");
        assert_eq!(first.sites, "198.18.0.96/27");
        assert_eq!(first.database, "198.18.0.66");
        assert_eq!(first.mac, "02:42:c6:12:00:42");
        assert_eq!(addresses(5).database, "198.18.1.66");
        assert_eq!(addresses(1024).subnet, "198.19.0.0/26");
        assert_eq!(addresses(2047).sites, "198.19.255.224/27");
        assert_eq!(addresses(2048).database, "198.18.0.2");
    }

    #[test]
    fn a_url_names_the_part() {
        assert_eq!(
            url(3, Part::Preview, "abc"),
            "postgresql://preview:abc@198.18.0.194:5432/preview"
        );
    }
}
