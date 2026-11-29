-- Objects a client was allowed to upload but has not confirmed yet. A row
-- is consumed when the upload becomes a file version; rows past expires_at
-- are swept, together with their objects, by a background task.
CREATE TABLE pending_uploads (
    storage_key  TEXT PRIMARY KEY,
    user_id      UUID NOT NULL REFERENCES users(id),
    size_bytes   BIGINT NOT NULL CHECK (size_bytes >= 0),  -- declared, signed into the PUT
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_pending_uploads_user_id    ON pending_uploads (user_id);
CREATE INDEX idx_pending_uploads_expires_at ON pending_uploads (expires_at);

-- Storage usage (quotas) is the sum of the versions each user uploaded.
CREATE INDEX idx_file_versions_created_by ON file_versions (created_by);
