pub mod config;
pub mod coop;
pub mod game;
pub mod http;
pub mod lobby;
pub mod map;
pub mod protocol;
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
    let (game_tx, game_rx) = mpsc::channel(4096);
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    tokio::spawn(lobby::run(Lobby::new(game_cfg, seed), game_rx));

    let state = AppState {
        game_tx,
        ip_conns: Arc::new(Mutex::new(HashMap::new())),
        max_conns_per_ip: server.max_conns_per_ip,
        trusted_proxy: server.trusted_proxy,
        idle_timeout: std::time::Duration::from_secs(server.idle_timeout_s.max(3)),
        allowed_origins: Arc::new(server.allowed_origins.clone()),
        new_conns: Arc::new(Mutex::new((std::time::Instant::now(), 0))),
        max_new_conns_per_sec: server.max_new_conns_per_sec,
    };
    http::router(&server.client_dir, state)
}
