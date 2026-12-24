//! What happens to project databases (`crate::databases`). It all runs on
//! the `runtime` queue, which can reach Docker and never waits for a build.

use laravel::prelude::*;
use laravel::queue::Queueable;
use laravel::workflow::Run;

use crate::databases::{self, backups};

/// Starts a database, or puts it on its new plan.
#[derive(Queueable)]
pub struct StartDatabase {
    pub database_id: i64,
}

#[laravel::workflow::workflow(name = "databases.start", queue = "runtime")]
impl StartDatabase {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        // The first one downloads Postgres.
        run.step("start", databases::start(self.database_id))
            .timeout(15.minutes())
            .await
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        databases::failed(self.database_id, error).await
    }
}

/// Removes a database with its data and backups.
#[derive(Queueable)]
pub struct RemoveDatabase {
    pub database_id: i64,
}

#[laravel::workflow::workflow(name = "databases.remove", queue = "runtime")]
impl RemoveDatabase {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("remove", databases::remove(self.database_id))
            .timeout(10.minutes())
            .await
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        databases::failed(self.database_id, error).await
    }
}

/// Backs a database up. Then, at night, moves it to the Postgres that this
/// release of Supernova comes with.
#[derive(Queueable)]
pub struct BackUpProjectDatabase {
    pub database_id: i64,
    pub nightly: bool,
}

#[laravel::workflow::workflow(name = "databases.back_up", queue = "runtime")]
impl BackUpProjectDatabase {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("back-up", backups::run(self.database_id))
            .timeout(30.minutes())
            .await?;
        if self.nightly {
            run.step("update", databases::start(self.database_id))
                .timeout(15.minutes())
                .await?;
        }
        Ok(())
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        // The backup's own row says why, and an alert opens.
        tracing::warn!(database = self.database_id, %error, "a database backup failed");
        Ok(())
    }
}

/// Puts a backup back in place of a database's data, which is backed up
/// first.
#[derive(Queueable)]
pub struct RestoreDatabase {
    pub database_id: i64,
    pub backup_id: i64,
}

#[laravel::workflow::workflow(name = "databases.restore", queue = "runtime")]
impl RestoreDatabase {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step(
            "back-up",
            backups::before_restore(self.database_id, self.backup_id),
        )
        .timeout(30.minutes())
        .await?;
        run.step(
            "restore",
            backups::restore(self.database_id, self.backup_id),
        )
        .timeout(60.minutes())
        .await
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        databases::failed(self.database_id, error).await
    }
}
