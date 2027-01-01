//! Simulasi co-op satu room: pemain, semut, kapten, ratu, kotak hadiah, kastil.
//! Port dari `step()`, `strike()`, `fire()`, `hurt()`, `hurtP()`, `hitBox()` di rakayeet.html.
//!
//! Server yang menentukan semuanya: posisi pemain dihitung dari input, damage ke semut
//! dijumlahkan dari semua pemain (HP semut satu angka di server), kastil/ratu sama untuk
//! seluruh room. Client hanya mengirim input dan menggambar hasil.

use std::collections::{BTreeMap, HashMap, HashSet};

use bytes::{BufMut, Bytes, BytesMut};
use tokio::sync::mpsc::{self, error::TrySendError};

use crate::{
    game::sanitize_name,
    map::{BoxKind, MapData, PrizeBox, NG},
    protocol::{self, angle_to_u16, pos_to_i16},
    inventory::{self, OrbFx, WeaponLoad},
    tuning::Tuning,
};

const HERO_RAD: f32 = 0.6;
use crate::tuning::Stage;

fn tun() -> std::sync::Arc<Tuning> {
    crate::tuning::get()
}

/// Level maksimal (dari config admin).
pub fn level_max() -> u8 {
    tun().level_max.max(1)
}

/// Jeda dash di level `lv`: dasar dikurangi `lv_dash_cd` detik per level di atas Lv 1 (min 0,2 dtk).
pub fn dash_cd_for(lv: u8) -> f32 {
    let t = tun();
    (t.dash_cd - t.lv_dash_cd * (lv.max(1) - 1) as f32).max(0.2)
}

/// EXP untuk naik dari level `lv` ke `lv + 1` (rumus di [`Tuning::exp_to_next`]).
/// Hadiah yang belum disimpan: (akun, EXP, coin).
pub type Award = (i64, u32, u32);

/// Hadiah untuk ditulis ke database (di luar game loop).
#[derive(Debug, Clone, PartialEq)]
pub enum Reward {
    Exp(Award),
    /// (akun, jenis barang, sub, level)
    Item(i64, i16, u8, u8),
    /// Akun membuka map berikutnya (id stage) karena ratu map ini kalah.
    Unlock(i64, u8),
}

pub fn exp_to_next(lv: u8) -> u64 {
    tun().exp_to_next(lv)
}

/// Max HP untuk level tertentu.
pub fn max_hp_for(lv: u8) -> f32 {
    let t = tun();
    t.hero_max_hp * (1.0 + t.lv_hp * (lv.max(1) - 1) as f32)
}

/// Level dari total EXP (mulai 1, maks `LEVEL_MAX`).
pub fn level_for(exp: u64) -> u8 {
    let t = tun();
    let (mut lv, mut need) = (1u8, 0u64);
    while lv < t.level_max.max(1) {
        need += t.exp_to_next(lv);
        if exp < need {
            break;
        }
        lv += 1;
    }
    lv
}
const WORLD_LIMIT: f32 = 110.0;
/// Musuh dalam radius ini (m) dikirim di WORLD; kamera melihat ±45 m.
const VIEW_RADIUS: f32 = 60.0;
/// Musuh yang tidak berubah tetap dikirim ulang tiap N tick (1 detik).
const KEYFRAME_TICKS: u32 = 20;
/// MINIMAP (semua musuh, ringkas) tiap N tick (2×/detik).
const MINIMAP_TICKS: u32 = 10;
const ENEMY_BYTES: usize = 11;
/// Input dianggap basi (gerak & serang berhenti) kalau tidak diperbarui selama ini:
/// tab di latar belakang / koneksi tersendat tidak boleh membuat karakter jalan sendiri.
const STALE_INPUT_S: f32 = 0.25;

// ---------- tabel senjata (sama dengan rakayeet.html) ----------

#[derive(Debug, Clone, Copy)]
struct Move {
    d: f32,
    r: f32,
    a: f32,
    off: f32,
    dmg: f32,
    kb: f32,
    up: f32,
    lu: f32,
    ht: &'static [f32],
}

const HT: &[f32] = &[0.55];

const fn mv(d: f32, r: f32, a: f32, dmg: f32, kb: f32, up: f32, lu: f32) -> Move {
    Move {
        d,
        r,
        a,
        off: 0.0,
        dmg,
        kb,
        up,
        lu,
        ht: HT,
    }
}

const MOVES: [[Move; 4]; 4] = [
    // tombak: tebasan, tusukan, tusukan menerjang, putaran
    [
        mv(0.2, 4.0, 0.611, 20.0, 5.0, 0.0, 10.0),
        mv(0.2, 4.3, 0.8, 20.0, 5.0, 0.0, 10.0),
        mv(0.32, 4.4, 0.436, 32.0, 9.0, 0.0, 20.0),
        mv(0.5, 3.8, -1.0, 46.0, 13.0, 9.0, 2.0),
    ],
    // pedang
    [
        mv(0.18, 3.2, 0.1, 19.0, 5.0, 0.0, 4.0),
        mv(0.18, 3.2, 0.1, 19.0, 5.0, 0.0, 4.0),
        mv(0.26, 3.4, 0.2, 26.0, 6.0, 7.0, 3.0),
        mv(0.38, 3.7, -1.0, 42.0, 10.0, 0.0, 24.0),
    ],
    // gada
    [
        mv(0.34, 3.0, 0.35, 30.0, 10.0, 0.0, 2.5),
        mv(0.34, 3.0, 0.35, 30.0, 10.0, 0.0, 2.5),
        mv(0.44, 3.0, 0.35, 44.0, 12.0, 0.0, 3.0),
        Move {
            off: 2.2,
            ht: &[0.3],
            ..mv(0.66, 4.2, -1.0, 64.0, 15.0, 10.0, 7.0)
        },
    ],
    // kapak
    [
        mv(0.36, 3.5, 0.175, 32.0, 8.0, 0.0, 3.0),
        mv(0.36, 3.5, 0.175, 32.0, 8.0, 0.0, 3.0),
        mv(0.45, 4.0, -1.0, 40.0, 10.0, 0.0, 5.0),
        Move {
            ht: &[0.4],
            ..mv(0.6, 3.2, 0.45, 76.0, 14.0, 8.0, 6.0)
        },
    ],
];

/// 13 Des 2026: DPS panah −20% (Plastik) / −40% (tier lain); gatling = 0,8× DPS panah.
const BOW_W: [f32; 6] = [0.6, 0.72, 0.78, 0.84, 0.9, 0.96];
const GUN_W: [f32; 6] = [0.63, 0.7, 0.7, 0.77, 0.77, 0.84];
/// Seberapa kuat tier senjata ini dibanding tier Kayu, supaya tier tinggi tidak mengisi
/// musou lebih cepat hanya karena angka damage-nya besar (bonus level tetap ikut mempercepat).
fn tier_scale(ci: u8, ti: u8) -> f32 {
    let t = tun();
    let ti = (ti as usize).min(5);
    let s = match ci {
        BOW => t.bow_dmg[ti] / t.bow_dmg[1],
        GUN => t.gun_vol_dmg(ti) / t.gun_vol_dmg(1),
        _ => t.tier_mul[ti],
    };
    if s.is_finite() && s > 0.0 { s } else { 1.0 }
}
const BOW: u8 = 4;
const GUN: u8 = 5;
/// Peluru per rentetan gatling; jeda antar peluru tetap (tidak terpengaruh orb/talent/poin).
pub const GUN_BURST: u32 = 8;
pub const GUN_BURST_GAP: f32 = 0.002;

/// Poin Damage dihitung per detik: serangan dengan jeda nominal `interval` dtk (tanpa orb/poin kecepatan)
/// mendapat flat penuh hanya kalau jedanya ≥ `flat_ref_s`; yang lebih cepat dikurangi sebanding.
fn flat_k(interval: f32) -> f32 {
    (interval / tun().flat_ref_s).clamp(0.0, 1.0)
}

/// Gerakan combo ke-`i` untuk senjata `ci` tingkat `ti` (port `setWeapon`).
fn combo_move(ci: u8, ti: u8, i: usize) -> Move {
    let t = tun();
    let w = ci.min(3) as usize;
    let base = MOVES[w][i];
    let plastic = ti == 0;
    Move {
        dmg: t.weapon_dmg[w][i] * t.tier_mul[ti.min(5) as usize],
        d: base.d * if plastic { 1.1 } else { 1.0 },
        r: t.melee_range[w][i] * if plastic { 0.9 } else { 1.0 },
        // Jarak terpental semut (m) → dorongan awal (gesekan e^-6t: jarak = v0/6, v0 = kb/2).
        kb: (t.melee_kb_m[w][i] + t.melee_kb_tier * ti.min(5) as f32) * 12.0 * if plastic { 0.6 } else { 1.0 },
        ..base
    }
}

/// Gerakan combo dengan efek orb pemain (jeda lebih cepat, knockback lebih jauh).
fn hero_move(h: &Hero, i: usize) -> Move {
    let mut m = combo_move(h.ci, h.ti, i);
    m.d = h.delay(m.d);
    m.kb *= 1.0 + h.orb.kb / 100.0;
    m
}

// ---------- musuh ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sol,
    Cap,
    Boss,
}

struct Stats {
    hp: f32,
    dmg: f32,
    spd: f32,
    rad: f32,
    rng: f32,
    ag: f32,
}

fn stats(k: Kind, stage: Stage) -> Stats {
    let t = tun();
    let st = t.stage(stage);
    let (e, rad) = match k {
        Kind::Sol => (st.sol, 0.6),
        Kind::Cap => (st.cap, 0.95),
        Kind::Boss => (st.boss, 1.7),
    };
    Stats { hp: e.hp, dmg: e.dmg, spd: e.spd, rad, rng: e.rng, ag: e.aggro }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    Idle,
    Wind,
    Charge,
}

struct Enemy {
    id: u16,
    kind: Kind,
    x: f32,
    z: f32,
    vx: f32,
    vz: f32,
    y: f32,
    vy: f32,
    hp: f32,
    yaw: f32,
    cd: f32,
    st: St,
    wt: f32,
    stun: f32,
    hit_t: f32,
    home: (f32, f32),
    dead: bool,
    dead_t: f32,
    chg: f32,
    mv: bool,
    slow_t: f32,
    slow_pct: f32,
    hunt: bool,
    /// Prajurit pemburu (tersebar di titik acak): sekali melihat / dipukul pemain langsung `hunt`
    /// selamanya, tidak pernah pulang, dan tidak muncul lagi setelah mati.
    stalk: bool,
    chase: bool,
    ret: bool,
    cx: f32,
    cz: f32,
    hit_c: bool,
    /// Kastil yang dijaga (khusus kapten).
    base: Option<usize>,
}

// ---------- pemain ----------

/// Tombol yang ditekan sejak input terakhir.
pub mod press {
    pub const ATTACK: u8 = 1;
    pub const MUSOU: u8 = 2;
    pub const DASH: u8 = 4;
    /// Pasang tower ketapel (sekali per ronde).
    pub const PLANT: u8 = 8;
}

struct Hero {
    id: u16,
    name: String,
    out: mpsc::Sender<Bytes>,
    x: f32,
    z: f32,
    fx: f32,
    fz: f32,
    hp: f32,
    dead: bool,
    ci: u8,
    ti: u8,
    combo: i8,
    atk_t: f32,
    hit_n: usize,
    queued: bool,
    rec_t: f32,
    buf_j: bool,
    dash_t: f32,
    /// Kebal: selama dash + jeda singkat sesudahnya.
    immune_t: f32,
    dash_cd: f32,
    dash_hit: HashSet<u16>,
    mus_t: f32,
    mus_tick: f32,
    fire_t: f32,
    sh_cd: f32,
    dmg_t: f32,
    def_t: f32,
    musou: f32,
    moving: bool,
    // input terakhir dari client
    in_mx: f32,
    in_mz: f32,
    in_attack: bool,
    /// Arah bidik dari client (yang dilihat pemain di layar); dipakai saat menembak sambil diam.
    in_aim: Option<(f32, f32)>,
    in_press: u8,
    last_seq: u16,
    /// Waktu game saat input terakhir diterima.
    input_at: f32,
    /// Musuh yang sudah dikirim ke pemain ini: isi terakhir & tick kirim (untuk lewati yang tidak berubah).
    sent: HashMap<u16, ([u8; ENEMY_BYTES], u32)>,
    /// Koneksi putus; karakter ditahan sementara menunggu kembali.
    away: bool,
    /// Penghitung (wrapping) untuk efek di layar pemain lain.
    shots: u8,
    strikes: u8,
    // statistik
    kills: u32,
    damage: f32,
    /// Damage final per musuh di langkah ini (untuk angka damage di layar pemain ini).
    dmg_log: Vec<(u16, f32, bool)>,
    /// Akun pemain (None = tanpa login, mis. test) dan levelnya.
    account: Option<i64>,
    level: u8,
    /// EXP yang didapat di permainan ini dan belum disimpan.
    exp_gain: u32,
    coin_gain: u32,
    /// Coin yang didapat ronde ini (untuk HUD).
    coin_round: u32,
    /// Senjata milik akun (dibawa saat masuk) + jumlah barang di tas.
    loadout: Vec<WeaponLoad>,
    /// Jumlah barang di tas akun: [senjata, orb].
    inv_n: [u32; 2],
    orb: OrbFx,
    /// Jumlah orb tertempa di senjata yang dipakai (untuk durasi jurus).
    orb_lv: f32,
    /// Efek visual senjata: 2 jenis orb terbanyak, jenis<<4 | min(7, jumlah), 0xFF = kosong.
    orb_vis: [u8; 2],
    /// Pengali flat poin Damage untuk serangan yang sedang diproses (1 = penuh).
    flat_k: f32,
    /// Pengali damage serangan yang sedang diproses (level, Crimson, buff), ikut mengali talent Combat.
    flat_mul: f32,
    /// Poin status akun + talent.
    stats: crate::stats::Stats,
    /// Nuke Launcher yang sudah dipasang ronde ini (sekali saja).
    tower: Option<crate::tower::Placed>,
    /// Misil nuklir siap luncur (+1 tiap kapten kalah, bila akun punya launcher).
    missiles: u8,
}

impl Hero {
    fn dmg_mul(&self) -> f32 {
        let buff = if self.dmg_t > 0.0 { 1.05 } else { 1.0 };
        buff * (1.0 + tun().lv_dmg * (self.level.max(1) - 1) as f32) * (1.0 + self.orb.dmg / 100.0)
    }

    fn mus_mul(&self) -> f32 {
        let buff = if self.dmg_t > 0.0 { 1.05 } else { 1.0 };
        buff * (1.0 + tun().lv_mus_dmg * (self.level.max(1) - 1) as f32) * (1.0 + self.orb.dmg / 100.0)
    }

    /// Durasi jurus: dasar + `musou_orb_t` per orb yang tertempa di senjata yang dipakai.
    fn mus_dur(&self) -> f32 {
        tun().musou_t + self.orb_lv * tun().musou_orb_t
    }

    fn dash_mul(&self) -> f32 {
        let buff = if self.dmg_t > 0.0 { 1.05 } else { 1.0 };
        buff * (1.0 + tun().lv_dash_dmg * (self.level.max(1) - 1) as f32)
    }

    fn dash_stun_mul(&self) -> f32 {
        1.0 + tun().lv_dash_stun * (self.level.max(1) - 1) as f32
    }

    fn spd_mul(&self) -> f32 {
        1.0 + tun().lv_spd * (self.level.max(1) - 1) as f32
    }

    fn max_hp(&self) -> f32 {
        let t = tun();
        max_hp_for(self.level) + self.stats.hp as f32 * t.st_hp + self.tal(2) * t.tl_fort_amt
    }

    /// Level talent ke-`i` (Combat, Nimble, Fortify, Aegis, Fleet, Lethal).
    fn tal(&self, i: usize) -> f32 {
        self.stats.tal[i] as f32
    }

    /// Pengali jangkauan/area serangan senjata dari talent Lethal (musou tidak ikut).
    fn reach(&self) -> f32 {
        1.0 + self.tal(5) * tun().tl_leth_amt / 100.0
    }

    /// Jeda serangan: dipotong orb (ms) lalu poin kecepatan serang (%), tidak di bawah batas minimal.
    /// Defense total (= % potongan damage, sebelum batas): (dasar karakter + talent Aegis) × (1 + % Verdant + poin × st_def %).
    fn def_total(&self, t: &Tuning) -> f32 {
        (t.hero_def + self.tal(3) * t.tl_aeg_amt) * (1.0 + self.orb.def / 100.0 + self.stats.def as f32 * t.st_def / 100.0)
    }

    fn delay(&self, base: f32) -> f32 {
        let t = tun();
        let a = 1.0 - self.stats.aspd as f32 * t.st_aspd / 100.0 - self.tal(1) * t.tl_nim_amt / 100.0;
        (inventory::faster(&t, base, self.orb.delay) * a).max(base * t.orb_min_delay_pct / 100.0)
    }

    fn anim(&self) -> u8 {
        if self.dead {
            4
        } else if self.mus_t > 0.0 {
            3
        } else if self.dash_t > 0.0 {
            2
        } else if self.combo >= 0 {
            5
        } else if self.fire_t > 0.0 {
            6
        } else if self.moving {
            1
        } else {
            0
        }
    }
}

struct PrizeState {
    hp: u8,
    open: bool,
}

#[derive(Default)]
struct Flow {
    cell: Option<usize>,
    t: f32,
    dist: Vec<i32>,
    touched: Vec<u32>,
}

/// Jangkauan peta arah (sel ±1 m) dari pemain: jarak kejar terjauh (kapten 34 m) + cadangan.
/// Semut lebih jauh berjalan lurus mendekat, lalu memakai peta arah setelah masuk jangkauan.
const FLOW_MAX_D: i32 = 48;
/// Di atas jarak ini pemburu memakai peta jalur penuh.
const FAR_D: f32 = 40.0;

#[derive(Default)]
struct FarFlow {
    dist: Vec<i32>,
    cell: Option<usize>,
    t: f32,
}
/// Saat pemain berlari, peta arah dihitung ulang paling sering tiap ini (kecuali pindah ≥ 2 sel).
const FLOW_MIN_INTERVAL: f32 = 0.3;

/// Event ke semua pemain di room.
pub mod event {
    pub const CASTLE_TAKEN: u8 = 1;
    pub const BOSS_SPAWNED: u8 = 2;
    pub const WIN: u8 = 3;
    pub const LOSE: u8 = 4;
    pub const PLAYER_DOWN: u8 = 5;
    /// Nuklir diluncurkan (arg = pemain); jatuh di tengah map setelah hitung mundur.
    pub const NUKE_LAUNCH: u8 = 6;
    /// Nuklir jatuh (arg = pemain): semua musuh kena damage & melambat.
    pub const NUKE_HIT: u8 = 7;
}

/// Hasil kotak hadiah.
pub mod prize {
    pub const HEAL20: u8 = 0;
    pub const HEAL10: u8 = 1;
    pub const ATTACK_UP: u8 = 2;
    pub const DEFENSE_UP: u8 = 3;
    /// Orb (jenisnya dikirim terpisah lewat pesan DROP).
    pub const ORB: u8 = 4;
}

pub struct Sim {
    map: &'static MapData,
    /// Map yang dimainkan room ini (angka musuh & hadiah dari stage ini).
    pub stage: Stage,
    dt: f32,
    tick: u32,
    time: f32,
    coin_flush_t: f32,
    rng: u64,
    heroes: BTreeMap<u16, Hero>,
    enemies: Vec<Enemy>,
    next_enemy: u16,
    prizes: Vec<PrizeState>,
    /// Posisi kotak ronde ini (diundi dari `map.box_spots`; urutan & jenis = `map.boxes`).
    boxes: Vec<PrizeBox>,
    taken: Vec<bool>,
    base_init: Vec<u32>,
    base_spawn_t: Vec<f32>,
    boss_id: Option<u16>,
    boss_dead: bool,
    boss_spawn_t: f32,
    /// Nuklir yang sedang meluncur: (pemilik, sisa hitung mundur, damage).
    nukes: Vec<(u16, f32, f32)>,
    /// Slow nuklir global: (persen, berlaku sampai waktu game).
    nuke_slow: (f32, f32),
    /// Waktu sim paling awal misil berikutnya boleh diluncurkan (jeda bersama semua pemain).
    nuke_ready_at: f32,
    /// Peta jalur seluruh map per pemain, untuk ratu & antek pemburu yang jauh (peta biasa hanya ±48 m).
    far_flows: HashMap<u16, FarFlow>,
    ko: u32,
    /// (sisa detik, menang?) sebelum event akhir dikirim.
    ending: Option<(f32, bool)>,
    ended: bool,
    exp_bonus_done: bool,
    /// Barang dari permainan yang belum disimpan.
    drops: Vec<Reward>,
    flows: HashMap<u16, Flow>,
    /// Grid pemisah semut, dipakai ulang tiap tick (hindari alokasi).
    sep_grid: HashMap<i64, Vec<usize>>,
    pending: Vec<Bytes>,
}

fn lerp_angle(a: f32, b: f32, k: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = ((b - a + PI) % TAU + TAU) % TAU - PI;
    a + d * k
}

impl Sim {
    pub fn new(tick_rate: u8, seed: u64) -> Self {
        Self::new_stage(tick_rate, seed, Stage::Taman)
    }

