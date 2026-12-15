use laravel::model::{BelongsTo, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{Team, User};

/// A member's role in a team, from most to least privileged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Admin,
    Member,
    Viewer,
}

impl Role {
    /// Owners and admins manage the team: members, invitations and settings.
    pub fn manages_team(self) -> bool {
        matches!(self, Role::Owner | Role::Admin)
    }

    /// Everyone but viewers may create and change projects and sites.
    pub fn edits_content(self) -> bool {
        self != Role::Viewer
    }
}

#[model]
pub struct Membership {
    pub id: i64,
    pub team_id: i64,
    pub user_id: i64,
    pub role: Role,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub team: BelongsTo<Team>,
    #[belongs_to]
    pub user: BelongsTo<User>,
}

impl Membership {
    /// The user's role in the team, or `None` when they aren't a member.
    pub async fn role_of(user_id: i64, team_id: i64) -> laravel::Result<Option<Role>> {
        Membership::query()
            .filter(Membership::user_id.eq(user_id) & Membership::team_id.eq(team_id))
            .value(Membership::role)
            .await
    }
}
