use std::path::Path;

use axum::{
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
};

use crate::ws::{self, AppState};

/// Hanya file yang benar-benar dipakai game yang disajikan. Tambahkan di sini kalau
/// rakayeet.html mulai memakai file baru.
const PUBLIC_FILES: &[&str] = &[
    "rakayeet.html",
    "model.js",
    "fx_bolt.png",
    "fx_wind.glb",
    "bite.mp3",
    "hit1.mp3",
    "hit2.mp3",
    "lose.mp3",
    "win.mp3",
    "manifest.webmanifest",
];

/// `/` → rakayeet.html, `/ws` → WebSocket, sisanya file game dari `client_dir`.
/// File dikompres gzip bila browser mendukung, dan diberi header cache.
pub fn router(client_dir: &Path, state: AppState) -> Router {
    let statics = Router::new()
        .route_service("/", ServeFile::new(client_dir.join("rakayeet.html")))
        .fallback_service(ServeDir::new(client_dir))
        .layer(middleware::from_fn(cache_headers))
        .layer(middleware::from_fn(only_public_files))
        .layer(CompressionLayer::new());

    Router::new()
        .route("/ws", get(ws::ws_handler))
        .route("/api/room/{code}", get(room_info))
        .with_state(state)
        .merge(statics)
}

/// Folder client juga berisi `server/`, dokumen, dan aset yang tidak dipakai.
async fn only_public_files(req: Request, next: Next) -> Response {
    if is_public_path(req.uri().path()) {
        next.run(req).await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// HTML selalu dicek ulang (supaya perubahan game langsung terpakai);
/// aset lain boleh disimpan browser 1 hari.
async fn cache_headers(req: Request, next: Next) -> Response {
    let value = cache_control(req.uri().path());
    let mut res = next.run(req).await;
    if res.status().is_success() {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    res
}

pub fn cache_control(path: &str) -> &'static str {
    if path == "/" || path.ends_with(".html") {
        "no-cache"
    } else {
        "public, max-age=86400"
    }
}

pub fn is_public_path(path: &str) -> bool {
    let rel = path.trim_start_matches('/');
    rel.is_empty() || PUBLIC_FILES.contains(&rel)
}

/// Info room untuk "Join with code": map, masih menunggu atau tidak, jumlah pemain. 404 = tidak ada.
async fn room_info(
    axum::extract::State(st): axum::extract::State<AppState>,
    axum::extract::Path(code): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse, Json};
    let code = code.trim().to_ascii_uppercase();
    if code.len() != crate::lobby::CODE_LEN || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "room_not_found" }))).into_response();
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    if st.game_tx.send(crate::lobby::Cmd::RoomInfo { code, reply: tx }).await.is_err() {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({ "error": "server" }))).into_response();
    }
    match rx.await {
        Ok(Some(r)) => Json(serde_json::json!({ "stage": r.stage.id(), "waiting": r.waiting, "players": r.players, "size": r.size })).into_response(),
        _ => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "room_not_found" }))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::{cache_control, is_public_path};

    #[test]
    fn game_assets_are_public() {
        for p in ["/", "/rakayeet.html", "/model.js", "/fx_bolt.png", "/fx_wind.glb", "/hit1.mp3", "/win.mp3"] {
            assert!(is_public_path(p), "{p}");
        }
    }

    #[test]
    fn server_code_docs_unused_assets_and_tricks_are_hidden() {
        for p in [
            "/server/Cargo.toml",
            "/server/src/main.rs",
            "/server/map.json",
            "/ARCHITECTURE.md",
            "/cube-guy.glb",
            "/au_atk.png",
            "/unused-sounds/die.mp3",
            "/.env",
            "/.git/config",
            "/%2e%2e/etc/passwd.html",
            "/a//model.js",
            "/./model.js",
            "/unused-sounds/../model.js",
        ] {
            assert!(!is_public_path(p), "{p}");
        }
    }

    #[test]
    fn html_is_revalidated_and_assets_cached() {
        assert_eq!(cache_control("/"), "no-cache");
        assert_eq!(cache_control("/rakayeet.html"), "no-cache");
        assert_eq!(cache_control("/model.js"), "public, max-age=86400");
    }
}

