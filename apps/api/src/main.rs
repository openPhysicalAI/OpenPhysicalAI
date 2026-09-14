use openphysicalai_api::{AppConfig, build_app};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let config = AppConfig::from_env();
    let host = config.host.clone();
    let port = config.port;
    let app = build_app(config).await?;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    println!("OpenPhysicalAI Rust API listening at http://{host}:{port}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut termination) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {},
                    _ = termination.recv() => {},
                }
            }
            Err(error) => {
                tracing::warn!(%error, "Could not register SIGTERM handler");
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
