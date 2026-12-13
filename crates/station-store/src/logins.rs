//! The two ways in that are not the identity provider: a device login another
//! browser approves, and a recited phrase a visiting model reads.
//!
//! Both are capabilities with an expiry, so both are stored as hashes: the
//! device secret, the device code and the agent phrase are never in a row, a
//! backup or a log. A lookup is one equality against a unique index, and every
//! state change is a single conditional `UPDATE` — approval cannot revive a
//! used code, and consumption cannot happen twice, even if two requests race.
//!
//! Rate limits live here too, in a per-minute counter keyed by action and
//! caller. Postgres rather than process memory: a rolling deploy must not hand
//! a caller a fresh budget.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::StoreError;
use sqlx::{PgPool, Postgres, Transaction};

/// What a pending device login is doing, as both the waiting browser and the
/// approver need to see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    /// Waiting for a signed-in browser.
    Pending,
    /// Approved, and the waiting browser has this window to pick the session
    /// up.
    Approved,
    /// The session has already been picked up; the code is spent.
    Consumed,
    /// Past its code TTL, or approved longer ago than the pickup window.
    Expired,
}

/// One device login, without either secret.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceLogin {
    pub id: Uuid,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub approved_at: Option<DateTime<Utc>>,
    /// The row's literal state; [`DeviceLogin::state`] folds in the two
    /// clocks that end it.
    status: String,
}

impl DeviceLogin {
    /// The state at `now`. A pending login is over at its code TTL; an
    /// approved one is over at `approved_at + window`, whether or not the
    /// waiting browser ever came back.
    pub fn state(&self, now: DateTime<Utc>, approval_window_seconds: i64) -> DeviceState {
        match self.status.as_str() {
            "pending" if self.expires_at > now => DeviceState::Pending,
            "approved" => match self.approved_at {
                Some(approved_at)
                    if approved_at
                        .checked_add_signed(chrono::Duration::seconds(approval_window_seconds))
                        .is_some_and(|until| until > now) =>
                {
                    DeviceState::Approved
                }
                _ => DeviceState::Expired,
            },
            "consumed" => DeviceState::Consumed,
            _ => DeviceState::Expired,
        }
    }
}

/// One agent phrase's material. The phrase itself is not here: it is derived
/// from `seed`, `user_id` and the service's key, and only its hash is stored.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentPhrase {
    pub id: Uuid,
    pub user_id: Uuid,
    pub seed: Vec<u8>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// A phrase row as a URL's lookup finds it, expired or not, so the handler can
/// tell "never existed" (404) from "ended" (410).
#[derive(Clone, Debug, PartialEq)]
pub struct PhraseLookup {
    pub user_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Inserts a pending login and returns it. `expires_at` is the code's TTL,
/// computed by the caller's clock.
pub async fn create_device_login(
    pool: &PgPool,
    secret_hash: &[u8],
    code_hash: &[u8],
    user_agent: Option<&str>,
    expires_at: DateTime<Utc>,
) -> Result<DeviceLogin, StoreError> {
    let row = sqlx::query!(
        r#"INSERT INTO device_logins (secret_hash, code_hash, user_agent, expires_at)
           VALUES ($1, $2, $3, $4)
           RETURNING id, status, user_agent, created_at, expires_at, approved_at"#,
        secret_hash,
        code_hash,
        user_agent,
        expires_at
    )
    .fetch_one(pool)
    .await?;
    Ok(DeviceLogin {
        id: row.id,
        user_agent: row.user_agent,
        created_at: row.created_at,
        expires_at: row.expires_at,
        approved_at: row.approved_at,
        status: row.status,
    })
}

/// The login a waiting browser's cookie names.
pub async fn device_login_by_secret(
    pool: &PgPool,
    secret_hash: &[u8],
) -> Result<Option<DeviceLogin>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT id, status, user_agent, created_at, expires_at, approved_at
           FROM device_logins WHERE secret_hash = $1"#,
        secret_hash
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| DeviceLogin {
        id: row.id,
        user_agent: row.user_agent,
        created_at: row.created_at,
        expires_at: row.expires_at,
        approved_at: row.approved_at,
        status: row.status,
    }))
}

/// The login a typed code names.
pub async fn device_login_by_code(
    pool: &PgPool,
    code_hash: &[u8],
) -> Result<Option<DeviceLogin>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT id, status, user_agent, created_at, expires_at, approved_at
           FROM device_logins WHERE code_hash = $1"#,
        code_hash
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| DeviceLogin {
        id: row.id,
        user_agent: row.user_agent,
        created_at: row.created_at,
        expires_at: row.expires_at,
        approved_at: row.approved_at,
        status: row.status,
    }))
}

/// Binds a pending login to the approver, in one conditional update: a used,
/// expired or already-approved code changes nothing and answers `false`.
pub async fn approve_device_login(
    pool: &PgPool,
    code_hash: &[u8],
    user_id: Uuid,
) -> Result<bool, StoreError> {
    let updated = sqlx::query_scalar!(
        r#"UPDATE device_logins
           SET status = 'approved', approved_at = now(), approved_by = $2
           WHERE code_hash = $1 AND status = 'pending' AND expires_at > now()
           RETURNING id"#,
        code_hash,
        user_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(updated.is_some())
}

/// Consumes an approved login and answers the subject to sign in: the one
/// statement that makes "exactly once" true, because the status is part of
/// the `WHERE`.
pub async fn consume_device_login(
    pool: &PgPool,
    secret_hash: &[u8],
    approval_window_seconds: i64,
) -> Result<Option<String>, StoreError> {
    let subject = sqlx::query_scalar!(
        r#"WITH claimed AS (
               UPDATE device_logins
               SET status = 'consumed', consumed_at = now()
               WHERE secret_hash = $1 AND status = 'approved'
                 AND approved_at > now() - make_interval(secs => $2::double precision)
                 AND expires_at > now()
               RETURNING approved_by
           )
           SELECT u.subject FROM claimed JOIN users u ON u.id = claimed.approved_by"#,
        secret_hash,
        approval_window_seconds as f64
    )
    .fetch_optional(pool)
    .await?;
    Ok(subject)
}

