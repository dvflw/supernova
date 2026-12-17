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

/// Tells the people who look after a site (or the droplet) that something
/// went past its threshold.
#[derive(Mailable)]
#[mail(subject = "{subject_line}")]
pub struct AlertOpened {
    pub subject_line: String,
    pub summary: String,
    pub url: String,
}

/// Tells them the alert cleared.
#[derive(Mailable)]
#[mail(subject = "Cleared: {subject_line}")]
pub struct AlertResolved {
    pub subject_line: String,
    pub summary: String,
    /// How long it lasted, such as "25 minutes".
    pub opened: String,
    pub url: String,
}

/// Several alerts that opened or cleared in the same check, in one email.
#[derive(Mailable)]
#[mail(subject = "{subject_line}")]
pub struct AlertDigest {
    pub subject_line: String,
    pub alerts: Vec<DigestItem>,
    /// The team's Alerts page, or Settings → Server.
    pub url: String,
}

/// One line of an `AlertDigest`.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DigestItem {
    /// "Open" or "Cleared".
    pub status: String,
    pub title: String,
    /// What fired, or how long it lasted.
    pub detail: String,
    pub url: String,
}

impl From<&crate::alert_channels::Notice> for DigestItem {
    fn from(notice: &crate::alert_channels::Notice) -> Self {
        let (status, detail) = match notice.opened() {
            true => ("Open", notice.summary.clone()),
            false => (
                "Cleared",
                format!("Lasted {}.", notice.lasted.as_deref().unwrap_or("a while")),
            ),
        };
        Self {
            status: status.into(),
            title: notice.title.clone(),
            detail,
            url: notice.url.clone(),
        }
    }
}
