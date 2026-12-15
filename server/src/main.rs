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

    let accounts = match &server.database_url {
        Some(url) => rakayeet_server::accounts::Accounts::postgres(url).await?,
        None => {
            if server.app_env == rakayeet_server::config::AppEnv::Prod {
                bail!("PROD wajib DATABASE_URL (akun pemain)");
            }
            tracing::warn!("DATABASE_URL kosong: akun disimpan di memori dan hilang saat restart");
            rakayeet_server::accounts::Accounts::in_memory()
        }
    };
    if let (Ok(u), Ok(p)) = (std::env::var("ADMIN_USERNAME"), std::env::var("ADMIN_PASSWORD")) {
        if accounts.pg().is_some() {
            rakayeet_server::admin::bootstrap(&accounts, u.trim(), &p).await?;
        } else {
            tracing::warn!("ADMIN_USERNAME diabaikan: panel admin butuh DATABASE_URL");
        }
    }
    if let Some(db) = accounts.pg() {
        rakayeet_server::admin::load_tuning(db).await;
    }
    let app = rakayeet_server::build_with(&server, game, accounts);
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
