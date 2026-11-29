use trovr_metadata::MetadataError;
use trovr_storage::StorageError;

use crate::AppState;

/// Expired uploads deleted per batch (S3 deletes up to 1000 keys at once).
const SWEEP_BATCH: i64 = 1000;

#[derive(Debug, thiserror::Error)]
pub enum SweepError {
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Deletes expired pending uploads from storage, then forgets them; returns
/// how many were deleted. Safe to run concurrently (e.g. on every replica):
/// each batch is locked, and others skip it. When storage fails, the batch
/// is kept for the next sweep.
pub async fn sweep_expired_uploads(state: &AppState) -> Result<usize, SweepError> {
    let mut deleted = 0;
    loop {
        let expired = state.nodes.expired_uploads(SWEEP_BATCH).await?;
        let count = expired.storage_keys().len();
        if count == 0 {
            return Ok(deleted);
        }
        state.storage.delete(expired.storage_keys()).await?;
        deleted += expired.forget().await?;
        if i64::try_from(count).unwrap_or(i64::MAX) < SWEEP_BATCH {
            return Ok(deleted);
        }
    }
}
