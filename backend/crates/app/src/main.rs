use std::net::SocketAddr;
use std::time::Duration;

use trovr::{
    build_state, health_check, init_tracing, run_migrations, shutdown_signal, spawn_upload_sweeper,
};
use trovr_config::AppConfig;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = AppConfig::from_env()?;
    init_tracing(&config.log_format);

    tracing::info!(bind_addr = %config.bind_addr, "starting trovr");

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.database_url)
        .await?;

    run_migrations(&pool).await?;
    health_check(&pool).await?;
    tracing::info!("migrations applied and database reachable");

    let state = build_state(&config, pool)?;
    let sweeper = spawn_upload_sweeper(
        state.clone(),
        Duration::from_secs(config.upload_sweep_interval_seconds),
    );
    let listener = tokio::net::TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");

    // Peer addresses identify clients for the auth rate limiter.
    let app = trovr_api::router(state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    sweeper.abort();

    Ok(())
}
