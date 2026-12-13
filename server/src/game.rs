//! State satu map (satu room): pemain, tombak, tabrakan, damage.
//! Pembagian room dan game loop ada di `lobby.rs`.

use std::collections::BTreeMap;

use bytes::Bytes;
use tokio::sync::mpsc::{self, error::TrySendError};

use crate::{
    config::GameConfig,
    protocol::{self, PlayerSnap},
};

pub const PLAYER_RADIUS: f32 = 0.5;
const SPAWN_MARGIN: f32 = 2.0;
const MAX_NAME_CHARS: usize = 16;

struct Player {
    name: String,
    x: f32,
    y: f32,
    angle: f32,
    dir_x: f32,
    dir_y: f32,
    hp: u16,
    /// Kode animasi terakhir dari client.
    anim: u8,
    /// `Some(t)` = sedang mati, hidup lagi pada waktu `t`.
    respawn_at: Option<f64>,
    last_throw: f64,
    kills: u32,
    deaths: u32,
    damage_dealt: u32,
    out: mpsc::Sender<Bytes>,
}

impl Player {
    fn alive(&self) -> bool {
        self.respawn_at.is_none()
    }
}

struct Spear {
    id: u16,
    owner: u16,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    expires_at: f64,
}

pub struct World {
    cfg: GameConfig,
    players: BTreeMap<u16, Player>,
    spears: Vec<Spear>,
    next_spear_id: u16,
    tick: u32,
    /// Detik sejak server start (waktu game, maju per tick).
    time: f64,
    rng: u64,
    /// Event yang dikirim ke semua pemain pada tick berikutnya.
    pending: Vec<Bytes>,
}

impl World {
    pub fn new(cfg: GameConfig, seed: u64) -> Self {
        Self {
            cfg,
            players: BTreeMap::new(),
            spears: Vec::new(),
            next_spear_id: 0,
            tick: 0,
            time: 0.0,
            rng: seed | 1,
            pending: Vec::new(),
        }
    }

    pub fn config(&self) -> &GameConfig {
        &self.cfg
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    /// Pemain baru langsung menerima WELCOME dan nama semua pemain yang sudah ada.
    /// Pemain lain menerima nama pemain baru pada tick berikutnya.
    /// `id` dibuat oleh lobby supaya unik di semua room.
    pub fn join(&mut self, id: u16, raw_name: &str, out: mpsc::Sender<Bytes>) {
        let name = sanitize_name(raw_name, id);
        let (x, y) = self.random_pos();

        let _ = out.try_send(protocol::welcome(id, &self.cfg));
        for (&other_id, other) in &self.players {
            let _ = out.try_send(protocol::player_info(other_id, &other.name));
        }
        self.pending.push(protocol::player_info(id, &name));

        self.players.insert(
            id,
            Player {
                name,
                x,
                y,
                angle: 0.0,
                dir_x: 0.0,
                dir_y: 0.0,
                hp: self.cfg.max_hp,
                anim: 0,
                respawn_at: None,
                last_throw: f64::NEG_INFINITY,
                kills: 0,
                deaths: 0,
                damage_dealt: 0,
                out,
            },
        );
    }

    /// Antrekan pesan untuk semua pemain di room ini (dikirim tick berikutnya).
    pub fn queue(&mut self, msg: Bytes) {
        self.pending.push(msg);
    }

    /// Ambil pesan yang antre tanpa menjalankan simulasi (untuk room yang masih menunggu).
    pub fn take_pending(&mut self) -> Vec<Bytes> {
        std::mem::take(&mut self.pending)
    }

    pub fn leave(&mut self, id: u16) {
        if let Some(p) = self.players.remove(&id) {
            tracing::info!(
                id,
                name = %p.name,
                kills = p.kills,
                deaths = p.deaths,
                damage = p.damage_dealt,
                "pemain keluar"
            );
            self.pending.push(protocol::leave(id));
        }
    }

    pub fn input(&mut self, id: u16, dx: i8, dy: i8, angle: f32) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let mut vx = dx.max(-127) as f32 / 127.0;
        let mut vy = dy.max(-127) as f32 / 127.0;
        let len = (vx * vx + vy * vy).sqrt();
        if len > 1.0 {
            vx /= len;
            vy /= len;
        }
        p.dir_x = vx;
        p.dir_y = vy;
        if angle.is_finite() {
            p.angle = angle;
        }
    }

