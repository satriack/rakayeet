//! Satu koneksi WebSocket = satu pemain.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use futures_util::{
    stream::{SplitSink, SplitStream},
    SinkExt, StreamExt,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant as TokioInstant,
};

use crate::{
    config::TrustedProxy,
    lobby::{Cmd, JoinError},
    protocol::{self, err, ClientMsg},
};

/// Pesan client terbesar adalah JOIN: 2 + 48 byte.
const MAX_CLIENT_MSG_BYTES: usize = 64;
const JOIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Antrean kirim per pemain. Harus muat WELCOME + nama semua pemain lain.
const OUT_QUEUE: usize = 256;
/// Client normal kirim input ±20–30×/detik plus lemparan.
const MAX_MSGS_PER_SEC: u32 = 90;

#[derive(Clone)]
pub struct AppState {
    pub game_tx: mpsc::Sender<Cmd>,
    pub ip_conns: Arc<Mutex<HashMap<IpAddr, u32>>>,
    pub max_conns_per_ip: u32,
    pub trusted_proxy: TrustedProxy,
    pub idle_timeout: Duration,
    /// Origin tambahan yang diizinkan (selain host yang sama), mis. "https://rakayeet.id".
    pub allowed_origins: Arc<Vec<String>>,
    /// Batas koneksi baru per detik untuk seluruh server: (awal jendela, jumlah).
    pub new_conns: Arc<Mutex<(Instant, u32)>>,
    pub max_new_conns_per_sec: u32,
    /// `Some` = wajib login; nama pemain = username akun.
    pub accounts: Option<Arc<crate::accounts::Accounts>>,
    /// Penulis catatan anti-cheat (hanya dengan database).
    pub flags: Option<mpsc::Sender<crate::anticheat::Flag>>,
}

/// Tolak WebSocket dari halaman situs lain (Cross-Site WebSocket Hijacking).
/// Tanpa Origin (bukan browser) diizinkan; ancaman ini hanya lewat browser.
pub fn origin_allowed(headers: &HeaderMap, allowed: &[String]) -> bool {
    let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) else {
        return true;
    };
    if allowed.iter().any(|a| a == origin) {
        return true;
    }
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let origin_host = origin.split_once("://").map_or("", |(_, h)| h);
    !host.is_empty() && origin_host.eq_ignore_ascii_case(host)
}

fn allow_new_conn(state: &AppState) -> bool {
    let mut g = state.new_conns.lock().expect("lock");
    if g.0.elapsed() >= Duration::from_secs(1) {
        *g = (Instant::now(), 0);
    }
    g.1 += 1;
    g.1 <= state.max_new_conns_per_sec
}

