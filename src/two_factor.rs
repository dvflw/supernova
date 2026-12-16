//! Time-based one-time passwords (TOTP, RFC 6238) for two-factor login.
//! Laravel for Rust 0.3 has no 2FA of its own, so this wraps `totp-rs`.

use laravel::model::update;
use laravel::time::Timestamp;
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
/// from that step or earlier are refused. The user's row is locked while
/// this runs, so two requests can't both accept the same code.
pub async fn verify_code(user: &mut User, code: &str) -> laravel::Result<bool> {
    let (passed, fresh) = laravel::db::transaction(async |_| {
        let mut fresh = lock(user.id).await?;
        let passed = consume_code(&mut fresh, code).await?;
        Ok((passed, fresh))
    })
    .await?;

    *user = fresh;
    Ok(passed)
}

/// The code check itself; the caller holds the user's row lock.
async fn consume_code(user: &mut User, code: &str) -> laravel::Result<bool> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();

    let Some(secret) = user.two_factor_secret.as_deref() else {
        return Ok(false);
    };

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

/// Starts setup with a new, unconfirmed secret, unless 2FA is already on.
pub async fn start_setup(user_id: i64) -> laravel::Result<()> {
    laravel::db::transaction(async |_| {
        let mut user = lock(user_id).await?;

        if !user.has_two_factor() {
            update!(user {
                two_factor_secret: new_secret(),
                two_factor_recovery_codes: None::<Vec<String>>,
                two_factor_last_step: None::<i64>,
            })
            .await?;
        }

        Ok(())
    })
    .await
}

pub enum Confirmation {
    /// 2FA is already on, or setup was never started (or was turned off).
    NotPending,
    WrongCode,
    /// 2FA is on; these recovery codes are to be shown once.
    Confirmed(Vec<String>),
}

/// Finishes setup if the code matches the pending secret. The check and the
/// switch-on happen under one row lock, so a setup restarted or turned off
/// at the same moment can't be switched on with a secret nobody checked.
pub async fn confirm_setup(user_id: i64, code: &str) -> laravel::Result<Confirmation> {
    laravel::db::transaction(async |_| {
        let mut user = lock(user_id).await?;

        if user.has_two_factor() || user.two_factor_secret.is_none() {
            return Ok(Confirmation::NotPending);
        }

        if !consume_code(&mut user, code).await? {
            return Ok(Confirmation::WrongCode);
        }

        let codes = new_recovery_codes();
        let now: Timestamp = laravel::now().into();
        update!(user {
            two_factor_confirmed_at: now,
            two_factor_recovery_codes: codes.clone(),
        })
        .await?;

        Ok(Confirmation::Confirmed(codes))
    })
    .await
}

/// New recovery codes, if 2FA is on.
pub async fn regenerate_recovery_codes(user_id: i64) -> laravel::Result<Option<Vec<String>>> {
    laravel::db::transaction(async |_| {
        let mut user = lock(user_id).await?;

        if !user.has_two_factor() {
            return Ok(None);
        }

        let codes = new_recovery_codes();
        update!(user {
            two_factor_recovery_codes: codes.clone()
        })
        .await?;

        Ok(Some(codes))
    })
    .await
}

/// Turns 2FA off and forgets the secret and recovery codes.
pub async fn disable(user_id: i64) -> laravel::Result<()> {
    laravel::db::transaction(async |_| {
        let mut user = lock(user_id).await?;

        update!(user {
            two_factor_secret: None::<String>,
            two_factor_recovery_codes: None::<Vec<String>>,
            two_factor_confirmed_at: None::<Timestamp>,
            two_factor_last_step: None::<i64>,
        })
        .await?;

        Ok(())
    })
    .await
}

/// Uses up a recovery code if it's one of the user's. Like `verify_code`,
/// this holds the user's row so each code works exactly once.
pub async fn use_recovery_code(user: &mut User, code: &str) -> laravel::Result<bool> {
    let code = code.trim().to_lowercase();

    let (passed, fresh) = laravel::db::transaction(async |_| {
        let mut fresh = lock(user.id).await?;

        let Some(codes) = fresh.two_factor_recovery_codes.as_deref() else {
            return Ok((false, fresh));
        };

        if !codes.contains(&code) {
            return Ok((false, fresh));
        }

        let remaining: Vec<String> = codes
            .iter()
            .filter(|known| **known != code)
            .cloned()
            .collect();
        update!(fresh {
            two_factor_recovery_codes: remaining
        })
        .await?;

        Ok((true, fresh))
    })
    .await?;

    *user = fresh;
    Ok(passed)
}

/// Reads the user's row and locks it until the surrounding transaction ends.
async fn lock(user_id: i64) -> laravel::Result<User> {
    User::query()
        .filter(User::id.eq(user_id))
        .lock_for_update()
        .first()
        .await?
        .ok_or_else(|| laravel::Error::msg("user not found"))
}
