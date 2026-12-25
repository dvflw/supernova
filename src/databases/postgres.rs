//! What's particular to a Postgres database.

use super::{DatabaseSpec, Part};

/// The same image as Supernova's own database in `deploy/stack.yml`, where
/// Dependabot updates it. A database moves to a new one after its nightly
/// backup.
pub const IMAGE: &str =
    "postgres:17.12@sha256:2c8b5bd9fc09bfde001dd6a6f7cd19294a20be098d555b64c945a1de8a233a49";

pub fn command(memory_mb: i64) -> Vec<String> {
    let quarter = memory_mb / 4;
    let settings = [
        format!("shared_buffers={quarter}MB"),
        format!("effective_cache_size={}MB", quarter * 3),
        format!("maintenance_work_mem={}MB", quarter / 4),
        "max_connections=50".into(),
    ];
    std::iter::once("postgres".to_string())
        .chain(settings.into_iter().flat_map(|s| ["-c".to_string(), s]))
        .collect()
}

/// Creates each part's user and database unless they're there, and sets the
/// passwords. Also undoes a restore that was cut off.
pub fn setup_sql(database: &DatabaseSpec) -> String {
    let mut sql = String::new();
    for (part, password) in [
        (Part::App, &database.password),
        (Part::Preview, &database.preview_password),
    ] {
        let name = part.name();
        sql.push_str(&format!(
            "SELECT 'CREATE ROLE {name} LOGIN' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = '{name}')\\gexec\n\
             ALTER ROLE {name} PASSWORD '{password}';\n\
             SELECT 'CREATE DATABASE {name} OWNER {name}' WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = '{name}')\\gexec\n\
             ALTER DATABASE {name} ALLOW_CONNECTIONS true;\n\
             REVOKE ALL ON DATABASE {name} FROM PUBLIC;\n"
        ));
    }
    sql.push_str("REVOKE ALL ON DATABASE postgres FROM PUBLIC;\n\\q\n");
    sql
}

/// Clears what a restore left behind, and makes room for the next.
pub const NEW_SQL: &str = "\
DROP DATABASE IF EXISTS app_old;
DROP DATABASE IF EXISTS app_new WITH (FORCE);
CREATE DATABASE app_new OWNER app;
REVOKE ALL ON DATABASE app_new FROM PUBLIC;
\\q
";

/// Puts the restored `app_new` in place of `app`, in one step.
pub const SWAP_SQL: &str = "\
ALTER DATABASE app ALLOW_CONNECTIONS false;
SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity WHERE datname IN ('app', 'app_new');
BEGIN;
ALTER DATABASE app RENAME TO app_old;
ALTER DATABASE app_new RENAME TO app;
COMMIT;
DROP DATABASE app_old;
\\q
";

pub const SIZE_SQL: &str = "\
SELECT sum(pg_database_size(oid))::bigint FROM pg_database WHERE datallowconn;
\\q
";
