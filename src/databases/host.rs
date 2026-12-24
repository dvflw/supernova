//! Runs project databases: one Postgres container each, on this server.

use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::runtime::ResourcePlan;

/// One database to run.
#[derive(Clone, Debug, PartialEq)]
pub struct DatabaseSpec {
    pub id: i64,
    pub plan: ResourcePlan,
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
const NETWORK_SIZE: i64 = 32;

/// A database's network, and its own fixed address there. Sites use the
/// address because names can't be looked up from gVisor
/// (`runtime::sandbox`), and it has to outlive restarts.
pub fn addresses(id: i64) -> (String, String) {
    let [a, b] = RANGE;
    // 198.18.0.0/15, so the third number may carry into the second.
    let start = (id * NETWORK_SIZE) % (1 << 17);
    let at = |offset: i64| {
        let n = start + offset;
        format!(
            "{a}.{}.{}.{}",
            i64::from(b) + (n >> 16),
            (n >> 8) & 255,
            n & 255
        )
    };
    (format!("{}/27", at(0)), at(2))
}

/// Where a site finds its database.
pub fn url(id: i64, part: Part, password: &str) -> String {
    let user = part.name();
    let (_, address) = addresses(id);
    format!("postgresql://{user}:{password}@{address}:5432/{user}")
}

#[async_trait]
pub trait DatabaseHost: Send + Sync {
    /// Starts the database, and creates what's missing. One that already
    /// runs this way is left alone; another plan or a newer Postgres
    /// replaces the container and keeps the data.
    async fn ensure(&self, database: &DatabaseSpec) -> laravel::Result<()>;

    /// Removes the database and everything in it.
    async fn remove(&self, id: i64) -> laravel::Result<()>;

    /// Writes a dump of production's data to `path`.
    async fn dump(&self, id: i64, path: &Path) -> laravel::Result<()>;

    /// Replaces production's data with the dump at `path`. The current data
    /// stays until the dump is in.
    async fn restore(&self, id: i64, path: &Path) -> laravel::Result<()>;

    /// How many bytes the data takes, previews' included.
    async fn size(&self, id: i64) -> laravel::Result<i64>;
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

    async fn dump(&self, id: i64, path: &Path) -> laravel::Result<()> {
        self.record(format!("dump {id}"))?;
        std::fs::write(path, format!("dump of {id}"))?;
        Ok(())
    }

    async fn restore(&self, id: i64, path: &Path) -> laravel::Result<()> {
        let dump = std::fs::read_to_string(path)?;
        self.record(format!("restore {id} from {dump}"))
    }

    async fn size(&self, _id: i64) -> laravel::Result<i64> {
        Ok(8 << 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_database_has_its_own_addresses() {
        assert_eq!(
            addresses(1),
            ("198.18.0.32/27".into(), "198.18.0.34".into())
        );
        assert_eq!(
            addresses(9),
            ("198.18.1.32/27".into(), "198.18.1.34".into())
        );
        assert_eq!(
            addresses(2048),
            ("198.19.0.0/27".into(), "198.19.0.2".into())
        );
        assert_eq!(
            addresses(4095),
            ("198.19.255.224/27".into(), "198.19.255.226".into())
        );
        assert_eq!(
            addresses(4096),
            ("198.18.0.0/27".into(), "198.18.0.2".into())
        );
    }

    #[test]
    fn a_url_names_the_part() {
        assert_eq!(
            url(3, Part::Preview, "abc"),
            "postgresql://preview:abc@198.18.0.98:5432/preview"
        );
    }
}
