//! Time-based one-time passwords (TOTP, RFC 6238) for two-factor login.
//! Laravel for Rust 0.3 has no 2FA of its own, so this wraps `totp-rs`.

use laravel::model::update;
use totp_rs::{Builder, Secret, Totp};

use crate::models::User;

/// How many single-use recovery codes a user gets.
pub const RECOVERY_CODES: usize = 8;

/// A new random secret, base32 encoded for storage and manual entry.
pub fn new_secret() -> String {
    Secret::generate().to_base32()
}

/// The TOTP for a stored secret, labelled for authenticator apps.
pub fn totp(secret: &str, email: &str) -> laravel::Result<Totp> {
    let secret = Secret::try_from_base32(secret).map_err(|e| laravel::Error::msg(e.to_string()))?;

    Builder::new()
        .with_secret(secret)
        .with_issuer(Some(laravel::config().app.name.clone()))
        .with_account_name(email)
        .build()
        .map_err(|e| laravel::Error::msg(e.to_string()))
}

/// A QR code for the authenticator app, as a `data:` URL.
pub fn qr_data_url(secret: &str, email: &str) -> laravel::Result<String> {
    let png = totp(secret, email)?
        .to_qr_base64()
        .map_err(|e| laravel::Error::msg(e.to_string()))?;

    Ok(format!("data:image/png;base64,{png}"))
}

/// Fresh recovery codes, like `k3v9q-x7m2p`.
pub fn new_recovery_codes() -> Vec<String> {
    (0..RECOVERY_CODES)
        .map(|_| {
            let raw = laravel::str::random(10).to_lowercase();
            format!("{}-{}", &raw[..5], &raw[5..])
        })
        .collect()
}

/// Checks a six-digit code against the user's secret (pending or confirmed).
/// Each code is accepted once: the matched time step is stored, and codes
/// from that step or earlier are refused.
pub async fn verify_code(user: &mut User, code: &str) -> laravel::Result<bool> {
    let Some(secret) = user.two_factor_secret.as_deref() else {
        return Ok(false);
    };

    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();

    let Some(step) = totp(secret, &user.email)?.check_current(&code) else {
        return Ok(false);
    };

    let step = step as i64;

    if user.two_factor_last_step.is_some_and(|last| step <= last) {
        return Ok(false);
    }

    update!(user {
        two_factor_last_step: step
    })
    .await?;

    Ok(true)
}

/// Uses up a recovery code if it's one of the user's.
pub async fn use_recovery_code(user: &mut User, code: &str) -> laravel::Result<bool> {
    let code = code.trim().to_lowercase();

    let Some(codes) = user.two_factor_recovery_codes.as_deref() else {
        return Ok(false);
    };

    if !codes.contains(&code) {
        return Ok(false);
    }

    let remaining: Vec<String> = codes
        .iter()
        .filter(|known| **known != code)
        .cloned()
        .collect();
    update!(user {
        two_factor_recovery_codes: remaining
    })
    .await?;

    Ok(true)
}