/// IP pemain untuk batas koneksi. Di belakang proxy tepercaya (Caddy), pakai entri
/// terakhir X-Forwarded-For (yang ditambahkan proxy itu sendiri, jadi tidak bisa dipalsukan client).
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: TrustedProxy) -> IpAddr {
    if !trusted.trusts(peer) {
        return peer;
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .next_back()
        .unwrap_or(peer)
}

/// Jatah koneksi per IP; dilepas otomatis saat koneksi selesai.
struct IpSlot {
    conns: Arc<Mutex<HashMap<IpAddr, u32>>>,
    ip: IpAddr,
}

impl IpSlot {
    fn acquire(conns: &Arc<Mutex<HashMap<IpAddr, u32>>>, ip: IpAddr, max: u32) -> Option<Self> {
        let mut map = conns.lock().unwrap();
        let count = map.entry(ip).or_insert(0);
        if *count >= max {
            return None;
        }
        *count += 1;
        Some(Self {
            conns: conns.clone(),
            ip,
        })
    }
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        let mut map = self.conns.lock().unwrap();
        if let Some(count) = map.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

struct RateLimiter {
    window_start: Instant,
    count: u32,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            window_start: Instant::now(),
            count: 0,
        }
    }

    fn allow(&mut self) -> bool {
        if self.window_start.elapsed() >= Duration::from_secs(1) {
            self.window_start = Instant::now();
            self.count = 0;
        }
        self.count += 1;
        self.count <= MAX_MSGS_PER_SEC
    }
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Response {
    if !origin_allowed(&headers, &state.allowed_origins) {
        return (StatusCode::FORBIDDEN, "origin tidak diizinkan").into_response();
    }
    if !allow_new_conn(&state) {
        return (StatusCode::SERVICE_UNAVAILABLE, "server sibuk, coba lagi").into_response();
    }
    let ip = client_ip(addr.ip(), &headers, state.trusted_proxy);
    let Some(slot) = IpSlot::acquire(&state.ip_conns, ip, state.max_conns_per_ip) else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "terlalu banyak koneksi dari IP ini",
        )
            .into_response();
    };
    // Upgrade tetap diterima supaya browser bisa membaca alasan penolakan (pesan ERROR).
    let login = match &state.accounts {
        None => Ok(None),
        Some(acc) => match crate::accounts::cookie_token(&headers) {
            Some(t) => match acc.user_for_token(&t).await {
                Some(u) if u.banned() => Err(err::BANNED),
                Some(u) => {
                    let (loadout, inv_n, stats, stage_unlocked) = match acc.pg() {
                        Some(db) => {
                            let (l, n) = crate::inventory::loadout(db, u.id).await.unwrap_or_else(|e| {
                                tracing::warn!(error = %e, "gagal memuat tas");
                                (Vec::new(), [0, 0])
                            });
                            let s = crate::stats::load(db, u.id).await.unwrap_or_default();
                            (l, n, s, crate::accounts::stage_unlocked(db, u.id).await)
                        }
                        None => (Vec::new(), [0, 0], Default::default(), 0),
                    };
                    Ok(Some((u.username, crate::lobby::JoinAccount { id: u.id, exp: u.exp, loadout, inv_n, stats, stage_unlocked })))
                }
                None => Err(err::UNAUTHORIZED),
            },
            None => Err(err::UNAUTHORIZED),
        },
    };
    ws.max_message_size(MAX_CLIENT_MSG_BYTES)
        .on_upgrade(move |socket| async move {
            match login {
                Ok(username) => handle_socket(socket, state, username).await,
                Err(code) => {
                    let (mut sink, _) = socket.split();
                    send_error_and_close(&mut sink, code).await;
                }
            }
            drop(slot);
        })
}

