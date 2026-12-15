use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;

use crate::models::{Role, Team, User};

/// An emailed invitation to join a team. The link in the email is a signed
/// URL naming the invitation, so deleting the row revokes the link.
#[model]
pub struct Invitation {
    pub id: i64,
    pub team_id: i64,
    pub email: String,
    pub role: Role,
    pub invited_by_id: Option<i64>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub team: BelongsTo<Team>,
    #[belongs_to(foreign_key = "invited_by_id")]
    pub invited_by: BelongsTo<Option<User>>,
}

impl Invitation {
    pub const VALID_FOR_DAYS: i64 = 7;

    pub fn is_expired(&self) -> bool {
        self.expires_at < Timestamp::from(laravel::now())
    }
}

#[factory(Invitation)]
pub struct InvitationFactory;

impl InvitationFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Invitation> {
        create!(Invitation {
            team: Team::factory(),
            email: fake.unique().email(),
            role: Role::Member,
            expires_at: laravel::now().plus(Invitation::VALID_FOR_DAYS.days()),
        })
    }
}
