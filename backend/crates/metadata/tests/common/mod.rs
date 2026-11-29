#![allow(dead_code)]

use std::time::Duration;

use sqlx::PgPool;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ImageExt};
use testcontainers_modules::postgres::Postgres;
use uuid::Uuid;

use trovr_metadata::{FileVersion, MetadataError, NewContent, NewFile, Node, NodeStore};

pub struct TestStore {
    pub store: NodeStore,
    pub pool: PgPool,
    _container: ContainerAsync<Postgres>,
}

pub async fn start_store() -> TestStore {
    let container = Postgres::default()
        .with_tag("16-alpine")
        .start()
        .await
        .expect("postgres container should start");
    let host_port = container
        .get_host_port_ipv4(5432)
        .await
        .expect("postgres port should be published");
    let database_url = format!("postgres://postgres:postgres@127.0.0.1:{host_port}/postgres");

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("should connect to postgres");

    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("migrations should apply cleanly");

    TestStore {
        store: NodeStore::new(pool.clone()),
        pool,
        _container: container,
    }
}

/// How long uploads registered by the helpers below stay pending.
pub const UPLOAD_TTL: Duration = Duration::from_secs(600);

impl TestStore {
    /// Registers the pending upload `create_file` requires, then creates the
    /// file.
    pub async fn create_file(&self, new_file: NewFile) -> Result<Node, MetadataError> {
        self.register(new_file.created_by, &new_file.content).await;
        self.store.create_file(new_file).await
    }

    /// Registers the pending upload `add_version` requires, then adds it.
    pub async fn add_version(
        &self,
        node_id: Uuid,
        created_by: Uuid,
        content: NewContent,
    ) -> Result<FileVersion, MetadataError> {
        self.register(created_by, &content).await;
        self.store.add_version(node_id, created_by, content).await
    }

    /// Ignores failures (e.g. a key registered twice): the call under test
    /// reports what matters.
    async fn register(&self, user_id: Uuid, content: &NewContent) {
        let _ = self
            .store
            .register_upload(
                &content.storage_key,
                user_id,
                content.size_bytes.max(0),
                UPLOAD_TTL,
            )
            .await;
    }
}

pub async fn insert_user(pool: &PgPool, subject: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (issuer, subject, email, display_name) VALUES ('internal', $1, $2, $1) RETURNING id",
    )
    .bind(subject)
    .bind(format!("{subject}@example.com"))
    .fetch_one(pool)
    .await
    .expect("user insert should succeed")
}

pub fn content(storage_key: &str, size_bytes: i64) -> NewContent {
    NewContent {
        storage_key: storage_key.to_string(),
        size_bytes,
        checksum_sha256: None,
    }
}

pub fn new_file(
    created_by: Uuid,
    parent_id: Option<Uuid>,
    name: &str,
    storage_key: &str,
) -> NewFile {
    NewFile {
        created_by,
        parent_id,
        name: name.to_string(),
        mime_type: "text/plain".to_string(),
        content: content(storage_key, 42),
    }
}
