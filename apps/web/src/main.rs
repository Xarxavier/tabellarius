use std::time::Duration;

use tabellarius_web::{AppState, Config, router, spawn_housekeeping};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env().map_err(|e| anyhow::anyhow!("configuration error: {e}"))?;
    let state = AppState::build(&config).await?;
    spawn_housekeeping(state.clone(), Duration::from_secs(15 * 60));

    let app = router(state, &config.web_root);
    let listener = tokio::net::TcpListener::bind(config.listen_addr).await?;
    tracing::info!(
        address = %listener.local_addr()?,
        environment = ?config.environment,
        web_root = %config.web_root.display(),
        "Tabellarius web listening"
    );
    // Connect info: the telemetry rate limit needs the peer address.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
