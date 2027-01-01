//! Menjalankan server sungguhan di port acak lalu menyambung lewat WebSocket/HTTP.

use std::{net::SocketAddr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use rakayeet_server::{
    build,
    config::{GameConfig, ServerConfig},
    protocol::{self, err, s2c},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest, tungstenite::Message, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn start(game: GameConfig, max_conns_per_ip: u32) -> SocketAddr {
    start_auth(game, max_conns_per_ip, false).await
}

async fn start_auth(game: GameConfig, max_conns_per_ip: u32, auth: bool) -> SocketAddr {
    let client_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/..").to_string();
    let limit = max_conns_per_ip.to_string();
    let server = ServerConfig::from_lookup(|k| match k {
        "CLIENT_DIR" => Some(client_dir.clone()),
        "MAX_CONNS_PER_IP" => Some(limit.clone()),
        "AUTH_REQUIRED" => Some(auth.to_string()),
        _ => None,
    })
    .unwrap();
    let app = build(&server, game);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    addr
}

/// Room 1 pemain: langsung mulai saat join.
fn solo_rooms() -> GameConfig {
    GameConfig {
        room_size: 1,
        ..GameConfig::default()
    }
}

async fn connect(addr: SocketAddr) -> Ws {
    connect_async(format!("ws://{addr}/ws")).await.unwrap().0
}

async fn send(ws: &mut Ws, bytes: Vec<u8>) {
    ws.send(Message::Binary(bytes.into())).await.unwrap();
}

/// Pesan binary berikutnya, atau `None` kalau koneksi ditutup / 2 detik tanpa pesan.
async fn recv(ws: &mut Ws) -> Option<Vec<u8>> {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .ok()??
            .ok()?;
        match msg {
            Message::Binary(b) => return Some(b.to_vec()),
            Message::Close(_) => return None,
            _ => continue,
        }
    }
}

async fn recv_kind(ws: &mut Ws, kind: u8) -> Vec<u8> {
    for _ in 0..200 {
        let msg = recv(ws)
            .await
            .expect("koneksi tertutup sebelum pesan yang ditunggu");
        if msg[0] == kind {
            return msg;
        }
    }
    panic!("pesan 0x{kind:02X} tidak datang");
}

#[tokio::test]
async fn player_joins_and_receives_snapshots() {
    let addr = start(solo_rooms(), 3).await;
    let mut ws = connect(addr).await;
    send(&mut ws, protocol::encode_join("Raka")).await;

    let welcome = recv(&mut ws).await.unwrap();
    assert_eq!(welcome[0], s2c::WELCOME, "pesan pertama harus WELCOME");
    let id = u16::from_be_bytes([welcome[1], welcome[2]]);
    assert_eq!(welcome[3], 1, "mode co-op");

    let info = recv_kind(&mut ws, s2c::PLAYER_INFO).await;
    assert_eq!(u16::from_be_bytes([info[1], info[2]]), id);
    assert_eq!(&info[4..], b"Raka");

    let w = recv_kind(&mut ws, s2c::WORLD).await;
    assert_eq!(w[10], 1, "satu pemain");
    assert_eq!(u16::from_be_bytes([w[11], w[12]]), id);
    assert_eq!(u16::from_be_bytes([w[19], w[20]]), 1000, "hp penuh");
    assert_eq!(w[11 + PLAYER_BYTES], 0, "belum ada tower");
    let near = u16::from_be_bytes([w[12 + PLAYER_BYTES], w[13 + PLAYER_BYTES]]);
    assert!(
        near > 0 && near < 195,
        "WORLD hanya berisi semut di sekitar pemain: {near}"
    );
    let mini = recv_kind(&mut ws, s2c::MINIMAP).await;
    let all = u16::from_be_bytes([mini[1], mini[2]]);
    assert_eq!(all, 3 * 30 + 3 + 17 + 9 * 5, "MINIMAP berisi semua semut (termasuk 45 pemburu) + kapten");
}

#[tokio::test]
async fn second_player_sees_first_players_weapon_and_movement() {
    let addr = start(
        GameConfig {
            room_size: 2,
            ..GameConfig::default()
        },
        3,
    )
    .await;
    let mut a = connect(addr).await;
    send(&mut a, protocol::encode_join("Ani")).await;
    recv_kind(&mut a, s2c::WELCOME).await;

    let mut b = connect(addr).await;
    send(&mut b, protocol::encode_join("Budi")).await;
    recv_kind(&mut b, s2c::WELCOME).await;
    let info = recv_kind(&mut b, s2c::PLAYER_INFO).await;
    assert_eq!(&info[4..], b"Ani");

    // A ganti ke Gatling Kristal dan jalan ke utara; B harus melihat keduanya dari server.
    send(&mut a, protocol::encode_weapon(5, 5)).await;
    let first = player_entry(&recv_kind(&mut b, s2c::WORLD).await, id_of(&info)).unwrap();
    for seq in 1..=10u16 {
        send(&mut a, protocol::encode_control(seq, 0, -127, 0, 0)).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let mut seen = None;
    for _ in 0..40 {
        let w = recv_kind(&mut b, s2c::WORLD).await;
        let e = player_entry(&w, id_of(&info)).unwrap();
        if e.2 == 0x55 && e.1 < first.1 - 1.0 {
            seen = Some(e);
            break;
        }
    }
    assert!(seen.is_some(), "B melihat senjata & posisi baru A");
}

const PLAYER_BYTES: usize = 21;

fn id_of(info: &[u8]) -> u16 {
    u16::from_be_bytes([info[1], info[2]])
}

/// (x, z, weapon<<4|tier) pemain `id` di pesan WORLD.
fn player_entry(w: &[u8], id: u16) -> Option<(f32, f32, u8)> {
    (0..w[10] as usize)
        .map(|i| 11 + i * PLAYER_BYTES)
        .find_map(|o| {
            (u16::from_be_bytes([w[o], w[o + 1]]) == id).then(|| {
                (
                    i16::from_be_bytes([w[o + 2], w[o + 3]]) as f32 / 10.0,
                    i16::from_be_bytes([w[o + 4], w[o + 5]]) as f32 / 10.0,
                    w[o + 15],
                )
            })
        })
}

#[tokio::test]
async fn join_is_refused_when_server_is_full() {
    let addr = start(
        GameConfig {
            max_players: 2,
            room_size: 2,
            ..GameConfig::default()
        },
        10,
    )
    .await;
    let mut a = connect(addr).await;
    send(&mut a, protocol::encode_join("a")).await;
    recv_kind(&mut a, s2c::WELCOME).await;
    let mut b = connect(addr).await;
    send(&mut b, protocol::encode_join("b")).await;
    recv_kind(&mut b, s2c::WELCOME).await;

    let mut c = connect(addr).await;
    send(&mut c, protocol::encode_join("c")).await;
    assert_eq!(
        recv(&mut c).await.unwrap(),
        vec![s2c::ERROR, err::SERVER_FULL]
    );
    assert_eq!(recv(&mut c).await, None, "koneksi ditutup");
}

#[tokio::test]
async fn first_message_must_be_join() {
    let addr = start(GameConfig::default(), 3).await;
    let mut ws = connect(addr).await;
    send(&mut ws, protocol::encode_throw(0.0)).await;
    assert_eq!(
        recv(&mut ws).await.unwrap(),
        vec![s2c::ERROR, err::BAD_MESSAGE]
    );
}

#[tokio::test]
async fn connections_per_ip_are_limited() {
    let addr = start(GameConfig::default(), 2).await;
    let _a = connect(addr).await;
    let _b = connect(addr).await;
    let third = connect_async(format!("ws://{addr}/ws")).await;
    assert!(
        third.is_err(),
        "koneksi ke-3 dari IP yang sama harus ditolak"
    );
}

async fn http_status(addr: SocketAddr, path: &str) -> u16 {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    s.read_to_end(&mut resp).await.unwrap();
    let head = String::from_utf8_lossy(&resp[..12.min(resp.len())]).to_string();
    head[9..12].parse().unwrap()
}

#[tokio::test]
async fn serves_game_files_but_hides_server_code() {
    let addr = start(GameConfig::default(), 3).await;
    assert_eq!(http_status(addr, "/").await, 200);
    assert_eq!(http_status(addr, "/rakayeet.html").await, 200);
    assert_eq!(http_status(addr, "/hit1.mp3").await, 200);
    assert_eq!(http_status(addr, "/server/Cargo.toml").await, 404);
    assert_eq!(http_status(addr, "/server/src/main.rs").await, 404);
    assert_eq!(http_status(addr, "/ARCHITECTURE.md").await, 404);
    assert_eq!(
        http_status(addr, "/cube-guy.glb").await,
        404,
        "aset tak terpakai tidak disajikan"
    );
}

async fn join(addr: SocketAddr, name: &str) -> (Ws, u16) {
    let mut ws = connect(addr).await;
    send(&mut ws, protocol::encode_join(name)).await;
    let welcome = recv_kind(&mut ws, s2c::WELCOME).await;
    (ws, u16::from_be_bytes([welcome[1], welcome[2]]))
}

/// (room_id, state, host, count)
fn parse_lobby(m: &[u8]) -> (u16, u8, u16, u8) {
    (
        u16::from_be_bytes([m[1], m[2]]),
        m[3],
        u16::from_be_bytes([m[4], m[5]]),
        m[7],
    )
}

#[tokio::test]
async fn lobby_waits_then_host_hands_over_and_starts() {
    let addr = start(GameConfig::default(), 10).await; // room_size 4
    let (mut a, id_a) = join(addr, "Ani").await;
    let (mut b, id_b) = join(addr, "Budi").await;

    // B melihat lobby: menunggu, host A, 2 pemain.
    let mut lobby = parse_lobby(&recv_kind(&mut b, s2c::LOBBY).await);
    while lobby.3 < 2 {
        lobby = parse_lobby(&recv_kind(&mut b, s2c::LOBBY).await);
    }
    let room = lobby.0;
    assert_eq!(lobby, (room, protocol::ROOM_WAITING, id_a, 2));

    // B bukan host: START diabaikan.
    send(&mut b, protocol::encode_start()).await;
    // A menyerahkan host ke B.
    send(&mut a, protocol::encode_transfer_host(id_b)).await;
    loop {
        let l = parse_lobby(&recv_kind(&mut b, s2c::LOBBY).await);
        assert_eq!(
            l.1,
            protocol::ROOM_WAITING,
            "START dari non-host tidak boleh memulai"
        );
        if l.2 == id_b {
            break;
        }
    }

    // B (host baru) memulai tanpa menunggu penuh.
    send(&mut b, protocol::encode_start()).await;
    let start_msg = recv_kind(&mut a, s2c::GAME_START).await;
    assert_eq!(u16::from_be_bytes([start_msg[1], start_msg[2]]), room);
    let w = recv_kind(&mut a, s2c::WORLD).await;
    assert_eq!(w[10], 2);

    // Pemain baru tidak masuk room yang sudah main.
    let (mut c, id_c) = join(addr, "Cici").await;
    let l = parse_lobby(&recv_kind(&mut c, s2c::LOBBY).await);
    assert_ne!(l.0, room);
    assert_eq!((l.1, l.2, l.3), (protocol::ROOM_WAITING, id_c, 1));
}

#[tokio::test]
async fn silent_connection_is_dropped_after_idle_timeout() {
    let client_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/..").to_string();
    let server = ServerConfig::from_lookup(|k| match k {
        "CLIENT_DIR" => Some(client_dir.clone()),
        "IDLE_TIMEOUT_S" => Some("3".into()),
        "AUTH_REQUIRED" => Some("false".into()),
        _ => None,
    })
    .unwrap();
    let app = build(&server, GameConfig::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let mut ws = connect(addr).await;
    send(&mut ws, protocol::encode_join("Diam")).await;
    recv_kind(&mut ws, s2c::WELCOME).await;
    // Tidak membaca apa pun → tidak membalas ping → server memutus setelah 3 detik.
    tokio::time::sleep(Duration::from_millis(3600)).await;
    let closed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match ws.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return true,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(closed, "koneksi diam harus diputus");
}

#[tokio::test]
async fn responsive_connection_stays_open() {
    let client_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/..").to_string();
    let server = ServerConfig::from_lookup(|k| match k {
        "CLIENT_DIR" => Some(client_dir.clone()),
        "IDLE_TIMEOUT_S" => Some("3".into()),
        "AUTH_REQUIRED" => Some("false".into()),
        _ => None,
    })
    .unwrap();
    let app = build(&server, GameConfig::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let mut ws = connect(addr).await;
    send(&mut ws, protocol::encode_join("Aktif")).await;
    recv_kind(&mut ws, s2c::WELCOME).await;
    // Terus membaca (tungstenite membalas ping otomatis) selama 5 detik.
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        match tokio::time::timeout(Duration::from_millis(500), ws.next()).await {
            Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => {
                panic!("tidak boleh diputus")
            }
            _ => {}
        }
    }
}

/// POST JSON mentah; mengembalikan (status, header, body).
async fn post_json(addr: SocketAddr, path: &str, body: &str, cookie: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nContent-Type: application/json\r\nCookie: {cookie}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    let status = head[9..12].parse().unwrap();
    (status, head.to_string(), body.to_string())
}

#[tokio::test]
async fn login_is_required_and_name_comes_from_account() {
    let addr = start_auth(solo_rooms(), 3, true).await;

    let mut ws = connect(addr).await;
    let e = recv(&mut ws).await.expect("ERROR sebelum ditutup");
    assert_eq!((e[0], e[1]), (s2c::ERROR, err::UNAUTHORIZED), "tanpa login ditolak");

    let (st, head, body) =
        post_json(addr, "/api/register", r#"{"username":"Raka_01","password":"rahasia123"}"#, "").await;
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("recovery_code"), "{body}");
    let cookie = head
        .lines()
        .find_map(|l| l.strip_prefix("set-cookie: "))
        .and_then(|c| c.split(';').next())
        .expect("cookie sesi")
        .to_string();
    assert!(head.to_lowercase().contains("httponly"));

    let (st, _, _) = post_json(addr, "/api/register", r#"{"username":"raka_01","password":"rahasia123"}"#, "").await;
    assert_eq!(st, 409, "username sudah dipakai");

    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert("cookie", cookie.parse().unwrap());
    let mut ws = connect_async(req).await.unwrap().0;
    send(&mut ws, protocol::encode_join("NamaPalsu")).await;
    recv_kind(&mut ws, s2c::WELCOME).await;
    let info = recv_kind(&mut ws, s2c::PLAYER_INFO).await;
    assert_eq!(&info[4..], b"raka_01", "nama = username akun");

    let (st, _, _) = post_json(addr, "/api/logout", "", &cookie).await;
    assert_eq!(st, 200);
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert("cookie", cookie.parse().unwrap());
    let mut ws = connect_async(req).await.unwrap().0;
    let e = recv(&mut ws).await.unwrap();
    assert_eq!(e[1], err::UNAUTHORIZED, "sesi sudah keluar");
}
