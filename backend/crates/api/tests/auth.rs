mod common;

use std::net::IpAddr;
use std::num::NonZeroU32;

use axum::http::header::RETRY_AFTER;
use axum::http::{Method, StatusCode};
use common::{TestApp, TestOptions, TestResponse};
use serde_json::{Value, json};

async fn register(app: &TestApp, email: &str, password: &str, display_name: &str) -> TestResponse {
    app.request(
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": email, "password": password, "display_name": display_name })),
    )
    .await
}

async fn login(app: &TestApp, email: &str, password: &str) -> TestResponse {
    app.request(
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .await
}

#[tokio::test]
async fn register_then_login_then_me() {
    let app = TestApp::start().await;

    let registered = register(
        &app,
        " Alice@Example.com ",
        "correct horse battery",
        "Alice",
    )
    .await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{:?}",
        registered.body
    );
    assert_eq!(registered.body["email"], "alice@example.com");
    assert_eq!(registered.body["display_name"], "Alice");

    let logged_in = login(&app, "alice@example.com", "correct horse battery").await;
    assert_eq!(logged_in.status, StatusCode::OK);
    assert_eq!(logged_in.body["token_type"], "Bearer");

    let token = logged_in.body["access_token"].as_str().unwrap();
    let me = app.get("/api/v1/me", token).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["id"], registered.body["id"]);
}

#[tokio::test]
async fn registering_a_taken_email_is_a_conflict() {
    let app = TestApp::start().await;
    register(&app, "bob@example.com", "correct horse battery", "Bob").await;

    let again = register(&app, "BOB@example.com", "another password", "Bob 2").await;

    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(again.body["error"]["code"], "email_taken");
}

#[tokio::test]
async fn registration_validates_its_input() {
    let app = TestApp::start().await;

    for (email, password, display_name) in [
        ("not-an-email", "correct horse battery", "Carol"),
        ("carol@", "correct horse battery", "Carol"),
        ("carol@example.com", "short", "Carol"),
        ("carol@example.com", "correct horse battery", "   "),
    ] {
        let response = register(&app, email, password, display_name).await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{email:?} {password:?} {display_name:?}"
        );
        assert_eq!(response.body["error"]["code"], "invalid_request");
    }
}

#[tokio::test]
async fn login_with_wrong_credentials_is_unauthorized() {
    let app = TestApp::start().await;
    register(&app, "dave@example.com", "correct horse battery", "Dave").await;

    for (email, password) in [
        ("dave@example.com", "wrong password"),
        ("nobody@example.com", "correct horse battery"),
    ] {
        let response = login(&app, email, password).await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        assert_eq!(response.body["error"]["code"], "invalid_credentials");
    }
}

#[tokio::test]
async fn registration_can_be_disabled() {
    let mut options = TestOptions::default();
    options.settings.allow_registration = false;
    let app = TestApp::start_with(options).await;
    app.create_user("erin@example.com").await;

    let response = register(&app, "frank@example.com", "correct horse battery", "Frank").await;
    assert_eq!(response.status, StatusCode::FORBIDDEN);
    assert_eq!(response.body["error"]["code"], "registration_disabled");

    let existing = login(&app, "erin@example.com", common::PASSWORD).await;
    assert_eq!(
        existing.status,
        StatusCode::OK,
        "login still works for existing accounts"
    );
}

