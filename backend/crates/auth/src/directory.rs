//! Read-only lookups over `users` for other crates (e.g. to share a node by
//! email), since `trovr-auth` owns that table.

use sqlx::PgPool;
use uuid::Uuid;

use crate::AuthError;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct UserProfile {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
}

/// Active users this email can be trusted to designate, e.g. to share a node
/// with them. An address the identity provider did not verify never matches,
/// and when a provider verified it, accounts it did not vouch for (internal
/// accounts, whose emails are not verified) are ignored: someone registering
/// another person's address first cannot receive their shares, nor make
/// sharing with them ambiguous.
pub async fn find_users_by_email(
    pool: &PgPool,
    email: &str,
) -> Result<Vec<UserProfile>, AuthError> {
    let email = email.trim().to_lowercase();
    let users = sqlx::query_as::<_, UserProfile>(
        "WITH candidates AS (
             SELECT id, email, display_name, created_at,
                    issuer <> 'internal' AND email_verified AS verified
             FROM users
             WHERE lower(email) = $1 AND is_active
               AND (issuer = 'internal' OR email_verified)
         )
         SELECT id, email, display_name FROM candidates
         WHERE verified OR NOT EXISTS (SELECT 1 FROM candidates WHERE verified)
         ORDER BY created_at, id",
    )
    .bind(email)
    .fetch_all(pool)
    .await?;

    Ok(users)
}

/// Profiles for the given ids; unknown ids are skipped.
pub async fn find_users_by_ids(pool: &PgPool, ids: &[Uuid]) -> Result<Vec<UserProfile>, AuthError> {
    let users = sqlx::query_as::<_, UserProfile>(
        "SELECT id, email, display_name FROM users WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;

    Ok(users)
}

/// The profile of an active user, or `None` when the account is unknown or
/// deactivated.
pub async fn find_active_user(pool: &PgPool, id: Uuid) -> Result<Option<UserProfile>, AuthError> {
    let user = sqlx::query_as::<_, UserProfile>(
        "SELECT id, email, display_name FROM users WHERE id = $1 AND is_active",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(user)
}
