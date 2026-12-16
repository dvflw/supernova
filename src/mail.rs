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

/// Tells a team's owners and admins that a site stopped answering.
#[derive(Mailable)]
#[mail(subject = "{site_name} is down")]
pub struct SiteDown {
    pub site_name: String,
    pub domain: String,
    /// "through Cloudflare" or "on the droplet".
    pub checked: String,
    pub reason: String,
    pub url: String,
}

/// Tells a team's owners and admins that a site is answering again.
#[derive(Mailable)]
#[mail(subject = "{site_name} is back up")]
pub struct SiteRecovered {
    pub site_name: String,
    pub domain: String,
    pub checked: String,
    pub url: String,
}
