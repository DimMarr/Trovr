mod common;

use std::time::Duration;

use common::{UPLOAD_TTL, content, insert_user, new_file, start_store};
use trovr_metadata::{MetadataError, NodeStore};

#[tokio::test]
async fn confirming_consumes_the_pending_upload() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    let pending = db
        .store
        .register_upload("k1", alice, 42, UPLOAD_TTL)
        .await
        .unwrap();
    assert_eq!(pending.size_bytes, 42);
    assert!(pending.expires_at > pending.created_at);
    assert_eq!(db.store.pending_upload("k1", alice).await.unwrap(), pending);

    db.store
        .create_file(new_file(alice, None, "a.txt", "k1"))
        .await
        .unwrap();

    assert!(matches!(
        db.store.pending_upload("k1", alice).await,
        Err(MetadataError::StorageKeyInUse)
    ));
    assert!(matches!(
        db.store
            .create_file(new_file(alice, None, "b.txt", "k1"))
            .await,
        Err(MetadataError::StorageKeyInUse)
    ));
}

#[tokio::test]
async fn unknown_foreign_and_expired_uploads_cannot_be_confirmed() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    let bob = insert_user(&db.pool, "bob").await;
    db.store
        .register_upload("alices", alice, 42, UPLOAD_TTL)
        .await
        .unwrap();
    db.store
        .register_upload("expired", alice, 42, Duration::ZERO)
        .await
        .unwrap();

    for (user, key) in [
        (alice, "never-presigned"),
        (bob, "alices"),
        (alice, "expired"),
    ] {
        assert!(
            matches!(
                db.store.pending_upload(key, user).await,
                Err(MetadataError::UnknownUpload)
            ),
            "{key}"
        );
        assert!(
            matches!(
                db.store
                    .create_file(new_file(user, None, "x.txt", key))
                    .await,
                Err(MetadataError::UnknownUpload)
            ),
            "{key}"
        );
    }

    let file = db
        .create_file(new_file(bob, None, "bob.txt", "bobs"))
        .await
        .unwrap();
    assert!(matches!(
        db.store
            .add_version(file.id, bob, content("alices", 42))
            .await,
        Err(MetadataError::UnknownUpload)
    ));
}

#[tokio::test]
async fn confirmed_content_must_have_the_declared_size() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    db.store
        .register_upload("k1", alice, 41, UPLOAD_TTL)
        .await
        .unwrap();

    assert!(matches!(
        db.store
            .create_file(new_file(alice, None, "a.txt", "k1"))
            .await,
        Err(MetadataError::UploadSizeMismatch)
    ));
    // The failed confirmation left the upload pending.
    assert!(db.store.pending_upload("k1", alice).await.is_ok());
}

#[tokio::test]
async fn quotas_count_versions_and_pending_uploads() {
    let db = start_store().await;
    let store = NodeStore::new(db.pool.clone()).with_user_quota(Some(100));
    let alice = insert_user(&db.pool, "alice").await;
    let bob = insert_user(&db.pool, "bob").await;

    store
        .register_upload("v1", alice, 42, UPLOAD_TTL)
        .await
        .unwrap();
    let file = store
        .create_file(new_file(alice, None, "a.txt", "v1"))
        .await
        .unwrap();
    store
        .register_upload("pending", alice, 50, UPLOAD_TTL)
        .await
        .unwrap();
    assert_eq!(store.storage_usage(alice).await.unwrap(), 92);

    assert!(matches!(
        store.register_upload("v2", alice, 9, UPLOAD_TTL).await,
        Err(MetadataError::QuotaExceeded)
    ));
    store
        .register_upload("v2", alice, 8, UPLOAD_TTL)
        .await
        .unwrap();
    store
        .add_version(file.id, alice, content("v2", 8))
        .await
        .unwrap();
    assert_eq!(store.storage_usage(alice).await.unwrap(), 100);

    // Quotas are per user.
    store
        .register_upload("bobs", bob, 100, UPLOAD_TTL)
        .await
        .unwrap();
}

#[tokio::test]
async fn confirming_rechecks_a_lowered_quota() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    db.store
        .register_upload("k1", alice, 42, UPLOAD_TTL)
        .await
        .unwrap();
    let lowered = NodeStore::new(db.pool.clone()).with_user_quota(Some(41));

    assert!(matches!(
        lowered
            .create_file(new_file(alice, None, "a.txt", "k1"))
            .await,
        Err(MetadataError::QuotaExceeded)
    ));
}

#[tokio::test]
async fn sweeps_take_expired_uploads_once() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    for key in ["old-1", "old-2", "old-3"] {
        db.store
            .register_upload(key, alice, 1, Duration::ZERO)
            .await
            .unwrap();
    }
    db.store
        .register_upload("live", alice, 1, UPLOAD_TTL)
        .await
        .unwrap();

    let first = db.store.expired_uploads(2).await.unwrap();
    let second = db.store.expired_uploads(10).await.unwrap();
    let mut keys: Vec<String> = first
        .storage_keys()
        .iter()
        .chain(second.storage_keys())
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(first.storage_keys().len(), 2);
    assert_eq!(keys, ["old-1", "old-2", "old-3"]);

    // An abandoned sweep (storage failed) leaves its uploads for the next.
    drop(second);
    assert_eq!(first.forget().await.unwrap(), 2);
    let retry = db.store.expired_uploads(10).await.unwrap();
    assert_eq!(retry.storage_keys().len(), 1);
    retry.forget().await.unwrap();

    let remaining: Vec<String> = sqlx::query_scalar("SELECT storage_key FROM pending_uploads")
        .fetch_all(&db.pool)
        .await
        .unwrap();
    assert_eq!(remaining, ["live"]);
}
