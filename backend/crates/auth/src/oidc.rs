use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{AuthError, AuthenticatedUser, TokenValidator};

#[derive(Debug, Deserialize)]
struct DiscoveryDocument {
    jwks_uri: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct OidcClaims {
    sub: String,
    iss: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    /// Some providers send it as a string.
    #[serde(default, deserialize_with = "lenient_bool")]
    email_verified: bool,
    exp: i64,
    iat: i64,
}

fn lenient_bool<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Lenient {
        Bool(bool),
        Text(String),
    }
    Ok(match Option::<Lenient>::deserialize(deserializer)? {
        Some(Lenient::Bool(value)) => value,
        Some(Lenient::Text(text)) => text.eq_ignore_ascii_case("true"),
        None => false,
    })
}

/// How long fetched signing keys are trusted before being refreshed.
const JWKS_TTL: Duration = Duration::from_secs(600);
/// A token signed with a key that is not cached triggers a refresh (key
/// rotation), but never more often than this, so forged `kid`s cannot be used
/// to flood the identity provider.
const JWKS_MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
/// Asymmetric algorithms accepted from the identity provider; `none` and
/// shared-secret (HS*) algorithms never are.
const ALLOWED_ALGORITHMS: &[Algorithm] = &[
    Algorithm::RS256,
    Algorithm::RS384,
    Algorithm::RS512,
    Algorithm::PS256,
    Algorithm::PS384,
    Algorithm::PS512,
    Algorithm::ES256,
    Algorithm::ES384,
];

struct CachedJwks {
    jwks: Arc<JwkSet>,
    fetched_at: Instant,
}

/// Only the issuer, read before the signature is checked to turn away tokens
/// from other issuers without any network call.
#[derive(Deserialize)]
struct UnverifiedIssuer {
    iss: String,
}

pub struct OidcValidator {
    pool: PgPool,
    issuer_url: String,
    client_id: String,
    http_client: reqwest::Client,
    /// Held across a fetch, so concurrent requests share one refresh.
    jwks: Mutex<Option<CachedJwks>>,
}

impl OidcValidator {
    pub fn new(pool: PgPool, issuer_url: String, client_id: String) -> Self {
        Self {
            pool,
            issuer_url: issuer_url.trim_end_matches('/').to_string(),
            client_id,
            http_client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .expect("reqwest client should build with a valid default config"),
            jwks: Mutex::new(None),
        }
    }

    /// The issuer, without a trailing slash.
    pub fn issuer_url(&self) -> &str {
        &self.issuer_url
    }

    /// The client id tokens must be issued for (their `aud`).
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// The cached signing keys, fetched when missing or stale, or refreshed
    /// when `kid` is unknown and the last fetch is old enough.
    async fn signing_keys(&self, kid: &str) -> Result<Arc<JwkSet>, AuthError> {
        let mut cache = self.jwks.lock().await;
        if let Some(cached) = cache.as_ref() {
            let age = cached.fetched_at.elapsed();
            let knows_kid = cached.jwks.find(kid).is_some();
            if age < JWKS_TTL && (knows_kid || age < JWKS_MIN_REFRESH_INTERVAL) {
                return Ok(cached.jwks.clone());
            }
        }
        let jwks = Arc::new(self.fetch_jwks().await?);
        *cache = Some(CachedJwks {
            jwks: jwks.clone(),
            fetched_at: Instant::now(),
        });
        Ok(jwks)
    }

    async fn fetch_jwks(&self) -> Result<JwkSet, AuthError> {
        let discovery_url = format!("{}/.well-known/openid-configuration", self.issuer_url);

        let discovery: DiscoveryDocument = self
            .http_client
            .get(&discovery_url)
            .send()
            .await
            .map_err(|e| AuthError::Discovery(e.to_string()))?
            .json()
            .await
            .map_err(|e| AuthError::Discovery(e.to_string()))?;

        let jwks: JwkSet = self
            .http_client
            .get(&discovery.jwks_uri)
            .send()
            .await
            .map_err(|e| AuthError::Discovery(e.to_string()))?
            .json()
            .await
            .map_err(|e| AuthError::Discovery(e.to_string()))?;

        Ok(jwks)
    }
}

#[async_trait]
impl TokenValidator for OidcValidator {
    async fn validate(&self, token: &str) -> Result<AuthenticatedUser, AuthError> {
        let header = decode_header(token)?;
        if !ALLOWED_ALGORITHMS.contains(&header.alg) {
            return Err(AuthError::InvalidToken(format!(
                "unsupported token algorithm {:?}",
                header.alg
            )));
        }
        let kid = header
            .kid
            .ok_or_else(|| AuthError::InvalidToken("token header is missing a kid".to_string()))?;
        if unverified_issuer(token, header.alg)? != self.issuer_url {
            return Err(AuthError::InvalidToken("unexpected issuer".to_string()));
        }

        let jwks = self.signing_keys(&kid).await?;
        let jwk = jwks
            .find(&kid)
            .ok_or_else(|| AuthError::InvalidToken(format!("no matching jwk for kid {kid}")))?;
        let decoding_key = DecodingKey::from_jwk(jwk)?;

        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[&self.issuer_url]);
        validation.set_audience(&[&self.client_id]);

        let token_data = decode::<OidcClaims>(token, &decoding_key, &validation)?;
        let claims = token_data.claims;

        let email = claims.email.clone().unwrap_or_default();
        let display_name = claims.name.clone().unwrap_or_else(|| claims.sub.clone());

        // Every request authenticates, so only write when the profile is new
        // or changed: the common case is a single indexed read.
        let (user_id, is_active): (Uuid, bool) = sqlx::query_as(
            "WITH existing AS (
                 SELECT id, is_active FROM users
                 WHERE issuer = $1 AND subject = $2 AND email = $3 AND display_name = $4
                   AND email_verified = $5
             ),
             upserted AS (
                 INSERT INTO users (issuer, subject, email, display_name, email_verified)
                 SELECT $1, $2, $3, $4, $5 WHERE NOT EXISTS (SELECT 1 FROM existing)
                 ON CONFLICT (issuer, subject) DO UPDATE
                 SET email = EXCLUDED.email, display_name = EXCLUDED.display_name,
                     email_verified = EXCLUDED.email_verified, updated_at = now()
                 RETURNING id, is_active
             )
             SELECT id, is_active FROM existing UNION ALL SELECT id, is_active FROM upserted",
        )
        .bind(&claims.iss)
        .bind(&claims.sub)
        .bind(&email)
        .bind(&display_name)
        .bind(claims.email_verified)
        .fetch_one(&self.pool)
        .await?;

        if !is_active {
            return Err(AuthError::InvalidCredentials);
        }

        Ok(AuthenticatedUser {
            user_id,
            issuer: claims.iss,
            subject: claims.sub,
            email,
            display_name,
        })
    }
}

/// Reads `iss` without checking the signature; only used to reject tokens
/// early, never to trust them.
fn unverified_issuer(token: &str, alg: Algorithm) -> Result<String, AuthError> {
    let mut validation = Validation::new(alg);
    validation.insecure_disable_signature_validation();
    validation.validate_exp = false;
    validation.validate_aud = false;
    validation.required_spec_claims.clear();
    let data = decode::<UnverifiedIssuer>(token, &DecodingKey::from_secret(&[]), &validation)?;
    Ok(data.claims.iss.trim_end_matches('/').to_string())
}
