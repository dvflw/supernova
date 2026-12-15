//! Emails Supernova sends.

use laravel::mail::Mailable;

/// Invites someone to a team. `url` is a signed link that expires with the
/// invitation.
#[derive(Mailable)]
#[mail(subject = "{inviter_name} invited you to {team_name} on Supernova")]
pub struct TeamInvitation {
    pub team_name: String,
    pub inviter_name: String,
    pub role: String,
    pub url: String,
    pub days: i64,
}
