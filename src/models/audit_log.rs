use std::net::IpAddr;

use laravel::model::{BelongsTo, create, model};
use laravel::prelude::*;
use laravel::time::Timestamp;

use crate::models::{Team, User};

/// One entry in a team's audit log: who did what, and from where.
#[model]
pub struct AuditLog {
    pub id: i64,
    pub team_id: i64,
    pub user_id: Option<i64>,
    pub action: String,
    pub description: String,
    pub ip: Option<IpAddr>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub team: BelongsTo<Team>,
    #[belongs_to]
    pub user: BelongsTo<Option<User>>,
}

impl AuditLog {
    /// Records an action. `action` is a dotted name such as `project.created`;
    /// `description` is the sentence shown in the log.
    pub async fn record(
        request: &Request,
        team_id: i64,
        user: &User,
        action: &str,
        description: impl Into<String>,
    ) -> laravel::Result<()> {
        let description: String = description.into();

        create!(AuditLog {
            team_id,
            user_id: user.id,
            action,
            description: &description,
            ip: request.ip(),
        })
        .await?;

        Ok(())
    }

    /// Records something nobody did through Supernova, such as a DNS change
    /// made in the Cloudflare dashboard.
    pub async fn record_external(
        team_id: i64,
        action: &str,
        description: impl Into<String>,
    ) -> laravel::Result<()> {
        let description: String = description.into();

        create!(AuditLog {
            team_id,
            action,
            description: &description,
        })
        .await?;

        Ok(())
    }
}