    /// Posisi dari client (co-op: dipercaya, hanya dibatasi ke dalam map).
    pub fn set_state(&mut self, id: u16, x: f32, y: f32, angle: f32, anim: u8) {
        let map = self.cfg.map_size;
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        if !(x.is_finite() && y.is_finite() && angle.is_finite()) {
            return;
        }
        p.x = x.clamp(0.0, map);
        p.y = y.clamp(0.0, map);
        p.angle = angle;
        p.anim = anim;
        p.dir_x = 0.0;
        p.dir_y = 0.0;
    }

    /// Mengembalikan `false` kalau ditolak (mati, masih cooldown, atau sudut tidak valid).
    pub fn throw(&mut self, id: u16, angle: f32) -> bool {
        let cooldown = self.cfg.attack_cooldown_ms as f64 / 1000.0;
        let now = self.time;
        let Some(p) = self.players.get_mut(&id) else {
            return false;
        };
        if !p.alive() || !angle.is_finite() || now - p.last_throw < cooldown {
            return false;
        }
        p.last_throw = now;
        p.angle = angle;
        let (x, y) = (p.x, p.y);

        let spear_id = self.alloc_spear_id();
        let (sin, cos) = angle.sin_cos();
        self.spears.push(Spear {
            id: spear_id,
            owner: id,
            x,
            y,
            vx: cos * self.cfg.spear_speed,
            vy: sin * self.cfg.spear_speed,
            expires_at: now + self.cfg.spear_lifetime_s as f64,
        });
        self.pending
            .push(protocol::spear(spear_id, id, x, y, angle));
        true
    }

    /// Satu tick: respawn → gerak → tombak & tabrakan → snapshot.
    /// Mengembalikan semua pesan yang harus dikirim ke setiap pemain.
    pub fn step(&mut self) -> Vec<Bytes> {
        let dt = 1.0 / self.cfg.tick_rate as f32;
        self.tick = self.tick.wrapping_add(1);
        self.time += dt as f64;
        let now = self.time;
        let map = self.cfg.map_size;
        let speed = self.cfg.move_speed;
        let max_hp = self.cfg.max_hp;

        let to_respawn: Vec<u16> = self
            .players
            .iter()
            .filter(|(_, p)| matches!(p.respawn_at, Some(t) if now >= t))
            .map(|(&id, _)| id)
            .collect();
        for id in to_respawn {
            let (x, y) = self.random_pos();
            if let Some(p) = self.players.get_mut(&id) {
                p.x = x;
                p.y = y;
                p.hp = max_hp;
                p.respawn_at = None;
            }
        }

        for p in self.players.values_mut().filter(|p| p.alive()) {
            p.x = (p.x + p.dir_x * speed * dt).clamp(0.0, map);
            p.y = (p.y + p.dir_y * speed * dt).clamp(0.0, map);
        }

        let reach = self.cfg.spear_hitbox_radius + PLAYER_RADIUS;
        let mut i = 0;
        while i < self.spears.len() {
            let s = &mut self.spears[i];
            let (x0, y0) = (s.x, s.y);
            s.x += s.vx * dt;
            s.y += s.vy * dt;
            let (x1, y1, owner, spear_id, expires_at) = (s.x, s.y, s.owner, s.id, s.expires_at);

            // Cek sepanjang lintasan tick ini, bukan hanya titik akhir,
            // supaya tombak cepat tidak "menembus" pemain.
            let victim = if !self.cfg.pvp_enabled {
                None
            } else {
                self.players
                    .iter()
                    .filter(|(&pid, p)| pid != owner && p.alive())
                    .find(|(_, p)| seg_point_dist2(x0, y0, x1, y1, p.x, p.y) <= reach * reach)
                    .map(|(&pid, _)| pid)
            };

            if let Some(victim) = victim {
                self.apply_hit(spear_id, owner, victim);
                self.spears.swap_remove(i);
            } else if now >= expires_at || !(0.0..=map).contains(&x1) || !(0.0..=map).contains(&y1)
            {
                self.spears.swap_remove(i);
            } else {
                i += 1;
            }
        }

        let snaps: Vec<PlayerSnap> = self
            .players
            .iter()
            .map(|(&id, p)| PlayerSnap {
                id,
                x: p.x,
                y: p.y,
                angle: p.angle,
                hp: p.hp,
                anim: p.anim,
            })
            .collect();
        let mut out = std::mem::take(&mut self.pending);
        out.push(protocol::snapshot(self.tick, &snaps));
        out
    }

