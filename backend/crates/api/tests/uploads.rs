mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::{TestApp, TestOptions};
use serde_json::json;
use trovr_api::{ApiSettings, sweep_expired_uploads};
use trovr_metadata::{NewContent, NewFile};
use trovr_storage::ObjectStorage;

async fn pending_keys(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar("SELECT storage_key FROM pending_uploads ORDER BY storage_key")
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

fn with_pending_ttl(pending_upload_ttl: Duration) -> TestOptions {
    TestOptions {
        garage: true,
        settings: ApiSettings {
            pending_upload_ttl,
            ..TestOptions::default().settings
        },
        ..TestOptions::default()
    }
}

#[tokio::test]
async fn uploads_stay_pending_until_confirmed() {
    let app = TestApp::start_with_storage().await;
    let alice = app.create_user("alice@example.com").await;

    let storage_key = app.upload(&alice, "text/plain", b"hello").await;
    assert_eq!(pending_keys(&app).await, std::slice::from_ref(&storage_key));

    let confirmed = app
        .post(
            "/api/v1/files",
            &alice.token,
            json!({ "storage_key": storage_key, "name": "a.txt" }),
        )
        .await;
    assert_eq!(
        confirmed.status,
        StatusCode::CREATED,
        "{:?}",
        confirmed.body
    );
    assert!(pending_keys(&app).await.is_empty());
}

#[tokio::test]
async fn the_declared_size_is_signed_into_the_upload() {
    let app = TestApp::start_with_storage().await;
    let alice = app.create_user("alice@example.com").await;
    let initiated = app
        .post(
            "/api/v1/uploads",
            &alice.token,
            json!({ "size_bytes": 3, "mime_type": "text/plain" }),
        )
        .await;
    assert_eq!(initiated.body["upload"]["headers"]["content-length"], "3");

    let response = app
        .try_put_presigned(&initiated.body["upload"], b"more than three bytes")
        .await;

    assert!(
        response.status().is_client_error(),
        "storage accepted {}",
        response.status()
    );
}

#[tokio::test]
async fn keys_that_were_never_presigned_cannot_be_confirmed() {
    let app = TestApp::start_with_storage().await;
    let alice = app.create_user("alice@example.com").await;

    let confirmed = app
        .post(
            "/api/v1/files",
            &alice.token,
            json!({ "storage_key": ObjectStorage::new_object_key(alice.id), "name": "a.txt" }),
        )
        .await;

    assert_eq!(confirmed.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(confirmed.body["error"]["code"], "invalid_upload");
}

#[tokio::test]
async fn expired_uploads_cannot_be_confirmed_and_are_swept() {
    let app = TestApp::start_with(with_pending_ttl(Duration::ZERO)).await;
    let alice = app.create_user("alice@example.com").await;
    let storage_key = app.upload(&alice, "text/plain", b"too late").await;
    assert!(
        app.state
            .storage
            .head(&storage_key)
            .await
            .unwrap()
            .is_some()
    );

    let confirmed = app
        .post(
            "/api/v1/files",
            &alice.token,
            json!({ "storage_key": storage_key, "name": "a.txt" }),
        )
        .await;
    assert_eq!(confirmed.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(confirmed.body["error"]["code"], "invalid_upload");

    assert_eq!(sweep_expired_uploads(&app.state).await.unwrap(), 1);
    assert_eq!(app.state.storage.head(&storage_key).await.unwrap(), None);
    assert!(pending_keys(&app).await.is_empty());
    assert_eq!(sweep_expired_uploads(&app.state).await.unwrap(), 0);
}

#[tokio::test]
async fn sweeping_keeps_live_uploads_and_confirmed_files() {
    let app = TestApp::start_with_storage().await;
    let alice = app.create_user("alice@example.com").await;
    let file = app.upload_file(&alice, None, "a.txt", b"kept").await;
    let pending = app.upload(&alice, "text/plain", b"pending").await;

    assert_eq!(sweep_expired_uploads(&app.state).await.unwrap(), 0);

    assert!(app.state.storage.head(&pending).await.unwrap().is_some());
    let download = app
        .get(
            &format!("/api/v1/nodes/{}/download", file["id"].as_str().unwrap()),
            &alice.token,
        )
        .await;
    let bytes = app.fetch(&download.body).await.bytes().await.unwrap();
    assert_eq!(bytes.as_ref(), b"kept");
}

#[tokio::test]
async fn quotas_bound_what_each_user_stores() {
    let app = TestApp::start_with(TestOptions {
        garage: true,
        user_quota: Some(10),
        ..TestOptions::default()
    })
    .await;
    let alice = app.create_user("alice@example.com").await;
    let bob = app.create_user("bob@example.com").await;

    app.upload_file(&alice, None, "a.txt", b"12345").await;
    // Pending uploads count too.
    app.upload(&alice, "text/plain", b"123").await;

    let refused = app
        .post(
            "/api/v1/uploads",
            &alice.token,
            json!({ "size_bytes": 3, "mime_type": "text/plain" }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(refused.body["error"]["code"], "quota_exceeded");

    let me = app.get("/api/v1/me", &alice.token).await;
    assert_eq!(
        me.body["storage"],
        json!({ "used_bytes": 8, "quota_bytes": 10 })
    );

    // Quotas are per user.
    app.upload(&bob, "text/plain", b"0123456789").await;
}

#[tokio::test]
async fn me_reports_unlimited_storage_without_a_quota() {
    let app = TestApp::start().await;
    let alice = app.create_user("alice@example.com").await;

    let me = app.get("/api/v1/me", &alice.token).await;

    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["email"], "alice@example.com");
    assert_eq!(
        me.body["storage"],
        json!({ "used_bytes": 0, "quota_bytes": null })
    );
}

#[tokio::test]
async fn objects_storage_failed_to_delete_on_purge_are_swept_later() {
    // Storage is unreachable: purging cannot delete the object right away.
    let app = TestApp::start().await;
    let alice = app.create_user("alice@example.com").await;
    let storage_key = ObjectStorage::new_object_key(alice.id);
    app.state
        .nodes
        .register_upload(&storage_key, alice.id, 4, Duration::from_secs(60))
        .await
        .unwrap();
    let file = app
        .state
        .nodes
        .create_file(NewFile {
            created_by: alice.id,
            parent_id: None,
            name: "a.txt".to_string(),
            mime_type: "text/plain".to_string(),
            content: NewContent {
                storage_key: storage_key.clone(),
                size_bytes: 4,
                checksum_sha256: None,
            },
        })
        .await
        .unwrap();
    app.delete(&format!("/api/v1/nodes/{}", file.id), &alice.token)
        .await;

    let purged = app
        .delete(&format!("/api/v1/trash/{}", file.id), &alice.token)
        .await;

    assert_eq!(purged.status, StatusCode::NO_CONTENT);
    assert_eq!(pending_keys(&app).await, [storage_key]);
    assert!(
        sweep_expired_uploads(&app.state).await.is_err(),
        "the sweep retries, and fails while storage is down"
    );
    assert_eq!(pending_keys(&app).await.len(), 1);
}
