//! Map co-op: rintangan, kotak hadiah, kastil, dan navigasi semut.
//! Data dari `map.json` (dibuat oleh `tools/extract-map.mjs` dari rakayeet.html),
//! logika diporting dari fungsi `solid`, `colHit`, `navUpdate`, `clearLine`, `steer`.

use std::{collections::HashMap, collections::VecDeque, sync::OnceLock};

use serde::Deserialize;

/// Ukuran sel grid tabrakan (CG).
const CG: f32 = 10.0;
/// Grid navigasi: 240 × 240 sel 1 m, mulai dari -120.
pub const NG: i32 = 240;
const NO: f32 = -120.0;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
pub enum Collider {
    Circle {
        x: f32,
        z: f32,
        r: f32,
    },
    Rect {
        x: f32,
        z: f32,
        hw: f32,
        hd: f32,
        c: f32,
        s: f32,
    },
}

impl Collider {
    fn center(&self) -> (f32, f32) {
        match *self {
            Collider::Circle { x, z, .. } | Collider::Rect { x, z, .. } => (x, z),
        }
    }

    fn bound_radius(&self) -> f32 {
        match *self {
            Collider::Circle { r, .. } => r,
            Collider::Rect { hw, hd, .. } => hw.hypot(hd),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum BoxKind {
    #[serde(rename = "q")]
    Question,
    #[serde(rename = "heal")]
    Heal,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PrizeBox {
    pub x: f32,
    pub z: f32,
    pub kind: BoxKind,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Point {
    pub x: f32,
    pub z: f32,
}

#[derive(Deserialize)]
struct RawMap {
    colliders: Vec<Collider>,
    boxes: Vec<PrizeBox>,
    #[serde(default)]
    box_spots: Vec<Point>,
    bases: Vec<Point>,
    boss: Point,
    #[serde(default = "default_spawn")]
    spawn: Point,
    #[serde(default = "default_center")]
    center: Area,
    #[serde(default)]
    mud: Vec<Mud>,
}

/// Petak lumpur (persegi berputar, rumus sama dengan rintangan kotak & `inMud()` di rakayeet.html).
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Mud {
    pub x: f32,
    pub z: f32,
    pub hw: f32,
    pub hd: f32,
    pub c: f32,
    pub s: f32,
}

impl Mud {
    fn contains(&self, x: f32, z: f32) -> bool {
        let (dx, dz) = (x - self.x, z - self.z);
        (dx * self.c - dz * self.s).abs() <= self.hw && (dx * self.s + dz * self.c).abs() <= self.hd
    }
}

/// Area kemunculan musuh "tengah": x = cx + (acak−0,5)·w, z = cz − acak·h.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Area {
    pub x: f32,
    pub z: f32,
    pub w: f32,
    pub h: f32,
}

fn default_spawn() -> Point {
    Point { x: 0.0, z: 64.0 }
}

fn default_center() -> Area {
    Area { x: 0.0, z: 34.0, w: 24.0, h: 50.0 }
}

pub struct MapData {
    pub colliders: Vec<Collider>,
    grid: HashMap<i64, Vec<usize>>,
    pub boxes: Vec<PrizeBox>,
    /// Titik calon kotak; tiap ronde server mengundi posisi kotak dari sini.
    pub box_spots: Vec<Point>,
    pub bases: Vec<Point>,
    pub boss: Point,
    /// Titik mulai pemain & area musuh tengah.
    pub spawn: Point,
    pub center: Area,
    /// Petak lumpur (map Sawah); kosong di map lain.
    pub mud: Vec<Mud>,
    /// Indeks petak lumpur per sel grid CG, untuk `in_mud`.
    mud_grid: HashMap<i64, Vec<usize>>,
    /// 1 = sel navigasi terhalang.
    blocked: Vec<u8>,
    /// Tembok kastil & sarang ratu: serangan tidak boleh menembusnya.
    walls: Vec<Collider>,
    /// Sidik map, dibandingkan dengan yang dihitung browser (lihat `mapHash()` di rakayeet.html).
    pub hash: u32,
}

/// Persegi sejauh ini dari titik kastil / ratu dianggap tembok.
const WALL_NEAR: f32 = 14.0;
/// Tembok sedikit dikecilkan supaya serangan yang menyerempet ujungnya tetap kena.
const WALL_SHRINK: f32 = 0.05;

fn cell_key(i: i64, j: i64) -> i64 {
    i * 1000 + j
}

impl MapData {
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        let raw: RawMap = serde_json::from_str(json)?;
        let hash = map_hash(json)?;
        let mut grid: HashMap<i64, Vec<usize>> = HashMap::new();
        for (idx, c) in raw.colliders.iter().enumerate() {
            let (x, z) = c.center();
            let r = c.bound_radius() + 2.0;
            let (x0, x1) = (((x - r) / CG).floor() as i64, ((x + r) / CG).floor() as i64);
            let (z0, z1) = (((z - r) / CG).floor() as i64, ((z + r) / CG).floor() as i64);
            for i in x0..=x1 {
                for j in z0..=z1 {
                    grid.entry(cell_key(i, j)).or_default().push(idx);
                }
            }
        }
        // Tembok = rintangan persegi di sekitar kastil / sarang ratu (pohon, pagar tanaman,
        // bangku & mainan tidak menghalangi serangan).
        let walls = raw
            .colliders
            .iter()
            .filter(|c| match **c {
                Collider::Rect { x, z, .. } => raw
                    .bases
                    .iter()
                    .chain(std::iter::once(&raw.boss))
                    .any(|b| (b.x - x).hypot(b.z - z) < WALL_NEAR),
                Collider::Circle { .. } => false,
            })
            .copied()
            .collect();
        let mut mud_grid: HashMap<i64, Vec<usize>> = HashMap::new();
        for (idx, m) in raw.mud.iter().enumerate() {
            let r = m.hw.hypot(m.hd);
            for i in ((m.x - r) / CG).floor() as i64..=((m.x + r) / CG).floor() as i64 {
                for j in ((m.z - r) / CG).floor() as i64..=((m.z + r) / CG).floor() as i64 {
                    mud_grid.entry(cell_key(i, j)).or_default().push(idx);
                }
            }
        }
        let mut map = MapData {
            mud: raw.mud,
            mud_grid,
            walls,
            colliders: raw.colliders,
            grid,
            boxes: raw.boxes,
            box_spots: raw.box_spots,
            bases: raw.bases,
            boss: raw.boss,
            spawn: raw.spawn,
            center: raw.center,
            blocked: Vec::new(),
            hash,
        };
        let mut blocked = vec![0u8; (NG * NG) as usize];
        for j in 0..NG {
            for i in 0..NG {
                let (x, z) = (NO + i as f32 + 0.5, NO + j as f32 + 0.5);
                blocked[(j * NG + i) as usize] = map.col_hit(x, z, 0.75) as u8;
            }
        }
        map.blocked = blocked;
        Ok(map)
    }

    /// Titik (x, z) berada di petak lumpur. Port `inMud()`.
    pub fn in_mud(&self, x: f32, z: f32) -> bool {
        self.mud_grid
            .get(&cell_key((x / CG).floor() as i64, (z / CG).floor() as i64))
            .is_some_and(|l| l.iter().any(|&i| self.mud[i].contains(x, z)))
    }

    /// Dorong lingkaran (x, z, rad) keluar dari rintangan. Port `solid()`.
    pub fn solid(&self, x: &mut f32, z: &mut f32, rad: f32) {
        let key = cell_key((*x / CG).floor() as i64, (*z / CG).floor() as i64);
        let Some(list) = self.grid.get(&key) else {
            return;
        };
        for &idx in list {
            match self.colliders[idx] {
                Collider::Circle { x: cx, z: cz, r } => {
                    let (dx, dz) = (*x - cx, *z - cz);
                    let d = dx.hypot(dz);
                    let m = r + rad;
                    if d < m {
                        let n = if d == 0.0 { 0.01 } else { d };
                        *x += dx / n * (m - d);
                        *z += dz / n * (m - d);
                    }
                }
                Collider::Rect {
                    x: cx,
                    z: cz,
                    hw,
                    hd,
                    c,
                    s,
                } => {
                    let (dx, dz) = (*x - cx, *z - cz);
                    let lx = dx * c - dz * s;
                    let lz = dx * s + dz * c;
                    let qx = lx.clamp(-hw, hw);
                    let qz = lz.clamp(-hd, hd);
                    let (mut px, mut pz) = (lx - qx, lz - qz);
                    let d = px.hypot(pz);
                    if d >= rad {
                        continue;
                    }
                    if d > 1e-4 {
                        px = px / d * (rad - d);
                        pz = pz / d * (rad - d);
                    } else {
                        let ox = hw - lx.abs();
                        let oz = hd - lz.abs();
                        if ox < oz {
                            px = (if lx < 0.0 { -1.0 } else { 1.0 }) * (ox + rad);
                            pz = 0.0;
                        } else {
                            pz = (if lz < 0.0 { -1.0 } else { 1.0 }) * (oz + rad);
                            px = 0.0;
                        }
                    }
                    *x += px * c + pz * s;
                    *z += -px * s + pz * c;
                }
            }
        }
    }

    pub fn col_hit(&self, x: f32, z: f32, r: f32) -> bool {
        let (mut nx, mut nz) = (x, z);
        self.solid(&mut nx, &mut nz, r);
        nx != x || nz != z
    }

    pub fn nav_index(x: f32, z: f32) -> Option<usize> {
        let i = (x - NO).floor() as i32;
        let j = (z - NO).floor() as i32;
        (0..NG).contains(&i).then_some(())?;
        (0..NG).contains(&j).then_some(())?;
        Some((j * NG + i) as usize)
    }

    pub fn is_blocked(&self, idx: usize) -> bool {
        self.blocked[idx] != 0
    }

    /// Jarak BFS dari sel `start` ke semua sel (−1 = tidak terjangkau). Port `navUpdate()`.
    pub fn flow_field(&self, start: usize, dist: &mut Vec<i32>) {
        // Tanpa daftar `touched`, isi lama harus dikosongkan seluruhnya (kalau tidak, BFS
        // berhenti di sel lama dan arah tetap menuju titik awal sebelumnya).
        dist.clear();
        self.flow_field_bounded(start, dist, &mut Vec::new(), i32::MAX);
    }

    /// Seperti `flow_field`, tapi hanya sampai `max_d` langkah dari `start` (di luar itu semut
    /// berjalan lurus, lihat `steer`). `touched` mengingat sel yang diisi supaya pengosongan
    /// berikutnya hanya menyentuh sel itu, bukan seluruh 240×240 sel.
    pub fn flow_field_bounded(
        &self,
        start: usize,
        dist: &mut Vec<i32>,
        touched: &mut Vec<u32>,
        max_d: i32,
    ) {
        if dist.len() != (NG * NG) as usize {
            dist.clear();
            dist.resize((NG * NG) as usize, -1);
            touched.clear();
        } else {
            for &k in touched.iter() {
                dist[k as usize] = -1;
            }
            touched.clear();
        }
        let mut queue = VecDeque::with_capacity(4096);
        dist[start] = 0;
        touched.push(start as u32);
        queue.push_back(start);
        while let Some(k) = queue.pop_front() {
            let (i, j) = ((k as i32) % NG, (k as i32) / NG);
            let d = dist[k] + 1;
            if d > max_d {
                continue;
            }
            let mut visit = |q: usize| {
                if dist[q] < 0 && self.blocked[q] == 0 {
                    dist[q] = d;
                    touched.push(q as u32);
                    queue.push_back(q);
                }
            };
            if i > 0 {
                visit(k - 1);
            }
            if i < NG - 1 {
                visit(k + 1);
            }
            if j > 0 {
                visit(k - NG as usize);
            }
            if j < NG - 1 {
                visit(k + NG as usize);
            }
        }
    }

    /// Ada tembok di antara dua titik? (garis vs persegi terputar, uji slab)
    pub fn wall_between(&self, x0: f32, z0: f32, x1: f32, z1: f32) -> bool {
        self.walls.iter().any(|w| {
            let Collider::Rect { x, z, hw, hd, c, s } = *w else { return false };
            let loc = |px: f32, pz: f32| {
                let (dx, dz) = (px - x, pz - z);
                (dx * c - dz * s, dx * s + dz * c)
            };
            let (ax, az) = loc(x0, z0);
            let (bx, bz) = loc(x1, z1);
            let (mut t0, mut t1) = (0.0f32, 1.0f32);
            for (p, d, h) in [(ax, bx - ax, hw - WALL_SHRINK), (az, bz - az, hd - WALL_SHRINK)] {
                if d.abs() < 1e-6 {
                    if p.abs() > h {
                        return false;
                    }
                } else {
                    let (mut u, mut v) = ((-h - p) / d, (h - p) / d);
                    if u > v {
                        std::mem::swap(&mut u, &mut v);
                    }
                    t0 = t0.max(u);
                    t1 = t1.min(v);
                    if t0 > t1 {
                        return false;
                    }
                }
            }
            true
        })
    }

    /// Port `clearLine()`.
    pub fn clear_line(&self, x0: f32, z0: f32, x1: f32, z1: f32) -> bool {
        let d = (x1 - x0).hypot(z1 - z0);
        let n = (d / 0.7).ceil() as i32;
        for s in 1..n {
            let t = s as f32 / n as f32;
            match Self::nav_index(x0 + (x1 - x0) * t, z0 + (z1 - z0) * t) {
                Some(k) if self.blocked[k] == 0 => {}
                _ => return false,
            }
        }
        true
    }

    /// Arah gerak semut menuju target. Port `steer()`.
    #[allow(clippy::too_many_arguments)]
    pub fn steer(
        &self,
        ex: f32,
        ez: f32,
        tx: f32,
        tz: f32,
        dx: f32,
        dz: f32,
        d: f32,
        dist: &[i32],
    ) -> (f32, f32) {
        let direct = (dx / d, dz / d);
        if d < 3.0 || (d < 30.0 && self.clear_line(ex, ez, tx, tz)) || dist.is_empty() {
            return direct;
        }
        let Some(k) = Self::nav_index(ex, ez) else {
            return direct;
        };
        let (i, j) = ((k as i32) % NG, (k as i32) / NG);
        let mut best = if dist[k] >= 0 { dist[k] as f32 } else { 1e9 };
        let (mut bx, mut bz) = (0, 0);
        for (a, b) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let (ii, jj) = (i + a, j + b);
            if ii < 0 || jj < 0 || ii >= NG || jj >= NG {
                continue;
            }
            let q = (jj * NG + ii) as usize;
            if dist[q] < 0 {
                continue;
            }
            let diag = a != 0 && b != 0;
            if diag
                && (self.blocked[(j * NG + ii) as usize] != 0
                    || self.blocked[(jj * NG + i) as usize] != 0)
            {
                continue;
            }
            let v = dist[q] as f32 + if diag { 0.4 } else { 0.0 };
            if v < best {
                best = v;
                bx = a;
                bz = b;
            }
        }
        if bx == 0 && bz == 0 {
            return direct;
        }
        let tx = NO + (i + bx) as f32 + 0.5 - ex;
        let tz = NO + (j + bz) as f32 + 0.5 - ez;
        let tl = tx.hypot(tz);
        let tl = if tl == 0.0 { 1.0 } else { tl };
        (tx / tl, tz / tl)
    }
}

/// Sidik map: jumlah rintangan, lalu tiap kotak hadiah (x, z ×100 dibulatkan ke bawah, jenis).
/// Dihitung dari angka f64 asli supaya sama persis dengan browser.
fn map_hash(json: &str) -> Result<u32, serde_json::Error> {
    #[derive(Deserialize)]
    struct Raw64 {
        colliders: Vec<serde_json::Value>,
        boxes: Vec<Box64>,
    }
    #[derive(Deserialize)]
    struct Box64 {
        x: f64,
        z: f64,
        kind: String,
    }
    let raw: Raw64 = serde_json::from_str(json)?;
    let mut h = raw.colliders.len() as u32;
    for b in &raw.boxes {
        h = h
            .wrapping_mul(31)
            .wrapping_add((b.x * 100.0).floor() as i32 as u32);
        h = h
            .wrapping_mul(31)
            .wrapping_add((b.z * 100.0).floor() as i32 as u32);
        h = h.wrapping_mul(31).wrapping_add(u32::from(b.kind == "heal"));
    }
    Ok(h)
}

static MAP: OnceLock<MapData> = OnceLock::new();
static MAP_LA: OnceLock<MapData> = OnceLock::new();
static MAP_KB: OnceLock<MapData> = OnceLock::new();
static MAP_RF: OnceLock<MapData> = OnceLock::new();
static MAP_LY: OnceLock<MapData> = OnceLock::new();
static MAP_SW: OnceLock<MapData> = OnceLock::new();
static MAP_GR: OnceLock<MapData> = OnceLock::new();
static MAP_NEW: [OnceLock<MapData>; 13] = [const { OnceLock::new() }; 13];

/// Map Taman (server/map.json, ditanam saat build).
pub fn map() -> &'static MapData {
    MAP.get_or_init(|| MapData::parse(include_str!("../map.json")).expect("map.json tidak valid"))
}

/// Map untuk stage: Taman = map.json, Perumahan = map_perumahan.json, Kebun = map_kebun.json, Sawah = map_sawah.json, Gudang = map_gudang.json, Rawa = map_rawa.json, Beras = map_beras.json (semua dari tools/extract-map.mjs).
pub fn map_for(stage: crate::tuning::Stage) -> &'static MapData {
    match stage {
        crate::tuning::Stage::Taman => map(),
        crate::tuning::Stage::Perumahan => MAP_LA.get_or_init(|| MapData::parse(include_str!("../map_perumahan.json")).expect("map_perumahan.json tidak valid")),
        crate::tuning::Stage::Kebun => MAP_KB.get_or_init(|| MapData::parse(include_str!("../map_kebun.json")).expect("map_kebun.json tidak valid")),
        crate::tuning::Stage::Sawah => MAP_RF.get_or_init(|| MapData::parse(include_str!("../map_sawah.json")).expect("map_sawah.json tidak valid")),
        crate::tuning::Stage::Gudang => MAP_LY.get_or_init(|| MapData::parse(include_str!("../map_gudang.json")).expect("map_gudang.json tidak valid")),
        crate::tuning::Stage::Rawa => MAP_SW.get_or_init(|| MapData::parse(include_str!("../map_rawa.json")).expect("map_rawa.json tidak valid")),
        crate::tuning::Stage::Beras => MAP_GR.get_or_init(|| MapData::parse(include_str!("../map_beras.json")).expect("map_beras.json tidak valid")),
        crate::tuning::Stage::Kandang => MAP_NEW[0].get_or_init(|| MapData::parse(include_str!("../map_kandang.json")).expect("map_kandang.json tidak valid")),
        crate::tuning::Stage::Malam => MAP_NEW[1].get_or_init(|| MapData::parse(include_str!("../map_malam.json")).expect("map_malam.json tidak valid")),
        crate::tuning::Stage::Sampah => MAP_NEW[2].get_or_init(|| MapData::parse(include_str!("../map_sampah.json")).expect("map_sampah.json tidak valid")),
        crate::tuning::Stage::Bambu => MAP_NEW[3].get_or_init(|| MapData::parse(include_str!("../map_bambu.json")).expect("map_bambu.json tidak valid")),
        crate::tuning::Stage::Tebu => MAP_NEW[4].get_or_init(|| MapData::parse(include_str!("../map_tebu.json")).expect("map_tebu.json tidak valid")),
        crate::tuning::Stage::Pasar => MAP_NEW[5].get_or_init(|| MapData::parse(include_str!("../map_pasar.json")).expect("map_pasar.json tidak valid")),
        crate::tuning::Stage::Kopi => MAP_NEW[6].get_or_init(|| MapData::parse(include_str!("../map_kopi.json")).expect("map_kopi.json tidak valid")),
        crate::tuning::Stage::Pantai => MAP_NEW[7].get_or_init(|| MapData::parse(include_str!("../map_pantai.json")).expect("map_pantai.json tidak valid")),
        crate::tuning::Stage::Gua => MAP_NEW[8].get_or_init(|| MapData::parse(include_str!("../map_gua.json")).expect("map_gua.json tidak valid")),
        crate::tuning::Stage::Kaktus => MAP_NEW[9].get_or_init(|| MapData::parse(include_str!("../map_kaktus.json")).expect("map_kaktus.json tidak valid")),
        crate::tuning::Stage::Sawit => MAP_NEW[10].get_or_init(|| MapData::parse(include_str!("../map_sawit.json")).expect("map_sawit.json tidak valid")),
        crate::tuning::Stage::Kuil => MAP_NEW[11].get_or_init(|| MapData::parse(include_str!("../map_kuil.json")).expect("map_kuil.json tidak valid")),
        crate::tuning::Stage::Kawah => MAP_NEW[12].get_or_init(|| MapData::parse(include_str!("../map_kawah.json")).expect("map_kawah.json tidak valid")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perumahan_map_loads() {
        let m = map_for(crate::tuning::Stage::Perumahan);
        assert_eq!(m.bases.len(), 4, "4 spot");
        assert_eq!((m.spawn.x, m.spawn.z), (-6.0, 96.0));
        assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15);
        assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "titik mulai bebas");
        for b in &m.bases {
            assert!(!m.col_hit(b.x, b.z, 0.75), "titik spot bebas");
        }
        assert_ne!(m.hash, map().hash);
    }