    /// Kirim ke semua pemain tanpa menunggu. Kalau antrean client penuh
    /// (koneksinya lambat), pesan untuk client itu dibuang. Mengembalikan jumlah yang dibuang.
    pub fn broadcast(&self, msgs: &[Bytes]) -> usize {
        let mut dropped = 0;
        for p in self.players.values() {
            for m in msgs {
                if let Err(TrySendError::Full(_)) = p.out.try_send(m.clone()) {
                    dropped += 1;
                }
            }
        }
        dropped
    }

    fn apply_hit(&mut self, spear_id: u16, owner: u16, victim: u16) {
        let damage = self.cfg.spear_damage;
        let respawn_at = self.time + self.cfg.respawn_delay_s as f64;
        let Some(v) = self.players.get_mut(&victim) else {
            return;
        };
        let dealt = damage.min(v.hp);
        v.hp -= dealt;
        let hp_left = v.hp;
        let killed = hp_left == 0;
        if killed {
            v.respawn_at = Some(respawn_at);
            v.deaths += 1;
            v.dir_x = 0.0;
            v.dir_y = 0.0;
        }
        if let Some(o) = self.players.get_mut(&owner) {
            o.damage_dealt += dealt as u32;
            if killed {
                o.kills += 1;
            }
        }
        self.pending.push(protocol::hit(spear_id, victim, hp_left));
        if killed {
            self.pending.push(protocol::death(victim, owner));
        }
    }

    fn alloc_spear_id(&mut self) -> u16 {
        self.next_spear_id = self.next_spear_id.wrapping_add(1);
        self.next_spear_id
    }

    /// xorshift64: cukup untuk posisi spawn, tanpa dependency tambahan.
    fn next_rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 40) as f32 / (1u64 << 24) as f32
    }

    fn random_pos(&mut self) -> (f32, f32) {
        let span = (self.cfg.map_size - 2.0 * SPAWN_MARGIN).max(0.0);
        (
            SPAWN_MARGIN + self.next_rand() * span,
            SPAWN_MARGIN + self.next_rand() * span,
        )
    }
}

/// Jarak kuadrat dari titik (px,py) ke segmen (ax,ay)–(bx,by).
fn seg_point_dist2(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    (px - cx) * (px - cx) + (py - cy) * (py - cy)
}

