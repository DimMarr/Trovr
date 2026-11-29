use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use trovr_auth::{InternalValidator, OidcValidator};
use trovr_metadata::NodeStore;
use trovr_storage::ObjectStorage;

#[derive(Debug, Clone)]
pub struct ApiSettings {
    /// Whether `POST /auth/register` may create internal accounts.
    pub allow_registration: bool,
    pub max_upload_bytes: i64,
    pub upload_url_ttl: Duration,
    pub download_url_ttl: Duration,
    /// Login and registration attempts a client IP regains per minute.
    pub auth_rate_limit_per_minute: NonZeroU32,
    /// Attempts a client IP may make in a row.
    pub auth_rate_limit_burst: NonZeroU32,
    /// Reverse proxies in front of the API whose `X-Forwarded-For` entries
    /// are trusted to name the client; 0 uses the socket peer address.
    pub trusted_proxy_hops: usize,
    /// How long an upload may stay unconfirmed before the sweeper deletes it.
    pub pending_upload_ttl: Duration,
}

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub nodes: NodeStore,
    pub storage: ObjectStorage,
    /// `None` when internal accounts are disabled (`auth_mode = oidc`).
    pub internal_auth: Option<Arc<InternalValidator>>,
    /// `None` when external identity providers are disabled
    /// (`auth_mode = internal`).
    pub oidc_auth: Option<Arc<OidcValidator>>,
    pub settings: ApiSettings,
}
