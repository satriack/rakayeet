use std::net::SocketAddr;

use anyhow::bail;
use rakayeet_server::config::{GameConfig, ServerConfig};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let server = ServerConfig::from_env()?;
    server.check_prod()?;

    // Langkah 1: config gameplay masih hardcode. Nanti dimuat dari PostgreSQL.
    let game = GameConfig::default();
    if let Err(errs) = game.validate() {
        bail!("config gameplay tidak valid: {}", errs.join("; "));
    }

    let app = rakayeet_server::build(&server, game);
    let listener = TcpListener::bind(server.bind_addr).await?;
    tracing::info!(
        addr = %server.bind_addr,
        env = ?server.app_env,
        client_dir = %server.client_dir.display(),
        "Rakayeet server jalan: buka http://{}/",
        server.bind_addr
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
