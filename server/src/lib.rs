#![recursion_limit = "256"]
pub mod accounts;
pub mod anticheat;
pub mod stats;
pub mod talents;
pub mod admin;
pub mod config;
pub mod coop;
pub mod game;
pub mod http;
pub mod inventory;
pub mod lobby;
pub mod map;
pub mod protocol;
pub mod totp;
pub mod tower;
pub mod shop;
pub mod tuning;
pub mod ws;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::Router;
use tokio::sync::mpsc;

use crate::{
    config::{GameConfig, ServerConfig},
    lobby::Lobby,
    ws::AppState,
};

/// Menjalankan game loop di background dan mengembalikan router HTTP/WebSocket.
pub fn build(server: &ServerConfig, game_cfg: GameConfig) -> Router {
    build_with(server, game_cfg, accounts::Accounts::in_memory())
}

/// Sama seperti [`build`] tetapi dengan penyimpanan akun tertentu (mis. Postgres).
pub fn build_with(
    server: &ServerConfig,
    game_cfg: GameConfig,
    accounts: Arc<accounts::Accounts>,
) -> Router {
    let (game_tx, game_rx) = mpsc::channel(4096);
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let lobby = Lobby::new(game_cfg, seed).with_exp_sink(accounts.spawn_exp_writer());
    tokio::spawn(lobby::run(lobby, game_rx));

    let flags = accounts.pg().cloned().map(anticheat::spawn_writer);
    let state = AppState {
        game_tx,
        ip_conns: Arc::new(Mutex::new(HashMap::new())),
        max_conns_per_ip: server.max_conns_per_ip,
        trusted_proxy: server.trusted_proxy,
        idle_timeout: std::time::Duration::from_secs(server.idle_timeout_s.max(3)),
        allowed_origins: Arc::new(server.allowed_origins.clone()),
        new_conns: Arc::new(Mutex::new((std::time::Instant::now(), 0))),
        max_new_conns_per_sec: server.max_new_conns_per_sec,
        accounts: if server.auth_required { Some(accounts.clone()) } else { None },
        flags,
    };
    let api = accounts::ApiState {
        accounts,
        trusted_proxy: server.trusted_proxy,
        allowed_origins: Arc::new(server.allowed_origins.clone()),
        cookie_secure: server.cookie_secure,
    };
    let mut app = http::router(&server.client_dir, state).merge(accounts::router(api.clone())).merge(inventory::router(api.clone())).merge(stats::router(api.clone())).merge(talents::router(api.clone())).merge(tower::router(api.clone()));
    if let Some(db) = api.accounts.pg() {
        let html = std::fs::read_to_string(server.client_dir.join("admin.html")).unwrap_or_else(|_| "admin.html tidak ditemukan".into());
        app = app
            .merge(admin::router(admin::AdminState {
                db: db.clone(),
                accounts: api.accounts.clone(),
                trusted_proxy: server.trusted_proxy,
                allowed_origins: api.allowed_origins.clone(),
                cookie_secure: server.cookie_secure,
            }))
            .merge(Router::new().route("/admin", axum::routing::get(admin::page)).with_state(Arc::new(html)));
    }
    app
}
