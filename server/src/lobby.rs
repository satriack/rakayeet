//! Pembagian pemain ke room dan game loop untuk semua room.
//!
//! Aturan room:
//! - Pemain baru masuk ke room yang **masih menunggu** dan belum penuh; kalau tidak ada,
//!   dibuat room baru. Room yang sudah main tidak menerima pemain baru.
//! - Pemain pertama di room menjadi host. Host bisa menyerahkan host ke pemain lain.
//!   Kalau host keluar, host pindah ke pemain yang paling lama di room.
//! - Room mulai otomatis saat penuh (`room_size`), atau lebih awal kalau host menekan mulai.
//! - Room dihapus saat kosong.
//!
//! Hanya satu task (`run`) yang memegang `Lobby`, jadi tidak perlu Mutex.

use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use bytes::Bytes;
use tokio::{
    sync::{mpsc, oneshot},
    time::MissedTickBehavior,
};

use crate::{config::GameConfig, coop::Sim, protocol, tuning::Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinError {
    ServerFull,
    /// Map di browser berbeda dengan server (halaman versi lama).
    MapMismatch,
    /// Kode room tidak ada (sudah bubar / salah ketik).
    RoomNotFound,
    /// Room dengan kode itu sudah mulai main.
    RoomStarted,
    /// Room dengan kode itu sudah penuh.
    RoomFull,
}

/// Info singkat room untuk tombol "Join with code" (sebelum membuka WebSocket).
#[derive(Debug, Clone, PartialEq)]
pub struct RoomInfo {
    pub stage: Stage,
    pub waiting: bool,
    pub players: u8,
    pub size: u8,
}

/// Huruf kode room: tanpa yang mudah tertukar (O/0, I/1/L).
const CODE_CHARS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const CODE_LEN: usize = 5;

/// Lama karakter ditahan setelah koneksi putus di tengah permainan.
pub const REJOIN_GRACE_S: f32 = 15.0;

/// Akun pemain yang masuk: EXP + isi tas.
#[derive(Debug)]
pub struct JoinAccount {
    pub id: i64,
    pub exp: u64,
    pub loadout: Vec<crate::inventory::WeaponLoad>,
    /// Jumlah barang di tas: [senjata, orb].
    pub inv_n: [u32; 2],
    /// Map tertinggi yang terbuka untuk akun ini.
    pub stage_unlocked: u8,
    pub stats: crate::stats::Stats,
}

pub enum Cmd {
    Join {
        name: String,
        token: u64,
        map_hash: Option<u32>,
        /// Map pilihan (sudah divalidasi di ws.rs).
        stage: Stage,
        /// Kode room dari teman: masuk ke room itu saja.
        code: Option<String>,
        /// Akun (id, total EXP) kalau pemain login.
        account: Option<JoinAccount>,
        out: mpsc::Sender<Bytes>,
        reply: oneshot::Sender<Result<u16, JoinError>>,
    },
    Control {
        id: u16,
        seq: u16,
        mx: i8,
        mz: i8,
        held: u8,
        presses: u8,
        aim: Option<(i8, i8)>,
    },
    Weapon {
        id: u16,
        weapon: u8,
        tier: u8,
    },
    WeaponItem {
        id: u16,
        item: i64,
    },
    Start {
        id: u16,
    },
    /// Info room untuk kode (dari HTTP GET /api/room/{code}).
    RoomInfo {
        code: String,
        reply: oneshot::Sender<Option<RoomInfo>>,
    },
    Extend {
        id: u16,
    },
    TransferHost {
        id: u16,
        to: u16,
    },
    Leave {
        id: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomState {
    Waiting,
    Playing,
}

struct Room {
    state: RoomState,
    host: u16,
    /// Kode untuk dibagikan host ke teman (unik selama room ada).
    code: String,
    /// Urut sesuai waktu masuk.
    members: Vec<u16>,
    /// Sisa hitung mundur ruang tunggu (detik); 0 → mulai otomatis.
    countdown: f32,
    /// Berapa kali tiap pemain sudah menambah waktu.
    extends: HashMap<u16, u8>,
    world: Sim,
}

pub struct Lobby {
    cfg: GameConfig,
    exp_tx: Option<mpsc::UnboundedSender<crate::coop::Reward>>,
    rooms: BTreeMap<u16, Room>,
    player_room: HashMap<u16, u16>,
    next_player_id: u16,
    next_room_id: u16,
    seed: u64,
    /// token sesi → id pemain, dan sebaliknya.
    tokens: HashMap<u64, u16>,
    token_of: HashMap<u16, u64>,
    /// Pemain yang koneksinya putus: sisa masa tenggang (detik).
    away: HashMap<u16, f32>,
}

impl Lobby {
    pub fn new(cfg: GameConfig, seed: u64) -> Self {
        Self {
            cfg,
            rooms: BTreeMap::new(),
            player_room: HashMap::new(),
            next_player_id: 0,
            next_room_id: 0,
            seed,
            tokens: HashMap::new(),
            exp_tx: None,
            token_of: HashMap::new(),
            away: HashMap::new(),
        }
    }

    pub fn config(&self) -> &GameConfig {
        &self.cfg
    }

    pub fn player_count(&self) -> usize {
        self.player_room.len()
    }

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join {
                name,
                token,
                map_hash,
                stage,
                code,
                account,
                out,
                reply,
            } => {
                let r = self.join_code(&name, out, token, map_hash, stage, code.as_deref());
                if let (Ok(id), Some(a)) = (&r, account) {
                    if let Some(room) = self.player_room.get(id).and_then(|r| self.rooms.get_mut(r)) {
                        room.world.set_account(*id, a.id, a.exp);
                        room.world.set_loadout(*id, a.loadout, a.inv_n);
                        room.world.set_stats(*id, a.stats);
                    }
                }
                let _ = reply.send(r);
            }
            Cmd::Control {
                id,
                seq,
                mx,
                mz,
                held,
                presses,
                aim,
            } => {
                if let Some(room) = self.playing_room_of(id) {
                    room.world.control(id, seq, mx, mz, held & 1 != 0, presses);
                    room.world.set_aim(id, aim);
                }
            }
            Cmd::Weapon { id, weapon, tier } => {
                if let Some(room) = self
                    .player_room
                    .get(&id)
                    .and_then(|r| self.rooms.get_mut(r))
                {
                    room.world.set_weapon(id, weapon, tier);
                }
            }
            Cmd::WeaponItem { id, item } => {
                if let Some(room) = self
                    .player_room
                    .get(&id)
                    .and_then(|r| self.rooms.get_mut(r))
                {
                    room.world.select_weapon(id, item);
                }
            }
            Cmd::RoomInfo { code, reply } => {
                let _ = reply.send(self.room_info(&code));
            }
            Cmd::Start { id } => {
                self.start(id);
            }
            Cmd::Extend { id } => {
                self.extend(id);
            }
            Cmd::TransferHost { id, to } => {
                self.transfer_host(id, to);
            }
            Cmd::Leave { id } => self.disconnect(id),
        }
    }

    pub fn join(&mut self, name: &str, out: mpsc::Sender<Bytes>) -> Result<u16, JoinError> {
        self.join_with(name, out, 0, None)
    }

    /// `token` dari WELCOME sebelumnya: kalau karakternya sedang ditahan (koneksi putus),
    /// pemain kembali ke karakter itu. `map_hash` harus sama dengan map server.
    pub fn join_with(
        &mut self,
        name: &str,
        out: mpsc::Sender<Bytes>,
        token: u64,
        map_hash: Option<u32>,
    ) -> Result<u16, JoinError> {
        self.join_stage(name, out, token, map_hash, Stage::Taman)
    }

    /// Seperti [`Lobby::join_code`] tanpa kode (masuk room terbuka mana saja untuk map itu).
    pub fn join_stage(&mut self, name: &str, out: mpsc::Sender<Bytes>, token: u64, map_hash: Option<u32>, stage: Stage) -> Result<u16, JoinError> {
        self.join_code(name, out, token, map_hash, stage, None)
    }

    /// Info room berdasarkan kode (None = tidak ada).
    pub fn room_info(&self, code: &str) -> Option<RoomInfo> {
        self.rooms.values().find(|r| r.code == code).map(|r| RoomInfo {
            stage: r.world.stage,
            waiting: r.state == RoomState::Waiting,
            players: r.members.len() as u8,
            size: self.cfg.room_size,
        })
    }

    /// Masuk room untuk map `stage`: dengan `code` hanya ke room itu (harus masih menunggu & belum penuh),
    /// tanpa kode ke room terbuka mana saja dengan map yang sama (atau membuat room baru).
    pub fn join_code(
        &mut self,
        name: &str,
        out: mpsc::Sender<Bytes>,
        token: u64,
        map_hash: Option<u32>,
        stage: Stage,
        code: Option<&str>,
    ) -> Result<u16, JoinError> {
        if map_hash.is_some_and(|h| h != crate::map::map_for(stage).hash) {
            return Err(JoinError::MapMismatch);
        }
        if let Some(id) = self
            .tokens
            .get(&token)
            .copied()
            .filter(|id| self.away.contains_key(id))
        {
            let room_id = self.player_room[&id];
            let room = self.rooms.get_mut(&room_id).expect("room ada");
            let start = (room.state == RoomState::Playing).then(|| protocol::game_start(room_id));
            if room.world.reattach(id, out.clone(), token, start) {
                self.away.remove(&id);
                self.queue_lobby_state(room_id);
                return Ok(id);
            }
        }
        if self.player_room.len() >= self.cfg.max_players as usize {
            return Err(JoinError::ServerFull);
        }
        let room_size = self.cfg.room_size as usize;
        let open_room = match code {
            Some(c) => {
                let Some((&rid, r)) = self.rooms.iter().find(|(_, r)| r.code == c && r.world.stage == stage) else {
                    return Err(JoinError::RoomNotFound);
                };
                if r.state != RoomState::Waiting {
                    return Err(JoinError::RoomStarted);
                }
                if r.members.len() >= room_size {
                    return Err(JoinError::RoomFull);
                }
                Some(rid)
            }
            None => self
                .rooms
                .iter()
                .find(|(_, r)| r.state == RoomState::Waiting && r.members.len() < room_size && r.world.stage == stage)
                .map(|(&rid, _)| rid),
        };
        let id = self.alloc_player_id();
        let room_id = match open_room {
            Some(rid) => rid,
            None => self.create_room(id, stage),
        };

        let token = self.new_token();
        self.tokens.insert(token, id);
        self.token_of.insert(id, token);
        let room = self.rooms.get_mut(&room_id).expect("room ada");
        room.world.join(id, name, out, token);
        room.members.push(id);
        self.player_room.insert(id, room_id);
        tracing::info!(id, room = room_id, count = room.members.len(), "masuk room");

        if room.members.len() >= room_size {
            self.start_room(room_id, "penuh");
        } else {
            self.queue_lobby_state(room_id);
        }
        Ok(id)
    }

    /// Koneksi putus (refresh, tutup tab, sinyal hilang): pemain langsung keluar dari room.
    /// Masuk lagi = mulai dari lobby & ronde baru. EXP/coin/barang yang sudah didapat tetap tersimpan.
    pub fn disconnect(&mut self, id: u16) {
        if self.player_room.contains_key(&id) {
            tracing::info!(id, "koneksi putus, keluar dari room");
            self.leave(id);
        }
    }

    pub fn leave(&mut self, id: u16) {
        self.away.remove(&id);
        if let Some(t) = self.token_of.remove(&id) {
            self.tokens.remove(&t);
        }
        let Some(room_id) = self.player_room.remove(&id) else {
            return;
        };
        let Some(room) = self.rooms.get_mut(&room_id) else {
            return;
        };
        if let Some(tx) = &self.exp_tx {
            for a in room.world.take_exp(Some(id)) {
                let _ = tx.send(a);
            }
        }
        room.world.leave(id);
        room.members.retain(|&m| m != id);
        if room.members.is_empty() {
            self.rooms.remove(&room_id);
            tracing::info!(room = room_id, "room kosong, dihapus");
            return;
        }
        if room.host == id {
            room.host = room.members[0];
        }
        self.queue_lobby_state(room_id);
    }

    /// Hanya host, dan hanya saat room masih menunggu.
    pub fn start(&mut self, id: u16) -> bool {
        let Some(&room_id) = self.player_room.get(&id) else {
            return false;
        };
        let room = &self.rooms[&room_id];
        if room.state != RoomState::Waiting || room.host != id {
            return false;
        }
        self.start_room(room_id, "dimulai host");
        true
    }

    /// Tambah waktu tunggu. Tiap pemain maksimal `lobby_extend_max` kali dan sisa waktu
    /// tidak boleh melebihi `lobby_countdown_max_s`, supaya room tidak bisa digantung.
    pub fn extend(&mut self, id: u16) -> bool {
        let Some(&room_id) = self.player_room.get(&id) else {
            return false;
        };
        let (add, max_left, max_times) = (
            self.cfg.lobby_extend_s,
            self.cfg.lobby_countdown_max_s,
            self.cfg.lobby_extend_max,
        );
        let room = self.rooms.get_mut(&room_id).expect("room ada");
        let used = room.extends.get(&id).copied().unwrap_or(0);
        if room.state != RoomState::Waiting || used >= max_times || room.countdown + add > max_left
        {
            return false;
        }
        room.countdown += add;
        room.extends.insert(id, used + 1);
        self.queue_lobby_state(room_id);
        true
    }

    /// Hanya host; `to` harus pemain lain di room yang sama.
    pub fn transfer_host(&mut self, id: u16, to: u16) -> bool {
        let Some(&room_id) = self.player_room.get(&id) else {
            return false;
        };
        let room = self.rooms.get_mut(&room_id).expect("room ada");
        if room.host != id || to == id || !room.members.contains(&to) {
            return false;
        }
        room.host = to;
        self.queue_lobby_state(room_id);
        true
    }

    /// Satu tick untuk semua room. Room yang menunggu hanya mengirim pesan yang antre;
    /// room yang main menjalankan simulasi. Mengembalikan jumlah pesan yang dibuang.
    pub fn tick(&mut self) -> usize {
        let dt = 1.0 / self.cfg.tick_rate as f32;
        let expired: Vec<u16> = self
            .rooms
            .iter_mut()
            .filter(|(_, r)| r.state == RoomState::Waiting)
            .filter_map(|(&id, r)| {
                r.countdown -= dt;
                (r.countdown <= 0.0).then_some(id)
            })
            .collect();
        for room_id in expired {
            self.start_room(room_id, "waktu tunggu habis");
        }
        let gone: Vec<u16> = self
            .away
            .iter_mut()
            .filter_map(|(&id, left)| {
                *left -= dt;
                (*left <= 0.0).then_some(id)
            })
            .collect();
        for id in gone {
            tracing::info!(id, "tidak kembali, dikeluarkan");
            self.leave(id);
        }
        let mut dropped = 0;
        let mut awards = Vec::new();
        for room in self.rooms.values_mut() {
            let msgs = match room.state {
                RoomState::Waiting => room.world.take_pending(),
                // Room yang sudah menang/kalah tidak disimulasikan lagi; hanya kirim event tersisa.
                RoomState::Playing if room.world.is_over() => {
                    awards.extend(room.world.take_exp(None));
                    room.world.take_pending()
                }
                RoomState::Playing => {
                    let m = room.world.step();
                    // Barang dari kotak langsung disimpan (tidak menunggu ronde selesai).
                    awards.extend(room.world.take_drops());
                    m
                }
            };
            if !msgs.is_empty() {
                dropped += room.world.broadcast(&msgs);
            }
            if room.state == RoomState::Playing && !room.world.is_over() {
                dropped += room.world.send_snapshots();
            }
        }
        self.send_exp(awards);
        dropped
    }

    /// EXP dikirim ke penulis database (tidak pernah menunggu di game loop).
    fn send_exp(&self, awards: Vec<crate::coop::Reward>) {
        if let Some(tx) = &self.exp_tx {
            for a in awards {
                let _ = tx.send(a);
            }
        }
    }

    /// Pasang saluran penyimpan EXP (akun, tambahan EXP).
    pub fn with_exp_sink(mut self, tx: mpsc::UnboundedSender<crate::coop::Reward>) -> Self {
        self.exp_tx = Some(tx);
        self
    }

    fn create_room(&mut self, host: u16, stage: Stage) -> u16 {
        let room_id = loop {
            self.next_room_id = self.next_room_id.wrapping_add(1);
            if self.next_room_id != 0 && !self.rooms.contains_key(&self.next_room_id) {
                break self.next_room_id;
            }
        };
        let seed = self.seed ^ (room_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let code = self.new_room_code();
        self.rooms.insert(
            room_id,
            Room {
                state: RoomState::Waiting,
                host,
                code,
                members: Vec::new(),
                countdown: self.cfg.lobby_countdown_s,
                extends: HashMap::new(),
                world: Sim::new_stage(self.cfg.tick_rate, seed, stage),
            },
        );
        tracing::info!(room = room_id, host, "room baru");
        room_id
    }

    fn start_room(&mut self, room_id: u16, reason: &str) {
        let room = self.rooms.get_mut(&room_id).expect("room ada");
        room.state = RoomState::Playing;
        room.world.queue(protocol::game_start(room_id));
        tracing::info!(
            room = room_id,
            players = room.members.len(),
            reason,
            "room mulai"
        );
        self.queue_lobby_state(room_id);
    }

    fn queue_lobby_state(&mut self, room_id: u16) {
        let room = self.rooms.get_mut(&room_id).expect("room ada");
        let state = match room.state {
            RoomState::Waiting => protocol::ROOM_WAITING,
            RoomState::Playing => protocol::ROOM_PLAYING,
        };
        let msg = protocol::lobby_with_code(
            &room.code,
            room_id,
            state,
            room.host,
            self.cfg.room_size,
            &room.members,
            room.countdown,
        );
        room.world.queue(msg);
    }

    fn playing_room_of(&mut self, id: u16) -> Option<&mut Room> {
        let room_id = *self.player_room.get(&id)?;
        self.rooms
            .get_mut(&room_id)
            .filter(|r| r.state == RoomState::Playing)
    }

    /// Token sesi dari pengacak kriptografis OS (/dev/urandom), tidak bisa ditebak.
    /// Kode room acak dari pengacak OS, unik di antara room yang ada.
    fn new_room_code(&self) -> String {
        use std::io::Read;
        loop {
            let mut buf = [0u8; CODE_LEN];
            std::fs::File::open("/dev/urandom")
                .and_then(|mut f| f.read_exact(&mut buf))
                .expect("pengacak OS tersedia");
            let code: String = buf.iter().map(|b| CODE_CHARS[*b as usize % CODE_CHARS.len()] as char).collect();
            if !self.rooms.values().any(|r| r.code == code) {
                return code;
            }
        }
    }

    fn new_token(&mut self) -> u64 {
        use std::io::Read;
        loop {
            let mut buf = [0u8; 8];
            std::fs::File::open("/dev/urandom")
                .and_then(|mut f| f.read_exact(&mut buf))
                .expect("pengacak OS tersedia");
            let t = u64::from_ne_bytes(buf);
            if t != 0 && !self.tokens.contains_key(&t) {
                return t;
            }
        }
    }

    fn alloc_player_id(&mut self) -> u16 {
        loop {
            self.next_player_id = self.next_player_id.wrapping_add(1);
            if self.next_player_id != 0 && !self.player_room.contains_key(&self.next_player_id) {
                return self.next_player_id;
            }
        }
    }
}

pub async fn run(mut lobby: Lobby, mut rx: mpsc::Receiver<Cmd>) {
    let period = Duration::from_secs_f64(1.0 / lobby.config().tick_rate as f64);
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let started = Instant::now();
                let dropped = lobby.tick();
                let took = started.elapsed();
                if took > period / 2 {
                    tracing::warn!(?took, players = lobby.player_count(), "tick lambat");
                }
                if dropped > 0 {
                    tracing::debug!(dropped, "pesan dibuang karena antrean client penuh");
                }
            }
            cmd = rx.recv() => match cmd {
                Some(cmd) => lobby.handle(cmd),
                None => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::s2c;

    fn lobby(room_size: u8) -> Lobby {
        Lobby::new(
            GameConfig {
                room_size,
                ..GameConfig::default()
            },
            7,
        )
    }

    fn join(l: &mut Lobby) -> (u16, mpsc::Receiver<Bytes>) {
        let (tx, rx) = mpsc::channel(256);
        (l.join("p", tx).unwrap(), rx)
    }

    fn room_of(l: &Lobby, id: u16) -> u16 {
        l.player_room[&id]
    }

    fn state(l: &Lobby, id: u16) -> RoomState {
        l.rooms[&room_of(l, id)].state
    }

    fn host(l: &Lobby, id: u16) -> u16 {
        l.rooms[&room_of(l, id)].host
    }

    fn drain(rx: &mut mpsc::Receiver<Bytes>) -> Vec<Bytes> {
        let mut v = Vec::new();
        while let Ok(m) = rx.try_recv() {
            v.push(m);
        }
        v
    }

    #[test]
    fn players_wait_together_and_first_is_host() {
        let mut l = lobby(4);
        let (a, mut rx_a) = join(&mut l);
        let (b, _rx_b) = join(&mut l);
        assert_eq!(room_of(&l, a), room_of(&l, b));
        assert_eq!(state(&l, a), RoomState::Waiting);
        assert_eq!(host(&l, a), a);

        l.tick();
        let last_lobby = drain(&mut rx_a)
            .into_iter()
            .filter(|m| m[0] == s2c::LOBBY)
            .last()
            .unwrap();
        assert_eq!(last_lobby[3], protocol::ROOM_WAITING);
        assert_eq!(&last_lobby[4..6], &a.to_be_bytes(), "host");
        assert_eq!(last_lobby[6], 4, "kapasitas");
        assert_eq!(last_lobby[7], 2, "jumlah pemain");
    }

    #[test]
    fn join_with_room_code() {
        let mut l = lobby(3);
        let ch = || mpsc::channel(256).0;
        let host = l.join_stage("host", ch(), 0, None, Stage::Taman).unwrap();
        let code = l.rooms[&l.player_room[&host]].code.clone();
        assert_eq!(code.len(), CODE_LEN);
        assert!(code.bytes().all(|b| CODE_CHARS.contains(&b)));
        // room terbuka lain untuk map yang sama
        let other = l.join_stage("x", ch(), 0, None, Stage::Perumahan).unwrap();
        let f = l.join_code("teman", ch(), 0, None, Stage::Taman, Some(&code)).unwrap();
        assert_eq!(l.player_room[&f], l.player_room[&host], "kode = room host");
        assert_ne!(l.player_room[&other], l.player_room[&host]);
        assert_eq!(l.join_code("y", ch(), 0, None, Stage::Taman, Some("ZZZZZ")), Err(JoinError::RoomNotFound));
        assert_eq!(l.join_code("y", ch(), 0, None, Stage::Perumahan, Some(&code)), Err(JoinError::RoomNotFound), "map berbeda");
        let info = l.room_info(&code).unwrap();
        assert_eq!((info.stage, info.waiting, info.players, info.size), (Stage::Taman, true, 2, 3));
        // penuh (3) → mulai otomatis → kode menolak karena sudah mulai
        l.join_code("z", ch(), 0, None, Stage::Taman, Some(&code)).unwrap();
        assert_eq!(l.join_code("w", ch(), 0, None, Stage::Taman, Some(&code)), Err(JoinError::RoomStarted));
        assert!(!l.room_info(&code).unwrap().waiting);
        assert!(l.room_info("ZZZZZ").is_none());
    }

    #[test]
    fn rooms_are_separated_by_stage() {
        let mut l = lobby(4);
        let (tx1, _r1) = mpsc::channel(64);
        let (tx2, _r2) = mpsc::channel(64);
        let (tx3, _r3) = mpsc::channel(64);
        let a = l.join_stage("a", tx1, 0, None, Stage::Taman).unwrap();
        let b = l.join_stage("b", tx2, 0, None, Stage::Perumahan).unwrap();
        let c = l.join_stage("c", tx3, 0, None, Stage::Taman).unwrap();
        assert_ne!(l.player_room[&a], l.player_room[&b], "map berbeda = room berbeda");
        assert_eq!(l.player_room[&a], l.player_room[&c]);
        assert_eq!(l.rooms[&l.player_room[&b]].world.stage, Stage::Perumahan);
    }

    #[test]
    fn waiting_room_sends_no_world_and_ignores_input() {
        let mut l = lobby(4);
        let (a, mut rx_a) = join(&mut l);
        l.handle(Cmd::Control {
            id: a,
            seq: 1,
            mx: 127,
            mz: 0,
            held: 1,
            presses: 1,
            aim: None,
        });
        l.tick();
        l.tick();
        let kinds: Vec<u8> = drain(&mut rx_a).iter().map(|m| m[0]).collect();
        assert!(!kinds.contains(&s2c::WORLD));
    }

    #[test]
    fn room_starts_automatically_when_full() {
        let mut l = lobby(4);
        let ids: Vec<_> = (0..4).map(|_| join(&mut l)).collect();
        let (a, ref _rx) = ids[0];
        assert_eq!(state(&l, a), RoomState::Playing);
        let mut rx_last = ids.into_iter().last().unwrap().1;
        l.tick();
        let kinds: Vec<u8> = drain(&mut rx_last).iter().map(|m| m[0]).collect();
        assert!(kinds.contains(&s2c::GAME_START));
        assert!(kinds.contains(&s2c::WORLD));
    }

    #[test]
    fn finished_room_is_no_longer_simulated() {
        let mut l = lobby(1);
        let (a, mut rx) = join(&mut l);
        let room = room_of(&l, a);
        l.rooms.get_mut(&room).unwrap().world.force_end_for_test();
        drain(&mut rx);
        l.tick();
        assert!(
            drain(&mut rx).iter().all(|m| m[0] != s2c::WORLD),
            "tidak ada simulasi/snapshot baru"
        );
    }

    #[test]
    fn waiting_room_starts_by_itself_when_countdown_ends() {
        let mut l = lobby(4);
        let (a, _rx) = join(&mut l);
        let ticks = (l.cfg.lobby_countdown_s * l.cfg.tick_rate as f32) as usize;
        for _ in 0..ticks - 2 {
            l.tick();
        }
        assert_eq!(state(&l, a), RoomState::Waiting);
        l.tick();
        l.tick();
        l.tick();
        assert_eq!(
            state(&l, a),
            RoomState::Playing,
            "mulai otomatis setelah 30 detik"
        );
    }

    #[test]
    fn extending_is_limited_per_player_and_capped() {
        let mut l = lobby(4);
        let (a, _ra) = join(&mut l);
        let (b, _rb) = join(&mut l);
        let room = room_of(&l, a);
        assert!(l.extend(a));
        assert!(l.extend(a));
        assert!(!l.extend(a), "maks 2 kali per pemain");
        assert!(l.extend(b));
        assert_eq!(l.rooms[&room].countdown, 30.0 + 45.0);
        assert!(l.extend(b), "75 + 15 = 90 ≤ 120");
        let (c, _rc) = join(&mut l);
        assert!(l.extend(c), "105");
        assert!(l.extend(c), "120");
        let (d, _rd) = join(&mut l); // pemain ke-4: room penuh → langsung mulai
        assert_eq!(room_of(&l, d), room);
        assert_eq!(state(&l, d), RoomState::Playing);
        assert!(!l.extend(a), "room sudah main");
    }

    #[test]
    fn countdown_cap_blocks_extension() {
        let mut l = Lobby::new(
            GameConfig {
                room_size: 8,
                max_players: 50,
                lobby_extend_max: 10,
                ..GameConfig::default()
            },
            1,
        );
        let ids: Vec<_> = (0..7).map(|_| join(&mut l)).collect();
        let mut ok = 0;
        for (id, _) in &ids {
            while l.extend(*id) {
                ok += 1;
            }
        }
        assert_eq!(ok, 6, "30 + 6×15 = 120 lalu berhenti");
        assert_eq!(l.rooms[&room_of(&l, ids[0].0)].countdown, 120.0);
    }

    fn token_of_welcome(rx: &mut mpsc::Receiver<Bytes>) -> u64 {
        let w = drain(rx)
            .into_iter()
            .find(|m| m[0] == s2c::WELCOME)
            .unwrap();
        u64::from_be_bytes(w[4..12].try_into().unwrap())
    }

    #[test]
    fn disconnect_mid_round_leaves_and_rejoin_starts_fresh() {
        let mut l = lobby(2);
        let (a, mut ra) = join(&mut l);
        let (b, _rb) = join(&mut l); // room penuh → main
        let token = token_of_welcome(&mut ra);
        l.disconnect(a);
        assert!(!l.player_room.contains_key(&a), "langsung keluar, tidak ditahan");
        let (tx, mut rx) = mpsc::channel(256);
        let again = l.join_with("p", tx, token, None).unwrap();
        assert_ne!(again, a, "token lama tidak menyambung ke karakter lama");
        assert_ne!(room_of(&l, again), room_of(&l, b), "masuk room baru");
        let kinds: Vec<u8> = drain(&mut rx).iter().map(|m| m[0]).collect();
        assert!(!kinds.contains(&s2c::GAME_START), "mulai dari lobby");
    }

    #[test]
    fn unknown_token_and_waiting_room_disconnect_behave_normally() {
        let mut l = lobby(4);
        let (a, _ra) = join(&mut l);
        l.disconnect(a); // masih menunggu → langsung keluar
        assert!(!l.player_room.contains_key(&a));
        let (tx, _rx) = mpsc::channel(256);
        assert!(
            l.join_with("p", tx, 12345, None).is_ok(),
            "token asing → pemain baru"
        );
    }

    #[test]
    fn wrong_map_version_is_refused() {
        let mut l = lobby(4);
        let (tx, _rx) = mpsc::channel(256);
        let real = crate::map::map().hash;
        assert_eq!(
            l.join_with("p", tx.clone(), 0, Some(real ^ 1)),
            Err(JoinError::MapMismatch)
        );
        assert!(l.join_with("p", tx, 0, Some(real)).is_ok());
    }

    #[test]
    fn only_host_can_start_early() {
        let mut l = lobby(4);
        let (a, _rx_a) = join(&mut l);
        let (b, _rx_b) = join(&mut l);
        assert!(!l.start(b), "bukan host");
        assert_eq!(state(&l, a), RoomState::Waiting);
        assert!(l.start(a));
        assert_eq!(state(&l, b), RoomState::Playing);
        assert!(!l.start(a), "sudah main");
    }

    #[test]
    fn solo_host_can_start_alone() {
        let mut l = lobby(4);
        let (a, _rx) = join(&mut l);
        assert!(l.start(a));
        assert_eq!(state(&l, a), RoomState::Playing);
    }

    #[test]
    fn host_can_be_handed_over() {
        let mut l = lobby(4);
        let (a, _rx_a) = join(&mut l);
        let (b, _rx_b) = join(&mut l);
        assert!(!l.transfer_host(b, b), "bukan host");
        assert!(!l.transfer_host(a, a), "ke diri sendiri");
        assert!(!l.transfer_host(a, 999), "bukan anggota room");
        assert!(l.transfer_host(a, b));
        assert_eq!(host(&l, a), b);
        assert!(!l.start(a), "a bukan host lagi");
        assert!(l.start(b));
    }

    #[test]
    fn host_leaving_passes_host_to_oldest_member() {
        let mut l = lobby(4);
        let (a, _rx_a) = join(&mut l);
        let (b, _rx_b) = join(&mut l);
        let (c, _rx_c) = join(&mut l);
        l.leave(a);
        assert_eq!(host(&l, c), b);
    }

    #[test]
    fn started_room_takes_no_new_players() {
        let mut l = lobby(4);
        let (a, _rx_a) = join(&mut l);
        assert!(l.start(a));
        let (b, _rx_b) = join(&mut l);
        assert_ne!(room_of(&l, a), room_of(&l, b));
        assert_eq!(state(&l, b), RoomState::Waiting);
        assert_eq!(host(&l, b), b);
    }

    #[test]
    fn empty_room_is_removed() {
        let mut l = lobby(4);
        let (a, _rx_a) = join(&mut l);
        let room = room_of(&l, a);
        l.leave(a);
        assert!(!l.rooms.contains_key(&room));
        assert_eq!(l.player_count(), 0);
    }

    #[test]
    fn server_cap_counts_all_rooms() {
        let mut l = Lobby::new(
            GameConfig {
                max_players: 3,
                room_size: 2,
                ..GameConfig::default()
            },
            1,
        );
        join(&mut l);
        join(&mut l);
        join(&mut l);
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(l.join("x", tx), Err(JoinError::ServerFull));
        assert_eq!(l.rooms.len(), 2);
    }
}