    /// Room baru untuk map `stage` (angka musuh & hadiah dari stage itu).
    pub fn new_stage(tick_rate: u8, seed: u64, stage: Stage) -> Self {
        let map = crate::map::map_for(stage);
        let mut sim = Sim {
            map,
            stage,
            dt: 1.0 / tick_rate as f32,
            tick: 0,
            time: 0.0,
            rng: seed | 1,
            heroes: BTreeMap::new(),
            enemies: Vec::new(),
            next_enemy: 0,
            prizes: map
                .boxes
                .iter()
                .map(|_| PrizeState { hp: 5, open: false })
                .collect(),
            taken: vec![false; map.bases.len()],
            base_init: vec![0; map.bases.len()],
            base_spawn_t: vec![10.0; map.bases.len()],
            boss_id: None,
            boss_dead: false,
            boss_spawn_t: 10.0,
            nukes: Vec::new(),
            nuke_slow: (0.0, -1.0),
            nuke_ready_at: 0.0,
            far_flows: HashMap::new(),
            ko: 0,
            ending: None,
            ended: false,
            exp_bonus_done: false,
            drops: Vec::new(),
            coin_flush_t: 0.0,
            boxes: map.boxes.clone(),
            flows: HashMap::new(),
            sep_grid: HashMap::new(),
            pending: Vec::new(),
        };
        sim.boxes = sim.roll_boxes();
        sim.populate();
        sim
    }

    /// Undi posisi kotak dari titik calon: jarak antar kotak minimal 15 m (dilonggarkan
    /// kalau tidak cukup). Jenis & jumlah tetap sama dengan map supaya urutan cocok di browser.
    fn roll_boxes(&mut self) -> Vec<PrizeBox> {
        let spots = &self.map.box_spots;
        let n = self.map.boxes.len();
        if spots.len() < n {
            return self.map.boxes.clone();
        }
        let mut order: Vec<usize> = (0..spots.len()).collect();
        for i in (1..order.len()).rev() {
            let j = ((self.rand() * (i + 1) as f32) as usize).min(i);
            order.swap(i, j);
        }
        for gap in [15.0f32, 12.0, 9.0, 0.0] {
            let mut pick: Vec<usize> = Vec::with_capacity(n);
            for &k in &order {
                let p = spots[k];
                if pick.iter().all(|&q| (spots[q].x - p.x).hypot(spots[q].z - p.z) >= gap) {
                    pick.push(k);
                    if pick.len() == n {
                        break;
                    }
                }
            }
            if pick.len() == n {
                return self
                    .map
                    .boxes
                    .iter()
                    .zip(pick)
                    .map(|(b, k)| PrizeBox { x: spots[k].x, z: spots[k].z, kind: b.kind })
                    .collect();
            }
        }
        self.map.boxes.clone()
    }

    /// Posisi & status semua kotak, dikirim ke pemain yang masuk / kembali.
    fn boxes_msg(&self) -> Bytes {
        let mut b = BytesMut::with_capacity(2 + self.boxes.len() * 5);
        b.put_u8(protocol::s2c::BOXES);
        b.put_u8(self.boxes.len() as u8);
        for (p, st) in self.boxes.iter().zip(&self.prizes) {
            b.put_i16(pos_to_i16(p.x));
            b.put_i16(pos_to_i16(p.z));
            b.put_u8(st.open as u8);
        }
        b.freeze()
    }

    /// Port `reset()`: SOL_PER_BASE semut + 1 kapten per kastil, SOL_CENTER semut di tengah.
    fn populate(&mut self) {
        for b in 0..self.map.bases.len() {
            let (bx, bz) = (self.map.bases[b].x, self.map.bases[b].z);
            self.base_init[b] = tun().stage(self.stage).sol_per_base;
            // Prajurit penjaga berdiri di titiknya masing-masing (spiral di sekitar kapten, jarak antar
            // prajurit ±2–3 m) supaya tidak bergerombol di satu titik; titik di dalam rintangan diputar/digeser.
            let mut placed: Vec<(f32, f32)> = vec![(bx, bz - 2.0)];
            for k in 0..tun().stage(self.stage).sol_per_base {
                let (mut x, mut z) = (bx, bz);
                for t in 0..16 {
                    let a = k as f32 * 2.399_963 + self.rand() * 0.15 + t as f32 * 0.9;
                    let r = 2.5 + 1.35 * (k as f32).sqrt() + self.rand() * 0.3 + t as f32 * 0.35;
                    (x, z) = (bx + a.sin() * r, bz + a.cos() * r);
                    if !self.map.col_hit(x, z, 0.7) && placed.iter().all(|&(px, pz)| (px - x).hypot(pz - z) > 1.6) {
                        break;
                    }
                }
                placed.push((x, z));
                self.spawn(Kind::Sol, x, z, (x, z));
            }
            let cap = self.spawn(Kind::Cap, bx, bz - 2.0, (bx, bz));
            self.enemy_mut(cap).base = Some(b);
        }
        for _ in 0..tun().stage(self.stage).sol_center {
            let c = self.map.center;
            let (x, z) = (c.x + (self.rand() - 0.5) * c.w, c.z - self.rand() * c.h);
            self.spawn(Kind::Sol, x, z, (x, z));
        }
        self.spawn_stalkers();
    }

