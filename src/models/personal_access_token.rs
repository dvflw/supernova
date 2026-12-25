use laravel::model::{create, model, update};
use laravel::time::Timestamp;
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};

use crate::models::{Team, User};

/// Every token starts with this, so secret scanners can spot a leaked one.
pub const PREFIX: &str = "snp_";

/// What a token may do. `Read` is every token's; the others add to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    Read,
    Write,
    /// Rollbacks, deleting DNS records, restoring and deleting databases,
    /// Under Attack mode.
    WriteDestructive,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Read, Scope::Write, Scope::WriteDestructive];

    /// The scopes behind a choice on a form, and how to say them.
    pub fn for_access(access: &str) -> Option<(Vec<Scope>, &'static str)> {
        match access {
            "read" => Some((vec![Scope::Read], "read-only")),
            "write" => Some((vec![Scope::Read, Scope::Write], "read and write")),
            "destructive" => Some((Scope::ALL.to_vec(), "read, write and destructive")),
            _ => None,
        }
    }

    /// As stored: comma-separated.
    pub fn join(scopes: &[Scope]) -> String {
        let scopes: Vec<&str> = scopes.iter().map(|scope| scope.as_str()).collect();
        scopes.join(",")
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
            Scope::WriteDestructive => "write:destructive",
        }
    }

    pub fn parse(text: &str) -> Option<Scope> {
        match text {
            "read" => Some(Scope::Read),
            "write" => Some(Scope::Write),
            "write:destructive" => Some(Scope::WriteDestructive),
            _ => None,
        }
    }
}

/// Lets an MCP client act as a user within one team, with the user's own
/// role there and at most the token's scopes. Only the hash is stored.
#[model]
pub struct PersonalAccessToken {
    pub id: i64,
    pub user_id: i64,
    pub team_id: i64,
    pub name: String,
    #[serde(skip)]
    pub token_hash: String,
    pub scopes: String,
    pub last_used_at: Option<Timestamp>,
    pub expires_at: Option<Timestamp>,
    /// The app that got this token by signing in with OAuth, if one did.
    pub client_id: Option<String>,
    #[serde(skip)]
    pub refresh_token_hash: Option<String>,
    #[serde(skip)]
    pub previous_refresh_hash: Option<String>,
    pub refresh_expires_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl PersonalAccessToken {
    /// A new token's text, not yet stored.
    pub fn plaintext() -> laravel::Result<String> {
        Ok(format!("{PREFIX}{}", random_secret()?))
    }

    /// Makes a token and returns it with the plaintext, which is shown once.
    pub async fn issue(
        user: &User,
        team: &Team,
        name: &str,
        scopes: &[Scope],
        expires_at: Option<Timestamp>,
    ) -> laravel::Result<(PersonalAccessToken, String)> {
        let plaintext = Self::plaintext()?;
        let mut scopes: Vec<Scope> = scopes.to_vec();
        scopes.push(Scope::Read);
        scopes.sort();
        scopes.dedup();

        let token = create!(PersonalAccessToken {
            user_id: user.id,
            team_id: team.id,
            name: name,
            token_hash: hash(&plaintext),
            scopes: Scope::join(&scopes),
            expires_at: expires_at,
        })
        .await?;
        Ok((token, plaintext))
    }

    /// The live token a client sent, noting that it was used.
    pub async fn authenticate(plaintext: &str) -> laravel::Result<Option<PersonalAccessToken>> {
        if !plaintext.starts_with(PREFIX) {
            return Ok(None);
        }
        let Some(mut token) = PersonalAccessToken::query()
            .filter(PersonalAccessToken::token_hash.eq(hash(plaintext)))
            .first()
            .await?
        else {
            return Ok(None);
        };
        let now = laravel::now().timestamp();
        if token.expires_at.is_some_and(|expires| expires <= now) {
            return Ok(None);
        }
        // At most once a minute, so busy clients don't write on every call.
        if token
            .last_used_at
            .is_none_or(|used| now.as_second() - used.as_second() >= 60)
        {
            update!(token {
                last_used_at: Some(now)
            })
            .await?;
        }
        Ok(Some(token))
    }

    pub fn scope_list(&self) -> Vec<Scope> {
        self.scopes.split(',').filter_map(Scope::parse).collect()
    }

    pub fn allows(&self, scope: Scope) -> bool {
        self.scope_list().contains(&scope)
    }
}

/// 192 random bits, as hex.
pub fn random_secret() -> laravel::Result<String> {
    let mut bytes = [0u8; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| laravel::Error::msg("couldn't make a random token"))?;
    Ok(hex::encode(bytes))
}

/// The stored form of a token: hex SHA-256. Tokens are long and random, so
/// a fast hash is enough.
pub fn hash(plaintext: &str) -> String {
    hex::encode(Sha256::digest(plaintext.as_bytes()))
}
