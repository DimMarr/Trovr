use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgExecutor, Postgres, Transaction};
use uuid::Uuid;

use crate::{MetadataError, NewContent, NodeStore};

/// An upload a user was allowed to send to storage and has not confirmed
/// as a file version yet.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct PendingUpload {
    pub storage_key: String,
    pub user_id: Uuid,
    /// Declared when the upload was presigned; the object must have exactly
    /// this size.
    pub size_bytes: i64,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Expired pending uploads, locked so that no other sweeper (e.g. another
/// replica) handles them at the same time. Delete their objects, then call
/// [`ExpiredUploads::forget`]; dropping it instead releases them for a
/// later sweep.
pub struct ExpiredUploads {
    tx: Transaction<'static, Postgres>,
    storage_keys: Vec<String>,
}

impl ExpiredUploads {
    pub fn storage_keys(&self) -> &[String] {
        &self.storage_keys
    }

    /// Deletes the rows, once their objects are gone from storage.
    pub async fn forget(mut self) -> Result<usize, MetadataError> {
        sqlx::query("DELETE FROM pending_uploads WHERE storage_key = ANY($1)")
            .bind(&self.storage_keys)
            .execute(&mut *self.tx)
            .await?;
        self.tx.commit().await?;
        Ok(self.storage_keys.len())
    }
}

impl NodeStore {
    /// Records that `user_id` may upload `size_bytes` at `storage_key` for
    /// the next `ttl`, unless that would exceed the user quota.
    pub async fn register_upload(
        &self,
        storage_key: &str,
        user_id: Uuid,
        size_bytes: i64,
        ttl: Duration,
    ) -> Result<PendingUpload, MetadataError> {
        if size_bytes < 0 {
            return Err(MetadataError::InvalidContent("size must not be negative"));
        }

        let mut tx = self.pool.begin().await?;
        lock_user(&mut tx, user_id).await?;
        self.check_quota(&mut tx, user_id, size_bytes).await?;

        let upload = sqlx::query_as::<_, PendingUpload>(
            "INSERT INTO pending_uploads (storage_key, user_id, size_bytes, expires_at) \
             VALUES ($1, $2, $3, now() + make_interval(secs => $4)) RETURNING *",
        )
        .bind(storage_key)
        .bind(user_id)
        .bind(size_bytes)
        .bind(ttl.as_secs_f64())
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(upload)
    }

    /// Finds the caller's unexpired pending upload at `storage_key`.
    pub async fn pending_upload(
        &self,
        storage_key: &str,
        user_id: Uuid,
    ) -> Result<PendingUpload, MetadataError> {
        let upload = sqlx::query_as::<_, PendingUpload>(
            "SELECT * FROM pending_uploads \
             WHERE storage_key = $1 AND user_id = $2 AND expires_at > now()",
        )
        .bind(storage_key)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;

        match upload {
            Some(upload) => Ok(upload),
            None => Err(missing_upload(&self.pool, storage_key).await),
        }
    }

    /// Queues objects whose deletion failed (e.g. after a purge) for the
    /// sweeper to retry, as already expired uploads. They are recorded with
    /// a size of 0: they no longer count against anyone's quota.
    pub async fn schedule_deletion(
        &self,
        storage_keys: &[String],
        user_id: Uuid,
    ) -> Result<(), MetadataError> {
        sqlx::query(
            "INSERT INTO pending_uploads (storage_key, user_id, size_bytes, expires_at) \
             SELECT key, $2, 0, now() FROM UNNEST($1::TEXT[]) AS key \
             ON CONFLICT (storage_key) DO UPDATE SET expires_at = now()",
        )
        .bind(storage_keys)
        .bind(user_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Bytes stored on behalf of `user_id`: every file version they uploaded
    /// (trashed ones included, until purged) and their pending uploads.
    pub async fn storage_usage(&self, user_id: Uuid) -> Result<i64, MetadataError> {
        usage(&self.pool, user_id).await
    }

    /// Locks up to `limit` expired pending uploads for deletion, skipping
    /// those another sweeper or a confirmation is already handling.
    pub async fn expired_uploads(&self, limit: i64) -> Result<ExpiredUploads, MetadataError> {
        let mut tx = self.pool.begin().await?;
        let storage_keys = sqlx::query_scalar(
            "SELECT storage_key FROM pending_uploads WHERE expires_at <= now() \
             ORDER BY expires_at LIMIT $1 FOR UPDATE SKIP LOCKED",
        )
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        Ok(ExpiredUploads { tx, storage_keys })
    }

    /// Consumes `uploader`'s pending upload for `content`, inside the
    /// transaction recording it as a file version: a concurrent sweep either
    /// already deleted it (and the confirmation fails) or skips it.
    pub(crate) async fn claim_upload(
        &self,
        conn: &mut PgConnection,
        uploader: Uuid,
        content: &NewContent,
    ) -> Result<(), MetadataError> {
        lock_user(conn, uploader).await?;

        let declared: Option<i64> = sqlx::query_scalar(
            "DELETE FROM pending_uploads \
             WHERE storage_key = $1 AND user_id = $2 AND expires_at > now() \
             RETURNING size_bytes",
        )
        .bind(&content.storage_key)
        .bind(uploader)
        .fetch_optional(&mut *conn)
        .await?;

        let Some(declared) = declared else {
            return Err(missing_upload(&mut *conn, &content.storage_key).await);
        };
        if declared != content.size_bytes {
            return Err(MetadataError::UploadSizeMismatch);
        }
        // The upload was already counted at presign time; this only bites
        // when the quota was lowered in between.
        self.check_quota(conn, uploader, content.size_bytes).await
    }

    /// Fails when storing `extra_bytes` more would exceed `user_id`'s quota.
    async fn check_quota(
        &self,
        conn: &mut PgConnection,
        user_id: Uuid,
        extra_bytes: i64,
    ) -> Result<(), MetadataError> {
        match self.user_quota {
            Some(quota) if usage(conn, user_id).await? + extra_bytes > quota => {
                Err(MetadataError::QuotaExceeded)
            }
            _ => Ok(()),
        }
    }
}

/// Serializes a user's quota checks with their concurrent uploads.
async fn lock_user(conn: &mut PgConnection, user_id: Uuid) -> Result<(), MetadataError> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(conn)
        .await?;
    Ok(())
}

async fn usage<'c>(executor: impl PgExecutor<'c>, user_id: Uuid) -> Result<i64, MetadataError> {
    let usage = sqlx::query_scalar(
        "SELECT (SELECT COALESCE(SUM(size_bytes), 0) FROM file_versions WHERE created_by = $1)::BIGINT \
              + (SELECT COALESCE(SUM(size_bytes), 0) FROM pending_uploads WHERE user_id = $1)::BIGINT",
    )
    .bind(user_id)
    .fetch_one(executor)
    .await?;
    Ok(usage)
}

/// Why no pending upload matches: it was already confirmed, or it is
/// unknown (never presigned, another user's, or expired).
async fn missing_upload<'c>(executor: impl PgExecutor<'c>, storage_key: &str) -> MetadataError {
    let used = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM file_versions WHERE storage_key = $1)",
    )
    .bind(storage_key)
    .fetch_one(executor)
    .await;
    match used {
        Ok(true) => MetadataError::StorageKeyInUse,
        Ok(false) => MetadataError::UnknownUpload,
        Err(err) => err.into(),
    }
}