    /// `stalk_spots` titik acak (diundi tiap ronde dari titik calon kotak, jauh dari titik mulai,
    /// markas, sarang ratu, dan satu sama lain) masing-masing berisi `stalk_per_spot` prajurit pemburu.
    fn spawn_stalkers(&mut self) {
        let st = tun().stage(self.stage).clone();
        let m = self.map;
        let far = |p: &crate::map::Point| {
            (p.x - m.spawn.x).hypot(p.z - m.spawn.z) > 30.0
                && (p.x - m.boss.x).hypot(p.z - m.boss.z) > 25.0
                && m.bases.iter().all(|b| (p.x - b.x).hypot(p.z - b.z) > 20.0)
        };
        let mut cand: Vec<(f32, f32)> = m.box_spots.iter().filter(|p| far(p)).map(|p| (p.x, p.z)).collect();
        let mut spots: Vec<(f32, f32)> = Vec::new();
        while spots.len() < st.stalk_spots as usize && !cand.is_empty() {
            let i = ((self.rand() * cand.len() as f32) as usize).min(cand.len() - 1);
            let (x, z) = cand.swap_remove(i);
            cand.retain(|&(cx, cz)| (cx - x).hypot(cz - z) > 22.0);
            spots.push((x, z));
        }
        for (sx, sz) in spots {
            for _ in 0..st.stalk_per_spot {
                let (x, z) = (sx + (self.rand() - 0.5) * 6.0, sz + (self.rand() - 0.5) * 6.0);
                let id = self.spawn(Kind::Sol, x, z, (sx, sz));
                self.enemy_mut(id).stalk = true;
            }
        }
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Damage dasar tembakan jarak jauh: satu undian merata per tembakan dalam rentang [bawah %, atas %]
    /// (semua musuh yang kena tembakan itu menerima angka yang sama; pengali & flat ditambahkan sesudahnya).
    fn roll_dmg(&mut self, base: f32, var: [f32; 2]) -> f32 {
        base * (1.0 + (var[0] + self.rand() * (var[1] - var[0])) / 100.0)
    }

    fn spawn(&mut self, kind: Kind, x: f32, z: f32, home: (f32, f32)) -> u16 {
        self.next_enemy = self.next_enemy.wrapping_add(1).max(1);
        let id = self.next_enemy;
        let s = stats(kind, self.stage);
        let (yaw, cd) = (self.rand() * 6.0, self.rand() * 2.0);
        self.enemies.push(Enemy {
            id,
            kind,
            x,
            z,
            vx: 0.0,
            vz: 0.0,
            y: 0.0,
            vy: 0.0,
            hp: s.hp,
            yaw,
            cd,
            st: St::Idle,
            wt: 0.0,
            stun: 0.0,
            hit_t: 0.0,
            home,
            dead: false,
            dead_t: 0.0,
            chg: 4.0,
            mv: false,
            slow_t: 0.0,
            slow_pct: 0.0,
            hunt: false,
            stalk: false,
            chase: false,
            ret: false,
            cx: 0.0,
            cz: 0.0,
            hit_c: false,
            base: None,
        });
        id
    }

    fn enemy_mut(&mut self, id: u16) -> &mut Enemy {
        self.enemies
            .iter_mut()
            .find(|e| e.id == id)
            .expect("musuh ada")
    }

    pub fn player_count(&self) -> usize {
        self.heroes.len()
    }

    pub fn alive_enemies(&self) -> usize {
        self.enemies.iter().filter(|e| !e.dead).count()
    }

    pub fn queue(&mut self, msg: Bytes) {
        self.pending.push(msg);
    }

    pub fn take_pending(&mut self) -> Vec<Bytes> {
        std::mem::take(&mut self.pending)
    }

    /// Semua pemain mulai di depan gerbang selatan (posisi awal single-player), sedikit bergeser.
    pub fn join(&mut self, id: u16, raw_name: &str, out: mpsc::Sender<Bytes>, token: u64) {
        let name = sanitize_name(raw_name, id);
        let slot = self.heroes.len() as f32;
        let _ = out.try_send(protocol::welcome_coop(id, token));
        for (&other, h) in &self.heroes {
            let _ = out.try_send(protocol::player_info(other, &h.name));
        }
        let _ = out.try_send(self.boxes_msg());
        self.pending.push(protocol::player_info(id, &name));
        self.heroes.insert(
            id,
            Hero {
                id,
                name,
                out,
                x: self.map.spawn.x + (slot - 1.5) * 2.0,
                z: self.map.spawn.z,
                fx: 0.0,
                fz: -1.0,
                hp: tun().hero_max_hp,
                dead: false,
                ci: 0,
                ti: 1,
                combo: -1,
                atk_t: 0.0,
                hit_n: 0,
                queued: false,
                rec_t: 0.0,
                buf_j: false,
                dash_t: 0.0,
                immune_t: 0.0,
                dash_cd: 0.0,
                dash_hit: HashSet::new(),
                mus_t: 0.0,
                mus_tick: 0.0,
                fire_t: 0.0,
                sh_cd: 0.0,
                dmg_t: 0.0,
                def_t: 0.0,
                musou: 0.0,
                moving: false,
                in_mx: 0.0,
                in_mz: 0.0,
                in_attack: false,
                in_aim: None,
                in_press: 0,
                last_seq: 0,
                input_at: 0.0,
                sent: HashMap::new(),
                away: false,
                shots: 0,
                strikes: 0,
                kills: 0,
                damage: 0.0,
                dmg_log: Vec::new(),
                account: None,
                level: 1,
                exp_gain: 0,
                coin_gain: 0,
                coin_round: 0,
                loadout: Vec::new(),
                inv_n: [0, 0],
                orb: OrbFx::default(),
                orb_lv: 0.0,
                orb_vis: [0xFF; 2],
                flat_k: 1.0,
                stats: Default::default(),
                flat_mul: 1.0,
                tower: None,
                missiles: 0,
            },
        );
    }

    /// Koneksi putus: karakter tetap di dunia (diam, masih bisa diserang) sampai kembali
    /// atau dikeluarkan lobby setelah masa tenggang.
    pub fn detach(&mut self, id: u16) {
        if let Some(h) = self.heroes.get_mut(&id) {
            h.away = true;
            h.in_mx = 0.0;
            h.in_mz = 0.0;
            h.in_attack = false;
            h.in_press = 0;
        }
    }

    /// Pasang koneksi baru ke karakter lama. Pemain menerima WELCOME, nama semua pemain,
    /// lalu `extra` (mis. GAME_START) sebelum WORLD berikutnya.
    pub fn reattach(
        &mut self,
        id: u16,
        out: mpsc::Sender<Bytes>,
        token: u64,
        extra: Option<Bytes>,
    ) -> bool {
        if !self.heroes.contains_key(&id) {
            return false;
        }
        let _ = out.try_send(protocol::welcome_coop(id, token));
        for (&other, o) in &self.heroes {
            let _ = out.try_send(protocol::player_info(other, &o.name));
        }
        let _ = out.try_send(self.boxes_msg());
        if let Some(m) = extra {
            let _ = out.try_send(m);
        }
        let h = self.heroes.get_mut(&id).expect("ada");
        h.out = out;
        h.away = false;
        h.sent.clear();
        tracing::info!(id, "pemain kembali");
        true
    }

    /// Hubungkan karakter ke akun; level dihitung dari total EXP akun.
    pub fn set_account(&mut self, id: u16, account: i64, exp: u64) {
        if let Some(h) = self.heroes.get_mut(&id) {
            let full = h.hp >= h.max_hp();
            h.account = Some(account);
            h.level = level_for(exp);
            if full {
                h.hp = h.max_hp();
            }
        }
    }

    /// EXP yang belum disimpan: dari satu pemain (`Some(id)`, saat keluar) atau semua pemain.
    /// Saat permainan selesai, bonus menang/kalah ditambahkan sekali.
    /// Barang yang didapat sejak dipanggil terakhir (untuk langsung disimpan).
    /// Barang dari kotak + coin dari kill, disimpan selama ronde berjalan
    /// (coin dikumpulkan maks tiap 1 detik supaya DB tidak ditulis tiap tick).
    pub fn take_drops(&mut self) -> Vec<Reward> {
        let mut out = std::mem::take(&mut self.drops);
        if self.time - self.coin_flush_t >= 1.0 {
            self.coin_flush_t = self.time;
            for h in self.heroes.values_mut() {
                if let (Some(a), c @ 1..) = (h.account, h.coin_gain) {
                    h.coin_gain = 0;
                    out.push(Reward::Exp((a, 0, c)));
                }
            }
        }
        out
    }

    pub fn take_exp(&mut self, only: Option<u16>) -> Vec<Reward> {
        if self.ended && !self.exp_bonus_done {
            self.exp_bonus_done = true;
            let bonus = if self.boss_dead { tun().exp_win } else { tun().exp_lose };
            for h in self.heroes.values_mut() {
                h.exp_gain += bonus;
            }
            if self.boss_dead {
                self.drop_win_orbs();
                if let Some(next) = Stage::from_id(self.stage.id() + 1) {
                    let accs: Vec<i64> = self.heroes.values().filter_map(|h| h.account).collect();
                    self.drops.extend(accs.into_iter().map(|a| Reward::Unlock(a, next.id())));
                }
            }
        }
        let mut out: Vec<Reward> = self
            .heroes
            .values_mut()
            .filter(|h| only.is_none_or(|id| id == h.id))
            .filter_map(|h| {
                let n = std::mem::take(&mut h.exp_gain);
                let c = std::mem::take(&mut h.coin_gain);
                h.account.filter(|_| n > 0 || c > 0).map(|a| Reward::Exp((a, n, c)))
            })
            .collect();
        out.append(&mut self.drops);
        out
    }

    /// Menang (ratu kalah): tiap pemain dapat orb +0 jenis acak (diundi per orb);
    /// jumlahnya menurut map: map 1–5 = 1, map 6–13 = 2, map 14–20 = 3.
    fn drop_win_orbs(&mut self) {
        let n = win_orbs(self.stage);
        let ids: Vec<u16> = self.heroes.keys().copied().collect();
        for id in ids {
            let mut h = self.heroes.remove(&id).expect("ada");
            for _ in 0..n {
                let o = ((self.rand() * inventory::ORB_TYPES as f32) as u8).min(inventory::ORB_TYPES - 1);
                self.give(&mut h, inventory::KIND_ORB, o, 0);
            }
            self.heroes.insert(id, h);
        }
    }


    /// Senjata & orb akun, dibawa saat masuk; senjata pertama langsung dipakai.
    pub fn set_loadout(&mut self, id: u16, loadout: Vec<WeaponLoad>, inv_n: [u32; 2]) {
        if let Some(h) = self.heroes.get_mut(&id) {
            h.loadout = loadout;
            h.inv_n = inv_n;
        }
        if let Some(first) = self.heroes.get(&id).and_then(|h| h.loadout.first()).map(|w| w.id) {
            self.select_weapon(id, first);
        }
    }

    /// Poin status akun (dibawa saat masuk).
    pub fn set_stats(&mut self, id: u16, stats: crate::stats::Stats) {
        if let Some(h) = self.heroes.get_mut(&id) {
            let full = h.hp >= h.max_hp();
            h.stats = stats;
            if full {
                h.hp = h.max_hp();
            }
        }
    }

    /// Pilih senjata dari tas (id barang); senjata yang tidak dimiliki diabaikan.
    pub fn select_weapon(&mut self, id: u16, item: i64) {
        let Some(h) = self.heroes.get_mut(&id) else {
            return;
        };
        let Some(w) = h.loadout.iter().find(|w| w.id == item).cloned() else {
            return;
        };
        if (h.ci, h.ti) != (w.ci, w.ti) {
            h.combo = -1;
        }
        h.ci = w.ci.min(5);
        h.ti = w.ti.min(5);
        h.orb = inventory::fx(&tun(), w.ci, &w.orbs);
        h.orb_lv = w.orbs.len() as f32;
        h.orb_vis = inventory::orb_vis(&w.orbs);
    }

    pub fn leave(&mut self, id: u16) {
        if let Some(h) = self.heroes.remove(&id) {
            tracing::info!(id, name = %h.name, kills = h.kills, damage = h.damage as u32, "pemain keluar");
            self.flows.remove(&id);
            self.pending.push(protocol::leave(id));
        }
    }

    /// Input terbaru. `presses` di-OR sampai dipakai tick berikutnya supaya tekanan singkat tidak hilang.
    pub fn control(&mut self, id: u16, seq: u16, mx: i8, mz: i8, attack: bool, presses: u8) {
        let Some(h) = self.heroes.get_mut(&id).filter(|h| !h.away) else {
            return;
        };
        let (mut x, mut z) = (mx.max(-127) as f32 / 127.0, mz.max(-127) as f32 / 127.0);
        let l = x.hypot(z);
        if l > 1.0 {
            x /= l;
            z /= l;
        }
        h.in_mx = x;
        h.in_mz = z;
        h.in_attack = attack;
        h.in_press |= presses;
        h.last_seq = seq;
        h.input_at = self.time;
    }

    /// Arah bidik client. Pemain memang bebas mengarahkan tembakan (sambil jalan pun bisa), jadi ini
    /// tidak memberi keuntungan curang; hanya menyamakan arah tembak server dengan yang tampil di layar.
    pub fn set_aim(&mut self, id: u16, aim: Option<(i8, i8)>) {
        if let Some(h) = self.heroes.get_mut(&id) {
            h.in_aim = aim.and_then(|(x, z)| {
                let (x, z) = (x.max(-127) as f32, z.max(-127) as f32);
                let l = x.hypot(z);
                (l > 0.0).then(|| (x / l, z / l))
            });
        }
    }

    pub fn set_weapon(&mut self, id: u16, ci: u8, ti: u8) {
        let Some(h) = self.heroes.get_mut(&id) else {
            return;
        };
        // Dengan akun (database), senjata hanya dari tas lewat `select_weapon`.
        if h.loadout.is_empty() && ci < 6 && ti < 6 && (h.ci, h.ti) != (ci, ti) {
            h.ci = ci;
            h.ti = ti;
            h.combo = -1;
            h.orb_vis = [0xFF; 2];
        }
    }

    pub fn is_over(&self) -> bool {
        self.ended
    }

    #[cfg(test)]
    pub fn force_end_for_test(&mut self) {
        self.ended = true;
    }

    // ================= tick =================

    pub fn step(&mut self) -> Vec<Bytes> {
        let dt = self.dt;
        self.time += dt;
        self.tick = self.tick.wrapping_add(1);

        let ids: Vec<u16> = self.heroes.keys().copied().collect();
        for id in ids {
            let mut h = self.heroes.remove(&id).expect("pemain ada");
            self.step_hero(&mut h, dt);
            self.heroes.insert(id, h);
        }

        self.update_flows(dt);
        self.update_far_flows(dt);
        self.spawn_waves(dt);
        self.separate();
        self.step_enemies(dt);
        self.step_towers(dt);
        for e in self.enemies.iter_mut().filter(|e| !e.dead) {
            let r = stats(e.kind, self.stage).rad;
            self.map.solid(&mut e.x, &mut e.z, r);
            box_solid(&self.boxes, &self.prizes, &mut e.x, &mut e.z, r);
        }
        self.check_end(dt);

        for h in self.heroes.values_mut() {
            if !h.dmg_log.is_empty() {
                self.pending.push(protocol::damage_msg(h.id, &h.dmg_log));
                h.dmg_log.clear();
            }
        }
        if self.tick.is_multiple_of(MINIMAP_TICKS) {
            let m = self.minimap();
            self.pending.push(m);
        }
        std::mem::take(&mut self.pending)
    }

    fn step_hero(&mut self, h: &mut Hero, dt: f32) {
        if self.time - h.input_at > STALE_INPUT_S {
            h.in_mx = 0.0;
            h.in_mz = 0.0;
            h.in_attack = false;
        }
        let (mut mx, mut mz) = (h.in_mx, h.in_mz);
        let ml = mx.hypot(mz);
        if ml > 1.0 {
            mx /= ml;
            mz /= ml;
        }
        let moving = ml > 0.15 && !h.dead;
        let mut presses = std::mem::take(&mut h.in_press);
        let mut attack_held = h.in_attack;
        if h.dead {
            presses = 0;
            attack_held = false;
        }
        let pressed = |b: u8| presses & b != 0;

        h.dash_cd -= dt;
        h.immune_t -= dt;
        if pressed(press::DASH) && h.dash_cd <= 0.0 && h.mus_t <= 0.0 {
            h.dash_t = 0.24;
            h.immune_t = 0.24 + tun().dash_grace;
            h.dash_hit.clear();
            h.dash_cd = dash_cd_for(h.level);
            h.combo = -1;
            h.atk_t = 0.0;
            if moving {
                h.fx = mx / ml;
                h.fz = mz / ml;
            }
        }
        if pressed(press::MUSOU) && h.musou >= 100.0 && h.mus_t <= 0.0 {
            h.mus_t = h.mus_dur();
            h.mus_tick = 0.0;
            h.musou = 0.0;
            h.combo = -1;
            h.atk_t = 0.0;
        }
        if pressed(press::PLANT) {
            let tt = &tun().tower;
            match (h.tower.as_ref(), h.stats.tower) {
                (None, Some(lvl)) => h.tower = Some(crate::tower::Placed { x: h.x, z: h.z, lvl, arm: tt.arm_t }),
                (Some(tw), _) if tw.arm <= 0.0 && h.missiles > 0 && self.time >= self.nuke_ready_at && (h.x - tw.x).hypot(h.z - tw.z) <= tt.launch_radius => {
                    h.missiles -= 1;
                    self.nuke_ready_at = self.time + tt.launch_cd;
                    let dmg = tt.nuke_dmg[tw.lvl.min(crate::tower::TOWER_MAX) as usize] + h.level as f32 * tt.dmg_per_level;
                    self.nukes.push((h.id, tt.countdown, dmg));
                    self.pending.push(protocol::coop_event(event::NUKE_LAUNCH, h.id));
                }
                _ => {}
            }
        }
        let melee = h.ci < BOW;
        if !melee {
            if (attack_held || pressed(press::ATTACK)) && h.dash_t <= 0.0 && h.mus_t <= 0.0 {
                self.fire(h, dt, moving);
            } else {
                h.fire_t = (h.fire_t - dt).max(0.0);
            }
        } else if (pressed(press::ATTACK) || h.buf_j) && h.dash_t <= 0.0 && h.mus_t <= 0.0 {
            if h.rec_t > 0.0 {
                if pressed(press::ATTACK) {
                    h.buf_j = true;
                }
            } else if h.combo < 0 {
                h.buf_j = false;
                h.combo = 0;
                h.atk_t = hero_move(h, 0).d;
                h.hit_n = 0;
                h.queued = false;
            } else {
                h.queued = true;
            }
        }
        h.sh_cd -= dt * h.spd_mul();
        h.rec_t -= dt * h.spd_mul();

        let mut sp = 9.0 + h.tal(4) * tun().tl_fleet_amt;
        h.moving = false;
        if h.dash_t > 0.0 {
            h.dash_t -= dt;
            h.x += h.fx * 24.0 * dt;
            h.z += h.fz * 24.0 * dt;
            sp = 0.0;
            for i in 0..self.enemies.len() {
                let e = &self.enemies[i];
                if e.dead || h.dash_hit.contains(&e.id) {
                    continue;
                }
                let (dx, dz) = (e.x - h.x, e.z - h.z);
                let d = nz(dx.hypot(dz));
                if d < HERO_RAD + stats(e.kind, self.stage).rad + 0.5 {
                    h.dash_hit.insert(e.id);
                    let sm = h.dash_stun_mul();
                    let dmg = tun().dash_dmg * h.dash_mul();
                    if self.hurt(i, h, dmg, dx / d, dz / d, 3.0, 0.0, false) {
                        let e = &mut self.enemies[i];
                        e.stun = if e.kind == Kind::Boss { tun().dash_stun_boss } else { tun().dash_stun } * sm;
                    }
                }
            }
        } else if h.mus_t > 0.0 {
            sp = 4.0;
        } else if h.combo >= 0 {
            sp = 0.0;
        } else if h.fire_t > 0.0 {
            sp = if h.ci == GUN { 4.5 } else { 2.0 };
        }
        sp *= 1.0 + h.orb.spd / 100.0 + h.stats.spd as f32 * tun().st_spd / 100.0;
        // lumpur sawah: dash tidak terpengaruh (dash bergerak di atas, sp = 0)
        if self.map.in_mud(h.x, h.z) {
            sp *= 1.0 - tun().stage(self.stage).mud_hero_pct / 100.0;
        }
        if moving && sp > 0.0 {
            h.x += mx * sp * dt;
            h.z += mz * sp * dt;
            h.fx = mx / ml;
            h.fz = mz / ml;
            h.moving = true;
        }

        if h.combo >= 0 {
            let c = hero_move(h, h.combo as usize);
            if moving && h.atk_t > c.d * 0.7 {
                h.fx = mx / ml;
                h.fz = mz / ml;
            }
            h.atk_t -= dt * h.spd_mul();
            if h.atk_t > c.d * 0.4 {
                h.x += h.fx * c.lu * dt;
                h.z += h.fz * c.lu * dt;
            }
            while h.hit_n < c.ht.len() && h.atk_t < c.d * c.ht[h.hit_n] {
                h.hit_n += 1;
                self.strike(h, &c);
            }
            if h.atk_t <= 0.0 && (h.combo == 3 || h.atk_t <= -h.delay(tun().combo_gap[h.ti as usize])) {
                if h.queued && h.combo < 3 {
                    h.combo += 1;
                    h.atk_t = hero_move(h, h.combo as usize).d;
                    h.hit_n = 0;
                    h.queued = false;
                } else {
                    if h.combo == 3 {
                        h.rec_t = h.delay(tun().combo_rec[h.ti as usize]);
                    }
                    h.combo = -1;
                }
            }
        }

        if h.mus_t > 0.0 {
            h.mus_t -= dt;
            h.mus_tick -= dt;
            if h.mus_tick <= 0.0 {
                h.mus_tick += h.delay(tun().musou_tick);
                h.mus_tick = h.mus_tick.max(0.0);
                h.flat_k = flat_k(tun().musou_tick);
                h.flat_mul = h.mus_mul();
                for i in 0..self.enemies.len() {
                    let e = &self.enemies[i];
                    let (dx, dz) = (e.x - h.x, e.z - h.z);
                    let d = nz(dx.hypot(dz));
                    if d < tun().musou_radius {
                        // Damage jurus milik karakter; ratu mengurangi sendiri (kebal jurus %).
                        let tier = tun().tier_mul[(h.ti as usize).min(5)];
                        let res = if e.kind == Kind::Boss { 1.0 - tun().stage(self.stage).boss_musou_res / 100.0 } else { 1.0 };
                        let dmg = tun().musou_dmg * tier * h.mus_mul() * res;
                        self.hurt(i, h, dmg, dx / d, dz / d, tun().musou_kb * (1.0 + h.orb.kb / 100.0), 6.0, false);
                        if h.orb.slow > 0.0 {
                            let e = &mut self.enemies[i];
                            e.slow_t = tun().ranged_slow_t + h.orb.slow_t;
                            e.slow_pct = h.orb.slow.min(100.0);
                        }
                    }
                }
                h.flat_k = 1.0;
                h.flat_mul = 1.0;
                for b in 0..self.prizes.len() {
                    let p = self.boxes[b];
                    if (p.x - h.x).hypot(p.z - h.z) < tun().musou_radius {
                        self.hit_box(b, h);
                    }
                }
            }
        }

        h.x = h.x.clamp(-WORLD_LIMIT, WORLD_LIMIT);
        h.z = h.z.clamp(-WORLD_LIMIT, WORLD_LIMIT);
        self.map.solid(&mut h.x, &mut h.z, HERO_RAD);
        box_solid(&self.boxes, &self.prizes, &mut h.x, &mut h.z, HERO_RAD);
        h.dmg_t -= dt;
        h.def_t -= dt;
    }

    /// Port `strike()`: serangan jarak dekat (kipas atau lingkaran).
    fn strike(&mut self, h: &mut Hero, c: &Move) {
        h.strikes = h.strikes.wrapping_add(1);
        let sp = c.a.sin();
        let (cx, cz) = (h.x + h.fx * c.off, h.z + h.fz * c.off);
        let circle = c.a <= -0.99;
        let (fx, fz) = (h.fx, h.fz);
        let cr = c.r * h.reach();
        h.flat_mul = h.dmg_mul();
        let inside = |x: f32, z: f32, rad: f32| {
            let (dx, dz) = (x - cx, z - cz);
            let d = nz(dx.hypot(dz));
            d < cr + rad && (circle || d < 1.3 || (dx * fx + dz * fz) / d > sp)
        };
        let (hx, hz) = (h.x, h.z);
        for i in 0..self.enemies.len() {
            let e = &self.enemies[i];
            if e.dead || !inside(e.x, e.z, stats(e.kind, self.stage).rad) || self.map.wall_between(hx, hz, e.x, e.z) {
                continue;
            }
            let (dx, dz) = (e.x - cx, e.z - cz);
            let d = nz(dx.hypot(dz));
            self.hurt(i, h, c.dmg * h.dmg_mul(), dx / d, dz / d, c.kb, c.up, false);
        }
        h.flat_mul = 1.0;
        for b in 0..self.prizes.len() {
            let p = self.boxes[b];
            if !self.prizes[b].open && inside(p.x, p.z, 0.9) && !self.map.wall_between(hx, hz, p.x, p.z) {
                self.hit_box(b, h);
            }
        }
    }

    /// Port `fire()` + `aimAt()`: panah & gatling.
    fn fire(&mut self, h: &mut Hero, _dt: f32, moving: bool) {
        let ti = h.ti as usize;
        if let (false, Some((ax, az))) = (moving, h.in_aim) {
            // Client membidik musuh dari posisi yang tampil di layarnya (±100 ms di belakang server).
            h.fx = ax;
            h.fz = az;
        } else if !moving {
            let range = if h.ci == BOW {
                tun().bow_range[ti]
            } else {
                tun().gun_range[ti] + tun().gun_spread[ti]
            } * h.reach();
            let nearest = self
                .enemies
                .iter()
                .filter(|e| !e.dead)
                .map(|e| ((e.x - h.x).hypot(e.z - h.z), e.x, e.z))
                .filter(|(d, ex, ez)| *d < range && !self.map.wall_between(h.x, h.z, *ex, *ez))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((d, ex, ez)) = nearest {
                let d = nz(d);
                h.fx = (ex - h.x) / d;
                h.fz = (ez - h.z) / d;
            }
        }
        if h.ci == BOW {
            if h.sh_cd > 0.0 {
                return;
            }
            h.sh_cd = h.delay(tun().bow_cd[ti]);
            h.fire_t = 0.3;
            h.shots = h.shots.wrapping_add(1);
            h.flat_k = flat_k(tun().bow_cd[ti]);
            let dmg = self.roll_dmg(tun().bow_dmg[ti], tun().bow_dmg_var);
            self.area_hit(h, dmg, tun().bow_range[ti], BOW_W[ti], 0.0, tun().ranged_kb(tun().bow_kb_m, ti), true);
            h.flat_k = 1.0;
        } else {
            // Rentetan 8 peluru berjeda 0,002 dtk (total 0,014 dtk < 1 langkah server), jadi semua
            // dihitung di langkah yang sama. Damage, flat talent & isian musou dibagi rata per peluru;
            // undian damage sekali per rentetan. Hanya jeda antar rentetan yang ikut orb/talent/poin.
            h.fire_t = 0.15;
            if h.sh_cd > 0.0 {
                return;
            }
            let t = tun();
            h.sh_cd = h.delay(t.gun_cd(ti));
            h.shots = h.shots.wrapping_add(1);
            h.flat_k = flat_k(t.gun_cd(ti)) / GUN_BURST as f32;
            let dmg = self.roll_dmg(t.gun_vol_dmg(ti), t.gun_dmg_var) / GUN_BURST as f32;
            for i in 0..GUN_BURST {
                self.area_hit(h, dmg, t.gun_range[ti], GUN_W[ti], t.gun_spread[ti], t.ranged_kb(t.gun_kb_m, ti), i == 0);
            }
            h.flat_k = 1.0;
        }
    }

    /// Port `areaHit()` + `inArea()`: persegi panjang di depan pemain (+ lingkaran ujung).
    fn area_hit(&mut self, h: &mut Hero, dmg: f32, len: f32, wid: f32, rr: f32, kb: f32, boxes: bool) {
        let (px, pz, fx, fz) = (h.x, h.z, h.fx, h.fz);
        let k = h.reach();
        let (len, wid, rr) = (len * k, wid * k, rr * k);
        h.flat_mul = h.dmg_mul();
        let in_area = |x: f32, z: f32, rad: f32| {
            let (dx, dz) = (x - px, z - pz);
            let al = dx * fx + dz * fz;
            let sd = (dx * fz - dz * fx).abs();
            if al > -rad && al < len + rad && sd < wid / 2.0 + rad {
                return true;
            }
            rr > 0.0 && (x - px - fx * len).hypot(z - pz - fz * len) < rr + rad
        };
        let dmg = dmg * h.dmg_mul();
        for i in 0..self.enemies.len() {
            let e = &self.enemies[i];
            if !e.dead && in_area(e.x, e.z, stats(e.kind, self.stage).rad) && !self.map.wall_between(px, pz, e.x, e.z) {
                self.hurt(i, h, dmg, fx, fz, kb, 0.0, true);
            }
        }
        h.flat_mul = 1.0;
        for b in 0..self.prizes.len() {
            let p = self.boxes[b];
            if boxes && !self.prizes[b].open && in_area(p.x, p.z, 0.9) && !self.map.wall_between(px, pz, p.x, p.z) {
                self.hit_box(b, h);
            }
        }
    }

    /// Port `hurt()`: HP musuh satu angka di server, jadi damage dari beberapa pemain menumpuk.
    #[allow(clippy::too_many_arguments)]
    fn hurt(
        &mut self,
        i: usize,
        by: &mut Hero,
        dmg: f32,
        nx: f32,
        nz_: f32,
        kb: f32,
        up: f32,
        ranged: bool,
    ) -> bool {
        let e = &mut self.enemies[i];
        if e.dead {
            return false;
        }
        // Hanya damage yang benar-benar masuk (tanpa sisa melebihi HP) yang mengisi musou.
        // Poin Damage: tambahan flat tiap serangan.
        // Resisten damage stage (mis. kecoa −3%) berlaku untuk semua damage, termasuk poin Damage.
        // Talent Combat: flat per serangan (dikecilkan untuk serangan cepat, ikut pengali level/Crimson/buff).
        // Poin Damage (Info Karakter): +% dari semuanya. Resisten stage paling akhir.
        let t = tun();
        let flat = by.tal(0) * t.tl_cmb_amt * by.flat_k * by.flat_mul;
        let dmg = (dmg + flat) * (1.0 + by.stats.dmg as f32 * t.st_dmg_pct / 100.0) * (1.0 - t.stage(self.stage).dmg_res / 100.0);
        let applied = dmg.min(e.hp.max(0.0));
        e.hp -= dmg;
        let (eid, killed) = (e.id, e.hp <= 0.0);
        match by.dmg_log.iter_mut().find(|l| l.0 == eid) {
            Some(l) => {
                l.1 += dmg;
                l.2 |= killed;
            }
            None => by.dmg_log.push((eid, dmg, killed)),
        }
        e.hit_t = 0.12;
        // Ratu sama dengan kapten: terpental 60%.
        let sg = tun();
        let sg = sg.stage(self.stage);
        let res = 1.0 - if e.kind == Kind::Sol { sg.kb_res_sol } else { sg.kb_res_big } / 100.0;
        if ranged {
            e.slow_t = tun().ranged_slow_t + by.orb.slow_t;
            e.slow_pct = (tun().ranged_slow_pct + by.orb.slow).min(100.0);
        } else {
            e.vx = nx * kb * res * 0.5;
            e.vz = nz_ * kb * res * 0.5;
            if up > 0.0 {
                e.vy = up * res;
            }
            e.stun = if e.kind == Kind::Boss { tun().hit_stun_boss } else { tun().hit_stun };
            e.st = St::Idle;
        }
        by.damage += dmg;
        if by.mus_t <= 0.0 {
            let gain = applied / tier_scale(by.ci, by.ti) * tun().musou_per_dmg;
            by.musou = (by.musou + gain).min(100.0);
        }
        if e.hp > 0.0 {
            return true;
        }
        self.on_kill(i, by);
        true
    }

    /// Musuh `i` baru mati oleh `by`: hadiah EXP/coin, markas, ratu.
    fn on_kill(&mut self, i: usize, by: &mut Hero) {
        self.on_kill_by(i, Some(by));
    }

    /// `by` = None: pemilik nuklir sudah keluar (musuh tetap mati, tanpa hadiah).
    fn on_kill_by(&mut self, i: usize, mut by: Option<&mut Hero>) {
        let e = &mut self.enemies[i];
        e.dead = true;
        e.dead_t = 1.1;
        e.vy = e.vy.max(6.0);
        e.vx *= 1.6;
        e.vz *= 1.6;
        let (kind, base, id) = (e.kind, e.base, e.id);
        self.ko += 1;
        if kind == Kind::Cap {
            // tiap kapten kalah: +1 misil nuklir untuk setiap pemain yang punya Nuke Launcher
            for h in self.heroes.values_mut().filter(|h| h.stats.tower.is_some()) {
                h.missiles = h.missiles.saturating_add(1);
            }
            if let Some(b) = by.as_deref_mut().filter(|b| b.stats.tower.is_some()) {
                b.missiles = b.missiles.saturating_add(1);
            }
        }
        let t = tun();
        let sg = t.stage(self.stage);
        let (ev, cv) = match kind {
            Kind::Sol => (sg.exp_sol, sg.coin_sol),
            Kind::Cap => (sg.exp_cap, sg.coin_cap),
            Kind::Boss => (sg.exp_boss, sg.coin_boss),
        };
        if let Some(by) = by {
            by.kills += 1;
            // angka berkoma (dari admin) dibulatkan ke atas tiap kill
            by.exp_gain += ev.max(0.0).ceil() as u32;
            let c = cv.max(0.0).ceil() as u32;
            by.coin_gain += c;
            by.coin_round += c;
            if c > 0 {
                self.pending.push(protocol::coin_msg(by.id, by.coin_round));
            }
        }
        if let Some(b) = base {
            self.take_base(b);
        }
        if kind == Kind::Boss && self.boss_id == Some(id) {
            self.boss_dead = true;
            if self.ending.is_none() {
                self.ending = Some((1.6, true));
            }
        }
    }

    /// Nuke Launcher: hitung jeda siap pakai; nuklir yang sedang meluncur jatuh di tengah map
    /// setelah hitung mundur. True damage ke semua musuh (tanpa resisten stage, tanpa bonus),
    /// lalu semua musuh di map (termasuk yang muncul kemudian) melambat selama `slow_t` detik.
    fn step_towers(&mut self, dt: f32) {
        for h in self.heroes.values_mut() {
            if let Some(tw) = h.tower.as_mut() {
                tw.arm = (tw.arm - dt).max(0.0);
            }
        }
        for n in self.nukes.iter_mut() {
            n.1 -= dt;
        }
        let landed: Vec<(u16, f32, f32)> = self.nukes.iter().filter(|n| n.1 <= 0.0).copied().collect();
        self.nukes.retain(|n| n.1 > 0.0);
        for (owner, _, dmg) in landed {
            self.nuke_hit(owner, dmg);
        }
    }

    fn nuke_hit(&mut self, owner: u16, dmg: f32) {
        let t = tun();
        self.nuke_slow = (t.tower.slow_pct, self.time + t.tower.slow_t);
        self.pending.push(protocol::coop_event(event::NUKE_HIT, owner));
        let mut h = self.heroes.remove(&owner);
        for i in 0..self.enemies.len() {
            let e = &mut self.enemies[i];
            if e.dead {
                continue;
            }
            e.hp -= dmg;
            e.hit_t = 0.12;
            if let Some(h) = h.as_mut() {
                h.damage += dmg;
            }
            if self.enemies[i].hp <= 0.0 {
                self.on_kill_by(i, h.as_mut());
            }
        }
        if let Some(h) = h {
            self.heroes.insert(owner, h);
        }
    }

    fn take_base(&mut self, b: usize) {
        if self.taken[b] {
            return;
        }
        self.taken[b] = true;
        self.pending
            .push(protocol::coop_event(event::CASTLE_TAKEN, b as u16));
        tracing::info!(castle = b, "kastil direbut");
        if self.taken.iter().all(|&t| t) {
            self.spawn_boss();
        }
    }

    /// Port `spawnBoss()`.
    fn spawn_boss(&mut self) {
        let (bx, bz) = (self.map.boss.x, self.map.boss.z);
        let id = self.spawn(Kind::Boss, bx, bz + 4.0, (bx, bz));
        self.boss_id = Some(id);
        self.boss_spawn_t = 10.0;
        for _ in 0..tun().stage(self.stage).boss_escort {
            let (x, z) = (
                bx + (self.rand() - 0.5) * 32.0,
                bz + (self.rand() - 0.5) * 26.0,
            );
            let a = self.spawn(Kind::Sol, x, z, (bx, bz));
            self.enemy_mut(a).hunt = true;
        }
        self.pending
            .push(protocol::coop_event(event::BOSS_SPAWNED, id));
        tracing::info!("ratu semut muncul");
    }

    /// Port `hitBox()`: buff untuk pemain yang membuka.
    fn hit_box(&mut self, b: usize, h: &mut Hero) {
        let p = &mut self.prizes[b];
        if p.open {
            return;
        }
        p.hp = p.hp.saturating_sub(1);
        if p.hp > 0 {
            return;
        }
        p.open = true;
        let result = if self.boxes[b].kind == BoxKind::Heal {
            h.hp = (h.hp + h.max_hp() * tun().heal_box).min(h.max_hp());
            prize::HEAL20
        } else {
            let t = tun();
            let total = t.box_w_def + t.box_w_atk + t.box_w_heal + t.box_w_orb;
            let r = self.rand() * total;
            if r < t.box_w_def {
                h.def_t = t.buff_def_t;
                prize::DEFENSE_UP
            } else if r < t.box_w_def + t.box_w_atk {
                h.dmg_t = t.buff_atk_t;
                prize::ATTACK_UP
            } else if r < t.box_w_def + t.box_w_atk + t.box_w_heal {
                h.hp = (h.hp + h.max_hp() * t.heal_small).min(h.max_hp());
                prize::HEAL10
            } else {
                let orb = ((self.rand() * inventory::ORB_TYPES as f32) as u8).min(inventory::ORB_TYPES - 1);
                self.give(h, inventory::KIND_ORB, orb, 0);
                prize::ORB
            }
        };
        self.pending.push(protocol::box_open(b as u8, result, h.id));
    }

    /// Barang masuk tas akun (kalau tas penuh, barang hilang); semua pemain diberi tahu.
    fn give(&mut self, h: &mut Hero, kind: i16, sub: u8, lvl: u8) {
        let k = (kind == inventory::KIND_ORB) as usize;
        let full = h.inv_n[k] >= tun().inv_cap(kind);
        if let (Some(a), false) = (h.account, full) {
            h.inv_n[k] += 1;
            self.drops.push(Reward::Item(a, kind, sub, lvl));
        }
        self.pending.push(protocol::drop_msg(h.id, kind as u8, sub, lvl, full));
    }

    /// Ratu & antek pemburu mengejar pemain terdekat ke mana pun di map: peta jalur penuh
    /// hanya untuk pemain yang sedang diburu dari jauh, dihitung ulang saat pemain pindah sel
    /// (paling sering tiap 0,5 dtk).
    fn update_far_flows(&mut self, dt: f32) {
        let heroes: Vec<(u16, f32, f32)> = self.heroes.values().filter(|h| !h.dead).map(|h| (h.id, h.x, h.z)).collect();
        let mut need: HashSet<u16> = HashSet::new();
        for e in self.enemies.iter().filter(|e| !e.dead && (e.kind == Kind::Boss || e.hunt)) {
            if let Some(&(id, x, z)) = heroes
                .iter()
                .min_by(|a, b| (a.1 - e.x).hypot(a.2 - e.z).total_cmp(&(b.1 - e.x).hypot(b.2 - e.z)))
            {
                if (x - e.x).hypot(z - e.z) > FAR_D {
                    need.insert(id);
                }
            }
        }
        self.far_flows.retain(|id, _| need.contains(id));
        for (id, x, z) in heroes {
            if !need.contains(&id) {
                continue;
            }
            let Some(c) = MapData::nav_index(x, z) else { continue };
            let f = self.far_flows.entry(id).or_default();
            f.t -= dt;
            if f.cell == Some(c) || (f.t > 0.0 && f.cell.is_some()) {
                continue;
            }
            f.cell = Some(c);
            f.t = 0.5;
            self.map.flow_field(c, &mut f.dist);
        }
    }

    fn update_flows(&mut self, dt: f32) {
        self.flows.retain(|id, _| self.heroes.contains_key(id));
        for (&id, h) in &self.heroes {
            let f = self.flows.entry(id).or_default();
            f.t -= dt;
            if h.dead {
                continue;
            }
            let Some(c) = MapData::nav_index(h.x, h.z) else {
                continue;
            };
            // Tidak ada semut di sekitar → tidak perlu peta arah (dihitung lagi begitu semut datang).
            let r = FLOW_MAX_D as f32;
            if !self
                .enemies
                .iter()
                .any(|e| !e.dead && (e.x - h.x).abs() < r && (e.z - h.z).abs() < r)
            {
                f.cell = None;
                continue;
            }
            // Peta rintangan tidak berubah: di sel yang sama hasilnya pasti identik.
            if f.cell == Some(c) {
                continue;
            }
            let moved = f.cell.map_or(i32::MAX, |old| {
                let (a, b) = (old as i32, c as i32);
                ((a % NG) - (b % NG)).abs().max(((a / NG) - (b / NG)).abs())
            });
            if moved < 2 && f.t > 0.0 {
                continue;
            }
            f.cell = Some(c);
            f.t = FLOW_MIN_INTERVAL;
            self.map
                .flow_field_bounded(c, &mut f.dist, &mut f.touched, FLOW_MAX_D);
        }
    }

    /// Kastil yang kaptennya mati (dan sarang ratu setelah ratu mati) memunculkan semut tiap 10 detik.
    fn spawn_waves(&mut self, dt: f32) {
        let mut alive = self.alive_enemies();
        let mut spots: Vec<(usize, f32, f32)> = Vec::new();
        for b in 0..self.taken.len() {
            if self.taken[b] {
                self.base_spawn_t[b] -= dt;
                if self.base_spawn_t[b] <= 0.0 {
                    self.base_spawn_t[b] = 10.0;
                    spots.push((
                        self.base_init[b] as usize,
                        self.map.bases[b].x,
                        self.map.bases[b].z,
                    ));
                }
            }
        }
        if self.boss_dead {
            self.boss_spawn_t -= dt;
            if self.boss_spawn_t <= 0.0 {
                self.boss_spawn_t = 10.0;
                spots.push((tun().stage(self.stage).boss_escort as usize, self.map.boss.x, self.map.boss.z));
            }
        }
        for (init, bx, bz) in spots {
            let n = ((init as f32 * 0.2).round() as usize).min((tun().stage(self.stage).max_alive as usize).saturating_sub(alive));
            for _ in 0..n {
                let (x, z) = (
                    bx + (self.rand() - 0.5) * 10.0,
                    bz + (self.rand() - 0.5) * 10.0,
                );
                let id = self.spawn(Kind::Sol, x, z, (bx, bz));
                self.enemy_mut(id).hunt = true;
            }
            alive += n;
        }
    }

    /// Port "separation": semut tidak saling tumpuk.
    fn separate(&mut self) {
        let mut grid = std::mem::take(&mut self.sep_grid);
        grid.retain(|_, v| !v.is_empty());
        grid.values_mut().for_each(Vec::clear);
        for (i, e) in self.enemies.iter().enumerate().filter(|(_, e)| !e.dead) {
            let k = (e.x / 1.6).floor() as i64 * 1000 + (e.z / 1.6).floor() as i64;
            grid.entry(k).or_default().push(i);
        }
        for cell in grid.values() {
            for a in 0..cell.len() {
                for b in a + 1..cell.len() {
                    let (p, q) = (cell[a], cell[b]);
                    let (dx, dz) = (
                        self.enemies[q].x - self.enemies[p].x,
                        self.enemies[q].z - self.enemies[p].z,
                    );
                    let d = nz(dx.hypot(dz));
                    let m = stats(self.enemies[p].kind, self.stage).rad + stats(self.enemies[q].kind, self.stage).rad;
                    if d < m {
                        let f = (m - d) / d * 0.5;
                        self.enemies[p].x -= dx * f;
                        self.enemies[p].z -= dz * f;
                        self.enemies[q].x += dx * f;
                        self.enemies[q].z += dz * f;
                    }
                }
            }
        }
        self.sep_grid = grid;
    }

    /// Port loop musuh. Target = pemain hidup terdekat.
    fn step_enemies(&mut self, dt: f32) {
        let k = |base: f32| 1.0 - (1.0 - base).powf(dt * 60.0);
        let (map, mud_e) = (self.map, 1.0 - tun().stage(self.stage).mud_enemy_pct / 100.0);
        // slow nuklir: semua musuh di map selama efek masih berlaku, termasuk yang baru muncul
        let nuke_k = if self.time < self.nuke_slow.1 { 1.0 - self.nuke_slow.0 / 100.0 } else { 1.0 };
        let alive_heroes: Vec<(u16, f32, f32)> = self
            .heroes
            .iter()
            .filter(|(_, h)| !h.dead)
            .map(|(&id, h)| (id, h.x, h.z))
            .collect();
        let mut hits: Vec<(u16, f32, Kind)> = Vec::new();
        let mut i = 0;
        while i < self.enemies.len() {
            let r1 = self.rand();
            let r2 = self.rand();
            let e = &mut self.enemies[i];
            let s = stats(e.kind, self.stage);
            e.x += e.vx * dt;
            e.z += e.vz * dt;
            let fr = (-6.0 * dt).exp();
            e.vx *= fr;
            e.vz *= fr;
            if e.y > 0.0 || e.vy > 0.0 {
                e.y += e.vy * dt;
                e.vy -= 26.0 * dt;
                if e.y < 0.0 {
                    e.y = 0.0;
                    e.vy = 0.0;
                }
            }
            e.hit_t -= dt;
            e.mv = false;
            e.slow_t -= dt;
            if e.dead {
                e.dead_t -= dt;
                if e.dead_t <= 0.0 {
                    self.enemies.swap_remove(i);
                } else {
                    i += 1;
                }
                continue;
            }
            i += 1;

            let target = alive_heroes
                .iter()
                .map(|&(id, x, z)| (id, x, z, (x - e.x).hypot(z - e.z)))
                .min_by(|a, b| a.3.total_cmp(&b.3));
            e.cd -= dt;
            e.stun -= dt;
            for &(_, hx, hz) in &alive_heroes {
                let (dx, dz) = (hx - e.x, hz - e.z);
                let d = nz(dx.hypot(dz));
                let md = HERO_RAD + s.rad;
                if d < md {
                    e.x -= dx / d * (md - d);
                    e.z -= dz / d * (md - d);
                }
            }
            if e.stun > 0.0 || e.y > 0.0 {
                continue;
            }
            let (tid, tx, tz, d, dx, dz) = match target {
                Some((id, x, z, _)) => {
                    let (dx, dz) = (x - e.x, z - e.z);
                    (Some(id), x, z, nz(dx.hypot(dz)), dx, dz)
                }
                None => (None, e.x, e.z, f32::INFINITY, 0.0, 1.0),
            };
            let face = |e: &mut Enemy, kk: f32| e.yaw = lerp_angle(e.yaw, dx.atan2(dz), k(kk));
            // slow Indigo & lumpur sawah bertumpuk (dikalikan)
            let slow = if e.slow_t > 0.0 { 1.0 - e.slow_pct / 100.0 } else { 1.0 } * if map.in_mud(e.x, e.z) { mud_e } else { 1.0 } * nuke_k;

            if e.st == St::Wind {
                e.wt -= dt;
                face(e, 0.08);
                if e.wt <= 0.0 {
                    if let Some(t) = tid {
                        if d < s.rng + 0.6 {
                            hits.push((t, s.dmg, e.kind));
                        }
                    }
                    e.st = St::Idle;
                    e.cd = if e.kind == Kind::Sol {
                        1.6 + r1 * 1.6
                    } else {
                        1.0
                    };
                }
                continue;
            }
            if e.st == St::Charge {
                e.wt -= dt;
                e.x += e.cx * 16.0 * dt * slow;
                e.z += e.cz * 16.0 * dt * slow;
                e.mv = true;
                if let Some(t) = tid {
                    if d < 2.6 && !e.hit_c {
                        e.hit_c = true;
                        hits.push((t, 70.0, e.kind));
                    }
                }
                if e.wt <= 0.0 {
                    e.st = St::Idle;
                }
                continue;
            }
            let hd = (e.x - e.home.0).hypot(e.z - e.home.1);
            if e.stalk && !e.hunt && tid.is_some() && (d < s.ag || e.hit_t > 0.0) {
                e.hunt = true;
            }
            if e.kind == Kind::Boss && tid.is_some() {
                e.chg -= dt;
                if e.chg <= 0.0 && d > 4.0 && d < 20.0 {
                    e.chg = 5.0 + r2 * 2.0;
                    e.st = St::Charge;
                    e.wt = 0.7;
                    e.cx = dx / d;
                    e.cz = dz / d;
                    e.hit_c = false;
                    e.yaw = dx.atan2(dz);
                    continue;
                }
            }
            if e.kind == Kind::Cap {
                // Pemain terdekat masih dalam jangkauan pandang, atau kapten sedang dipukul.
                let threat = tid.is_some() && (d < s.ag || e.hit_t > 0.0);
                if e.ret {
                    if threat {
                        // Sedang pulang tapi diserang / ada pemain dekat → buru pemain terdekat lagi.
                        e.ret = false;
                        e.chase = true;
                    } else if hd < 3.0 {
                        e.ret = false;
                    }
                } else if e.chase {
                    // Pulang hanya kalau pemain kabur, atau sudah terlalu jauh dari markas
                    // DAN tidak ada pemain di jangkauan pandang.
                    if d > tun().stage(self.stage).cap_giveup || (hd > tun().stage(self.stage).cap_leash && !threat) {
                        e.chase = false;
                        e.ret = true;
                    }
                } else if d < s.ag || (e.hunt && tid.is_some()) {
                    e.chase = true;
                }
            }
            let engaged = tid.is_some()
                && if e.kind == Kind::Cap {
                    e.chase
                } else {
                    d < s.ag || e.hunt
                };
            if engaged {
                face(e, 0.15);
                if d > s.rng {
                    let spd = s.spd
                        * if e.kind == Kind::Sol && d > 8.0 {
                            1.0
                        } else {
                            0.8
                        }
                        * slow;
                    let far = (e.kind == Kind::Boss || e.hunt) && d > FAR_D;
                    let dist = match tid.and_then(|t| self.far_flows.get(&t)).filter(|_| far) {
                        Some(f) => &f.dist[..],
                        None => tid.and_then(|t| self.flows.get(&t)).map_or(&[][..], |f| &f.dist[..]),
                    };
                    let (ux, uz) = self.map.steer(e.x, e.z, tx, tz, dx, dz, d, dist);
                    e.x += ux * spd * dt;
                    e.z += uz * spd * dt;
                    if (ux * dz - uz * dx).abs() > 0.3 * d {
                        e.yaw = lerp_angle(e.yaw, ux.atan2(uz), k(0.2));
                    }
                    e.mv = true;
                } else if e.cd <= 0.0 {
                    e.st = St::Wind;
                    e.wt = if e.kind == Kind::Boss { 0.55 } else { 0.45 };
                }
            } else if hd > 3.0 && !(e.stalk && e.hunt) {
                let (hx, hz) = (e.home.0 - e.x, e.home.1 - e.z);
                let rs = if e.ret { 4.0 } else { 2.5 };
                e.x += hx / hd * rs * dt;
                e.z += hz / hd * rs * dt;
                e.mv = true;
                e.yaw = lerp_angle(e.yaw, hx.atan2(hz), k(0.1));
            }
        }
        for (id, dmg, kind) in hits {
            self.hurt_hero(id, dmg, kind);
        }
    }

    /// Port `hurtP()`.
    fn hurt_hero(&mut self, id: u16, dmg: f32, by: Kind) {
        if self.ending.is_some() {
            return;
        }
        let Some(h) = self.heroes.get_mut(&id) else {
            return;
        };
        if h.dash_t > 0.0 || h.immune_t > 0.0 || h.mus_t > 0.0 || h.dead {
            return;
        }
        // Buff pertahanan memotong damage langsung; lalu defense = defense senjata × (1 + % Verdant + % poin)
        // dipakai langsung sebagai % potongan (dibatasi def_cap). Minimal `min_dmg_taken` tetap masuk.
        let t = tun();
        let d = dmg * (1.0 - if h.def_t > 0.0 { t.buff_def_pct / 100.0 } else { 0.0 });
        let red = h.def_total(&t).min(t.def_cap) / 100.0;
        h.hp -= (d * (1.0 - red)).max(t.min_dmg_taken.min(dmg));
        let rate = if by == Kind::Sol { tun().musou_hurt_sol } else { tun().musou_hurt_big };
        h.musou = (h.musou + dmg * rate / 100.0).min(100.0);
        if h.hp <= 0.0 {
            h.hp = 0.0;
            h.dead = true;
            h.combo = -1;
            h.fire_t = 0.0;
            h.dash_t = 0.0;
            self.pending
                .push(protocol::coop_event(event::PLAYER_DOWN, id));
            tracing::info!(id, "pemain tumbang");
        }
    }

    /// Menang: ratu mati. Kalah: semua pemain tumbang.
    fn check_end(&mut self, dt: f32) {
        if self.ended {
            return;
        }
        if self.ending.is_none() && !self.heroes.is_empty() && self.heroes.values().all(|h| h.dead)
        {
            self.ending = Some((2.0, false));
        }
        if let Some((t, win)) = self.ending.as_mut() {
            *t -= dt;
            if *t <= 0.0 {
                let win = *win;
                self.ended = true;
                let kind = if win { event::WIN } else { event::LOSE };
                self.pending.push(protocol::coop_event(
                    kind,
                    self.ko.min(u16::MAX as u32) as u16,
                ));
                tracing::info!(win, ko = self.ko, "permainan selesai");
            }
        }
    }

    /// Bagian WORLD yang sama untuk semua pemain: header + semua pemain.
    fn world_prefix(&self) -> BytesMut {
        let mut b = BytesMut::with_capacity(16 + self.heroes.len() * 21 + 64 * ENEMY_BYTES);
        b.put_u8(protocol::s2c::WORLD);
        b.put_u32(self.tick);
        b.put_u16(self.ko.min(u16::MAX as u32) as u16);
        let mut flags = 0u8;
        for (i, &t) in self.taken.iter().enumerate().take(3) {
            if t {
                flags |= 1 << i;
            }
        }
        if self.boss_id.is_some() {
            flags |= 1 << 3;
        }
        if self.boss_dead {
            flags |= 1 << 4;
        }
        b.put_u8(flags);
        let boss_hp = self
            .boss_id
            .and_then(|id| self.enemies.iter().find(|e| e.id == id))
            // persen HP boss (0..65535), dibulatkan ke atas supaya boss yang masih hidup tidak terbaca 0
            .map_or(0, |e| (e.hp.max(0.0) / stats(e.kind, self.stage).hp * 65535.0).ceil().min(65535.0) as u16);
        b.put_u16(boss_hp);
        b.put_u8(self.heroes.len() as u8);
        for (&id, h) in &self.heroes {
            b.put_u16(id);
            b.put_i16(pos_to_i16(h.x));
            b.put_i16(pos_to_i16(h.z));
            b.put_u16(angle_to_u16(h.fx.atan2(h.fz)));
            b.put_u16(h.hp.max(0.0).round() as u16);
            b.put_u8(h.anim());
            b.put_u8(h.musou.clamp(0.0, 100.0) as u8);
            let mut buffs = 0u8;
            if h.dmg_t > 0.0 {
                buffs |= 1;
            }
            if h.def_t > 0.0 {
                buffs |= 2;
            }
            if h.away {
                buffs |= 4;
            }
            b.put_u8(buffs);
            b.put_u16(h.last_seq);
            b.put_u8(h.ci << 4 | h.ti);
            b.put_u8(if h.combo >= 0 { h.combo as u8 } else { 0xFF });
            b.put_u8(h.shots);
            b.put_u8(h.strikes);
            b.put_u8(h.orb_vis[0]);
            b.put_u8(h.orb_vis[1]);
        }
        // launcher terpasang: n u8, (hero u16, x i16, z i16, lvl u8, misil u8, sisa jeda siap detik u8)×n
        let towers: Vec<(u16, &crate::tower::Placed)> = self.heroes.iter().filter_map(|(&id, h)| h.tower.as_ref().map(|t| (id, t))).collect();
        b.put_u8(towers.len() as u8);
        for (id, t) in towers {
            b.put_u16(id);
            b.put_i16(pos_to_i16(t.x));
            b.put_i16(pos_to_i16(t.z));
            b.put_u8(t.lvl);
            b.put_u8(self.heroes[&id].missiles);
            // sisa jeda = jeda siap launcher sendiri atau jeda antar misil bersama, mana yang lebih lama
            b.put_u8(t.arm.max(self.nuke_ready_at - self.time).ceil().clamp(0.0, 255.0) as u8);
        }
        b
    }

    /// Kirim WORLD ke tiap pemain (lihat README: WORLD 0x8A). Hanya musuh dalam
    /// `VIEW_RADIUS`, dan yang tidak berubah sejak kiriman terakhir dilewati kecuali
    /// sudah `KEYFRAME_TICKS`. Musuh yang keluar radius dilupakan, jadi saat masuk lagi
    /// langsung terkirim. Mengembalikan jumlah pesan yang dibuang (antrean penuh).
    pub fn send_snapshots(&mut self) -> usize {
        let prefix = self.world_prefix().freeze();
        let stage = self.stage;
        let encoded: Vec<(u16, f32, f32, [u8; ENEMY_BYTES])> = self
            .enemies
            .iter()
            .map(|e| (e.id, e.x, e.z, encode_enemy(e, stage)))
            .collect();
        let tick = self.tick;
        let mut dropped = 0;
        for h in self.heroes.values_mut() {
            let mut b = BytesMut::with_capacity(prefix.len() + 2 + 64 * ENEMY_BYTES);
            b.put_slice(&prefix);
            let count_at = b.len();
            b.put_u16(0);
            let mut count = 0u16;
            let mut near: HashMap<u16, ([u8; ENEMY_BYTES], u32)> =
                HashMap::with_capacity(h.sent.len() + 8);
            for (id, x, z, bytes) in &encoded {
                if (x - h.x).hypot(z - h.z) > VIEW_RADIUS {
                    continue;
                }
                let send = match h.sent.get(id) {
                    Some((last, at)) => last != bytes || tick.wrapping_sub(*at) >= KEYFRAME_TICKS,
                    None => true,
                };
                if send {
                    b.put_slice(bytes);
                    count += 1;
                    near.insert(*id, (*bytes, tick));
                } else {
                    near.insert(*id, h.sent[id]);
                }
            }
            h.sent = near;
            b[count_at..count_at + 2].copy_from_slice(&count.to_be_bytes());
            if let Err(TrySendError::Full(_)) = h.out.try_send(b.freeze()) {
                dropped += 1;
            }
        }
        dropped
    }

    /// MINIMAP 0x8D: semua musuh hidup, ringkas: `n u16, n × (id u16, x i8, z i8, type u8)`.
    fn minimap(&self) -> Bytes {
        let alive: Vec<&Enemy> = self.enemies.iter().filter(|e| !e.dead).collect();
        let mut b = BytesMut::with_capacity(3 + alive.len() * 5);
        b.put_u8(protocol::s2c::MINIMAP);
        b.put_u16(alive.len() as u16);
        for e in alive {
            b.put_u16(e.id);
            b.put_i8(e.x.round().clamp(-128.0, 127.0) as i8);
            b.put_i8(e.z.round().clamp(-128.0, 127.0) as i8);
            b.put_u8(kind_code(e.kind));
        }
        b.freeze()
    }

    pub fn broadcast(&self, msgs: &[Bytes]) -> usize {
        let mut dropped = 0;
        for h in self.heroes.values() {
            for m in msgs {
                if let Err(TrySendError::Full(_)) = h.out.try_send(m.clone()) {
                    dropped += 1;
                }
            }
        }
        dropped
    }
}

/// Jumlah orb +0 hadiah menang per pemain.
pub fn win_orbs(stage: Stage) -> u32 {
    match stage.id() {
        0..=4 => 1,
        5..=12 => 2,
        _ => 3,
    }
}

fn kind_code(k: Kind) -> u8 {
    match k {
        Kind::Sol => 0,
        Kind::Cap => 1,
        Kind::Boss => 2,
    }
}

/// Satu musuh di WORLD (11 byte, lihat README).
fn encode_enemy(e: &Enemy, stage: Stage) -> [u8; ENEMY_BYTES] {
    let mut f = 0u8;
    if e.mv {
        f |= 1;
    }
    match e.st {
        St::Wind => f |= 2,
        St::Charge => f |= 4,
        St::Idle => {}
    }
    if e.stun > 0.0 {
        f |= 8;
    }
    if e.hit_t > 0.0 {
        f |= 16;
    }
    if e.dead {
        f |= 32;
    }
    let (id, x, z) = (
        e.id.to_be_bytes(),
        pos_to_i16(e.x).to_be_bytes(),
        pos_to_i16(e.z).to_be_bytes(),
    );
    [
        id[0],
        id[1],
        kind_code(e.kind),
        x[0],
        x[1],
        z[0],
        z[1],
        (angle_to_u16(e.yaw) >> 8) as u8,
        ((e.hp.max(0.0) / stats(e.kind, stage).hp) * 255.0).round() as u8,
        f,
        (e.y * 20.0).clamp(0.0, 255.0) as u8,
    ]
}

fn nz(d: f32) -> f32 {
    if d == 0.0 {
        0.01
    } else {
        d
    }
}

/// Port `boxSolid()`: kotak hadiah yang belum terbuka ikut menghalangi.
fn box_solid(boxes: &[PrizeBox], prizes: &[PrizeState], x: &mut f32, z: &mut f32, rad: f32) {
    for (b, p) in boxes.iter().zip(prizes) {
        if p.open {
            continue;
        }
        let (dx, dz) = (*x - b.x, *z - b.z);
        let d = dx.hypot(dz);
        let m = 0.95 + rad;
        if d < m {
            let n = nz(d);
            *x += dx / n * (m - d);
            *z += dz / n * (m - d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_melee_weapon_has_exactly_one_full_circle_move() {
        for (w, moves) in MOVES.iter().enumerate() {
            let full: Vec<_> = moves.iter().filter(|m| m.a <= -1.0).collect();
            assert_eq!(
                full.len(),
                1,
                "senjata {w} harus punya tepat 1 serangan 360°"
            );
        }
        // lebar busur yang diminta: tombak #1 110°, #3 ±130°, kapak #1-2 ±160°, gada #3 = ayunan 139°
        // strike(): kena kalau cos(sudut) > sin(a) → lebar kipas = 180° − 2·a(rad)
        let deg = |a: f32| 180.0 - 2.0 * a.to_degrees();
        assert!((deg(MOVES[0][0].a) - 110.0).abs() < 1.0);
        assert!((deg(MOVES[0][2].a) - 130.0).abs() < 1.0);
        assert!((deg(MOVES[3][0].a) - 160.0).abs() < 1.0);
        assert!((deg(MOVES[3][1].a) - 160.0).abs() < 1.0);
        assert_eq!(MOVES[2][2].a, MOVES[2][0].a);
        assert_eq!(MOVES[2][2].off, 0.0);
    }
    use crate::protocol::s2c;

    fn sim_with(n: u16) -> (Sim, Vec<mpsc::Receiver<Bytes>>) {
        let mut s = Sim::new(20, 99);
        let mut rxs = Vec::new();
        for id in 1..=n {
            let (tx, rx) = mpsc::channel(1024);
            s.join(id, "p", tx, 0);
            rxs.push(rx);
        }
        (s, rxs)
    }

    fn take(s: &mut Sim, id: u16) -> Hero {
        s.heroes.remove(&id).unwrap()
    }

    fn kinds(rx: &mut mpsc::Receiver<Bytes>) -> Vec<Bytes> {
        let mut v = Vec::new();
        while let Ok(m) = rx.try_recv() {
            v.push(m);
        }
        v
    }

    fn cap_index(s: &Sim, base: usize) -> usize {
        s.enemies.iter().position(|e| e.base == Some(base)).unwrap()
    }

    /// id musuh di pesan WORLD terakhir untuk penerima ini.
    fn world_enemy_ids(rx: &mut mpsc::Receiver<Bytes>) -> Vec<u16> {
        let w = kinds(rx)
            .into_iter()
            .rev()
            .find(|m| m[0] == s2c::WORLD)
            .expect("WORLD");
        let o = 11 + w[10] as usize * 21;
        // blok launcher: n u8 + 9 byte per launcher
        let o = o + 1 + w[o] as usize * 9;
        let n = u16::from_be_bytes([w[o], w[o + 1]]) as usize;
        (0..n)
            .map(|i| u16::from_be_bytes([w[o + 2 + i * 11], w[o + 3 + i * 11]]))
            .collect()
    }

    fn frame(s: &mut Sim) {
        let m = s.step();
        s.broadcast(&m);
        s.send_snapshots();
    }

    #[test]
    fn world_only_contains_enemies_near_each_player() {
        let (mut s, mut rxs) = sim_with(2);
        s.heroes.get_mut(&1).unwrap().z = 100.0; // jauh di selatan
        s.heroes.get_mut(&2).unwrap().x = -48.0; // di Kastil Barat
        s.heroes.get_mut(&2).unwrap().z = 15.0;
        frame(&mut s);
        let far: Vec<u16> = world_enemy_ids(&mut rxs[0]);
        let near: Vec<u16> = world_enemy_ids(&mut rxs[1]);
        for id in &far {
            let e = s.enemies.iter().find(|e| e.id == *id).unwrap();
            assert!((e.x - s.heroes[&1].x).hypot(e.z - s.heroes[&1].z) <= VIEW_RADIUS + 1.0);
        }
        assert!(
            near.len() > 20,
            "semut kastil barat terlihat: {}",
            near.len()
        );
        assert!(far.len() < near.len());
    }

    #[test]
    fn unchanged_enemies_are_skipped_until_keyframe() {
        let (mut s, mut rxs) = sim_with(1);
        s.enemies.retain(|e| e.kind == Kind::Sol);
        s.enemies.truncate(1);
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z) = (0.0, 100.0);
        let e = &mut s.enemies[0];
        (e.x, e.z, e.home) = (40.0, 100.0, (40.0, 100.0)); // dalam radius, di luar jangkauan aggro → diam
        frame(&mut s);
        assert_eq!(
            world_enemy_ids(&mut rxs[0]).len(),
            1,
            "pertama kali dikirim"
        );
        frame(&mut s);
        assert_eq!(
            world_enemy_ids(&mut rxs[0]).len(),
            0,
            "tidak berubah → dilewati"
        );
        for _ in 0..KEYFRAME_TICKS - 2 {
            frame(&mut s);
        }
        frame(&mut s);
        assert_eq!(
            world_enemy_ids(&mut rxs[0]).len(),
            1,
            "keyframe tiap 1 detik"
        );
    }

    #[test]
    fn enemy_reentering_view_is_sent_immediately() {
        let (mut s, mut rxs) = sim_with(1);
        s.enemies.retain(|e| e.kind == Kind::Sol);
        s.enemies.truncate(1);
        let e = &mut s.enemies[0];
        (e.x, e.z, e.home) = (40.0, 100.0, (40.0, 100.0));
        s.heroes.get_mut(&1).unwrap().z = 100.0;
        frame(&mut s);
        world_enemy_ids(&mut rxs[0]);
        s.heroes.get_mut(&1).unwrap().x = -80.0; // keluar radius
        frame(&mut s);
        assert!(world_enemy_ids(&mut rxs[0]).is_empty());
        s.heroes.get_mut(&1).unwrap().x = 0.0; // masuk lagi
        frame(&mut s);
        assert_eq!(world_enemy_ids(&mut rxs[0]).len(), 1);
    }

    #[test]
    fn minimap_lists_every_living_enemy_twice_a_second() {
        let (mut s, mut rxs) = sim_with(1);
        let alive = s.alive_enemies();
        let mut minis = Vec::new();
        for _ in 0..MINIMAP_TICKS * 2 {
            frame(&mut s);
            minis.extend(
                kinds(&mut rxs[0])
                    .into_iter()
                    .filter(|m| m[0] == s2c::MINIMAP),
            );
        }
        assert_eq!(minis.len(), 2);
        let n = u16::from_be_bytes([minis[1][1], minis[1][2]]) as usize;
        assert_eq!(n, s.alive_enemies());
        assert!(n <= alive);
        assert_eq!(minis[1].len(), 3 + n * 5);
    }

    #[test]
    fn detached_player_stays_and_can_reattach() {
        let (mut s, _rxs) = sim_with(2);
        s.heroes.get_mut(&1).unwrap().hp = 640.0;
        s.detach(1);
        s.control(1, 5, 127, 0, true, press::ATTACK);
        assert_eq!(s.heroes[&1].in_mx, 0.0, "input diabaikan saat terputus");
        frame(&mut s);
        assert!(s.heroes[&1].away);
        let (tx, mut rx) = mpsc::channel(256);
        assert!(s.reattach(1, tx, 99, Some(protocol::game_start(3))));
        let first: Vec<u8> = kinds(&mut rx).iter().map(|m| m[0]).collect();
        assert_eq!(
            &first[..3],
            &[s2c::WELCOME, s2c::PLAYER_INFO, s2c::PLAYER_INFO]
        );
        assert_eq!(first[3], s2c::BOXES, "posisi kotak dikirim ulang");
        assert_eq!(first[4], s2c::GAME_START);
        assert_eq!(s.heroes[&1].hp, 640.0, "HP tetap");
        assert!(!s.heroes[&1].away);
        frame(&mut s);
        assert!(kinds(&mut rx).iter().any(|m| m[0] == s2c::WORLD));
    }

    #[test]
    fn world_starts_like_single_player() {
        let (s, _) = sim_with(1);
        let count = |k| s.enemies.iter().filter(|e| e.kind == k).count();
        let t = Tuning::default().taman;
        assert_eq!(count(Kind::Sol), 3 * t.sol_per_base as usize + t.sol_center as usize + (t.stalk_spots * t.stalk_per_spot) as usize);
        assert_eq!(s.enemies.iter().filter(|e| e.stalk).count(), 45, "9 titik × 5 pemburu");
        assert_eq!(count(Kind::Cap), 3);
        assert_eq!(count(Kind::Boss), 0);
    }

    #[test]
    fn damage_from_two_players_adds_up_on_one_ant() {
        let (mut s, _) = sim_with(2);
        let (mut a, mut b) = (take(&mut s, 1), take(&mut s, 2));
        s.enemies[0].hp = 100.0;
        assert!(s.hurt(0, &mut a, 13.0, 1.0, 0.0, 0.0, 0.0, true));
        assert!(s.hurt(0, &mut b, 8.0, 1.0, 0.0, 0.0, 0.0, true));
        assert_eq!(s.enemies[0].hp, 79.0);
        assert_eq!((a.damage, b.damage), (13.0, 8.0));
    }

    #[test]
    fn last_hit_kills_and_counts_for_room() {
        let (mut s, _) = sim_with(2);
        let (mut a, mut b) = (take(&mut s, 1), take(&mut s, 2));
        s.enemies[0].hp = 30.0;
        s.hurt(0, &mut a, 20.0, 1.0, 0.0, 0.0, 0.0, true);
        s.hurt(0, &mut b, 20.0, 1.0, 0.0, 0.0, 0.0, true);
        assert!(s.enemies[0].dead);
        assert_eq!((s.ko, a.kills, b.kills), (1, 0, 1));
        assert!(
            !s.hurt(0, &mut a, 5.0, 1.0, 0.0, 0.0, 0.0, true),
            "sudah mati"
        );
    }

    #[test]
    fn killing_all_captains_takes_castles_and_spawns_queen_for_everyone() {
        let (mut s, mut rxs) = sim_with(2);
        let mut a = take(&mut s, 1);
        for base in 0..3 {
            let i = cap_index(&s, base);
            s.hurt(i, &mut a, 10_000.0, 1.0, 0.0, 0.0, 0.0, true);
        }
        assert_eq!(s.taken, vec![true, true, true]);
        assert!(s.boss_id.is_some());
        s.heroes.insert(1, a);
        let msgs = s.step();
        s.broadcast(&msgs);
        s.send_snapshots();
        for rx in rxs.iter_mut() {
            let got = kinds(rx);
            let events: Vec<(u8, u16)> = got
                .iter()
                .filter(|m| m[0] == s2c::EVENT)
                .map(|m| (m[1], u16::from_be_bytes([m[2], m[3]])))
                .collect();
            assert_eq!(
                events.iter().filter(|e| e.0 == event::CASTLE_TAKEN).count(),
                3
            );
            assert!(events.iter().any(|e| e.0 == event::BOSS_SPAWNED));
            let world = got.iter().rev().find(|m| m[0] == s2c::WORLD).unwrap();
            assert_eq!(world[7] & 0b1111, 0b1111, "3 kastil + ratu");
        }
    }

    #[test]
    fn killing_the_queen_wins() {
        let (mut s, mut rxs) = sim_with(1);
        let mut a = take(&mut s, 1);
        for base in 0..3 {
            let i = cap_index(&s, base);
            s.hurt(i, &mut a, 1e7, 1.0, 0.0, 0.0, 0.0, true);
        }
        let q = s.enemies.iter().position(|e| e.kind == Kind::Boss).unwrap();
        s.hurt(q, &mut a, 1e7, 1.0, 0.0, 0.0, 0.0, true);
        a.x = 0.0;
        a.z = 100.0; // jauh dari semut
        s.heroes.insert(1, a);
        for _ in 0..40 {
            let m = s.step();
            s.broadcast(&m);
            s.send_snapshots();
        }
        assert!(s.is_over());
        let got = kinds(&mut rxs[0]);
        assert!(got.iter().any(|m| m[0] == s2c::EVENT && m[1] == event::WIN));
    }

    #[test]
    fn all_players_down_loses() {
        let (mut s, mut rxs) = sim_with(2);
        s.hurt_hero(1, 5000.0, Kind::Boss);
        assert!(!s.ended);
        s.hurt_hero(2, 5000.0, Kind::Boss);
        for _ in 0..50 {
            let m = s.step();
            s.broadcast(&m);
            s.send_snapshots();
        }
        assert!(s.is_over());
        let got = kinds(&mut rxs[1]);
        assert!(got
            .iter()
            .any(|m| m[0] == s2c::EVENT && m[1] == event::LOSE));
        assert!(got
            .iter()
            .any(|m| m[0] == s2c::EVENT && m[1] == event::PLAYER_DOWN));
    }

    #[test]
    fn server_moves_player_from_input_not_from_client_position() {
        let (mut s, _) = sim_with(1);
        let (x0, z0) = (s.heroes[&1].x, s.heroes[&1].z);
        for seq in 1..=10 {
            s.control(1, seq, 0, -127, false, 0); // ke utara, input tiap tick
            s.step();
        }
        let h = &s.heroes[&1];
        assert!(
            (h.z - (z0 - 9.0 * 0.5)).abs() < 0.6,
            "9 m/s × 0.5 s, z={}",
            h.z
        );
        assert!((h.x - x0).abs() < 0.6);
        assert_eq!(h.last_seq, 10);
    }

    #[test]
    fn mud_slows_player_by_stage_tuning_but_not_dash_or_dry_ground() {
        let mut s = Sim::new_stage(20, 5, Stage::Sawah);
        let (tx, _rx) = mpsc::channel(1024);
        s.join(1, "p", tx, 0);
        s.enemies.clear();
        s.boxes.clear();
        let walk = |s: &mut Sim, x: f32, z: f32, press_: u8| {
            let h = s.heroes.get_mut(&1).unwrap();
            (h.x, h.z, h.dash_cd) = (x, z, 0.0);
            for k in 0..5 {
                let seq = s.heroes[&1].last_seq.wrapping_add(1);
                s.control(1, seq, 0, -127, false, if k == 0 { press_ } else { 0 });
                s.step();
            }
            z - s.heroes[&1].z
        };
        let m = *s.map.mud.iter().find(|m| m.hd > 4.0 && m.hw > 4.0 && (0..=12).all(|k| !s.map.col_hit(m.x, m.z + 2.0 - k as f32 * 0.5, 1.0) && s.map.in_mud(m.x, m.z + 2.0 - k as f32 * 0.5))).expect("ada petak lumpur lapang");
        let (sx, sz) = (s.map.spawn.x, s.map.spawn.z);
        let dry = walk(&mut s, sx, sz, 0);
        let wet = walk(&mut s, m.x, m.z + 1.0, 0);
        assert!((dry - 9.0 * 0.25).abs() < 0.15, "kering {dry:.2} m");
        assert!((wet / dry - 0.85).abs() < 0.02, "lumpur −15%: {wet:.2} vs {dry:.2}");
        let dash_dry = walk(&mut s, sx, sz, press::DASH);
        let dash_wet = walk(&mut s, m.x, m.z + 2.0, press::DASH);
        assert!((dash_dry - dash_wet).abs() < 0.05, "dash tidak melambat: {dash_wet:.2} vs {dash_dry:.2}");
    }

    #[test]
    fn movement_stops_when_input_goes_stale() {
        let (mut s, _) = sim_with(1);
        s.control(1, 1, 0, -127, true, 0);
        for _ in 0..4 {
            s.step(); // 0,2 s: masih jalan
        }
        let z_mid = s.heroes[&1].z;
        assert!(z_mid < 64.0 - 1.0);
        for _ in 0..20 {
            s.step(); // 1 s tanpa input baru
        }
        let moved_after = z_mid - s.heroes[&1].z;
        assert!(
            moved_after < 9.0 * 0.15,
            "berhenti setelah input basi, gerak lanjutan {moved_after}"
        );
        assert!(!s.heroes[&1].in_attack);
    }

    #[test]
    fn dash_has_cooldown() {
        let (mut s, _) = sim_with(1);
        s.control(1, 1, 0, 0, false, press::DASH);
        s.step();
        assert!(s.heroes[&1].dash_t > 0.0);
        for _ in 0..10 {
            s.step();
        }
        s.control(1, 2, 0, 0, false, press::DASH);
        s.step();
        assert!(s.heroes[&1].dash_t <= 0.0, "masih cooldown 5 detik");
    }

    #[test]
    fn spear_combo_hits_ant_in_front() {
        let (mut s, _) = sim_with(1);
        s.enemies.retain(|e| e.kind == Kind::Sol);
        s.enemies.truncate(1);
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z, h.fx, h.fz) = (0.0, 100.0, 0.0, -1.0);
        let e = &mut s.enemies[0];
        (e.x, e.z, e.hp) = (0.0, 97.5, 1000.0);
        s.control(1, 1, 0, 0, false, press::ATTACK);
        for _ in 0..6 {
            s.step();
        }
        assert_eq!(
            s.heroes[&1].strikes, 1,
            "satu tebasan untuk efek di layar lain"
        );
        let dealt = 1000.0 - s.enemies[0].hp;
        assert!(
            (dealt - 660.0).abs() < 0.05,
            "tombak kayu tusukan pertama = 600 × 1,1, dapat {dealt}"
        );
    }

    #[test]
    fn weapon_tier_scales_damage() {
        assert!((combo_move(0, 1, 0).dmg - 660.0).abs() < 1e-2);
        assert!((combo_move(0, 5, 0).dmg - 1140.0).abs() < 1e-2);
        assert!((combo_move(0, 0, 0).dmg - 600.0).abs() < 1e-2, "plastik ×1");
        assert!(
            (combo_move(0, 0, 0).d - 0.22).abs() < 1e-6,
            "plastik lebih lambat"
        );
        let (mut s, _) = sim_with(1);
        s.set_weapon(1, 4, 5);
        assert_eq!((s.heroes[&1].ci, s.heroes[&1].ti), (4, 5));
        s.set_weapon(1, 9, 0);
        assert_eq!(s.heroes[&1].ci, 4, "senjata tidak valid diabaikan");
    }

    #[test]
    fn ranged_shots_are_counted_for_other_screens() {
        let (mut s, _) = sim_with(1);
        s.set_weapon(1, BOW, 1);
        for seq in 0..20u16 {
            s.control(1, seq, 0, 0, true, if seq == 0 { press::ATTACK } else { 0 });
            s.step(); // 1 detik, cooldown panah kayu 0.6 s
        }
        assert_eq!(s.heroes[&1].shots, 2);
        s.set_weapon(1, GUN, 1);
        let before = s.heroes[&1].shots;
        for seq in 20..40u16 {
            s.control(1, seq, 0, 0, true, 0);
            s.step(); // gatling kayu: 1 rentetan tiap 0,3 dtk
        }
        let fired = s.heroes[&1].shots.wrapping_sub(before);
        assert!((3..=4).contains(&fired), "{fired}");
    }

    #[test]
    fn prize_box_opens_after_five_hits_for_everyone() {
        let (mut s, mut rxs) = sim_with(2);
        let mut a = take(&mut s, 1);
        for _ in 0..4 {
            s.hit_box(0, &mut a);
        }
        assert!(!s.prizes[0].open);
        s.hit_box(0, &mut a);
        assert!(s.prizes[0].open);
        s.heroes.insert(1, a);
        let m = s.step();
        s.broadcast(&m);
        s.send_snapshots();
        for rx in rxs.iter_mut() {
            let got = kinds(rx);
            let open = got
                .iter()
                .find(|m| m[0] == s2c::BOX_OPEN)
                .expect("BOX_OPEN");
            assert_eq!((open[1], u16::from_be_bytes([open[3], open[4]])), (0, 1));
        }
    }

    #[test]
    fn ants_chase_the_nearest_player() {
        let (mut s, _) = sim_with(2);
        s.enemies.retain(|e| e.kind == Kind::Sol);
        s.enemies.truncate(1);
        s.heroes.get_mut(&1).unwrap().x = -60.0;
        s.heroes.get_mut(&1).unwrap().z = 100.0;
        s.heroes.get_mut(&2).unwrap().x = 10.0;
        s.heroes.get_mut(&2).unwrap().z = 100.0;
        let e = &mut s.enemies[0];
        (e.x, e.z, e.home) = (0.0, 100.0, (0.0, 100.0));
        for _ in 0..10 {
            s.step();
        }
        assert!(
            s.enemies[0].x > 1.0,
            "mendekati pemain 2 (lebih dekat): x={}",
            s.enemies[0].x
        );
    }

    #[test]
    fn captain_chases_beyond_old_radius_then_gives_up_and_returns() {
        let (mut s, _) = sim_with(1);
        let ci = cap_index(&s, 1);
        let (hx, hz) = s.enemies[ci].home;
        s.enemies
            .retain(|e| e.kind == Kind::Cap && e.base == Some(1));
        s.enemies[0].x = hx;
        s.enemies[0].z = hz;
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z) = (hx - 10.0, hz);
        s.step();
        assert!(s.enemies[0].chase);
        // pemain lari menjauh perlahan: kapten tetap mengejar lewat radius 20
        for _ in 0..200 {
            let h = s.heroes.get_mut(&1).unwrap();
            h.x -= 0.2; // menjauh dari kastil, sedikit lebih cepat dari kapten
            s.step();
        }
        let e = &s.enemies[0];
        assert!((e.x - hx).hypot(e.z - hz) > 20.0, "lewat radius lama");
        // pemain kabur jauh → kapten menyerah dan pulang
        let h = s.heroes.get_mut(&1).unwrap();
        h.x = -100.0;
        h.z = 100.0;
        s.step();
        assert!(s.enemies[0].ret && !s.enemies[0].chase);
    }

    /// Damage satu denyut jurus ke semut di samping pemain, untuk senjata `ci` tier `ti`.
    fn musou_pulse(ci: u8, ti: u8) -> f32 {
        let (mut s, _) = sim_with(1);
        s.enemies.clear();
        let id = s.spawn(Kind::Cap, 100.0, 103.0, (100.0, 103.0));
        let e = s.enemy_mut(id);
        (e.hp, e.stun) = (1e4, 1.0);
        s.set_weapon(1, ci, ti);
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z, h.musou) = (100.0, 100.0, 100.0);
        s.control(1, 1, 0, 0, false, press::MUSOU);
        s.step();
        1e4 - s.enemies[0].hp
    }