/// How many logins are waiting right now: the cap that keeps an unauthenticated
/// route from filling the table.
pub async fn pending_device_logins(pool: &PgPool) -> Result<i64, StoreError> {
    let count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM device_logins
           WHERE status = 'pending' AND expires_at > now()"#
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// Forgets device logins that ended more than `grace_seconds` ago.
pub async fn sweep_device_logins(pool: &PgPool, grace_seconds: i64) -> Result<u64, StoreError> {
    let deleted = sqlx::query!(
        r#"DELETE FROM device_logins
           WHERE expires_at < now() - make_interval(secs => $1::double precision)"#,
        grace_seconds as f64
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(deleted)
}

/// Counts one call against a per-minute budget, answering whether it fits.
///
/// The upsert is the whole check: two concurrent callers increment the same
/// row and both read a number that includes the other.
pub async fn allow_rate(
    pool: &PgPool,
    action: &str,
    key: &str,
    limit: i32,
) -> Result<bool, StoreError> {
    let allowed = sqlx::query_scalar!(
        r#"INSERT INTO login_rate_limits (action, key, window_start, count)
           VALUES ($1, $2, date_trunc('minute', now()), 1)
           ON CONFLICT (action, key, window_start)
           DO UPDATE SET count = login_rate_limits.count + 1
           RETURNING count <= $3 AS "allowed!""#,
        action,
        key,
        limit
    )
    .fetch_one(pool)
    .await?;
    Ok(allowed)
}

/// Forgets counters whose minute is long past.
pub async fn sweep_rate_limits(pool: &PgPool) -> Result<u64, StoreError> {
    let deleted = sqlx::query!(
        r#"DELETE FROM login_rate_limits
           WHERE window_start < now() - interval '1 day'"#
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(deleted)
}

/// Creates a phrase and revokes the person's previous one in the same
/// transaction: rotation and creation are one act, so a person never has two
/// live phrases and an old URL dies the moment a new one appears.
pub async fn create_agent_phrase(
    pool: &PgPool,
    user_id: Uuid,
    phrase_hash: &[u8],
    seed: &[u8],
    expires_at: DateTime<Utc>,
) -> Result<AgentPhrase, StoreError> {
    let mut tx: Transaction<'_, Postgres> = pool.begin().await?;
    sqlx::query!(
        r#"UPDATE agent_phrases SET revoked_at = now()
           WHERE user_id = $1 AND revoked_at IS NULL"#,
        user_id
    )
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query!(
        r#"INSERT INTO agent_phrases (user_id, phrase_hash, seed, expires_at)
           VALUES ($1, $2, $3, $4)
           RETURNING id, user_id, seed, created_at, expires_at"#,
        user_id,
        phrase_hash,
        seed,
        expires_at
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(AgentPhrase {
        id: row.id,
        user_id: row.user_id,
        seed: row.seed,
        created_at: row.created_at,
        expires_at: row.expires_at,
    })
}

/// The person's live phrase, if one is neither revoked nor expired.
pub async fn active_agent_phrase(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Option<AgentPhrase>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT id, user_id, seed, created_at, expires_at
           FROM agent_phrases
           WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > now()
           ORDER BY created_at DESC
           LIMIT 1"#,
        user_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| AgentPhrase {
        id: row.id,
        user_id: row.user_id,
        seed: row.seed,
        created_at: row.created_at,
        expires_at: row.expires_at,
    }))
}

/// The row a recited phrase names, expired or revoked included, so a URL can
/// answer "gone" rather than "never existed".
pub async fn agent_phrase(
    pool: &PgPool,
    phrase_hash: &[u8],
) -> Result<Option<PhraseLookup>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT user_id, expires_at, revoked_at
           FROM agent_phrases WHERE phrase_hash = $1"#,
        phrase_hash
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| PhraseLookup {
        user_id: row.user_id,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
    }))
}

/// Ends every live phrase a person has. What the rotate button does before it
/// creates the next one, and what a leaked link leaves to be done.
pub async fn revoke_agent_phrases(pool: &PgPool, user_id: Uuid) -> Result<u64, StoreError> {
    let revoked = sqlx::query!(
        r#"UPDATE agent_phrases SET revoked_at = now()
           WHERE user_id = $1 AND revoked_at IS NULL"#,
        user_id
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(revoked)
}

/// Forgets phrases that ended more than `grace_seconds` ago.
pub async fn sweep_agent_phrases(pool: &PgPool, grace_seconds: i64) -> Result<u64, StoreError> {
    let deleted = sqlx::query!(
        r#"DELETE FROM agent_phrases
           WHERE expires_at < now() - make_interval(secs => $1::double precision)"#,
        grace_seconds as f64
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(deleted)
}
