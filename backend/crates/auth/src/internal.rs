use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use async_trait::async_trait;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{AuthError, AuthenticatedUser, TokenValidator};

const INTERNAL_ISSUER: &str = "internal";
const TOKEN_TTL_SECONDS: i64 = 3600;

/// Verified instead of a real hash when the email is unknown, so that a
/// failed login takes as long whether or not the account exists.
static DUMMY_PASSWORD_HASH: LazyLock<String> =
    LazyLock::new(|| hash_password(b"trovr-dummy-password").expect("dummy hash should compute"));

#[derive(Debug, Serialize, Deserialize)]
struct InternalClaims {
    sub: String,
    iss: String,
    email: String,
    name: String,
    iat: i64,
    exp: i64,
}

pub struct InternalValidator {
    encoding_key: EncodingKey,
    decoding_key: DecodingKey,
    /// Argon2 is CPU and memory heavy: at most one hash per core runs at a
    /// time, the other requests wait instead of starving the runtime.
    hashing: Arc<Semaphore>,
}

impl InternalValidator {
    pub fn new(private_key_pem: &str, public_key_pem: &str) -> Result<Self, AuthError> {
        let encoding_key = EncodingKey::from_rsa_pem(private_key_pem.as_bytes())?;
        let decoding_key = DecodingKey::from_rsa_pem(public_key_pem.as_bytes())?;
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Ok(Self {
            encoding_key,
            decoding_key,
            hashing: Arc::new(Semaphore::new(cores)),
        })
    }

    /// Runs Argon2 work on the blocking thread pool, bounded by `hashing`.
    async fn run_hashing<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, AuthError> {
        let _permit = self
            .hashing
            .acquire()
            .await
            .map_err(|e| AuthError::Hash(e.to_string()))?;
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| AuthError::Hash(e.to_string()))
    }

    pub async fn create_internal_user(
        &self,
        pool: &PgPool,
        email: &str,
        display_name: &str,
        password: &str,
    ) -> Result<Uuid, AuthError> {
        let email = email.trim().to_lowercase();
        let password = password.to_owned();
        let password_hash = self
            .run_hashing(move || hash_password(password.as_bytes()))
            .await??;

        let mut tx = pool.begin().await?;

        let user_id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (issuer, subject, email, display_name) VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(INTERNAL_ISSUER)
        .bind(&email)
        .bind(&email)
        .bind(display_name)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| match err {
            sqlx::Error::Database(db_err) if db_err.is_unique_violation() => {
                AuthError::UserAlreadyExists
            }
            err => AuthError::Database(err),
        })?;

        sqlx::query("INSERT INTO local_credentials (user_id, password_hash) VALUES ($1, $2)")
            .bind(user_id)
            .bind(password_hash)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;

        Ok(user_id)
    }

    pub async fn login(
        &self,
        pool: &PgPool,
        email: &str,
        password: &str,
    ) -> Result<String, AuthError> {
        let email = email.trim().to_lowercase();
        let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
            "SELECT u.id, u.email, u.display_name, c.password_hash \
             FROM users u JOIN local_credentials c ON c.user_id = u.id \
             WHERE u.issuer = $1 AND u.email = $2 AND u.is_active",
        )
        .bind(INTERNAL_ISSUER)
        .bind(&email)
        .fetch_optional(pool)
        .await?;

        let password = password.to_owned();
        let Some((user_id, email, display_name, password_hash)) = row else {
            self.run_hashing(move || verify_password(password.as_bytes(), &DUMMY_PASSWORD_HASH))
                .await??;
            return Err(AuthError::InvalidCredentials);
        };

        self.run_hashing(move || verify_password(password.as_bytes(), &password_hash))
            .await??;

        self.issue_token(user_id, &email, &display_name)
    }

    pub fn issue_token(
        &self,
        user_id: Uuid,
        email: &str,
        display_name: &str,
    ) -> Result<String, AuthError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after unix epoch")
            .as_secs() as i64;

        let claims = InternalClaims {
            sub: user_id.to_string(),
            iss: INTERNAL_ISSUER.to_string(),
            email: email.to_string(),
            name: display_name.to_string(),
            iat: now,
            exp: now + TOKEN_TTL_SECONDS,
        };

        let token = encode(&Header::new(Algorithm::RS256), &claims, &self.encoding_key)?;
        Ok(token)
    }
}

fn hash_password(password: &[u8]) -> Result<String, AuthError> {
    // Draws a random 16-byte salt from the operating system (getrandom).
    Argon2::default()
        .hash_password(password)
        .map(|hash| hash.to_string())
        .map_err(|e| AuthError::Hash(e.to_string()))
}

fn verify_password(password: &[u8], password_hash: &str) -> Result<(), AuthError> {
    let parsed_hash =
        PasswordHash::new(password_hash).map_err(|e| AuthError::Hash(e.to_string()))?;
    Argon2::default()
        .verify_password(password, &parsed_hash)
        .map_err(|_| AuthError::InvalidCredentials)
}

#[async_trait]
impl TokenValidator for InternalValidator {
    async fn validate(&self, token: &str) -> Result<AuthenticatedUser, AuthError> {
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[INTERNAL_ISSUER]);

        let token_data = decode::<InternalClaims>(token, &self.decoding_key, &validation)?;
        let claims = token_data.claims;

        let user_id =
            Uuid::parse_str(&claims.sub).map_err(|e| AuthError::InvalidToken(e.to_string()))?;

        Ok(AuthenticatedUser {
            user_id,
            issuer: claims.iss,
            subject: claims.sub,
            email: claims.email,
            display_name: claims.name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hashed by argon2 0.5 (`SaltString::generate`), the format of the
    /// credentials already stored in deployed databases.
    const ARGON2_0_5_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$nJ/6wq/8ZmF5kJ5s/Bn3+w$W6X2fq4HRHtNKkLCfgurJV8Y+oJVuavD9hCdjFXkAPg";

    #[test]
    fn hashes_stored_by_earlier_versions_still_verify() {
        verify_password(b"correct horse battery staple", ARGON2_0_5_HASH)
            .expect("the right password should verify");
        assert!(matches!(
            verify_password(b"wrong password", ARGON2_0_5_HASH),
            Err(AuthError::InvalidCredentials)
        ));
    }

    #[test]
    fn hashes_use_a_fresh_salt_and_the_same_phc_format() {
        let first = hash_password(b"secret").expect("hash should compute");
        let second = hash_password(b"secret").expect("hash should compute");
        assert_ne!(first, second);
        assert!(first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        verify_password(b"secret", &first).expect("a fresh hash should verify");
    }

    #[test]
    fn malformed_hashes_are_a_hashing_error() {
        assert!(matches!(
            verify_password(b"secret", "not a phc string"),
            Err(AuthError::Hash(_))
        ));
    }
}