    #[test]
    fn musou_damage_scales_with_tier_same_for_every_weapon() {
        let md = tun().musou_dmg;
        assert!((musou_pulse(0, 1) - md * 1.1).abs() < 0.01, "Kayu = musou_dmg × 1,1");
        assert!((musou_pulse(0, 5) - md * 1.9).abs() < 0.01, "Kristal = musou_dmg × 1,9");
        assert!((musou_pulse(0, 0) - md).abs() < 0.01, "Plastik = musou_dmg");
        for ci in 1..6 {
            assert!(
                (musou_pulse(ci, 3) - musou_pulse(0, 3)).abs() < 0.01,
                "senjata {ci} sama dengan tombak di tier Perak"
            );
        }
    }

    #[test]
    fn level_curve_and_bonuses() {
        assert_eq!(level_for(0), 1);
        assert_eq!(exp_to_next(1), 500);
        assert_eq!(exp_to_next(10), 10_000);
        assert_eq!(level_for(499), 1);
        assert_eq!(level_for(500), 2);
        assert_eq!(level_for(1331), 3);
        assert_eq!(level_for(1330), 2);
        assert_eq!(level_for(16_416), 10);
        assert_eq!(level_for(u64::MAX / 2), level_max());
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 2053);
        let h = &s.heroes[&1];
        assert_eq!(h.level, 3);
        assert!((h.dmg_mul() - 1.01).abs() < 1e-5);
        assert!((h.spd_mul() - 1.003).abs() < 1e-5);
        assert!((h.hp - 1040.0).abs() < 1e-3, "max HP +40, mulai penuh");
        assert!((s.heroes[&1].mus_mul() - 1.04).abs() < 1e-5);
        assert!((s.heroes[&1].dash_mul() - 1.04).abs() < 1e-5);
        assert!((s.heroes[&1].dash_stun_mul() - 1.2).abs() < 1e-5);
        s.hurt_hero(1, 100.0, Kind::Sol);
        assert!((s.heroes[&1].hp - 945.0).abs() < 1e-3, "level tidak mengurangi damage, hanya def dasar 5%");
    }

    #[test]
    fn kills_and_ending_give_exp_once() {
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.heroes.get_mut(&1).unwrap().exp_gain = 12;
        assert_eq!(s.take_exp(None), vec![Reward::Exp((7, 12, 0))]);
        assert!(s.take_exp(None).is_empty(), "tidak dobel");
        s.force_end_for_test();
        assert!(s.take_exp(None).is_empty(), "kalah = 0 EXP");
    }

    #[test]
    fn musou_fills_from_damage_not_time() {
        let (mut s, _) = sim_with(1);
        s.heroes.get_mut(&1).unwrap().musou = 0.0;
        for _ in 0..200 {
            s.step();
        }
        assert_eq!(s.heroes[&1].musou, 0.0, "tidak terisi seiring waktu");
        s.hurt_hero(1, 30.0, Kind::Cap);
        assert!((s.heroes[&1].musou - 3.0).abs() < 1e-4, "kapten 10% dari 30");
        s.heroes.get_mut(&1).unwrap().musou = 0.0;
        s.hurt_hero(1, 20.0, Kind::Sol);
        assert!((s.heroes[&1].musou - 1.0).abs() < 1e-4, "semut 5% dari 20");
    }

    #[test]
    fn orb_effects_apply_to_selected_weapon() {
        use crate::inventory::*;
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.set_loadout(
            1,
            vec![
                WeaponLoad { id: 10, ci: 1, ti: 0, orbs: vec![(VIOLET_MELEE, 7), (SOLARIS, 0), (VIOLET_MELEE, 0), (SOLARIS, 3), (VIOLET_MELEE, 2)], def: 5.0 },
                WeaponLoad { id: 11, ci: 4, ti: 1, orbs: vec![(INDIGO, 7)], def: 4.0 },
            ],
            [2, 3],
        );
        let h = &s.heroes[&1];
        assert_eq!((h.ci, h.ti), (1, 0), "senjata pertama dipakai");
        assert!((h.orb.delay - 5.7).abs() < 1e-4, "3 Violet = 5,7%");
        assert!((h.orb.spd - 2.2).abs() < 1e-4, "2 Solaris = 2,2%");
        let d = hero_move(h, 0).d;
        assert!((d - 0.18 * 1.1 * (1.0 - 0.057)).abs() < 1e-5, "jeda pedang plastik dipotong 5,7%: {d}");
        s.set_weapon(1, 3, 5);
        assert_eq!(s.heroes[&1].ci, 1, "senjata di luar tas ditolak");
        s.select_weapon(1, 99);
        assert_eq!(s.heroes[&1].ci, 1);
        s.select_weapon(1, 11);
        let h = &s.heroes[&1];
        assert_eq!((h.ci, h.ti), (4, 1));
        assert_eq!(h.orb.slow, 2.68, "1 Indigo, level orb tidak berpengaruh");
    }

    #[test]
    fn orb_visual_follows_selected_weapon() {
        use crate::inventory::*;
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.set_loadout(
            1,
            vec![
                WeaponLoad { id: 10, ci: 1, ti: 0, orbs: vec![(VIOLET_MELEE, 3), (SOLARIS, 7), (SOLARIS, 0)], def: 5.0 },
                WeaponLoad { id: 11, ci: 4, ti: 1, orbs: vec![(INDIGO, 0)], def: 4.0 },
                WeaponLoad { id: 12, ci: 0, ti: 0, orbs: vec![], def: 4.0 },
            ],
            [3, 3],
        );
        assert_eq!(s.heroes[&1].orb_vis, [SOLARIS << 4 | 2, VIOLET_MELEE << 4 | 1], "jenis terbanyak dulu, level = jumlah");
        s.select_weapon(1, 11);
        assert_eq!(s.heroes[&1].orb_vis, [INDIGO << 4 | 1, 0xFF], "kosong = 0xFF");
        s.select_weapon(1, 12);
        assert_eq!(s.heroes[&1].orb_vis, [0xFF; 2]);
        let snap = s.world_prefix();
        assert_eq!(snap[snap.len() - 1], 0, "belum ada tower");
        assert_eq!(&snap[snap.len() - 3..snap.len() - 1], &[0xFF, 0xFF], "2 byte orb di akhir entri pemain");
    }

    #[test]
    fn box_prizes_follow_weights_and_orb_types_are_even() {
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        let qi = (0..s.boxes.len()).find(|&b| s.boxes[b].kind != BoxKind::Heal).unwrap();
        let mut res = [0u32; 5];
        let mut types = [0u32; 7];
        for _ in 0..14_000 {
            s.prizes[qi].open = false;
            s.prizes[qi].hp = 1;
            s.pending.clear();
            let mut h = s.heroes.remove(&1).unwrap();
            h.inv_n = [0, 0];
            s.hit_box(qi, &mut h);
            s.heroes.insert(1, h);
            let m = s.pending.last().unwrap();
            res[m[2] as usize] += 1;
            if m[2] == prize::ORB {
                s.pending.pop();
                let d = s.pending.last().unwrap();
                types[d[4] as usize] += 1;
            }
        }
        // bobot 15/15/25/45 (total 100)
        let pct = |n: u32| n as f32 / 140.0;
        assert!((pct(res[prize::DEFENSE_UP as usize]) - 15.0).abs() < 1.5, "{res:?}");
        assert!((pct(res[prize::ATTACK_UP as usize]) - 15.0).abs() < 1.5, "{res:?}");
        assert!((pct(res[prize::HEAL10 as usize]) - 25.0).abs() < 1.5, "{res:?}");
        assert!((pct(res[prize::ORB as usize]) - 45.0).abs() < 1.5, "{res:?}");
        assert!(!s.take_drops().is_empty(), "orb langsung bisa disimpan di tengah ronde");
        assert!(s.take_drops().is_empty(), "tidak dobel");
        let orbs: u32 = types.iter().sum();
        for t in types {
            assert!((t as f32 / orbs as f32 - 1.0 / 7.0).abs() < 0.02, "jenis orb tidak rata: {types:?}");
        }
        s.drops.clear();
    }

    /// Ratu harus datang ke pemain yang jauh (mis. di kastil barat), tidak tersangkut di sarang.
    #[test]
    fn boss_reaches_far_player() {
        for (px, pz) in [(-48.0, 22.0), (48.0, 8.0), (0.0, -30.0), (-90.0, 60.0)] {
            let (mut s, _) = sim_with(1);
            s.enemies.clear();
            s.spawn_boss();
            // ratu + 5 antek pemburu
            let mut n = 0;
            s.enemies.retain(|e| e.kind == Kind::Boss || (e.hunt && { n += 1; n <= 5 }));
            s.boss_spawn_t = 1e9;
            let start = {
                let b = s.enemies.iter().find(|e| e.kind == Kind::Boss).unwrap();
                (b.x - px).hypot(b.z - pz)
            };
            for _ in 0..(45 * 20) {
                let h = s.heroes.get_mut(&1).unwrap();
                (h.x, h.z, h.hp, h.dead) = (px, pz, 1e9, false);
                s.step();
            }
            for b in s.enemies.iter().filter(|e| !e.dead) {
                let d = (b.x - px).hypot(b.z - pz);
                assert!(d < 12.0, "{:?} masih {d:.0} m dari pemain di ({px},{pz}) (awal ratu {start:.0} m), posisi ({:.0},{:.0})", b.kind, b.x, b.z);
            }
            assert!(s.enemies.len() >= 4, "ratu + antek ikut dites");
        }
    }

    /// Pemain pindah jauh: ratu & pemburu harus mengikuti posisi baru, bukan posisi lama.
    #[test]
    fn base_guards_stand_apart_around_their_captain() {
        for st in Stage::ALL {
            let s = Sim::new_stage(20, 11, st);
            // radius spiral penjaga tumbuh dengan √jumlah (lihat populate), jadi batas "dekat markas" ikut jumlahnya
            let near = 14f32.max(2.5 + 1.35 * (tun().stage(st).sol_per_base as f32).sqrt() + 7.0);
            for b in &s.map.bases {
                let g: Vec<(f32, f32)> = s.enemies.iter().filter(|e| e.kind == Kind::Sol && !e.stalk && (e.home.0 - b.x).hypot(e.home.1 - b.z) < near).map(|e| (e.x, e.z)).collect();
                assert_eq!(g.len(), tun().stage(st).sol_per_base as usize, "{st:?}: penjaga dekat markas");
                let mut nns: Vec<f32> = Vec::new();
                for (i, &(x, z)) in g.iter().enumerate() {
                    let nn = g.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, &(ox, oz))| (ox - x).hypot(oz - z)).fold(f32::MAX, f32::min);
                    assert!(nn > 1.5 && nn < 8.0, "{st:?}: jarak ke tetangga terdekat {nn:.2} m");
                    assert!(!s.map.col_hit(x, z, 0.6), "{st:?}: tidak di dalam rintangan");
                    nns.push(nn);
                }
                nns.sort_by(f32::total_cmp);
                let med = nns[nns.len() / 2];
                assert!((1.6..=3.2).contains(&med), "{st:?}: median jarak antar prajurit {med:.2} m");
            }
        }
    }

    #[test]
    fn stalkers_spread_out_then_chase_forever_without_respawn() {
        for st in Stage::ALL {
            let mut s = Sim::new_stage(20, 7, st);
            let (tx, _rx) = mpsc::channel(1024);
            s.join(1, "p", tx, 0);
            let sp: Vec<(f32, f32)> = s.enemies.iter().filter(|e| e.stalk).map(|e| e.home).collect();
            assert_eq!(sp.len(), 45, "{st:?}");
            let mut homes = sp.clone();
            homes.dedup();
            assert_eq!(homes.len(), 9, "{st:?}: 9 titik");
            let m = s.map;
            for &(x, z) in &homes {
                assert!((x - m.spawn.x).hypot(z - m.spawn.z) > 30.0, "jauh dari titik mulai");
                assert!(homes.iter().filter(|&&o| o != (x, z)).all(|&(ox, oz)| (ox - x).hypot(oz - z) > 22.0), "titik saling berjauhan");
            }
        }
        // satu kelompok: diam sampai pemain mendekat, lalu mengejar terus walau pemain kabur jauh
        let (mut s, _) = sim_with(1);
        s.enemies.retain(|e| e.stalk);
        let home = s.enemies[0].home;
        s.enemies.retain(|e| e.home == home);
        assert_eq!(s.enemies.len(), 5);
        let put = |s: &mut Sim, x: f32, z: f32, steps: usize| {
            for _ in 0..steps {
                let h = s.heroes.get_mut(&1).unwrap();
                (h.x, h.z, h.hp, h.dead) = (x, z, 1e9, false);
                s.step();
            }
        };
        put(&mut s, home.0 + 200.0, home.1, 20);
        assert!(s.enemies.iter().all(|e| !e.hunt), "belum bertemu: diam");
        let near = s.map.box_spots.iter().map(|p| (p.x, p.z)).min_by(|a, b| ((a.0 - home.0).hypot(a.1 - home.1) - 12.0).abs().total_cmp(&((b.0 - home.0).hypot(b.1 - home.1) - 12.0).abs())).unwrap();
        put(&mut s, near.0, near.1, 10);
        assert!(s.enemies.iter().all(|e| e.hunt), "bertemu: semua memburu");
        let far = s.map.box_spots.iter().map(|p| (p.x, p.z)).max_by(|a, b| (a.0 - home.0).hypot(a.1 - home.1).total_cmp(&(b.0 - home.0).hypot(b.1 - home.1))).unwrap();
        let d0 = s.enemies.iter().map(|e| (e.x - far.0).hypot(e.z - far.1)).fold(0.0, f32::max);
        put(&mut s, far.0, far.1, 20 * 20);
        for e in &s.enemies {
            assert!(e.hunt, "tidak pernah pulang");
            assert!((e.x - far.0).hypot(e.z - far.1) < d0 - 40.0, "terus mendekati pemain: ({:.0},{:.0})", e.x, e.z);
        }
        // mati: tidak muncul lagi
        for e in s.enemies.iter_mut() {
            e.hp = 0.0;
            e.dead = true;
            e.dead_t = 0.01;
        }
        put(&mut s, far.0, far.1, 20 * 30);
        assert!(!s.enemies.iter().any(|e| e.stalk), "tidak ada respawn pemburu");
    }

    #[test]
    fn hunters_follow_player_who_moves() {
        let (mut s, _) = sim_with(1);
        s.enemies.clear();
        s.spawn_boss();
        let mut n = 0;
        s.enemies.retain(|e| e.kind == Kind::Boss || (e.hunt && { n += 1; n <= 5 }));
        s.boss_spawn_t = 1e9;
        let put = |s: &mut Sim, x: f32, z: f32, secs: usize| {
            for _ in 0..secs * 20 {
                let h = s.heroes.get_mut(&1).unwrap();
                (h.x, h.z, h.hp, h.dead) = (x, z, 1e9, false);
                s.step();
            }
        };
        put(&mut s, 48.0, 8.0, 3); // peta jalur dibuat untuk posisi timur
        put(&mut s, -48.0, 22.0, 50); // pindah ke barat
        for b in s.enemies.iter().filter(|e| !e.dead) {
            let d = (b.x + 48.0).hypot(b.z - 22.0);
            assert!(d < 12.0, "{:?} masih {d:.0} m dari posisi baru, di ({:.0},{:.0})", b.kind, b.x, b.z);
        }
    }

    #[test]
    fn flow_field_recompute_is_fresh() {
        let m = crate::map::map();
        let mut d = Vec::new();
        let a = MapData::nav_index(0.0, 64.0).unwrap(); // titik awal pemain (pasti bebas)
        let b = MapData::nav_index(0.5, 50.0).unwrap();
        assert!(!m.is_blocked(a) && !m.is_blocked(b));
        m.flow_field(a, &mut d);
        m.flow_field(b, &mut d);
        assert_eq!(d[b], 0);
        assert!(d[a] >= 10, "jarak dari titik baru harus dihitung ulang: {}", d[a]);
    }

    #[test]
    fn win_drops_orbs_by_map_and_full_bag_loses_items() {
        for (stage, n) in [(Stage::Taman, 1), (Stage::Rawa, 2), (Stage::Pasar, 2), (Stage::Kopi, 3), (Stage::Kawah, 3)] {
            let (mut s, _) = sim_with(2);
            s.stage = stage;
            s.set_account(1, 7, 0);
            s.set_account(2, 8, 0);
            s.boss_dead = true;
            s.force_end_for_test();
            let r = s.take_exp(None);
            for acc in [7, 8] {
                let got = r.iter().filter(|x| matches!(x, Reward::Item(a, 1, _, 0) if *a == acc)).count();
                assert_eq!(got, n, "{stage:?}: tiap pemain dapat {n} orb +0");
            }
            assert!(!r.iter().any(|x| matches!(x, Reward::Item(_, 0, _, _))), "tidak ada senjata lagi");
        }
        // tas orb penuh: tidak disimpan
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.heroes.get_mut(&1).unwrap().inv_n = [0, tun().inv_max_orb];
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(!s.take_exp(None).iter().any(|x| matches!(x, Reward::Item(..))));
    }

    #[test]
    fn stage_perumahan_resists_and_indigo_extends_slow() {
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Perumahan;
        s.enemies.clear();
        s.spawn(Kind::Sol, 0.0, 0.0, (0.0, 0.0));
        assert!((s.enemies[0].hp - tun().perumahan.sol.hp).abs() < 1e-3, "HP kecoa dari stage Perumahan");
        s.enemies[0].hp = 1000.0;
        let mut by = s.heroes.remove(&1).unwrap();
        s.hurt(0, &mut by, 100.0, 1.0, 0.0, 10.0, 0.0, false);
        let sg = tun().perumahan.clone();
        assert!((1000.0 - s.enemies[0].hp - 100.0 * (1.0 - sg.dmg_res / 100.0)).abs() < 1e-3, "damage diterima dipotong dmg_res stage");
        let vx_kecoa = s.enemies[0].vx;
        // 10 Indigo: slow 0,3 + fx_indigo_t[9] dtk
        by.orb = inventory::fx(&tun(), 4, &[(inventory::INDIGO, 7); 10]);
        s.hurt(0, &mut by, 1.0, 1.0, 0.0, 0.0, 0.0, true);
        assert!((s.enemies[0].slow_t - (tun().ranged_slow_t + tun().fx_indigo_t[9])).abs() < 1e-5);
        s.heroes.insert(1, by);
        // knockback kecoa kecil vs semut kecil mengikuti kb_res_sol kedua stage
        let (mut t, _) = sim_with(1);
        t.enemies.clear();
        t.spawn(Kind::Sol, 0.0, 0.0, (0.0, 0.0));
        t.enemies[0].hp = 1000.0;
        let mut by = t.heroes.remove(&1).unwrap();
        t.hurt(0, &mut by, 100.0, 1.0, 0.0, 10.0, 0.0, false);
        let k = (1.0 - sg.kb_res_sol / 100.0) / (1.0 - tun().taman.kb_res_sol / 100.0);
        assert!((vx_kecoa / t.enemies[0].vx - k).abs() < 1e-4, "{vx_kecoa} vs {}", t.enemies[0].vx);
    }

    #[test]
    fn beating_the_queen_unlocks_the_next_stage() {
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Perumahan.id())));
        // ratu kecoa kalah: Kebun terbuka; ratu tawon kalah: Sawah; ratu belalang kalah: Gudang Kayu; ratu rayap kalah: Rawa; ratu nyamuk kalah: Gudang Beras; ratu kutu beras kalah: tidak ada map berikutnya
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Perumahan;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Kebun.id())));
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Kebun;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Sawah.id())), "ratu tawon kalah: Sawah terbuka");
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Sawah;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Gudang.id())), "ratu belalang kalah: Gudang Kayu terbuka");
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Gudang;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Rawa.id())), "ratu rayap kalah: Rawa terbuka");
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Rawa;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Beras.id())), "ratu nyamuk kalah: Gudang Beras terbuka");
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Beras;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(s.take_exp(None).contains(&Reward::Unlock(7, Stage::Kandang.id())), "ratu kutu beras kalah: Kandang Ayam terbuka");
        for (a, b) in [(Stage::Kandang, Stage::Malam), (Stage::Malam, Stage::Sampah), (Stage::Sampah, Stage::Bambu), (Stage::Bambu, Stage::Tebu), (Stage::Tebu, Stage::Pasar), (Stage::Pasar, Stage::Kopi), (Stage::Kopi, Stage::Pantai), (Stage::Pantai, Stage::Gua), (Stage::Gua, Stage::Kaktus), (Stage::Kaktus, Stage::Sawit), (Stage::Sawit, Stage::Kuil), (Stage::Kuil, Stage::Kawah)] {
            let (mut s, _) = sim_with(1);
            s.stage = a;
            s.set_account(1, 7, 0);
            s.boss_dead = true;
            s.force_end_for_test();
            assert!(s.take_exp(None).contains(&Reward::Unlock(7, b.id())), "{a:?} kalah: {b:?} terbuka");
        }
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Kawah;
        s.set_account(1, 7, 0);
        s.boss_dead = true;
        s.force_end_for_test();
        assert!(!s.take_exp(None).iter().any(|r| matches!(r, Reward::Unlock(..))));
        // kalah: tidak membuka apa pun
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.force_end_for_test();
        assert!(!s.take_exp(None).iter().any(|r| matches!(r, Reward::Unlock(..))));
    }

    #[test]
    fn decimal_rewards_round_up_per_kill() {
        let mut t = Tuning::default();
        t.perumahan.coin_sol = 10.2;
        t.perumahan.exp_sol = 1.05;
        crate::tuning::set(t);
        let (mut s, _) = sim_with(1);
        s.stage = Stage::Perumahan;
        s.set_account(1, 7, 0);
        s.enemies.clear();
        let mut by = s.heroes.remove(&1).unwrap();
        for _ in 0..3 {
            s.spawn(Kind::Sol, 0.0, 0.0, (0.0, 0.0));
            let i = s.enemies.len() - 1;
            s.enemies[i].hp = 1.0;
            s.hurt(i, &mut by, 100.0, 1.0, 0.0, 0.0, 0.0, false);
        }
        crate::tuning::set(Tuning::default());
        assert_eq!((by.coin_gain, by.exp_gain), (33, 6), "10,2 → 11 coin, 1,05 → 2 EXP per kill");
        s.heroes.insert(1, by);
    }

    #[test]
    fn bag_capacity_is_per_kind() {
        let t = Tuning::default();
        assert_eq!((t.inv_max_weapon, t.inv_max_orb), (50, 250));
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        let mut h = s.heroes.remove(&1).unwrap();
        h.inv_n = [t.inv_max_weapon, t.inv_max_orb - 1];
        s.give(&mut h, inventory::KIND_WEAPON, 0, 0);
        s.give(&mut h, inventory::KIND_ORB, 0, 0);
        s.give(&mut h, inventory::KIND_ORB, 1, 0);
        s.heroes.insert(1, h);
        let items: Vec<_> = s.drops.iter().filter(|r| matches!(r, Reward::Item(..))).collect();
        assert_eq!(items.len(), 1, "senjata penuh ditolak, 1 orb masuk, orb berikutnya penuh: {items:?}");
        assert!(matches!(items[0], Reward::Item(7, 1, 0, 0)));
        assert_eq!(s.heroes[&1].inv_n, [50, 250]);
    }

    #[test]
    fn boxes_are_random_each_round_and_spread_out() {
        let a = Sim::new(30, 1).boxes;
        let b = Sim::new(30, 2).boxes;
        assert_eq!(a.len(), 15);
        assert!(a.iter().zip(&b).any(|(p, q)| p.x != q.x || p.z != q.z), "ronde beda → posisi beda");
        let m = crate::map::map();
        for (p, o) in a.iter().zip(&m.boxes) {
            assert_eq!(p.kind, o.kind, "jenis & urutan sama dengan map");
            assert!(m.box_spots.iter().any(|s| s.x == p.x && s.z == p.z), "dari titik calon");
        }
        for i in 0..a.len() {
            for j in 0..i {
                assert!((a[i].x - a[j].x).hypot(a[i].z - a[j].z) >= 15.0, "jarak antar kotak ≥ 15 m");
            }
        }
        let s = Sim::new(30, 1);
        let msg = s.boxes_msg();
        assert_eq!((msg[0], msg[1] as usize, msg.len()), (s2c::BOXES, 15, 2 + 15 * 5));
    }

    #[test]
    fn musou_uses_orbs_and_boss_resists() {
        use crate::inventory::{WeaponLoad, AZURE, CRIMSON};
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        // dua orb tertempa → durasi +2 × musou_orb_t (level orb tidak berpengaruh)
        s.set_loadout(1, vec![WeaponLoad { id: 5, ci: 0, ti: 0, orbs: vec![(CRIMSON, 7), (AZURE, 7)], def: 5.0 }], [1, 2]);
        let h = &s.heroes[&1];
        assert!((h.mus_dur() - (tun().musou_t + 2.0 * tun().musou_orb_t)).abs() < 1e-4, "{}", h.mus_dur());
        assert!((h.mus_mul() - (1.0 + tun().fx_crimson[0] / 100.0)).abs() < 1e-4, "crimson ikut jurus");
        // ratu kebal jurus 15%
        let (mut s, _) = sim_with(1);
        s.enemies.clear();
        let id = s.spawn(Kind::Boss, 100.0, 103.0, (100.0, 103.0));
        let e = s.enemy_mut(id);
        (e.hp, e.stun) = (1e4, 1.0);
        s.set_weapon(1, 0, 0);
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z, h.musou) = (100.0, 100.0, 100.0);
        s.control(1, 1, 0, 0, false, press::MUSOU);
        s.step();
        assert!((1e4 - s.enemies[0].hp - tun().musou_dmg * 0.85).abs() < 0.01);
        // jeda 0,1 dtk: ±20 denyut dalam 2 dtk
        let hits = (2.0 / tun().musou_tick).round();
        assert_eq!(hits, 20.0);
    }

    #[test]
    fn stat_points_apply() {
        use crate::stats::Stats;
        let (mut s, _) = sim_with(1);
        let hp0 = s.heroes[&1].max_hp();
        // Aegis 75 × 0,2 + dasar 5 = defense karakter 20
        s.set_stats(1, Stats { hp: 3, dmg: 5, def: 4, spd: 10, aspd: 50, tal: [0, 0, 0, 75, 0, 0], tower: None });
        let h = &s.heroes[&1];
        assert_eq!(h.max_hp(), hp0 + 300.0, "HP +100/poin");
        assert_eq!(h.hp, h.max_hp(), "HP penuh ikut naik");
        assert!((h.delay(1.0) - 0.9).abs() < 1e-5, "50 poin × 0,2% = jeda −10%");
        // defense karakter 20, 4 poin (+1%/poin) → 20,8% potongan: kapten 30 → 23,76; semut 6 → 4,752
        let hp = s.heroes[&1].hp;
        s.hurt_hero(1, 30.0, Kind::Cap);
        assert!((hp - s.heroes[&1].hp - 23.76).abs() < 1e-3);
        let hp = s.heroes[&1].hp;
        s.hurt_hero(1, 6.0, Kind::Sol);
        assert!((hp - s.heroes[&1].hp - 4.752).abs() < 1e-3);
        // + Verdant +20% & buff pertahanan (−10% langsung): 20 × 1,24 = 24,8% → 30 × 0,9 × 0,752
        {
            let h = s.heroes.get_mut(&1).unwrap();
            h.orb = inventory::OrbFx { def: 20.0, ..Default::default() };
            h.def_t = 5.0;
        }
        let hp = s.heroes[&1].hp;
        s.hurt_hero(1, 30.0, Kind::Cap);
        assert!((hp - s.heroes[&1].hp - 30.0 * 0.9 * 0.752).abs() < 1e-3);
        // batas 75%: defense 200 → kapten 30 × 0,9 × 0,25
        s.heroes.get_mut(&1).unwrap().stats.tal[3] = 975;
        let hp = s.heroes[&1].hp;
        s.hurt_hero(1, 30.0, Kind::Cap);
        assert!((hp - s.heroes[&1].hp - 30.0 * 0.9 * 0.25).abs() < 1e-3);
        s.heroes.get_mut(&1).unwrap().def_t = 0.0;
        s.heroes.get_mut(&1).unwrap().orb = Default::default();
        // damage 5 poin = +2,5% (0,5%/poin)
        s.enemies.clear();
        s.spawn(Kind::Sol, 0.0, 0.0, (0.0, 0.0));
        s.enemies[0].hp = 1000.0;
        let mut by = s.heroes.remove(&1).unwrap();
        s.hurt(0, &mut by, 20.0, 1.0, 0.0, 0.0, 0.0, false);
        s.heroes.insert(1, by);
        assert!((1000.0 - s.enemies[0].hp - 20.5).abs() < 1e-4);
    }

    #[test]
    fn nuke_launcher_plants_arms_launches_and_hits_everything() {
        let (mut s, _) = sim_with(3);
        s.enemies.clear();
        s.stage = Stage::Perumahan; // ada resisten damage, tapi nuklir = true damage
        for id in 1..=3 {
            let h = s.heroes.get_mut(&id).unwrap();
            (h.x, h.z) = (100.0, 100.0);
        }
        // tanpa launcher di akun: tombol Plant tidak berbuat apa-apa
        s.control(1, 1, 0, 0, false, press::PLANT);
        s.step();
        assert!(s.heroes[&1].tower.is_none());
        s.heroes.get_mut(&1).unwrap().stats.tower = Some(1);
        s.heroes.get_mut(&2).unwrap().stats.tower = Some(0);
        s.control(1, 2, 0, 0, false, press::PLANT);
        s.step();
        let p = s.heroes[&1].tower.clone().expect("launcher terpasang");
        assert!((p.arm - (30.0 - s.dt)).abs() < 1e-3, "siap 30 dtk setelah dipasang");
        // kapten kalah → +1 misil untuk tiap pemain yang punya launcher (pemain 3 tidak punya)
        s.spawn(Kind::Cap, 60.0, 60.0, (0.0, 0.0));
        s.enemies[0].hp = 1.0;
        let mut by = s.heroes.remove(&3).unwrap();
        s.hurt(0, &mut by, 50.0, 1.0, 0.0, 0.0, 0.0, false);
        s.heroes.insert(3, by);
        assert_eq!([1, 2, 3].map(|i| s.heroes[&i].missiles), [1, 1, 0]);
        // belum siap: L tidak meluncurkan
        s.control(1, 3, 0, 0, false, press::PLANT);
        s.step();
        assert!(s.nukes.is_empty() && s.heroes[&1].missiles == 1);
        s.heroes.get_mut(&1).unwrap().tower.as_mut().unwrap().arm = 0.0;
        s.control(1, 4, 0, 0, false, press::PLANT);
        s.step();
        assert_eq!(s.nukes.len(), 1, "diluncurkan");
        assert_eq!(s.heroes[&1].missiles, 0);
        assert!((s.heroes[&1].tower.as_ref().unwrap().x - p.x).abs() < 1e-4, "launcher tidak pindah");
        // musuh di mana saja di map kena 4000 true damage (+1) saat nuklir jatuh
        s.spawn(Kind::Sol, -80.0, -80.0, (0.0, 0.0));
        s.spawn(Kind::Boss, 80.0, -80.0, (0.0, 0.0));
        let i_sol = s.enemies.len() - 2;
        s.enemies[i_sol].hp = 3000.0;
        s.enemies[i_sol + 1].hp = 10000.0;
        let exp0 = s.heroes[&1].exp_gain;
        s.step_towers(9.0);
        assert_eq!(s.enemies[i_sol + 1].hp, 10000.0, "belum jatuh sebelum 10 dtk");
        s.step_towers(1.01);
        assert!(s.enemies[i_sol].dead, "prajurit mati");
        let lv = s.heroes[&1].level as f32;
        assert!((s.enemies[i_sol + 1].hp - (6000.0 - lv * 50.0)).abs() < 1e-3, "ratu −(4000 + level×50) tanpa potongan resisten");
        assert!(s.heroes[&1].exp_gain > exp0, "hadiah ke pemilik misil");
        assert_eq!(s.nuke_slow.0, 25.0);
        assert!((s.nuke_slow.1 - (s.time + 15.0)).abs() < 1e-3);
        // jeda antar misil 30 dtk berlaku untuk semua pemain di map
        for id in [1, 2] {
            let h = s.heroes.get_mut(&id).unwrap();
            h.missiles = 2;
            h.tower = Some(crate::tower::Placed { x: h.x, z: h.z, lvl: 0, arm: 0.0 });
        }
        s.nuke_ready_at = s.time + 30.0;
        s.control(2, 10, 0, 0, false, press::PLANT);
        s.step();
        assert!(s.nukes.is_empty() && s.heroes[&2].missiles == 2, "pemain lain juga harus menunggu jeda");
        s.nuke_ready_at = s.time;
        s.control(2, 11, 0, 0, false, press::PLANT);
        s.step();
        assert_eq!(s.nukes.len(), 1, "jeda selesai: bisa meluncur");
        assert!((s.nuke_ready_at - (s.time - s.dt + 30.0)).abs() < 0.05, "jeda 30 dtk dimulai lagi");
        s.control(1, 12, 0, 0, false, press::PLANT);
        s.step();
        assert_eq!(s.nukes.len(), 1, "pemain 1 tertahan jeda dari misil pemain 2");
        // tap beruntun: banyak L dalam satu tick dari 2 pemain sekaligus → tetap hanya 1 misil
        s.nukes.clear();
        s.nuke_ready_at = s.time;
        for seq in 20..25 {
            s.control(1, seq, 0, 0, false, press::PLANT);
            s.control(2, seq, 0, 0, false, press::PLANT);
        }
        s.step();
        for seq in 25..30 {
            s.control(1, seq, 0, 0, false, press::PLANT);
            s.step();
        }
        assert_eq!(s.nukes.len(), 1, "hanya 1 misil walau tombol ditekan beruntun");
        assert_eq!(s.heroes[&1].missiles + s.heroes[&2].missiles, 2, "hanya 1 misil terpakai");
        // harus berdiri dalam radius luncur dari launcher sendiri
        s.nukes.clear();
        s.nuke_ready_at = s.time;
        let r = tun().tower.launch_radius;
        let h = s.heroes.get_mut(&1).unwrap();
        let tw = h.tower.as_mut().unwrap();
        (tw.x, tw.z) = (h.x + r + 1.0, h.z);
        s.control(1, 40, 0, 0, false, press::PLANT);
        s.step();
        assert!(s.nukes.is_empty(), "di luar radius: tidak meluncur");
        let h = s.heroes.get_mut(&1).unwrap();
        let tw = h.tower.as_mut().unwrap();
        (tw.x, tw.z) = (h.x + r - 0.5, h.z);
        s.control(1, 41, 0, 0, false, press::PLANT);
        s.step();
        assert_eq!(s.nukes.len(), 1, "di dalam radius: meluncur");
    }

    #[test]
    fn talents_apply() {
        use crate::stats::Stats;
        let t = Tuning::default();
        let (mut s, _) = sim_with(1);
        let hp0 = s.heroes[&1].max_hp();
        s.set_stats(1, Stats { tal: [0, 100, 10, 0, 10, 10], ..Default::default() });
        let h = &s.heroes[&1];
        assert_eq!(h.max_hp(), hp0 + 1000.0, "Fortify +100 HP/poin");
        assert!((h.delay(1.0) - 0.85).abs() < 1e-5, "Nimble 100 × 0,15% = jeda −15%");
        assert!((h.delay(0.25) - 0.25 * 0.85).abs() < 1e-5);
        assert!((h.reach() - 1.2).abs() < 1e-5, "Lethal 10 × 2%");
        // Fleet 10 × 0,2 → jalan 11 m/dtk, dibanding 9 tanpa talent
        let walk = |fleet: u32| {
            let (mut s, _) = sim_with(1);
            s.enemies.clear();
            s.set_stats(1, Stats { tal: [0, 0, 0, 0, fleet, 0], ..Default::default() });
            let h = s.heroes.get_mut(&1).unwrap();
            (h.x, h.z) = (100.0, 100.0);
            s.control(1, 1, 127, 0, false, 0);
            s.step();
            let h = &s.heroes[&1];
            (h.x - 100.0).hypot(h.z - 100.0)
        };
        let r = walk(10) / walk(0);
        assert!((r - (9.0 + 10.0 * t.tl_fleet_amt) / 9.0).abs() < 1e-3, "rasio {r}");
    }

    #[test]
    fn lethal_extends_melee_reach_not_musou() {
        let (mut s, _) = sim_with(1);
        s.enemies.clear();
        s.set_weapon(1, 0, 0);
        // tombak tebasan 1: jangkauan 4,0 × 0,9 (Plastik) = 3,6 + radius semut 0,6 → 4,2; dengan Lethal 10 → 3,6 × 1,2 = 4,32 + 0,6
        s.spawn(Kind::Sol, 0.0, 104.6, (0.0, 104.6));
        s.enemies[0].hp = 1000.0;
        let c = combo_move(0, 0, 0);
        let mut h = s.heroes.remove(&1).unwrap();
        (h.x, h.z, h.fx, h.fz) = (0.0, 100.0, 0.0, 1.0);
        s.strike(&mut h, &c);
        assert_eq!(s.enemies[0].hp, 1000.0, "tanpa Lethal tidak sampai");
        h.stats.tal[5] = 10;
        s.strike(&mut h, &c);
        s.heroes.insert(1, h);
        assert!(s.enemies[0].hp < 1000.0, "Lethal menambah jangkauan");
    }

    #[test]
    fn boss_hp_is_sent_as_fraction_of_stage_max() {
        let (mut s, _) = sim_with(1);
        s.enemies.clear();
        let id = s.spawn(Kind::Boss, 100.0, 103.0, (100.0, 103.0));
        s.boss_id = Some(id);
        let max = stats(Kind::Boss, s.stage).hp;
        let read = |s: &Sim| { let b = s.world_prefix(); u16::from_be_bytes([b[8], b[9]]) };
        assert_eq!(read(&s), 65535);
        s.enemy_mut(id).hp = max / 2.0;
        assert!((read(&s) as i32 - 32768).abs() <= 1);
        s.enemy_mut(id).hp = 0.001;
        assert_eq!(read(&s), 1, "boss hidup tidak boleh terbaca 0");
    }

    #[test]
    fn ranged_damage_rolls_within_range() {
        let (mut s, _) = sim_with(1);
        let t = Tuning::default();
        let (lo, hi) = (t.bow_dmg[0] * 0.92, t.bow_dmg[0] * 1.03);
        let (mut mn, mut mx, mut sum) = (f32::MAX, f32::MIN, 0.0);
        for _ in 0..5000 {
            let d = s.roll_dmg(t.bow_dmg[0], t.bow_dmg_var);
            assert!(d >= lo - 1e-4 && d <= hi + 1e-4, "{d}");
            mn = mn.min(d);
            mx = mx.max(d);
            sum += d;
        }
        let b0 = t.bow_dmg[0];
        assert!(mn < lo + b0 * 0.01 && mx > hi - b0 * 0.01, "seluruh rentang terpakai: {mn}..{mx}");
        assert!((sum / 5000.0 - b0 * 0.975).abs() < b0 * 0.01, "rata-rata = tengah rentang");
        for _ in 0..2000 {
            let (g, d) = (t.gun_vol_dmg(2), s.roll_dmg(t.gun_vol_dmg(2), t.gun_dmg_var));
            assert!((g * 0.95 - 1e-4..=g * 1.05 + 1e-4).contains(&d), "{d}");
        }
    }

    #[test]
    fn gatling_dps_tracks_bow_per_tier() {
        let t = Tuning::default();
        for ti in 0..6 {
            let (bow, gun) = (t.bow_dmg[ti] / t.bow_cd[ti], t.gun_vol_dmg(ti) / t.gun_cd(ti));
            assert!((gun / bow - t.gun_ratio[ti]).abs() < 1e-5, "tier {ti}: {}", gun / bow);
            assert!((t.gun_cd(ti) - t.bow_cd[ti] * 0.5).abs() < 1e-6);
        }
        assert!((t.gun_ratio[0], t.gun_ratio[5]) == (0.91, 0.94));
        assert!((t.gun_spread[0] - 1.19 * 1.07).abs() < 1e-3 && (t.gun_spread[5] - 2.24 * 1.07).abs() < 1e-3);
    }

    #[test]
    fn gatling_burst_is_one_volley_of_eight() {
        let t = Tuning::default();
        let (mut s, _) = sim_with(1);
        s.set_weapon(1, GUN, 0);
        s.enemies.clear();
        s.spawn(Kind::Sol, 0.0, 3.0, (0.0, 0.0));
        s.enemies[0].hp = 1000.0;
        let mut by = s.heroes.remove(&1).unwrap();
        (by.x, by.z, by.fx, by.fz, by.musou) = (0.0, 0.0, 0.0, 1.0, 0.0);
        let shots = by.shots;
        s.fire(&mut by, 0.05, true);
        assert_eq!(by.shots, shots.wrapping_add(1), "satu rentetan = satu tembakan di jaringan");
        assert!((by.sh_cd - by.delay(t.gun_cd(0))).abs() < 1e-6, "jeda serang = jeda rentetan");
        let (lost, mus) = (1000.0 - s.enemies[0].hp, by.musou);
        assert!(lost > t.gun_vol_dmg(0) * 0.95 - 1e-3 && lost < t.gun_vol_dmg(0) * 1.05 + 1e-3, "8 peluru = 1 rentetan penuh: {lost}");
        // isian musou = damage rentetan (per peluru 1/8), setara satu tembakan berdamage sama
        assert!((mus - lost / tier_scale(GUN, 0) * t.musou_per_dmg).abs() < 1e-3, "{mus}");
        // sebelum jeda habis tidak menembak lagi
        s.fire(&mut by, 0.05, true);
        assert_eq!(by.shots, shots.wrapping_add(1));
        s.heroes.insert(1, by);
    }

    #[test]
    fn damage_log_is_final_uncapped_and_merged_per_enemy() {
        let (mut s, _) = sim_with(1);
        s.set_weapon(1, GUN, 0);
        s.enemies.clear();
        s.spawn(Kind::Sol, 0.0, 3.0, (0.0, 0.0));
        s.spawn(Kind::Sol, 0.0, 30.0, (0.0, 0.0));
        s.enemies[0].hp = 1000.0;
        let id0 = s.enemies[0].id;
        let mut by = s.heroes.remove(&1).unwrap();
        (by.x, by.z, by.fx, by.fz, by.sh_cd) = (0.0, 0.0, 0.0, 1.0, 0.0);
        s.fire(&mut by, 0.05, true);
        // 8 peluru ke musuh yang sama = satu catatan, sebesar total HP yang hilang
        assert_eq!(by.dmg_log.len(), 1, "{:?}", by.dmg_log);
        let (id, d, kill) = by.dmg_log[0];
        assert!(id == id0 && !kill && (d - (1000.0 - s.enemies[0].hp)).abs() < 1e-3);
        // pukulan yang membunuh: angka = damage final, bukan sisa HP
        by.dmg_log.clear();
        let id1 = s.enemies[1].id;
        s.enemies[1].hp = 0.5;
        s.hurt(1, &mut by, 20.0, 0.0, 1.0, 0.0, 0.0, false);
        let (id, d, kill) = by.dmg_log[0];
        assert!(id == id1 && kill && d >= 20.0 - 1e-3, "{d}");
        s.heroes.insert(1, by);
        // dikirim sekali per langkah lalu dikosongkan
        let out = s.step();
        let m = out.iter().find(|m| m[0] == protocol::s2c::DAMAGE).expect("pesan damage");
        assert_eq!((u16::from_be_bytes([m[1], m[2]]), m[3]), (1, 1));
        assert_eq!(u16::from_be_bytes([m[4], m[5]]), id1);
        assert!(u16::from_be_bytes([m[6], m[7]]) >= 19 && m[8] == 1);
        assert!(s.heroes[&1].dmg_log.is_empty());
    }

    #[test]
    fn standing_shot_follows_client_aim() {
        // Musuh A paling dekat di server, B di arah bidik client: panah harus ke B, bukan A.
        let (mut s, _) = sim_with(1);
        s.set_weapon(1, BOW, 0);
        s.enemies.clear();
        s.spawn(Kind::Sol, 0.0, 3.0, (0.0, 0.0));
        s.spawn(Kind::Sol, 2.0, 5.0, (0.0, 0.0));
        for e in s.enemies.iter_mut() {
            e.hp = 1000.0;
        }
        s.set_aim(1, Some((47, 118)));
        let mut by = s.heroes.remove(&1).unwrap();
        (by.x, by.z, by.fx, by.fz, by.sh_cd) = (0.0, 0.0, 1.0, 0.0, 0.0);
        s.fire(&mut by, 0.05, false);
        assert!((by.fx - 0.3700).abs() < 1e-2 && (by.fz - 0.9290).abs() < 1e-2, "hadap ikut bidikan client");
        assert_eq!(s.enemies[0].hp, 1000.0, "musuh terdekat di server tidak kena");
        assert!(s.enemies[1].hp < 1000.0, "musuh di arah bidikan kena");
        // tanpa bidikan client: server membidik musuh terdekat sendiri
        by.in_aim = None;
        by.sh_cd = 0.0;
        s.fire(&mut by, 0.05, false);
        assert!(by.fx.abs() < 1e-4 && (by.fz - 1.0).abs() < 1e-4 && s.enemies[0].hp < 1000.0);
        s.heroes.insert(1, by);
    }

    #[test]
    fn dash_cooldown_drops_per_level() {
        let t = Tuning::default();
        assert!((dash_cd_for(1) - t.dash_cd).abs() < 1e-6, "Lv 1 = dasar");
        assert!((dash_cd_for(2) - (t.dash_cd - 0.025)).abs() < 1e-5);
        assert!((dash_cd_for(11) - (t.dash_cd - 0.25)).abs() < 1e-5);
        assert!((dash_cd_for(50) - (t.dash_cd - 49.0 * 0.025)).abs() < 1e-4);
        let (mut s, _) = sim_with(1);
        s.heroes.get_mut(&1).unwrap().level = 21;
        s.heroes.get_mut(&1).unwrap().dash_cd = 0.0;
        s.control(1, 1, 0, 0, false, press::DASH);
        s.step();
        let cd = s.heroes[&1].dash_cd;
        assert!((cd - (t.dash_cd - 0.5)).abs() < 0.1, "dash di Lv 21 → jeda 0,5 dtk lebih pendek: {cd}");
    }

    #[test]
    fn damage_points_count_per_second_not_per_hit() {
        use crate::stats::Stats;
        let t = Tuning::default();
        assert!((flat_k(t.gun_cd(0)) - 0.35 / 0.6).abs() < 1e-5, "gatling plastik 0,35 dtk dapat 58% flat per rentetan");
        assert_eq!(flat_k(t.bow_cd[0]), 1.0, "panah plastik 0,7 dtk > acuan 0,6 dtk: flat penuh");
        assert!((flat_k(t.bow_cd[5]) - 0.4 / 0.6).abs() < 1e-5);
        assert!((flat_k(t.musou_tick) - 0.1 / 0.6).abs() < 1e-5);
        // lewat rentetan sungguhan: Combat 40 = +40 × tl_cmb_amt flat ×k dibagi 8 peluru, lalu Damage 5 poin = +2,5%
        let (mut s, _) = sim_with(1);
        s.set_stats(1, Stats { dmg: 5, tal: [40, 0, 0, 0, 0, 0], ..Default::default() });
        s.set_weapon(1, GUN, 0);
        s.enemies.clear();
        s.spawn(Kind::Sol, 0.0, 3.0, (0.0, 0.0));
        s.enemies[0].hp = 10_000.0;
        {
            let h = s.heroes.get_mut(&1).unwrap();
            h.x = 0.0;
            h.z = 0.0;
            h.fx = 0.0;
            h.fz = 1.0;
        }
        let mut by = s.heroes.remove(&1).unwrap();
        s.fire(&mut by, 0.05, true);
        s.heroes.insert(1, by);
        let lost = 10_000.0 - s.enemies[0].hp;
        let k = 1.0 + 5.0 * t.st_dmg_pct / 100.0;
        let fl = 40.0 * t.tl_cmb_amt * flat_k(t.gun_cd(0));
        let (lo, hi) = ((t.gun_vol_dmg(0) * 0.95 + fl) * k, (t.gun_vol_dmg(0) * 1.05 + fl) * k);
        assert!(lost > lo - 1e-3 && lost < hi + 1e-3, "{lo} <= {lost} <= {hi}");
    }

    #[test]
    fn dash_gives_immunity_plus_grace() {
        let (mut s, _) = sim_with(1);
        s.enemies.clear();
        s.heroes.get_mut(&1).unwrap().dash_cd = 0.0;
        s.control(1, 1, 0, 0, false, press::DASH);
        s.step();
        let hp0 = s.heroes[&1].hp;
        s.hurt_hero(1, 50.0, Kind::Cap);
        assert_eq!(s.heroes[&1].hp, hp0, "kebal saat dash");
        // sesudah dash selesai, masih kebal selama dash_grace
        while s.heroes[&1].dash_t > 0.0 {
            s.step();
        }
        s.hurt_hero(1, 50.0, Kind::Cap);
        assert_eq!(s.heroes[&1].hp, hp0, "kebal sesaat setelah dash");
        for _ in 0..30 {
            s.step();
        }
        s.hurt_hero(1, 50.0, Kind::Cap);
        assert!(s.heroes[&1].hp < hp0, "kebal habis");
    }

    #[test]
    fn plastic_gatling_hits_ant_and_box() {
        for ti in 0..6u8 {
            let (mut s, _) = sim_with(1);
            s.enemies.clear();
            s.spawn(Kind::Sol, 0.0, 95.0, (0.0, 95.0));
            s.enemies[0].hp = 1000.0;
            let h = s.heroes.get_mut(&1).unwrap();
            (h.x, h.z, h.ci, h.ti) = (0.0, 100.0, 5, ti);
            for _ in 0..30 {
                s.control(1, 1, 0, 0, true, 0);
                s.step();
            }
            assert!(s.enemies[0].hp < 1000.0, "gatling tier {ti} kena semut (hp {})", s.enemies[0].hp);
        }
    }

    #[test]
    fn hits_do_not_pass_through_walls() {
        // (hero x, enemy x, kena?) — dinding timur kastil (48,0) di x=55,3..56,7
        for (hx, ex, hit) in [(57.4, 54.9, false), (53.0, 50.5, true)] {
            for ci in [0u8, 4u8] {
                let (mut s, _) = sim_with(1);
                s.enemies.clear();
                s.spawn(Kind::Sol, ex, 5.0, (ex, 5.0));
                let hp0 = s.enemies[0].hp;
                let mut h = s.heroes.remove(&1).unwrap();
                (h.x, h.z, h.ci, h.ti) = (hx, 5.0, ci, 1);
                (h.fx, h.fz) = (-1.0, 0.0);
                if ci == 0 {
                    let m = combo_move(0, 1, 0);
                    s.strike(&mut h, &m);
                } else {
                    h.sh_cd = 0.0;
                    s.fire(&mut h, 0.033, false);
                }
                s.heroes.insert(1, h);
                assert_eq!(s.enemies[0].hp < hp0, hit, "ci={ci} hero x={hx} musuh x={ex}");
            }
        }
    }

    #[test]
    fn kills_give_coins() {
        let (mut s, _) = sim_with(1);
        s.set_account(1, 7, 0);
        s.heroes.get_mut(&1).unwrap().coin_gain = 0;
        s.heroes.get_mut(&1).unwrap().exp_gain = 0;
        s.enemies.clear();
        for (k, kind) in [Kind::Sol, Kind::Cap, Kind::Boss].into_iter().enumerate() {
            s.spawn(kind, 10.0 + k as f32 * 5.0, 10.0, (0.0, 0.0));
        }
        for i in 0..3 {
            let mut by = s.heroes.remove(&1).unwrap();
            s.hurt(i, &mut by, 1e9, 0.0, 1.0, 0.0, 0.0, false);
            s.heroes.insert(1, by);
        }
        assert_eq!(s.heroes[&1].coin_gain, 290);
        assert_eq!(s.heroes[&1].coin_round, 290);
        // pesan HUD coin dikirim tiap kill, angka terakhir = total ronde
        let last = s.pending.iter().rev().find(|m| m[0] == protocol::s2c::COIN).expect("ada pesan coin");
        assert_eq!(u32::from_be_bytes([last[3], last[4], last[5], last[6]]), 290);
        // disimpan selama ronde (bukan menunggu akhir), maks 1x per detik
        s.coin_flush_t = s.time - 1.0;
        let r = s.take_drops();
        assert!(r.contains(&Reward::Exp((7, 0, 290))), "{r:?}");
        assert_eq!(s.heroes[&1].coin_gain, 0);
        assert!(s.take_drops().is_empty(), "belum 1 detik");
        // akhir ronde tidak menyimpan coin dua kali
        s.force_end_for_test();
        assert!(!s.take_exp(None).iter().any(|x| matches!(x, Reward::Exp((_, _, c)) if *c > 0)));
    }

    #[test]
    fn returning_captain_turns_back_for_nearby_or_attacking_player() {
        let (mut s, _) = sim_with(1);
        let ci = cap_index(&s, 1);
        let (hx, hz) = s.enemies[ci].home;
        s.enemies
            .retain(|e| e.kind == Kind::Cap && e.base == Some(1));
        // kapten jauh dari markas, sedang pulang; pemain 10 m darinya
        (s.enemies[0].x, s.enemies[0].z) = (hx + 50.0, hz);
        (s.enemies[0].ret, s.enemies[0].chase) = (true, false);
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z) = (hx + 60.0, hz);
        s.step();
        assert!(
            s.enemies[0].chase && !s.enemies[0].ret,
            "ada pemain di radius → buru lagi"
        );

        // pemain di luar radius tapi memukul kapten yang sedang pulang
        (s.enemies[0].ret, s.enemies[0].chase) = (true, false);
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z) = (hx + 50.0 + 32.0, hz);
        s.enemies[0].hit_t = 0.2;
        s.step();
        assert!(s.enemies[0].chase, "dipukul saat pulang → balas memburu");
    }

    #[test]
    fn leash_does_not_drop_a_player_who_stays_close() {
        let (mut s, _) = sim_with(1);
        let ci = cap_index(&s, 1);
        let (hx, hz) = s.enemies[ci].home;
        s.enemies
            .retain(|e| e.kind == Kind::Cap && e.base == Some(1));
        // ke arah dalam map: sudah 80 m dari markas (lewat batas 70) tapi pemain menempel 5 m
        (s.enemies[0].x, s.enemies[0].z) = (hx - 80.0, hz);
        s.enemies[0].chase = true;
        let h = s.heroes.get_mut(&1).unwrap();
        (h.x, h.z) = (hx - 85.0, hz);
        s.step();
        assert!(s.enemies[0].chase && !s.enemies[0].ret, "tetap memburu");
        // pemain menjauh ke luar radius pandang (32 m, belum 34 m) → baru pulang
        let ex = s.enemies[0].x;
        let h = s.heroes.get_mut(&1).unwrap();
        h.x = ex - 32.0;
        s.step();
        assert!(
            s.enemies[0].ret,
            "jauh dari markas & pemain di luar radius → pulang"
        );
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test --release --lib tick_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn tick_cost() {
        let mut s = Sim::new(20, 5);
        for id in 1..=4u16 {
            let (tx, rx) = mpsc::channel(1 << 16);
            std::mem::forget(rx);
            s.join(id, "p", tx, 0);
        }
        for e in s.enemies.iter_mut() {
            e.hunt = true;
        }
        let t = std::time::Instant::now();
        for n in 0..400u16 {
            for id in 1..=4u16 {
                let mz = if n % 40 < 20 { -127 } else { 127 };
                s.control(
                    id,
                    n,
                    0,
                    mz,
                    true,
                    if n % 10 == 0 { press::ATTACK } else { 0 },
                );
            }
            let m = s.step();
            s.broadcast(&m);
            s.send_snapshots();
        }
        let per = t.elapsed() / 400;
        println!(
            "rata-rata per tick: {per:?} (anggaran 50 ms), semut hidup {}",
            s.alive_enemies()
        );
    }
    /// 10 pemain = 3 room (4+4+2), tiap pemain jalan berkeliling & menyerang terus, 60 detik.
    /// `cargo test --release --lib ten_players -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn ten_players() {
        let sizes = [4u16, 4, 2];
        let mut rooms: Vec<Sim> = sizes
            .iter()
            .enumerate()
            .map(|(r, &n)| {
                let mut s = Sim::new(20, 11 + r as u64);
                for id in 1..=n {
                    let (tx, rx) = mpsc::channel(1 << 16);
                    std::mem::forget(rx);
                    s.join(id, "p", tx, 0);
                    s.set_weapon(id, (id % 6) as u8, 3);
                }
                s
            })
            .collect();
        let ticks: usize = std::env::var("TICKS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1200);
        let mut times = Vec::with_capacity(ticks);
        for n in 0..ticks {
            let t = std::time::Instant::now();
            for (r, s) in rooms.iter_mut().enumerate() {
                for id in 1..=sizes[r] {
                    // tiap pemain berputar pelan dengan arah berbeda → menjelajah peta & bertemu semut
                    let a = (n as f32 / 60.0) + id as f32 * 1.7 + r as f32;
                    let (mx, mz) = ((a.cos() * 127.0) as i8, (a.sin() * 127.0) as i8);
                    s.control(
                        id,
                        n as u16 + 1,
                        mx,
                        mz,
                        true,
                        if n % 3 == 0 { press::ATTACK } else { 0 },
                    );
                }
                let m = s.step();
                s.broadcast(&m);
                s.send_snapshots();
            }
            times.push(t.elapsed());
        }
        times.sort();
        let avg = times.iter().sum::<std::time::Duration>() / ticks as u32;
        let alive: Vec<usize> = rooms.iter().map(|s| s.alive_enemies()).collect();
        println!(
            "3 room / 10 pemain: rata-rata {avg:?}, p99 {:?}, maks {:?} per tick (anggaran 50 ms); semut hidup {alive:?}",
            times[ticks * 99 / 100],
            times[ticks - 1]
        );
    }
}