/// Huruf, angka, spasi, `_`, `-`; maks 16 karakter. Kosong → `Yeeter#0042`.
pub fn sanitize_name(raw: &str, id: u16) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        .take(MAX_NAME_CHARS)
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        format!("Yeeter#{:04}", id % 10_000)
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::s2c;

    fn world(cfg: GameConfig) -> World {
        World::new(cfg, 42)
    }

    fn join(w: &mut World, name: &str) -> (u16, mpsc::Receiver<Bytes>) {
        let (tx, rx) = mpsc::channel(256);
        let id = w.players.keys().max().map_or(1, |m| m + 1);
        w.join(id, name, tx);
        (id, rx)
    }

    fn place(w: &mut World, id: u16, x: f32, y: f32) {
        let p = w.players.get_mut(&id).unwrap();
        p.x = x;
        p.y = y;
    }

    fn hp(w: &World, id: u16) -> u16 {
        w.players[&id].hp
    }

    fn drain_kinds(rx: &mut mpsc::Receiver<Bytes>) -> Vec<u8> {
        let mut kinds = Vec::new();
        while let Ok(m) = rx.try_recv() {
            kinds.push(m[0]);
        }
        kinds
    }

    #[test]
    fn new_player_gets_welcome_then_existing_names() {
        let mut w = world(GameConfig::default());
        let (_a, _rx_a) = join(&mut w, "Ani");
        let (b, mut rx_b) = join(&mut w, "Budi");
        let first = rx_b.try_recv().unwrap();
        assert_eq!(first[0], s2c::WELCOME);
        assert_eq!(&first[1..3], &b.to_be_bytes());
        assert_eq!(rx_b.try_recv().unwrap()[0], s2c::PLAYER_INFO);
    }

    #[test]
    fn movement_follows_input_and_stays_inside_map() {
        let mut w = world(GameConfig::default());
        let (id, _rx) = join(&mut w, "a");
        place(&mut w, id, 10.0, 10.0);
        w.input(id, 127, 0, 0.0);
        w.step();
        let p = &w.players[&id];
        assert!((p.x - (10.0 + 6.0 / 20.0)).abs() < 1e-4);
        assert_eq!(p.y, 10.0);

        place(&mut w, id, 0.1, 0.1);
        w.input(id, -127, -127, 0.0);
        w.step();
        let p = &w.players[&id];
        assert_eq!((p.x, p.y), (0.0, 0.0));
    }

    #[test]
    fn diagonal_input_is_not_faster() {
        let mut w = world(GameConfig::default());
        let (id, _rx) = join(&mut w, "a");
        place(&mut w, id, 50.0, 50.0);
        w.input(id, 127, 127, 0.0);
        w.step();
        let p = &w.players[&id];
        let moved = ((p.x - 50.0).powi(2) + (p.y - 50.0).powi(2)).sqrt();
        assert!((moved - 6.0 / 20.0).abs() < 1e-4, "{moved}");
    }

    #[test]
    fn throw_respects_cooldown() {
        let mut w = world(GameConfig::default()); // cooldown 600 ms, 20 Hz
        let (id, _rx) = join(&mut w, "a");
        assert!(w.throw(id, 0.0));
        assert!(!w.throw(id, 0.0));
        for _ in 0..11 {
            w.step();
        }
        assert!(!w.throw(id, 0.0), "baru 550 ms");
        w.step();
        assert!(w.throw(id, 0.0), "sudah 600 ms");
    }

    #[test]
    fn spear_hits_damages_and_kills_then_victim_respawns() {
        let cfg = GameConfig {
            spear_damage: 60,
            pvp_enabled: true,
            ..GameConfig::default()
        };
        let mut w = world(cfg);
        let (a, _rx_a) = join(&mut w, "a");
        let (b, mut rx_b) = join(&mut w, "b");
        place(&mut w, a, 10.0, 10.0);
        place(&mut w, b, 14.0, 10.0);

        assert!(w.throw(a, 0.0));
        let mut kinds = Vec::new();
        for _ in 0..10 {
            let msgs = w.step();
            w.broadcast(&msgs);
            kinds.extend(drain_kinds(&mut rx_b));
        }
        assert_eq!(hp(&w, b), 40);
        assert!(kinds.contains(&s2c::SPEAR));
        assert!(kinds.contains(&s2c::HIT));
        assert!(!kinds.contains(&s2c::DEATH));
        assert!(w.spears.is_empty(), "tombak hilang setelah kena");

        for _ in 0..12 {
            w.step(); // tunggu cooldown
        }
        place(&mut w, b, 14.0, 10.0);
        assert!(w.throw(a, 0.0));
        for _ in 0..10 {
            let msgs = w.step();
            w.broadcast(&msgs);
            kinds.extend(drain_kinds(&mut rx_b));
        }
        assert_eq!(hp(&w, b), 0);
        assert!(kinds.contains(&s2c::DEATH));
        assert_eq!(w.players[&a].kills, 1);
        assert_eq!(w.players[&b].deaths, 1);
        assert_eq!(w.players[&a].damage_dealt, 100);

        for _ in 0..61 {
            w.step(); // respawn 3 s
        }
        assert_eq!(hp(&w, b), 100);
        assert!(w.players[&b].alive());
    }

    #[test]
    fn dead_player_cannot_throw_or_move() {
        let mut w = world(GameConfig::default());
        let (a, _rx) = join(&mut w, "a");
        place(&mut w, a, 10.0, 10.0);
        w.players.get_mut(&a).unwrap().respawn_at = Some(100.0);
        assert!(!w.throw(a, 0.0));
        w.input(a, 127, 0, 0.0);
        w.step();
        assert_eq!(w.players[&a].x, 10.0);
    }

    #[test]
    fn spear_never_hits_its_owner() {
        let mut w = world(GameConfig::default());
        let (a, _rx) = join(&mut w, "a");
        place(&mut w, a, 10.0, 10.0);
        assert!(w.throw(a, 0.0));
        for _ in 0..40 {
            w.step();
        }
        assert_eq!(hp(&w, a), 100);
        assert!(w.spears.is_empty(), "kedaluwarsa setelah 1.5 s");
    }

    #[test]
    fn fast_spear_does_not_tunnel_through_player() {
        // 100 m/s di 10 Hz = 10 m per tick, jauh lebih besar dari hitbox (0.9 m).
        let cfg = GameConfig {
            spear_speed: 100.0,
            tick_rate: 10,
            pvp_enabled: true,
            ..GameConfig::default()
        };
        let mut w = world(cfg);
        let (a, _rx_a) = join(&mut w, "a");
        let (b, _rx_b) = join(&mut w, "b");
        place(&mut w, a, 10.0, 10.0);
        place(&mut w, b, 15.0, 10.0);
        assert!(w.throw(a, 0.0));
        w.step();
        assert_eq!(hp(&w, b), 75);
    }

    #[test]
    fn coop_mode_spears_pass_through_players() {
        let mut w = world(GameConfig::default());
        let (a, _rx_a) = join(&mut w, "a");
        let (b, _rx_b) = join(&mut w, "b");
        place(&mut w, a, 10.0, 10.0);
        place(&mut w, b, 14.0, 10.0);
        assert!(w.throw(a, 0.0));
        for _ in 0..10 {
            w.step();
        }
        assert_eq!(hp(&w, b), 100);
    }

    #[test]
    fn client_state_sets_position_inside_map() {
        let mut w = world(GameConfig::default());
        let (id, _rx) = join(&mut w, "a");
        w.set_state(id, 50.0, 60.0, 1.0, 3);
        assert_eq!(
            (w.players[&id].x, w.players[&id].y, w.players[&id].anim),
            (50.0, 60.0, 3)
        );
        w.set_state(id, -5.0, 9999.0, 1.0, 0);
        assert_eq!((w.players[&id].x, w.players[&id].y), (0.0, 200.0));
        w.set_state(id, f32::NAN, 1.0, 1.0, 0);
        assert_eq!(w.players[&id].x, 0.0);
    }

    #[test]
    fn leave_is_broadcast() {
        let mut w = world(GameConfig::default());
        let (a, _rx_a) = join(&mut w, "a");
        let (_b, mut rx_b) = join(&mut w, "b");
        w.step();
        drain_kinds(&mut rx_b);
        w.leave(a);
        let msgs = w.step();
        w.broadcast(&msgs);
        assert!(drain_kinds(&mut rx_b).contains(&s2c::LEAVE));
        assert_eq!(w.player_count(), 1);
    }

    #[test]
    fn names_are_cleaned_and_defaulted() {
        assert_eq!(sanitize_name("  Raka  <script>  ", 1), "Raka script");
        assert_eq!(
            sanitize_name("ABCDEFGHIJKLMNOPQRSTUV", 1),
            "ABCDEFGHIJKLMNOP"
        );
        assert_eq!(sanitize_name("<<>>", 42), "Yeeter#0042");
        assert_eq!(sanitize_name("", 7), "Yeeter#0007");
    }
}