#[tokio::test]
async fn internal_endpoints_do_not_exist_in_oidc_mode() {
    let app = TestApp::start_with(TestOptions {
        internal_auth: false,
        oidc_issuer: Some("http://127.0.0.1:9".to_string()),
        ..TestOptions::default()
    })
    .await;

    let registered = register(&app, "gina@example.com", "correct horse battery", "Gina").await;
    let logged_in = login(&app, "gina@example.com", "correct horse battery").await;

    assert_eq!(registered.status, StatusCode::NOT_FOUND);
    assert_eq!(logged_in.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn auth_config_describes_enabled_sign_in_methods() {
    let internal = TestApp::start().await;
    let config = internal
        .request(Method::GET, "/api/v1/auth/config", None, None)
        .await;
    assert_eq!(config.status, StatusCode::OK);
    assert_eq!(
        config.body,
        json!({
            "internal": { "enabled": true, "registration": true },
            "oidc": null,
            "max_upload_bytes": common::MAX_UPLOAD_BYTES,
        })
    );

    let closed = TestApp::start_with(TestOptions {
        settings: trovr_api::ApiSettings {
            allow_registration: false,
            ..TestOptions::default().settings
        },
        ..TestOptions::default()
    })
    .await;
    let config = closed
        .request(Method::GET, "/api/v1/auth/config", None, None)
        .await;
    assert_eq!(config.body["internal"]["registration"], false);

    let oidc = TestApp::start_with(TestOptions {
        internal_auth: false,
        oidc_issuer: Some("https://idp.example.com/realms/trovr/".to_string()),
        ..TestOptions::default()
    })
    .await;
    let config = oidc
        .request(Method::GET, "/api/v1/auth/config", None, None)
        .await;
    assert_eq!(
        config.body["internal"],
        json!({ "enabled": false, "registration": false })
    );
    assert_eq!(
        config.body["oidc"],
        json!({ "issuer": "https://idp.example.com/realms/trovr", "client_id": "trovr" })
    );
}

/// An app allowing two auth attempts per client, refilled every 30 seconds.
async fn rate_limited_app(trusted_proxy_hops: usize) -> TestApp {
    let mut options = TestOptions::default();
    options.settings.auth_rate_limit_per_minute = NonZeroU32::new(2).unwrap();
    options.settings.auth_rate_limit_burst = NonZeroU32::new(2).unwrap();
    options.settings.trusted_proxy_hops = trusted_proxy_hops;
    TestApp::start_with(options).await
}

fn wrong_login() -> Value {
    json!({ "email": "nobody@example.com", "password": "wrong password" })
}

fn ip(address: &str) -> IpAddr {
    address.parse().unwrap()
}

#[tokio::test]
async fn auth_attempts_are_rate_limited_per_client_ip() {
    let app = rate_limited_app(0).await;
    let client = ip("198.51.100.7");

    for _ in 0..2 {
        let response = app
            .post_from(client, None, "/api/v1/auth/login", wrong_login())
            .await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }

    let limited = app
        .post_from(client, None, "/api/v1/auth/login", wrong_login())
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.body["error"]["code"], "rate_limited");
    let retry_after: u64 = limited.headers[RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=30).contains(&retry_after), "{retry_after}");

    let registration = app
        .post_from(
            client,
            None,
            "/api/v1/auth/register",
            json!({ "email": "ivy@example.com", "password": "correct horse battery", "display_name": "Ivy" }),
        )
        .await;
    assert_eq!(
        registration.status,
        StatusCode::TOO_MANY_REQUESTS,
        "registration shares the login budget"
    );

    let other_client = app
        .post_from(
            ip("198.51.100.8"),
            None,
            "/api/v1/auth/login",
            wrong_login(),
        )
        .await;
    assert_eq!(other_client.status, StatusCode::UNAUTHORIZED);

    let config = app
        .request(Method::GET, "/api/v1/auth/config", None, None)
        .await;
    assert_eq!(
        config.status,
        StatusCode::OK,
        "other routes are not limited"
    );
}

#[tokio::test]
async fn forwarded_for_is_ignored_unless_proxies_are_trusted() {
    let app = rate_limited_app(0).await;
    let proxy = ip("10.0.0.2");

    for client in ["203.0.113.1", "203.0.113.2"] {
        app.post_from(proxy, Some(client), "/api/v1/auth/login", wrong_login())
            .await;
    }
    let response = app
        .post_from(
            proxy,
            Some("203.0.113.3"),
            "/api/v1/auth/login",
            wrong_login(),
        )
        .await;

    assert_eq!(response.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn trusted_proxies_identify_clients_by_forwarded_for() {
    let app = rate_limited_app(1).await;
    let proxy = ip("10.0.0.2");

    // The proxy appends the address it saw; whatever the client sent before
    // it is ignored, so a forged header does not escape the limit.
    for forged in ["1.1.1.1", "2.2.2.2"] {
        let response = app
            .post_from(
                proxy,
                Some(&format!("{forged}, 203.0.113.1")),
                "/api/v1/auth/login",
                wrong_login(),
            )
            .await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }
    let limited = app
        .post_from(
            proxy,
            Some("3.3.3.3, 203.0.113.1"),
            "/api/v1/auth/login",
            wrong_login(),
        )
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);

    let other_client = app
        .post_from(
            proxy,
            Some("203.0.113.2"),
            "/api/v1/auth/login",
            wrong_login(),
        )
        .await;
    assert_eq!(other_client.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn ipv6_clients_are_limited_per_64_prefix() {
    let app = rate_limited_app(0).await;

    for address in ["2001:db8::1", "2001:db8::2"] {
        app.post_from(ip(address), None, "/api/v1/auth/login", wrong_login())
            .await;
    }
    let same_prefix = app
        .post_from(
            ip("2001:db8::ffff"),
            None,
            "/api/v1/auth/login",
            wrong_login(),
        )
        .await;
    let other_prefix = app
        .post_from(
            ip("2001:db8:0:1::1"),
            None,
            "/api/v1/auth/login",
            wrong_login(),
        )
        .await;

    assert_eq!(same_prefix.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(other_prefix.status, StatusCode::UNAUTHORIZED);
}