    #[test]
    fn kebun_map_loads() {
        let m = map_for(crate::tuning::Stage::Kebun);
        assert_eq!(m.bases.len(), 4, "4 sarang lebah");
        assert_eq!((m.spawn.x, m.spawn.z), (-40.0, 98.0), "tata letak tidak simetris");
        assert_eq!((m.boss.x, m.boss.z), (74.0, -92.0), "sarang di kanan atas, menghadap selatan");
        assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15);
        assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "titik mulai bebas");
        assert!(!m.col_hit(m.boss.x, m.boss.z + 4.0, 1.7), "titik muncul ratu bebas");
        for b in &m.bases {
            assert!(!m.col_hit(b.x, b.z, 0.75), "titik spot bebas");
        }
        assert!(m.wall_between(74.0, -93.0, 74.0, -108.0), "pagar tanaman belakang sarang menahan serangan");
        assert_ne!(m.hash, map_for(crate::tuning::Stage::Perumahan).hash);
    }

    #[test]
    fn bundled_map_loads() {
        let m = map();
        assert_eq!(m.bases.len(), 3);
        assert_eq!(m.boxes.len(), 15);
        assert!(m.colliders.len() > 100);
        assert_eq!((m.boss.x, m.boss.z), (0.0, -78.0));
    }

    #[test]
    fn castle_and_nest_walls_block_lines() {
        let m = map();
        assert_eq!(m.walls.len(), 4 * 6, "5 tembok + gerbang per kastil & sarang ratu");
        // dinding timur kastil (48,0) ada di x=56
        assert!(m.wall_between(52.0, 0.0, 60.0, 0.0));
        assert!(!m.wall_between(50.0, 0.0, 54.0, 0.0), "di dalam kastil");
        assert!(!m.wall_between(58.0, 0.0, 62.0, 0.0), "di luar kastil");
        // dinding belakang sarang ratu di z=-88
        assert!(m.wall_between(0.0, -84.0, 0.0, -92.0));
        // pohon / pagar tanaman tidak dihitung tembok
        assert!(m.walls.iter().all(|w| matches!(w, Collider::Rect { .. })));
    }

    #[test]
    fn circle_pushes_out() {
        let m = MapData::parse(
            r#"{"colliders":[{"x":0,"z":0,"r":1}],"boxes":[],"bases":[],"boss":{"x":0,"z":0}}"#,
        )
        .unwrap();
        let (mut x, mut z) = (1.0, 0.0);
        m.solid(&mut x, &mut z, 0.5);
        assert!((x - 1.5).abs() < 1e-5 && z == 0.0);
        assert!(!m.col_hit(3.0, 0.0, 0.5));
    }

    #[test]
    fn rect_pushes_out() {
        let m = MapData::parse(
            r#"{"colliders":[{"x":0,"z":0,"hw":2,"hd":1,"c":1,"s":0}],"boxes":[],"bases":[],"boss":{"x":0,"z":0}}"#,
        )
        .unwrap();
        let (mut x, mut z) = (0.0, 1.2);
        m.solid(&mut x, &mut z, 0.5);
        assert!((z - 1.5).abs() < 1e-5, "{z}");
    }

    #[test]
    fn bounded_flow_field_stops_at_limit_and_resets_cleanly() {
        let m = MapData::parse(r#"{"colliders":[],"boxes":[],"bases":[],"boss":{"x":0,"z":0}}"#)
            .unwrap();
        let (mut dist, mut touched) = (Vec::new(), Vec::new());
        let a = MapData::nav_index(0.0, 0.0).unwrap();
        m.flow_field_bounded(a, &mut dist, &mut touched, 10);
        assert_eq!(dist[MapData::nav_index(5.0, 0.0).unwrap()], 5);
        assert_eq!(
            dist[MapData::nav_index(20.0, 0.0).unwrap()],
            -1,
            "di luar batas"
        );
        // pindah ke tempat lain: sisa isian lama harus bersih
        let b = MapData::nav_index(50.0, 50.0).unwrap();
        m.flow_field_bounded(b, &mut dist, &mut touched, 10);
        assert_eq!(dist[a], -1);
        let mut full = Vec::new();
        m.flow_field(b, &mut full);
        for (k, (&x, &y)) in dist.iter().zip(&full).enumerate() {
            assert_eq!(x, if (0..=10).contains(&y) { y } else { -1 }, "sel {k}");
        }
    }

    #[test]
    fn flow_field_routes_around_a_wall() {
        // Dinding vertikal x=0 dari z=-10..10; target di kiri, semut di kanan.
        let m = MapData::parse(
            r#"{"colliders":[{"x":0,"z":0,"hw":0.5,"hd":10,"c":1,"s":0}],"boxes":[],"bases":[],"boss":{"x":0,"z":0}}"#,
        )
        .unwrap();
        let mut dist = Vec::new();
        m.flow_field(MapData::nav_index(-5.0, 0.0).unwrap(), &mut dist);
        assert!(!m.clear_line(5.0, 0.0, -5.0, 0.0));
        let (ux, uz) = m.steer(5.0, 0.0, -5.0, 0.0, -10.0, 0.0, 10.0, &dist);
        assert!(uz.abs() > 0.5, "harus belok memutari dinding: {ux},{uz}");
    }

    #[test]
    fn sawah_map_loads_with_mud() {
        use crate::tuning::Stage;
        let m = map_for(Stage::Sawah);
        assert_eq!(m.bases.len(), 4, "4 spot");
        assert_eq!((m.spawn.x, m.spawn.z), (30.0, 98.0));
        assert_eq!((m.boss.x, m.boss.z), (-82.0, -66.0), "sarang di tepi kiri, menghadap timur");
        assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15);
        assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "titik mulai bebas");
        assert!(!m.in_mud(m.spawn.x, m.spawn.z), "titik mulai kering");
        assert!(!m.col_hit(m.boss.x, m.boss.z + 4.0, 1.7), "titik muncul ratu bebas");
        for b in &m.bases {
            assert!(!m.col_hit(b.x, b.z, 0.75), "titik spot bebas");
            assert!(m.in_mud(b.x + 6.0, b.z) || m.in_mud(b.x - 6.0, b.z), "spot dikelilingi lumpur");
        }
        assert!(m.mud.len() >= 60, "petak lumpur: {}", m.mud.len());
        // pematang: ada titik kering di antara petak, dan jalan tani tengah kering
        assert!(!m.in_mud(30.0, 60.0) && !m.in_mud(0.0, 4.0));
        assert!(m.wall_between(-83.0, -66.0, -98.0, -66.0), "pagar bambu belakang sarang (barat) menahan serangan");
        let wet = (0..200).flat_map(|i| (0..200).map(move |j| (-100.0 + i as f32, -100.0 + j as f32))).filter(|&(x, z)| m.in_mud(x, z)).count();
        assert!((12_000..30_000).contains(&wet), "luas lumpur {wet} m²");
        assert!(map_for(Stage::Kebun).mud.is_empty() && !map_for(Stage::Kebun).in_mud(0.0, 0.0));
        assert_ne!(m.hash, map_for(Stage::Kebun).hash);
    }

    #[test]
    fn gudang_map_loads() {
        use crate::tuning::Stage;
        let m = map_for(Stage::Gudang);
        assert_eq!(m.bases.len(), 4, "4 spot");
        assert_eq!((m.spawn.x, m.spawn.z), (46.0, 98.0));
        assert_eq!((m.boss.x, m.boss.z), (-70.0, -92.0));
        assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15);
        assert!(m.colliders.len() >= 120, "rintangan {}", m.colliders.len());
        assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "titik mulai bebas");
        assert!(!m.col_hit(m.boss.x, m.boss.z + 4.0, 1.7), "titik muncul ratu bebas");
        for b in &m.bases {
            assert!(!m.col_hit(b.x, b.z, 0.75), "titik spot bebas");
        }
        assert!(m.mud.is_empty());
        assert!(m.wall_between(-70.0, -93.0, -70.0, -108.0), "pagar balok belakang sarang menahan serangan");
        assert_ne!(m.hash, map_for(Stage::Sawah).hash);
    }

    #[test]
    fn rawa_map_loads() {
        use crate::tuning::Stage;
        let m = map_for(Stage::Rawa);
        assert_eq!(m.bases.len(), 4, "4 spot");
        assert_eq!((m.spawn.x, m.spawn.z), (-50.0, 98.0));
        assert_eq!((m.boss.x, m.boss.z), (86.0, -50.0), "sarang di tepi kanan, menghadap barat");
        assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15);
        assert!(m.colliders.len() >= 100, "rintangan {}", m.colliders.len());
        assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "titik mulai bebas");
        assert!(!m.col_hit(m.boss.x, m.boss.z + 4.0, 1.7), "titik muncul ratu bebas");
        for b in &m.bases {
            assert!(!m.col_hit(b.x, b.z, 0.75), "titik spot bebas");
        }
        assert!(m.mud.is_empty());
        assert!(m.wall_between(87.0, -50.0, 102.0, -50.0), "pagar kayu belakang sarang menahan serangan");
        assert_ne!(m.hash, map_for(Stage::Gudang).hash);
    }

    #[test]
    fn beras_map_loads() {
        use crate::tuning::Stage;
        let m = map_for(Stage::Beras);
        assert_eq!(m.bases.len(), 4, "4 spot");
        assert_eq!((m.spawn.x, m.spawn.z), (-24.0, 98.0));
        assert_eq!((m.boss.x, m.boss.z), (-82.0, -24.0), "sarang di tepi kiri, menghadap timur");
        assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15);
        assert!(m.colliders.len() >= 100, "rintangan {}", m.colliders.len());
        assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "titik mulai bebas");
        assert!(!m.col_hit(m.boss.x, m.boss.z + 4.0, 1.7), "titik muncul ratu bebas");
        for b in &m.bases {
            assert!(!m.col_hit(b.x, b.z, 0.75), "titik spot bebas");
        }
        assert!(m.mud.is_empty());
        assert!(m.wall_between(-83.0, -24.0, -98.0, -24.0), "dinding karung belakang sarang menahan serangan");
        assert_ne!(m.hash, map_for(Stage::Rawa).hash);
    }

    #[test]
    fn maps_8_to_20_load() {
        use crate::tuning::Stage;
        // (stage, spawn, ratu, arah bukaan sarang)
        let list = [
            (Stage::Kandang, (20.0, 98.0), (84.0, -84.0), 'W'),
            (Stage::Malam, (-30.0, 98.0), (-20.0, -94.0), 'S'),
            (Stage::Sampah, (60.0, 98.0), (-84.0, -70.0), 'E'),
            (Stage::Bambu, (-64.0, 98.0), (52.0, -94.0), 'S'),
            (Stage::Tebu, (-10.0, 98.0), (86.0, -20.0), 'W'),
            (Stage::Pasar, (30.0, 98.0), (-36.0, -94.0), 'S'),
            (Stage::Kopi, (-10.0, 98.0), (-86.0, -40.0), 'E'),
            (Stage::Pantai, (-40.0, 98.0), (84.0, -84.0), 'W'),
            (Stage::Gua, (-56.0, 98.0), (26.0, -94.0), 'S'),
            (Stage::Kaktus, (10.0, 98.0), (86.0, -60.0), 'W'),
            (Stage::Sawit, (58.0, 98.0), (-86.0, -84.0), 'E'),
            (Stage::Kuil, (-20.0, 98.0), (-50.0, -94.0), 'S'),
            (Stage::Kawah, (24.0, 98.0), (88.0, -30.0), 'W'),
        ];
        let mut hashes = vec![map_for(Stage::Beras).hash.clone()];
        for (st, sp, bs, f) in list {
            let m = map_for(st);
            assert_eq!(m.bases.len(), 4, "{st:?}: 4 spot");
            assert_eq!((m.spawn.x, m.spawn.z), sp, "{st:?}");
            assert_eq!((m.boss.x, m.boss.z), bs, "{st:?}");
            assert!(m.box_spots.len() >= 100 && m.boxes.len() == 15, "{st:?}");
            assert!(m.colliders.len() >= 100, "{st:?}: rintangan {}", m.colliders.len());
            assert!(!m.col_hit(m.spawn.x, m.spawn.z, 0.75), "{st:?}: titik mulai bebas");
            assert!(!m.col_hit(m.boss.x, m.boss.z + 4.0, 1.7), "{st:?}: titik muncul ratu bebas");
            for b in &m.bases {
                assert!(!m.col_hit(b.x, b.z, 0.75), "{st:?}: titik spot bebas");
            }
            assert!(m.mud.is_empty());
            let (x, z) = bs;
            let behind = match f {
                'S' => m.wall_between(x, z - 1.0, x, z - 16.0),
                'E' => m.wall_between(x - 1.0, z, x - 16.0, z),
                _ => m.wall_between(x + 1.0, z, x + 16.0, z),
            };
            assert!(behind, "{st:?}: pagar belakang sarang menahan serangan");
            assert!(!hashes.contains(&m.hash), "{st:?}: hash unik");
            hashes.push(m.hash.clone());
        }
    }
}