async fn handle_socket(socket: WebSocket, state: AppState, login: Option<(String, crate::lobby::JoinAccount)>) {
    let (username, account) = match login {
        Some((n, a)) => (Some(n), Some(a)),
        None => (None, None),
    };
    let account_id = account.as_ref().map(|a| a.id);
    let (mut sink, mut stream) = socket.split();

    let (name, token, map_hash, stage, code) =
        match tokio::time::timeout(JOIN_TIMEOUT, next_binary(&mut stream)).await {
            Ok(Some(buf)) => match protocol::decode_client(&buf) {
                Ok(ClientMsg::Join {
                    name,
                    token,
                    map_hash,
                    stage,
                    code,
                }) => (username.unwrap_or(name), token, map_hash, stage, code),
                _ => return send_error_and_close(&mut sink, err::BAD_MESSAGE).await,
            },
            Ok(None) => return,
            Err(_) => return send_error_and_close(&mut sink, err::JOIN_TIMEOUT).await,
        };

    // Map harus sudah ada layout-nya dan terbuka untuk akun ini (tanpa akun: hanya Taman).
    let unlocked = account.as_ref().map_or(0, |a| a.stage_unlocked);
    let Some(stage) = crate::tuning::Stage::from_id(stage).filter(|s| s.playable() && s.id() <= unlocked) else {
        return send_error_and_close(&mut sink, err::STAGE_LOCKED).await;
    };
    let (out_tx, mut out_rx) = mpsc::channel::<Bytes>(OUT_QUEUE);
    let kick_out = out_tx.clone();
    let mut kick_rx = state.accounts.as_ref().map(|a| a.kick.subscribe());
    let (reply_tx, reply_rx) = oneshot::channel();
    if state
        .game_tx
        .send(Cmd::Join {
            name,
            token,
            map_hash,
            stage,
            code,
            account,
            out: out_tx,
            reply: reply_tx,
        })
        .await
        .is_err()
    {
        return;
    }
    let id = match reply_rx.await {
        Ok(Ok(id)) => id,
        Ok(Err(JoinError::ServerFull)) => {
            return send_error_and_close(&mut sink, err::SERVER_FULL).await
        }
        Ok(Err(JoinError::MapMismatch)) => {
            return send_error_and_close(&mut sink, err::MAP_MISMATCH).await
        }
        Ok(Err(JoinError::RoomNotFound)) => return send_error_and_close(&mut sink, err::ROOM_NOT_FOUND).await,
        Ok(Err(JoinError::RoomStarted)) => return send_error_and_close(&mut sink, err::ROOM_STARTED).await,
        Ok(Err(JoinError::RoomFull)) => return send_error_and_close(&mut sink, err::ROOM_FULL).await,
        Err(_) => return,
    };
    tracing::info!(id, "pemain masuk");

    // Pesan dari game loop → browser.
    // Ping berkala: browser otomatis membalas Pong, jadi koneksi yang mati ketahuan.
    let idle = state.idle_timeout;
    let mut writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(idle / 3);
        ping.tick().await;
        loop {
            tokio::select! {
                msg = out_rx.recv() => match msg {
                    Some(msg) => {
                        if sink.send(Message::Binary(msg)).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                },
                _ = ping.tick() => {
                    if sink.send(Message::Ping(Bytes::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    });

    // Pesan dari browser → game loop.
    let mut limiter = RateLimiter::new();
    // Anti-cheat hanya untuk akun (ada yang bisa ditandai).
    let mut watch = account_id.zip(state.flags.clone()).map(|(uid, tx)| (uid, tx, crate::anticheat::Monitor::new(Instant::now())));
    let flush = |w: &mut Option<(i64, mpsc::Sender<crate::anticheat::Flag>, crate::anticheat::Monitor)>, force: bool| {
        if let Some((uid, tx, m)) = w.as_mut() {
            for (kind, count, detail) in m.take(Instant::now(), force) {
                let _ = tx.try_send(crate::anticheat::Flag { user_id: *uid, kind, count, detail });
            }
        }
    };
    let mut last_seen = TokioInstant::now();
    loop {
        tokio::select! {
            _ = &mut writer => break,
            code = wait_kick(&mut kick_rx, account_id) => {
                tracing::info!(id, code, "diputus oleh admin");
                let _ = kick_out.try_send(protocol::error(code));
                tokio::time::sleep(Duration::from_millis(300)).await;
                break;
            }
            _ = tokio::time::sleep_until(last_seen + idle) => {
                tracing::info!(id, "diputus: tidak ada respons");
                break;
            }
            msg = stream.next() => {
                last_seen = TokioInstant::now();
                let buf = match msg {
                    Some(Ok(Message::Binary(b))) => b,
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => continue, // ping/pong/teks diabaikan
                };
                if !limiter.allow() {
                    tracing::warn!(id, "diputus: kirim pesan terlalu sering");
                    if let Some((_, _, m)) = watch.as_mut() {
                        m.flood();
                    }
                    break;
                }
                // Input dibuang (bukan ditunggu) kalau game loop sedang penuh.
                match protocol::decode_client(&buf) {
                    Ok(ClientMsg::Control { seq, mx, mz, held, presses, aim }) => {
                        if let Some((_, _, m)) = watch.as_mut() {
                            m.control(Instant::now(), seq, mx, mz, held, presses);
                        }
                        let _ = state.game_tx.try_send(Cmd::Control { id, seq, mx, mz, held, presses, aim });
                    }
                    Ok(ClientMsg::WeaponItem { item }) => {
                        let _ = state.game_tx.send(Cmd::WeaponItem { id, item: item as i64 }).await;
                    }
                    Ok(ClientMsg::Weapon { weapon, tier }) => {
                        let _ = state.game_tx.send(Cmd::Weapon { id, weapon, tier }).await;
                    }
                    // Pesan mode PvP (belum aktif): diabaikan di room co-op.
                    Ok(ClientMsg::Input { .. }) | Ok(ClientMsg::Throw { .. }) => {}
                    Ok(ClientMsg::Start) => {
                        let _ = state.game_tx.send(Cmd::Start { id }).await;
                    }
                    Ok(ClientMsg::Extend) => {
                        let _ = state.game_tx.send(Cmd::Extend { id }).await;
                    }
                    Ok(ClientMsg::TransferHost { to }) => {
                        let _ = state.game_tx.send(Cmd::TransferHost { id, to }).await;
                    }
                    Ok(ClientMsg::Join { .. }) | Err(_) => {
                        tracing::warn!(id, "diputus: pesan tidak valid");
                        if let Some((_, _, m)) = watch.as_mut() {
                            let t = buf.first().copied().unwrap_or(0);
                            m.malformed(&format!("tipe {t:#04x}, {} byte", buf.len()));
                        }
                        break;
                    }
                }
                flush(&mut watch, false);
            }
        }
    }

    flush(&mut watch, true);
    let _ = state.game_tx.send(Cmd::Leave { id }).await;
    writer.abort();
}

/// Tunggu perintah admin untuk memutus akun ini (tidak pernah selesai kalau tanpa akun).
async fn wait_kick(rx: &mut Option<tokio::sync::broadcast::Receiver<(i64, u8)>>, account: Option<i64>) -> u8 {
    let (Some(rx), Some(me)) = (rx.as_mut(), account) else {
        return std::future::pending().await;
    };
    loop {
        match rx.recv().await {
            Ok((a, code)) if a == me => return code,
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => return std::future::pending().await,
        }
    }
}

async fn next_binary(stream: &mut SplitStream<WebSocket>) -> Option<Bytes> {
    loop {
        match stream.next().await? {
            Ok(Message::Binary(b)) => return Some(b),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
}

async fn send_error_and_close(sink: &mut SplitSink<WebSocket, Message>, code: u8) {
    let _ = sink.send(Message::Binary(protocol::error(code))).await;
    let _ = sink.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_ip_is_only_trusted_from_the_proxy() {
        let proxy: IpAddr = "127.0.0.1".parse().unwrap();
        let other: IpAddr = "10.0.0.9".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "6.6.6.6, 203.0.113.7".parse().unwrap());
        let only = TrustedProxy::Ip(proxy);
        assert_eq!(
            client_ip(proxy, &h, only),
            "203.0.113.7".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            client_ip(other, &h, only),
            other,
            "bukan dari proxy → abaikan header"
        );
        assert_eq!(
            client_ip(proxy, &h, TrustedProxy::None),
            proxy,
            "tanpa TRUSTED_PROXY → abaikan header"
        );
        assert_eq!(client_ip(proxy, &HeaderMap::new(), only), proxy);
        assert_eq!(
            client_ip(other, &h, TrustedProxy::Any),
            "203.0.113.7".parse::<IpAddr>().unwrap(),
            "proxy hosting (Render): IP proxy berubah-ubah, header selalu dipakai"
        );
    }

    #[test]
    fn cross_site_origin_is_refused() {
        let h = |o: Option<&str>| {
            let mut m = HeaderMap::new();
            m.insert("host", "game.local:8765".parse().unwrap());
            if let Some(o) = o {
                m.insert("origin", o.parse().unwrap());
            }
            m
        };
        let extra = vec!["https://rakayeet.id".to_string()];
        assert!(origin_allowed(&h(Some("http://game.local:8765")), &[]));
        assert!(origin_allowed(&h(None), &[]), "bukan browser");
        assert!(!origin_allowed(&h(Some("https://evil.example")), &[]));
        assert!(origin_allowed(&h(Some("https://rakayeet.id")), &extra));
    }

    #[test]
    fn ip_slot_limits_and_releases() {
        let conns = Arc::new(Mutex::new(HashMap::new()));
        let ip: IpAddr = "10.0.0.1".parse().unwrap();
        let a = IpSlot::acquire(&conns, ip, 2).unwrap();
        let _b = IpSlot::acquire(&conns, ip, 2).unwrap();
        assert!(IpSlot::acquire(&conns, ip, 2).is_none());
        drop(a);
        assert!(IpSlot::acquire(&conns, ip, 2).is_some());
    }

    #[test]
    fn rate_limiter_blocks_after_limit() {
        let mut r = RateLimiter::new();
        for _ in 0..MAX_MSGS_PER_SEC {
            assert!(r.allow());
        }
        assert!(!r.allow());
    }
}
