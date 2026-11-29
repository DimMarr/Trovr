//! Per client IP rate limiting of the unauthenticated auth routes.
//!
//! Each API replica keeps its own counters in memory: with N replicas behind
//! a load balancer a client gets up to N times the configured budget. That
//! is enough to keep Argon2 floods and password guessing in check without a
//! shared store.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{HeaderValue, RETRY_AFTER};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use governor::clock::Clock;
use governor::{DefaultKeyedRateLimiter, Quota};

use crate::{ApiError, ApiSettings};

/// Forget idle clients every this many checks, so the table does not grow
/// with every address ever seen.
const CLEANUP_EVERY: u32 = 1024;

pub(crate) struct AuthRateLimiter {
    limiter: DefaultKeyedRateLimiter<IpAddr>,
    trusted_proxy_hops: usize,
    checks: AtomicU32,
}

impl AuthRateLimiter {
    pub(crate) fn new(settings: &ApiSettings) -> Self {
        let quota = Quota::per_minute(settings.auth_rate_limit_per_minute)
            .allow_burst(settings.auth_rate_limit_burst);
        Self {
            limiter: DefaultKeyedRateLimiter::keyed(quota),
            trusted_proxy_hops: settings.trusted_proxy_hops,
            checks: AtomicU32::new(0),
        }
    }

    /// The address the budget is counted against.
    fn client_key(&self, peer: Option<IpAddr>, headers: &HeaderMap) -> IpAddr {
        let ip = forwarded_client(headers, self.trusted_proxy_hops)
            .or(peer)
            // Only reachable if the server is not given peer addresses.
            .unwrap_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        match ip {
            // One IPv6 host usually owns a whole /64.
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None => {
                    let bits = u128::from(v6) & !((1u128 << 64) - 1);
                    IpAddr::V6(Ipv6Addr::from(bits))
                }
            },
            v4 => v4,
        }
    }

    /// `Err` holds how long the client has to wait.
    fn check(&self, key: IpAddr) -> Result<(), std::time::Duration> {
        if self.checks.fetch_add(1, Ordering::Relaxed) % CLEANUP_EVERY == CLEANUP_EVERY - 1 {
            self.limiter.retain_recent();
        }
        self.limiter
            .check_key(&key)
            .map_err(|not_until| not_until.wait_time_from(self.limiter.clock().now()))
    }
}

/// The client address as seen by the outermost of `hops` trusted proxies,
/// each of which appends the address it received the request from. Entries
/// further left were written by the client and are ignored.
fn forwarded_client(headers: &HeaderMap, hops: usize) -> Option<IpAddr> {
    if hops == 0 {
        return None;
    }
    let entries: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .collect();
    let index = entries.len().saturating_sub(hops);
    entries.get(index)?.parse().ok()
}

pub(crate) async fn limit(
    State(limiter): State<Arc<AuthRateLimiter>>,
    request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    let key = limiter.client_key(peer, request.headers());
    match limiter.check(key) {
        Ok(()) => next.run(request).await,
        Err(wait) => {
            let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
            let error = ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many attempts, try again later",
            );
            ([(RETRY_AFTER, HeaderValue::from(seconds.max(1)))], error).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(forwarded_for: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in forwarded_for {
            headers.append("x-forwarded-for", value.parse().unwrap());
        }
        headers
    }

    fn ip(address: &str) -> Option<IpAddr> {
        Some(address.parse().unwrap())
    }

    #[test]
    fn forwarded_for_counts_trusted_hops_from_the_right() {
        let chain = headers(&["6.6.6.6, 203.0.113.1", "10.0.0.5"]);

        assert_eq!(forwarded_client(&chain, 0), None);
        assert_eq!(forwarded_client(&chain, 1), ip("10.0.0.5"));
        assert_eq!(forwarded_client(&chain, 2), ip("203.0.113.1"));
        // Fewer entries than proxies: the request skipped one of them.
        assert_eq!(
            forwarded_client(&headers(&["203.0.113.1"]), 2),
            ip("203.0.113.1")
        );
        assert_eq!(forwarded_client(&headers(&["garbage"]), 1), None);
        assert_eq!(forwarded_client(&HeaderMap::new(), 1), None);
    }
}
