//! Who a session belongs to: the identity provider's subject, the profile the
//! provider last vouched for, and the workspace that comes with it.
//!
//! A user is created the first time a valid signed session names a subject
//! this database has not seen. Creation, legacy adoption and the default
//! project happen together, so a user never exists for a request without a
//! workspace to open.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::StoreError;
use sqlx::{PgPool, Postgres, Transaction};

/// The subject the migration assigns pre-existing data to. No OIDC provider
/// mints it; it is a marker, not an account.
pub const LEGACY_SUBJECT: &str = "legacy-owner";

/// One account, as the session guard and the API see it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct User {
    pub id: Uuid,
    pub subject: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Signs a subject in: creates the account and its workspace on first login,
/// refreshes the profile on every later one.
///
/// The profile is what the provider's userinfo said this time. It is allowed
/// to be absent — a scope that returned no email is not a failed login — and
/// a later login with more claims fills it back in.
pub async fn sign_in(
    pool: &PgPool,
    subject: &str,
    email: Option<&str>,
    name: Option<&str>,
) -> Result<User, StoreError> {
    if let Some(user) = user_by_subject(pool, subject).await? {
        let user = sqlx::query_as!(
            User,
            r#"UPDATE users SET email = $2, name = $3, updated_at = now()
               WHERE id = $1
               RETURNING id, subject, email, name, created_at"#,
            user.id,
            email,
            name
        )
        .fetch_one(pool)
        .await?;
        return Ok(user);
    }
    create_user(pool, subject, email, name, true).await
}

/// The account a valid session names, created on the spot when the database
/// has no row for it.
///
/// A signed cookie proves the provider vouched for this subject, so a missing
/// row is a reset database or a row that was never written — not an
/// unauthorised visitor. It gets an account and a workspace, but not the
/// legacy archive: only a real OIDC login adopts that, so a test fixture or a
/// colleague cannot take the owner's history by arriving first.
pub async fn resolve_user(pool: &PgPool, subject: &str) -> Result<User, StoreError> {
    match user_by_subject(pool, subject).await? {
        Some(user) => Ok(user),
        None => create_user(pool, subject, None, None, false).await,
    }
}

/// One account by the provider's subject.
pub async fn user_by_subject(pool: &PgPool, subject: &str) -> Result<Option<User>, StoreError> {
    let user = sqlx::query_as!(
        User,
        "SELECT id, subject, email, name, created_at FROM users WHERE subject = $1",
        subject
    )
    .fetch_optional(pool)
    .await?;
    Ok(user)
}

/// Creates an account and its workspace in one transaction: the user row, any
/// legacy adoption, and the default project either all land or none do.
///
/// `adopt` is true only for a real OIDC sign-in. A session-first account (a
/// test fixture, or a signed cookie for a subject the database has not seen)
/// gets an empty workspace, so it cannot claim the pre-migration archive by
/// being the first request.
///
/// Two requests can race a first login. The loser's INSERT conflicts, and by
/// the time it unblocks the winner's transaction has committed — including
/// the workspace — so the loser only reads the row back.
async fn create_user(
    pool: &PgPool,
    subject: &str,
    email: Option<&str>,
    name: Option<&str>,
    adopt: bool,
) -> Result<User, StoreError> {
    let mut tx: Transaction<'_, Postgres> = pool.begin().await?;
    let inserted = sqlx::query_as!(
        User,
        r#"INSERT INTO users (subject, email, name) VALUES ($1, $2, $3)
           ON CONFLICT (subject) DO NOTHING
           RETURNING id, subject, email, name, created_at"#,
        subject,
        email,
        name
    )
    .fetch_optional(&mut *tx)
    .await?;

    let Some(user) = inserted else {
        // Another request created this account first. Its transaction has
        // committed, workspace included; this one has nothing left to do.
        let user = sqlx::query_as!(
            User,
            "SELECT id, subject, email, name, created_at FROM users WHERE subject = $1",
            subject
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(user);
    };

    if adopt {
        adopt_legacy(&mut tx, user.id).await?;
    }
    seed_default_project_in(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(user)
}

/// Moves the pre-migration archive to the first real account that logs in,
/// and reports whether it moved anything.
///
/// Idempotent by construction: after the transfer the legacy user owns no
/// projects or words, so a second call has nothing to select. It also refuses
/// to touch an account that already owns projects — that account has been
/// here before, and its workspace is not a landing zone for a stranger's
/// archive.
async fn adopt_legacy(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<bool, StoreError> {
    let Some(legacy_id) =
        sqlx::query_scalar!(r#"SELECT id FROM users WHERE subject = $1"#, LEGACY_SUBJECT)
            .fetch_optional(&mut **tx)
            .await?
    else {
        return Ok(false);
    };
    if legacy_id == user_id {
        return Ok(false);
    }
    let owns_projects = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM projects WHERE owner_id = $1) AS "exists!""#,
        user_id
    )
    .fetch_one(&mut **tx)
    .await?;
    if owns_projects {
        return Ok(false);
    }

    let projects = sqlx::query!(
        "UPDATE projects SET owner_id = $1 WHERE owner_id = $2",
        user_id,
        legacy_id
    )
    .execute(&mut **tx)
    .await?
    .rows_affected();
    let words = sqlx::query!(
        "UPDATE words SET owner_id = $1 WHERE owner_id = $2",
        user_id,
        legacy_id
    )
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(projects + words > 0)
}

/// `seed_default_project`, inside the transaction that creates a user.
async fn seed_default_project_in(
    tx: &mut Transaction<'_, Postgres>,
    owner_id: Uuid,
) -> Result<(), StoreError> {
    sqlx::query!(
        r#"INSERT INTO projects (owner_id, name) VALUES ($1, $2)
           ON CONFLICT (owner_id, name) DO NOTHING"#,
        owner_id,
        crate::DEFAULT_PROJECT_NAME
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
