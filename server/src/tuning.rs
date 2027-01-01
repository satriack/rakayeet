//! Angka gameplay yang bisa diubah dari panel admin (tanpa deploy). Disimpan sebagai JSON
//! berversi di tabel `game_config`; versi terbaru aktif dan langsung dipakai game loop.

use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnemyTuning {
    pub hp: f32,
    pub dmg: f32,
    pub spd: f32,
    /// Jarak serang (m).
    pub rng: f32,
    /// Jarak mulai mengejar pemain (m).
    pub aggro: f32,
}

impl Default for EnemyTuning {
    fn default() -> Self {
        Self { hp: 510.0, /* ×30 (1 Jan 2027): angka damage & HP musuh dibesarkan supaya bonus % terlihat */ dmg: 6.0, spd: 4.6, rng: 1.9, aggro: 26.0 }
    }
}

/// Angka musuh & hadiah satu map. Map baru = tambah satu set (lihat `Stage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageTuning {
    pub sol: EnemyTuning,
    pub cap: EnemyTuning,
    pub boss: EnemyTuning,
    pub sol_per_base: u32,
    pub sol_center: u32,
    pub boss_escort: u32,
    pub max_alive: u32,
    pub cap_giveup: f32,
    pub cap_leash: f32,
    /// EXP & coin per kill; angka berkoma dibulatkan ke atas tiap kill.
    pub exp_sol: f32,
    pub exp_cap: f32,
    pub exp_boss: f32,
    pub coin_sol: f32,
    pub coin_cap: f32,
    pub coin_boss: f32,
    /// Ratu: pengurang damage jurus (%).
    pub boss_musou_res: f32,
    /// Tahan knockback (%): musuh kecil & kapten/ratu (40% = terpental 60%).
    pub kb_res_sol: f32,
    pub kb_res_big: f32,
    /// Semua damage dari pemain berkurang segini (%).
    pub dmg_res: f32,
    /// Jumlah markas/spot yang harus diamankan sebelum ratu muncul (ditentukan layout map).
    pub bases: u32,
    /// Prajurit pemburu: jumlah titik acak & prajurit per titik (sekali bertemu mengejar terus, tanpa respawn).
    pub stalk_spots: u32,
    pub stalk_per_spot: u32,
    /// Lumpur (petak sawah): gerak pemain & musuh berkurang segini (%) selama di dalamnya; 0 = map tanpa lumpur.
    pub mud_hero_pct: f32,
    pub mud_enemy_pct: f32,
}

impl Default for StageTuning {
    /// Stage Taman (semut).
    fn default() -> Self {
        Self {
            sol: EnemyTuning::default(),
            cap: EnemyTuning { hp: 3570.0, /* HP prajurit 510 (17 × 30): kapten 7×, ratu 5× */ dmg: 30.0, spd: 5.0, rng: 2.8, aggro: 30.0 },
            boss: EnemyTuning { hp: 17850.0, dmg: 48.0, spd: 5.5, rng: 4.2, aggro: 999.0 },
            sol_per_base: 30, // jumlah semut +30% (25 Des): 23→30, 13→17, 29→38
            sol_center: 17,
            boss_escort: 38,
            max_alive: 400,
            cap_giveup: 34.0,
            cap_leash: 70.0,
            exp_sol: 1.0,
            exp_cap: 3.0,
            exp_boss: 11.0,
            coin_sol: 10.0,
            coin_cap: 30.0,
            coin_boss: 250.0,
            boss_musou_res: 15.0,
            kb_res_sol: 0.0,
            kb_res_big: 40.0,
            dmg_res: 0.0,
            bases: 3,
            stalk_spots: 9,
            stalk_per_spot: 5,
            mud_hero_pct: 0.0,
            mud_enemy_pct: 0.0,
        }
    }
}

impl StageTuning {
    /// Stage Perumahan Los Angeles (kecoa): map ke-2, diturunkan dari Taman (lihat `derived`).
    pub fn perumahan() -> Self {
        Self::derived(1)
    }

    /// Stage Kebun Bunga (tawon): map ke-3, diturunkan dari Perumahan dengan aturan yang sama (25 Des 2026).
    pub fn kebun() -> Self {
        Self::derived(2)
    }

    /// Stage Sawah "Rice Field" (wereng & belalang): map ke-4, diturunkan dari Kebun dengan aturan yang sama;
    /// lumpur memperlambat pemain 15% & musuh 7% (keputusan user 31 Des 2026).
    pub fn sawah() -> Self {
        Self { mud_hero_pct: 15.0, mud_enemy_pct: 7.0, ..Self::derived(3) }
    }

    /// Stage Gudang Kayu "Lumber Yard" (rayap & kumbang tanduk): map ke-5, diturunkan dari Sawah dengan aturan yang sama;
    /// tanpa mekanik khusus (keputusan user 31 Des 2026).
    pub fn gudang() -> Self {
        Self::derived(4)
    }

    /// Stage Rawa "Swamp" (nyamuk): map ke-6, diturunkan dari Gudang Kayu dengan aturan yang sama; tanpa mekanik khusus.
    pub fn rawa() -> Self {
        Self::derived(5)
    }

    /// Stage Gudang Beras "Granary" (kumbang beras): map ke-7, diturunkan dari Rawa dengan aturan yang sama; tanpa mekanik khusus.
    pub fn beras() -> Self {
        Self::derived(6)
    }

    /// Stage Kandang Ayam (kutu) "Chicken Coop": map ke-8, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn kandang() -> Self {
        Self::derived(7)
    }

    /// Stage Taman Malam (kunang-kunang) "Night Garden": map ke-9, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn malam() -> Self {
        Self::derived(8)
    }

    /// Stage Tempat Sampah (lalat) "Junkyard": map ke-10, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn sampah() -> Self {
        Self::derived(9)
    }

    /// Stage Hutan Bambu (kepik busuk) "Bamboo Grove": map ke-11, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn bambu() -> Self {
        Self::derived(10)
    }

    /// Stage Kebun Tebu (semut api) "Sugarcane Field": map ke-12, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn tebu() -> Self {
        Self::derived(11)
    }

    /// Stage Pasar Tradisional (lalat buah) "Traditional Market": map ke-13, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn pasar() -> Self {
        Self::derived(12)
    }

    /// Stage Kebun Kopi (kutu daun) "Coffee Plantation": map ke-14, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn kopi() -> Self {
        Self::derived(13)
    }

    /// Stage Pantai (kepiting pasir) "Beach": map ke-15, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn pantai() -> Self {
        Self::derived(14)
    }

    /// Stage Gua Kapur (jangkrik gua) "Limestone Cave": map ke-16, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn gua() -> Self {
        Self::derived(15)
    }

    /// Stage Kebun Kaktus (kalajengking) "Cactus Garden": map ke-17, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn kaktus() -> Self {
        Self::derived(16)
    }

    /// Stage Kebun Sawit (kumbang sawit) "Palm Oil Estate": map ke-18, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn sawit() -> Self {
        Self::derived(17)
    }

    /// Stage Kuil Tua (semut hitam) "Old Temple": map ke-19, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn kuil() -> Self {
        Self::derived(18)
    }

    /// Stage Kawah Gunung (semut lava) "Volcano Crater": map ke-20, diturunkan dengan aturan yang sama; tanpa mekanik khusus.
    pub fn kawah() -> Self {
        Self::derived(19)
    }

    /// Map ke-`i` (0 = Taman): aturan `next_from` diulang `i` kali dari Taman, lalu
    /// damage pemain ke musuh berkurang 1% tiap 3 map (map 1–3 0%, 4–6 1%, ...), berhenti di 5% mulai map 16 (1 Jan 2027), dan
    /// tahan knockback +1 poin tiap 5 map (map 1–5 +0, 6–10 +1, ...) (keputusan user 25 Des 2026).
    fn derived(i: u32) -> Self {
        let base = Self::default();
        let mut t = base.clone();
        for _ in 0..i {
            t = Self::next_from(&t);
        }
        t.dmg_res = base.dmg_res + (i / 3).min(5) as f32;
        t.kb_res_sol = base.kb_res_sol + (i / 5) as f32;
        t.kb_res_big = base.kb_res_big + (i / 5) as f32;
        t
    }

    /// Satu langkah ke map berikutnya: HP prajurit ×1,17, kapten 7× prajurit, ratu 5× kapten (24 Des);
    /// damage semua pangkat ×1,13 (25 Des); gerak ×1,02; EXP ×1,17 & coin ×1,07 dibulatkan ke atas;
    /// jumlah musuh kecil +5 per posisi; batas hidup bersamaan tetap 400; 4 spot sebelum ratu muncul.
    fn next_from(t: &Self) -> Self {
        let t = t.clone();
        let up = |e: EnemyTuning| EnemyTuning { dmg: e.dmg * 1.13, spd: e.spd * 1.02, ..e };
        let n = |v: u32| v + 5;
        let sol = EnemyTuning { hp: t.sol.hp * 1.17, ..up(t.sol) };
        let cap = EnemyTuning { hp: sol.hp * 7.0, ..up(t.cap) };
        let boss = EnemyTuning { hp: cap.hp * 5.0, ..up(t.boss) };
        Self {
            sol,
            cap,
            boss,
            sol_per_base: n(t.sol_per_base),
            sol_center: n(t.sol_center),
            boss_escort: n(t.boss_escort),
            exp_sol: (t.exp_sol * 1.17).ceil(),
            exp_cap: (t.exp_cap * 1.17).ceil(),
            exp_boss: (t.exp_boss * 1.17).ceil(),
            coin_sol: (t.coin_sol * 1.07).ceil(),
            coin_cap: (t.coin_cap * 1.07).ceil(),
            coin_boss: (t.coin_boss * 1.07).ceil(),
            bases: 4,
            ..t
        }
    }
}

/// Map yang bisa dimainkan; urutan = urutan unlock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    #[default]
    Taman,
    Perumahan,
    Kebun,
    Sawah,
    Gudang,
    Rawa,
    Beras,
    Kandang,
    Malam,
    Sampah,
    Bambu,
    Tebu,
    Pasar,
    Kopi,
    Pantai,
    Gua,
    Kaktus,
    Sawit,
    Kuil,
    Kawah,
}

impl Stage {
    pub const ALL: [Stage; 20] = [Stage::Taman, Stage::Perumahan, Stage::Kebun, Stage::Sawah, Stage::Gudang, Stage::Rawa, Stage::Beras, Stage::Kandang, Stage::Malam, Stage::Sampah, Stage::Bambu, Stage::Tebu, Stage::Pasar, Stage::Kopi, Stage::Pantai, Stage::Gua, Stage::Kaktus, Stage::Sawit, Stage::Kuil, Stage::Kawah];
    pub fn id(self) -> u8 {
        self as u8
    }
    pub fn from_id(i: u8) -> Option<Stage> {
        Self::ALL.get(i as usize).copied()
    }
    /// Sudah ada layout map-nya (bisa dimainkan).
    pub fn playable(self) -> bool {
        matches!(self, Stage::Taman | Stage::Perumahan | Stage::Kebun | Stage::Sawah | Stage::Gudang | Stage::Rawa | Stage::Beras | Stage::Kandang | Stage::Malam | Stage::Sampah | Stage::Bambu | Stage::Tebu | Stage::Pasar | Stage::Kopi | Stage::Pantai | Stage::Gua | Stage::Kaktus | Stage::Sawit | Stage::Kuil | Stage::Kawah)
    }
    pub fn name(self) -> &'static str {
        match self {
            Stage::Taman => "Park",
            Stage::Perumahan => "Suburbs",
            Stage::Kebun => "Flower Farm",
            Stage::Sawah => "Rice Field",
            Stage::Gudang => "Lumber Yard",
            Stage::Rawa => "Swamp",
            Stage::Beras => "Granary",
            Stage::Kandang => "Chicken Coop",
            Stage::Malam => "Night Garden",
            Stage::Sampah => "Junkyard",
            Stage::Bambu => "Bamboo Grove",
            Stage::Tebu => "Sugarcane Field",
            Stage::Pasar => "Traditional Market",
            Stage::Kopi => "Coffee Plantation",
            Stage::Pantai => "Beach",
            Stage::Gua => "Limestone Cave",
            Stage::Kaktus => "Cactus Garden",
            Stage::Sawit => "Palm Oil Estate",
            Stage::Kuil => "Old Temple",
            Stage::Kawah => "Volcano Crater",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TalentCfg {
    pub amt: f32,
    pub max: u32,
    pub base: f32,
    pub g: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    // ---- karakter utama
    pub hero_max_hp: f32,
    /// Poin status per naik level & efek tiap poin.
    pub stat_per_level: u32,
    pub st_hp: f32,
    /// Poin Damage (Info Karakter): +% damage per poin (pengali semua serangan, termasuk talent Combat).
    pub st_dmg_pct: f32,
    /// Poin Damage dihitung per detik: serangan yang lebih sering dari ini (dtk) mendapat flat × (jeda ÷ ini).
    pub flat_ref_s: f32,
    /// Defense dasar karakter (senjata tidak lagi memberi defense).
    pub hero_def: f32,
    /// Poin Defense: +% defense karakter per poin.
    pub st_def: f32,
    /// Persen per poin.
    pub st_spd: f32,
    pub st_aspd: f32,
    /// Damage minimal yang tetap masuk walau defense besar.
    pub min_dmg_taken: f32,
    pub dash_cd: f32,
    pub dash_dmg: f32,
    // ---- talent (beli pakai coin). Urutan: Combat, Nimble, Fortify, Aegis, Fleet, Lethal.
    /// Besar efek per poin: damage flat, −% jeda, +HP, +defense, +m/dtk jalan, +% area serang.
    pub tl_cmb_amt: f32,
    pub tl_nim_amt: f32,
    pub tl_fort_amt: f32,
    pub tl_aeg_amt: f32,
    pub tl_fleet_amt: f32,
    pub tl_leth_amt: f32,
    pub tl_cmb_max: u32,
    pub tl_nim_max: u32,
    pub tl_fort_max: u32,
    pub tl_aeg_max: u32,
    pub tl_fleet_max: u32,
    pub tl_leth_max: u32,
    /// Biaya poin ke-n (n dari 1) = base × (1 + g%)^(n−1).
    pub tl_cmb_base: f32,
    pub tl_nim_base: f32,
    pub tl_fort_base: f32,
    pub tl_aeg_base: f32,
    pub tl_fleet_base: f32,
    pub tl_leth_base: f32,
    pub tl_cmb_g: f32,
    pub tl_nim_g: f32,
    pub tl_fort_g: f32,
    pub tl_aeg_g: f32,
    pub tl_fleet_g: f32,
    pub tl_leth_g: f32,
    /// Selisih maksimal antar talent (dinormalisasi ke skala 100 poin, mis. maks 10 → ×10).
    pub tl_gap: u32,
    pub tl_reset_cost: u32,
    /// Reset mengembalikan % ini dari coin yang sudah dipakai untuk talent.
    pub tl_refund_pct: f32,
    pub dash_stun: f32,
    /// Kebal tambahan sesudah dash selesai (detik).
    pub dash_grace: f32,
    pub dash_stun_boss: f32,
    pub musou_dmg: f32,
    /// Durasi jurus dasar & jeda antar pukulan jurus (detik).
    pub musou_t: f32,
    pub musou_tick: f32,
    /// Tambahan durasi jurus per orb di senjata: × (level orb + 1).
    pub musou_orb_t: f32,
    pub musou_radius: f32,
    /// Dorongan musou ke musuh per denyut (dulu 9; −5% 24 Des supaya ratu tidak cepat terlempar keluar radius).
    pub musou_kb: f32,
    pub hit_stun: f32,
    pub hit_stun_boss: f32,
    pub heal_box: f32,
    pub heal_small: f32,
    /// % pengurangan kecepatan musuh kena panah/peluru
    pub ranged_slow_pct: f32,
    pub ranged_slow_t: f32,
    /// Isi bar musou per poin damage yang masuk (setara tier Kayu)
    pub musou_per_dmg: f32,
    /// % dari damage yang diterima yang mengisi musou
    pub musou_hurt_sol: f32,
    pub musou_hurt_big: f32,
    /// Damage combo per senjata jarak dekat [tombak, pedang, gada, kapak] × [serang 1..4].
    pub weapon_dmg: [[f32; 4]; 4],
    /// Pengali damage per tier [Plastik, Kayu, Batu, Perunggu, Perak, Emas].
    pub tier_mul: [f32; 6],
    pub bow_dmg: [f32; 6],
    pub bow_cd: [f32; 6],
    /// Gatling: DPS dibanding panah tier yang sama (mis. 0,91 = 91%). Damage satu rentetan
    /// = damage panah × rasio × `gun_cd_mul`, dibagi rata ke `GUN_BURST` peluru.
    pub gun_ratio: [f32; 6],
    /// Gatling: jeda serang antar rentetan = jeda panah × pengali ini (bisa dipercepat orb/talent/poin).
    pub gun_cd_mul: f32,
    /// Sebaran damage gatling per rentetan: [bawah %, atas %] dari damage dasar (undian merata).
    pub gun_dmg_var: [f32; 2],
    /// Sebaran damage panah per tembakan: [bawah %, atas %].
    pub bow_dmg_var: [f32; 2],
    /// Jangkauan tiap pukulan combo (m) [senjata][pukulan].
    pub melee_range: [[f32; 4]; 4],
    /// Jarak terpental semut per pukulan (m) [senjata][pukulan]; kapten & ratu ×0,6.
    pub melee_kb_m: [[f32; 4]; 4],
    /// Tambahan knockback jarak dekat per tier (m) di tiap pukulan: + nilai × indeks tier (Plastik 0 … Crystal 5).
    pub melee_kb_tier: f32,
    /// Knockback panah & peluru gatling (m) di tier Plastik.
    pub bow_kb_m: f32,
    pub gun_kb_m: f32,
    /// Tambahan knockback panah & gatling per tier (m).
    pub ranged_kb_tier: f32,
    /// Jeda antar pukulan combo per tier (dtk).
    pub combo_gap: [f32; 6],
    /// Jeda setelah pukulan ke-4 per tier (dtk).
    pub combo_rec: [f32; 6],
    pub bow_range: [f32; 6],
    pub gun_range: [f32; 6],
    /// Radius sebaran peluru di ujung (m).
    pub gun_spread: [f32; 6],

    // ---- buff kotak & hadiah
    pub buff_atk_t: f32,
    pub buff_def_t: f32,
    /// Bobot isi kotak hadiah acak (bukan kotak heal).
    pub box_w_def: f32,
    pub box_w_atk: f32,
    pub box_w_heal: f32,
    pub box_w_orb: f32,
    /// % peluang dapat senjata per tier saat menang (per pemain).
    pub drop_tier_pct: [f32; 6],
    /// Kapasitas tas per jenis: senjata & orb (orb yang sudah ditempa ke senjata tidak dihitung).
    pub inv_max_weapon: u32,
    pub inv_max_orb: u32,

    // ---- orb tertempa: efek TOTAL bila senjata berisi 1..10 orb sejenis (indeks = jumlah − 1).
    // Level orb tidak memengaruhi efek, hanya peluang tempa.
    pub fx_crimson: [f32; 10],
    pub fx_violet_melee: [f32; 10],
    pub fx_violet_bow: [f32; 10],
    pub fx_violet_gun: [f32; 10],
    pub fx_solaris: [f32; 10],
    /// Verdant: +% dari defense senjata.
    pub fx_verdant: [f32; 10],
    /// Defense dasar senjata (diundi bilangan bulat saat didapat): [min, maks] per tier, jarak dekat & jauh.
    pub def_melee: [[f32; 2]; 6],
    pub def_ranged: [[f32; 2]; 6],
    /// Defense = % potongan damage langsung, dibatasi segini.
    pub def_cap: f32,
    /// Buff pertahanan (kotak): potong damage langsung segini %.
    pub buff_def_pct: f32,
    pub fx_azure: [f32; 10],
    pub fx_indigo: [f32; 10],
    /// Jeda serangan tidak boleh di bawah % ini dari aslinya.
    pub orb_min_delay_pct: f32,
    /// Biaya & peluang upgrade +N → +N+1 (indeks N).
    pub orb_up_cost: [u32; 7],
    pub orb_up_ok: [f32; 7],
    pub orb_up_both: [f32; 7],
    pub orb_up_one: [f32; 7],
    /// Tempa orb ke senjata: biaya coin (selalu hangus).
    pub forge_cost: u32,
    /// Peluang berhasil (%) bila senjata sudah berisi n orb (indeks n = 0..9), memakai orb +0 / orb +7.
    pub forge_ok0: [f32; 10],
    pub forge_ok7: [f32; 10],
    /// Posisi orb +0..+7 di antara `forge_ok0` (0) dan `forge_ok7` (1).
    pub forge_lvl_w: [f32; 8],
    /// Pembagian sisa peluang (%): [gagal, orb pecah, senjata pecah, keduanya pecah], total 100.
    pub forge_split: [f32; 4],
    /// Harga toko: senjata per tier & item Pelepas Orb.
    pub shop_weapon_price: [u32; 6],
    pub remover_price: u32,
    /// Tower ketapel bambu (harga, stat per level, peluang upgrade).
    pub tower: crate::tower::TowerTuning,
    // ---- level & EXP
    pub level_max: u8,
    pub lv_hp: f32,
    pub lv_dmg: f32,
    pub lv_mus_dmg: f32,
    pub lv_dash_dmg: f32,
    /// Jeda dash berkurang segini (detik, tetap) tiap naik 1 level di atas Lv 1.
    pub lv_dash_cd: f32,
    pub lv_dash_stun: f32,
    pub lv_spd: f32,
    pub exp_win: u32,
    pub exp_lose: u32,
    /// Kurva EXP: ke level 2 = `exp_lv2`, lalu + `exp_easy_step` per level sampai `exp_easy_until`
    /// (fase mudah). Ke level `exp_easy_until + 1` = `exp_hard_first`, lalu naik `exp_hard_pct` % per level.
    pub exp_lv2: u32,
    pub exp_easy_step: u32,
    pub exp_easy_until: u8,
    pub exp_hard_first: u32,
    pub exp_hard_pct: f32,
    /// Indigo: tambahan durasi slow (detik) bila berisi 1..10 Indigo.
    pub fx_indigo_t: [f32; 10],
    // ---- musuh & hadiah per map (stage)
    pub taman: StageTuning,
    pub perumahan: StageTuning,
    pub kebun: StageTuning,
    pub sawah: StageTuning,
    pub gudang: StageTuning,
    pub rawa: StageTuning,
    pub beras: StageTuning,
    pub kandang: StageTuning,
    pub malam: StageTuning,
    pub sampah: StageTuning,
    pub bambu: StageTuning,
    pub tebu: StageTuning,
    pub pasar: StageTuning,
    pub kopi: StageTuning,
    pub pantai: StageTuning,
    pub gua: StageTuning,
    pub kaktus: StageTuning,
    pub sawit: StageTuning,
    pub kuil: StageTuning,
    pub kawah: StageTuning,
}

/// Total efek Crimson (%) bila senjata berisi 1..10 Crimson (aturan user 30 Des 2026): 5, 11, 19,
/// lalu tiap selisih minimal +2 dari selisih sebelumnya, dinaikkan ke bilangan prima terdekat.
pub const PRIME_FX: [f32; 10] = [5.0, 11.0, 19.0, 29.0, 41.0, 59.0, 79.0, 101.0, 127.0, 157.0];

/// Deret `PRIME_FX` × `k`, dibulatkan 3 desimal.
fn fx_scaled(k: f32) -> [f32; 10] {
    PRIME_FX.map(|v| (v * k * 1000.0).round() / 1000.0)
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            hero_max_hp: 1000.0,
            stat_per_level: 2,
            st_hp: 100.0,
            st_dmg_pct: 0.5,
            hero_def: 5.0,
            flat_ref_s: 0.6,
            st_def: 1.0,
            st_spd: 0.2,
            st_aspd: 0.2,
            min_dmg_taken: 2.0,
            dash_cd: 5.0,
            dash_dmg: 300.0,
            tl_cmb_amt: 7.5,
            tl_nim_amt: 0.15,
            tl_fort_amt: 100.0,
            tl_aeg_amt: 0.2,
            tl_fleet_amt: 0.2,
            tl_leth_amt: 2.0,
            tl_cmb_max: 100,
            tl_nim_max: 100,
            tl_fort_max: 100,
            tl_aeg_max: 100,
            tl_fleet_max: 10,
            tl_leth_max: 10,
            tl_cmb_base: 10000.0,
            tl_nim_base: 10000.0,
            tl_fort_base: 7500.0,
            tl_aeg_base: 12500.0,
            tl_fleet_base: 12500.0,
            tl_leth_base: 10000.0,
            tl_cmb_g: 2.5,
            tl_nim_g: 2.5,
            tl_fort_g: 2.5,
            tl_aeg_g: 2.5,
            tl_fleet_g: 35.0,
            tl_leth_g: 35.0,
            tl_gap: 20,
            tl_reset_cost: 1_000_000,
            tl_refund_pct: 20.0,
            dash_stun: 0.2,
            dash_grace: 0.15,
            dash_stun_boss: 0.2,
            musou_dmg: 210.0,
            musou_t: 2.0,
            musou_tick: 0.1,
            musou_orb_t: 0.1,
            musou_radius: 7.5,
            musou_kb: 8.55,
            hit_stun: 0.225,
            hit_stun_boss: 0.225,
            heal_box: 0.2,
            heal_small: 0.1,
            ranged_slow_pct: 10.0,
            ranged_slow_t: 0.3,
            musou_per_dmg: 0.0015,
            musou_hurt_sol: 5.0,
            musou_hurt_big: 10.0,
            // damage pemain ×30 (1 Jan 2027), seimbang dengan HP musuh ×30
            weapon_dmg: [
                [600.0, 600.0, 960.0, 1380.0],
                [570.0, 570.0, 780.0, 1260.0],
                [900.0, 900.0, 1320.0, 1920.0],
                [960.0, 960.0, 1200.0, 2280.0],
            ],
            tier_mul: [1.0, 1.1, 1.22, 1.45, 1.71, 1.9],
            bow_dmg: [180.0, 192.0, 207.0, 223.434, 281.529, 351.732],
            gun_dmg_var: [-5.0, 5.0],
            bow_dmg_var: [-8.0, 3.0],
            bow_cd: [0.7, 0.6, 0.55, 0.5, 0.45, 0.4],
            gun_ratio: [0.91, 0.916, 0.922, 0.928, 0.934, 0.94],
            gun_cd_mul: 0.5,
            melee_range: [[4.0, 4.3, 4.4, 3.8], [3.2, 3.2, 3.4, 3.7], [3.0, 3.0, 3.0, 4.2], [3.5, 3.5, 4.0, 3.2]],
            // −40% dari nilai awal (keputusan user 31 Des 2026).
            melee_kb_m: [[0.25, 0.25, 0.45, 0.65], [0.25, 0.25, 0.3, 0.5], [0.5, 0.5, 0.6, 0.75], [0.4, 0.4, 0.5, 0.7]],
            // Tier lebih tinggi terpental lebih jauh (keputusan user 31 Des 2026).
            melee_kb_tier: 0.03,
            bow_kb_m: 0.15,
            gun_kb_m: 0.10,
            ranged_kb_tier: 0.01,
            combo_gap: [0.25, 0.2, 0.16, 0.12, 0.08, 0.05],
            combo_rec: [0.6, 0.5, 0.42, 0.34, 0.26, 0.18],
            bow_range: [10.925, 12.65, 14.375, 16.1, 17.825, 19.55],
            gun_range: [6.0, 7.0, 8.0, 9.0, 10.0, 11.0],
            gun_spread: [1.2733, 1.498, 1.7227, 1.9474, 2.1721, 2.3968],
            buff_atk_t: 45.0,
            buff_def_t: 45.0,
            box_w_def: 15.0,
            box_w_atk: 15.0,
            box_w_heal: 25.0,
            box_w_orb: 45.0,
            drop_tier_pct: [23.0, 11.0, 0.0, 0.0, 0.0, 0.0],
            inv_max_weapon: 50,
            inv_max_orb: 250,
            // deret prima user (30 Des): 5, 11, 19, ... ; jenis lain = deret ini × faktor
            fx_crimson: PRIME_FX,
            fx_violet_melee: fx_scaled(0.3),
            fx_violet_bow: fx_scaled(0.3),
            fx_violet_gun: fx_scaled(0.3),
            fx_solaris: fx_scaled(0.2),
            fx_verdant: fx_scaled(0.2),
            def_melee: [[3.0, 6.0], [7.0, 11.0], [12.0, 17.0], [18.0, 24.0], [25.0, 32.0], [33.0, 41.0]],
            def_ranged: [[2.0, 3.0], [4.0, 5.0], [6.0, 8.0], [9.0, 12.0], [13.0, 16.0], [17.0, 20.0]],
            def_cap: 75.0,
            buff_def_pct: 10.0,
            fx_azure: fx_scaled(0.6),
            // total slow (dasar 10% + Indigo): 5 orb = 25%, 10 orb = 55%; bertingkat mengikuti deret prima (pangkat 0,818)
            fx_indigo: [2.68, 5.11, 7.99, 11.3, 15.0, 20.2, 25.65, 31.37, 37.83, 45.0],
            orb_min_delay_pct: 40.0,
            orb_up_cost: [2500, 5000, 10000, 20000, 40000, 80000, 160000],
            orb_up_ok: [83.0, 73.0, 61.0, 47.0, 23.0, 11.0, 5.0],
            orb_up_both: [1.0, 5.0, 7.0, 9.0, 5.0, 7.0, 9.0],
            orb_up_one: [2.0, 7.0, 11.0, 17.0, 19.0, 23.0, 29.0],
            forge_cost: 5000,
            forge_ok0: [90.0, 75.0, 61.0, 48.0, 36.0, 26.0, 17.0, 10.0, 5.0, 3.0],
            forge_ok7: [95.0, 95.0, 94.0, 93.0, 92.0, 91.0, 89.0, 88.0, 86.0, 85.0],
            forge_lvl_w: [0.0, 0.1, 0.2, 0.3, 0.45, 0.6, 0.8, 1.0],
            forge_split: [60.0, 25.0, 10.0, 5.0],
            shop_weapon_price: [10_000, 50_000, 250_000, 1_000_000, 3_000_000, 8_000_000],
            remover_price: 20_000,
            tower: Default::default(),
            level_max: 50,
            lv_hp: 0.02,
            lv_dmg: 0.005,
            lv_mus_dmg: 0.02,
            lv_dash_dmg: 0.02,
            lv_dash_cd: 0.025,
            lv_dash_stun: 0.10,
            lv_spd: 0.0015,
            exp_win: 3,
            exp_lose: 0,
            exp_lv2: 500,
            exp_easy_step: 331,
            exp_easy_until: 10,
            exp_hard_first: 10_000,
            exp_hard_pct: 17.0,
            fx_indigo_t: fx_scaled(0.001),
            taman: StageTuning::default(),
            perumahan: StageTuning::perumahan(),
            kebun: StageTuning::kebun(),
            sawah: StageTuning::sawah(),
            gudang: StageTuning::gudang(),
            rawa: StageTuning::rawa(),
            beras: StageTuning::beras(),
            kandang: StageTuning::kandang(),
            malam: StageTuning::malam(),
            sampah: StageTuning::sampah(),
            bambu: StageTuning::bambu(),
            tebu: StageTuning::tebu(),
            pasar: StageTuning::pasar(),
            kopi: StageTuning::kopi(),
            pantai: StageTuning::pantai(),
            gua: StageTuning::gua(),
            kaktus: StageTuning::kaktus(),
            sawit: StageTuning::sawit(),
            kuil: StageTuning::kuil(),
            kawah: StageTuning::kawah(),
        }
    }
}

impl Tuning {
    pub fn stage(&self, s: Stage) -> &StageTuning {
        match s {
            Stage::Taman => &self.taman,
            Stage::Perumahan => &self.perumahan,
            Stage::Kebun => &self.kebun,
            Stage::Sawah => &self.sawah,
            Stage::Gudang => &self.gudang,
            Stage::Rawa => &self.rawa,
            Stage::Beras => &self.beras,
            Stage::Kandang => &self.kandang,
            Stage::Malam => &self.malam,
            Stage::Sampah => &self.sampah,
            Stage::Bambu => &self.bambu,
            Stage::Tebu => &self.tebu,
            Stage::Pasar => &self.pasar,
            Stage::Kopi => &self.kopi,
            Stage::Pantai => &self.pantai,
            Stage::Gua => &self.gua,
            Stage::Kaktus => &self.kaktus,
            Stage::Sawit => &self.sawit,
            Stage::Kuil => &self.kuil,
            Stage::Kawah => &self.kawah,
        }
    }

    /// Baca config tersimpan. Config lama (sebelum ada stage) menyimpan angka musuh di atas;
    /// angka itu dipindah ke `taman` supaya tidak hilang.
    pub fn from_json(v: serde_json::Value) -> Result<Tuning, serde_json::Error> {
        let mut v = v;
        if let Some(o) = v.as_object_mut() {
            if !o.contains_key("taman") {
                const OLD: [&str; 16] = ["sol", "cap", "boss", "sol_per_base", "sol_center", "boss_escort", "max_alive", "cap_giveup", "cap_leash",
                    "exp_sol", "exp_cap", "exp_boss", "coin_sol", "coin_cap", "coin_boss", "boss_musou_res"];
                let mut t = serde_json::Map::new();
                for k in OLD {
                    if let Some(x) = o.remove(k) {
                        t.insert(k.into(), x);
                    }
                }
                if !t.is_empty() {
                    o.insert("taman".into(), serde_json::Value::Object(t));
                }
            }
        }
        serde_json::from_value(v)
    }

    /// Gatling tier `ti`: jeda nominal antar rentetan (dtk), sebelum orb/talent/poin.
    /// Dorongan awal knockback panah/gatling dari jarak terpental (m) + tambahan per tier.
    /// Gesekan e^-6t: jarak = v0/6 dan v0 = kb/2, jadi kb = jarak × 12.
    pub fn ranged_kb(&self, base_m: f32, ti: usize) -> f32 {
        (base_m + self.ranged_kb_tier * ti.min(5) as f32) * 12.0
    }

    pub fn gun_cd(&self, ti: usize) -> f32 {
        self.bow_cd[ti.min(5)] * self.gun_cd_mul
    }

    /// Gatling tier `ti`: damage dasar satu rentetan (semua peluru), sebelum undian & bonus.
    pub fn gun_vol_dmg(&self, ti: usize) -> f32 {
        let ti = ti.min(5);
        self.bow_dmg[ti] * self.gun_ratio[ti] * self.gun_cd_mul
    }

    /// Rentang defense dasar senjata `ci` (0..3 dekat, 4..5 jauh) tier `ti`.
    /// Angka talent ke-`i` (lihat `talents::KEYS`).
    pub fn talent(&self, i: usize) -> TalentCfg {
        let (amt, max, base, g) = match i {
            0 => (self.tl_cmb_amt, self.tl_cmb_max, self.tl_cmb_base, self.tl_cmb_g),
            1 => (self.tl_nim_amt, self.tl_nim_max, self.tl_nim_base, self.tl_nim_g),
            2 => (self.tl_fort_amt, self.tl_fort_max, self.tl_fort_base, self.tl_fort_g),
            3 => (self.tl_aeg_amt, self.tl_aeg_max, self.tl_aeg_base, self.tl_aeg_g),
            4 => (self.tl_fleet_amt, self.tl_fleet_max, self.tl_fleet_base, self.tl_fleet_g),
            _ => (self.tl_leth_amt, self.tl_leth_max, self.tl_leth_base, self.tl_leth_g),
        };
        TalentCfg { amt, max, base, g }
    }

    pub fn def_range(&self, ci: u8, ti: u8) -> [f32; 2] {
        let r = if ci < 4 { &self.def_melee } else { &self.def_ranged };
        r[(ti as usize).min(5)]
    }

    /// Undi defense dasar (bilangan bulat dalam rentang) dengan `r` ∈ [0, 1).
    pub fn roll_def(&self, ci: u8, ti: u8, r: f32) -> f32 {
        let [lo, hi] = self.def_range(ci, ti);
        (lo + (r * (hi - lo + 1.0)).floor()).min(hi)
    }

    /// Kapasitas tas untuk jenis barang `kind` (0 senjata, 1 orb).
    pub fn inv_cap(&self, kind: i16) -> u32 {
        if kind == 0 { self.inv_max_weapon } else { self.inv_max_orb }
    }

    /// Semua angka harus masuk akal; daftar error lengkap (per field) supaya mudah diperbaiki di panel.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut e = Vec::new();
        let mut x: Vec<String> = Vec::new();
        let mut chk = |name: &str, v: f32, lo: f32, hi: f32| {
            if !v.is_finite() || v < lo || v > hi {
                e.push(format!("{name}: harus {lo}–{hi}"));
            }
        };
        chk("hero_max_hp", self.hero_max_hp, 1.0, 60000.0);
        chk("dash_cd", self.dash_cd, 0.2, 120.0);
        chk("dash_dmg", self.dash_dmg, 0.0, 100000.0);
        chk("dash_stun", self.dash_stun, 0.0, 10.0);
        chk("dash_stun_boss", self.dash_stun_boss, 0.0, 10.0);
        chk("musou_dmg", self.musou_dmg, 0.0, 100000.0);
        chk("musou_t", self.musou_t, 0.5, 10.0);
        chk("musou_tick", self.musou_tick, 0.03, 1.0);
        chk("musou_orb_t", self.musou_orb_t, 0.0, 1.0);
        chk("musou_kb", self.musou_kb, 0.0, 100.0);
        chk("melee_kb_tier", self.melee_kb_tier, 0.0, 2.0);
        chk("bow_kb_m", self.bow_kb_m, 0.0, 20.0);
        chk("gun_kb_m", self.gun_kb_m, 0.0, 20.0);
        chk("ranged_kb_tier", self.ranged_kb_tier, 0.0, 2.0);
        chk("musou_radius", self.musou_radius, 1.0, 40.0);
        chk("hit_stun", self.hit_stun, 0.0, 5.0);
        chk("hit_stun_boss", self.hit_stun_boss, 0.0, 5.0);
        chk("heal_box", self.heal_box, 0.0, 1.0);
        chk("heal_small", self.heal_small, 0.0, 1.0);
        chk("ranged_slow_pct", self.ranged_slow_pct, 0.0, 100.0);
        chk("ranged_slow_t", self.ranged_slow_t, 0.0, 10.0);
        chk("musou_per_dmg", self.musou_per_dmg, 0.0, 100.0);
        chk("musou_hurt_sol", self.musou_hurt_sol, 0.0, 1000.0);
        chk("musou_hurt_big", self.musou_hurt_big, 0.0, 1000.0);
        for (w, row) in self.weapon_dmg.iter().enumerate() {
            for (i, v) in row.iter().enumerate() {
                chk(&format!("weapon_dmg[{w}][{i}]"), *v, 0.0, 100000.0);
            }
        }
        for i in 0..6 {
            chk(&format!("tier_mul[{i}]"), self.tier_mul[i], 0.0, 100.0);
            chk(&format!("bow_dmg[{i}]"), self.bow_dmg[i], 0.0, 100000.0);
            chk(&format!("bow_cd[{i}]"), self.bow_cd[i], 0.05, 10.0);
            chk(&format!("gun_ratio[{i}]"), self.gun_ratio[i], 0.0, 10.0);
        }
        chk("gun_cd_mul", self.gun_cd_mul, 0.05, 5.0);
        for (n, v) in [("gun_dmg_var", self.gun_dmg_var), ("bow_dmg_var", self.bow_dmg_var)] {
            chk(&format!("{n}[0]"), v[0], -90.0, 0.0);
            chk(&format!("{n}[1]"), v[1], 0.0, 500.0);
        }
        for w in 0..4 {
            for i in 0..4 {
                chk(&format!("melee_range[{w}][{i}]"), self.melee_range[w][i], 0.5, 20.0);
                chk(&format!("melee_kb_m[{w}][{i}]"), self.melee_kb_m[w][i], 0.0, 20.0);
            }
        }
        for i in 0..6 {
            chk(&format!("combo_gap[{i}]"), self.combo_gap[i], 0.0, 3.0);
            chk(&format!("combo_rec[{i}]"), self.combo_rec[i], 0.0, 5.0);
            chk(&format!("bow_range[{i}]"), self.bow_range[i], 1.0, 60.0);
            chk(&format!("gun_range[{i}]"), self.gun_range[i], 1.0, 60.0);
            chk(&format!("gun_spread[{i}]"), self.gun_spread[i], 0.0, 20.0);
            chk(&format!("drop_tier_pct[{i}]"), self.drop_tier_pct[i], 0.0, 100.0);
        }
        if self.drop_tier_pct.iter().sum::<f32>() > 100.0 {
            x.push("drop_tier_pct: total maksimal 100".into());
        }
        chk("buff_atk_t", self.buff_atk_t, 0.0, 600.0);
        chk("buff_def_t", self.buff_def_t, 0.0, 600.0);
        for (n, v) in [("box_w_def", self.box_w_def), ("box_w_atk", self.box_w_atk), ("box_w_heal", self.box_w_heal), ("box_w_orb", self.box_w_orb)] {
            chk(n, v, 0.0, 1000.0);
        }
        if self.box_w_def + self.box_w_atk + self.box_w_heal + self.box_w_orb <= 0.0 {
            x.push("box_w_*: total harus > 0".into());
        }
        chk("inv_max_weapon", self.inv_max_weapon as f32, 1.0, 5000.0);
        chk("inv_max_orb", self.inv_max_orb as f32, 1.0, 5000.0);
        for (n, a, hi) in [
            ("fx_crimson", &self.fx_crimson, 1000.0),
            ("fx_violet_melee", &self.fx_violet_melee, 90.0),
            ("fx_violet_bow", &self.fx_violet_bow, 90.0),
            ("fx_violet_gun", &self.fx_violet_gun, 90.0),
            ("fx_solaris", &self.fx_solaris, 300.0),
            ("fx_verdant", &self.fx_verdant, 500.0),
            ("fx_azure", &self.fx_azure, 1000.0),
            ("fx_indigo", &self.fx_indigo, 100.0),
            ("fx_indigo_t", &self.fx_indigo_t, 10.0),
        ] {
            for (i, v) in a.iter().enumerate() {
                chk(&format!("{n}[{i}]"), *v, 0.0, hi);
            }
        }
        chk("orb_min_delay_pct", self.orb_min_delay_pct, 5.0, 100.0);
        for i in 0..7 {
            chk(&format!("orb_up_cost[{i}]"), self.orb_up_cost[i] as f32, 0.0, 1e9);
            chk(&format!("orb_up_ok[{i}]"), self.orb_up_ok[i], 0.0, 100.0);
            chk(&format!("orb_up_both[{i}]"), self.orb_up_both[i], 0.0, 100.0);
            chk(&format!("orb_up_one[{i}]"), self.orb_up_one[i], 0.0, 100.0);
            if self.orb_up_ok[i] + self.orb_up_both[i] + self.orb_up_one[i] > 100.0 {
                x.push(format!("orb_up[{i}]: sukses + pecah keduanya + pecah satu maksimal 100"));
            }
        }
        chk("forge_cost", self.forge_cost as f32, 0.0, 1e9);
        chk("remover_price", self.remover_price as f32, 0.0, 1e9);
        for i in 0..10 {
            chk(&format!("forge_ok0[{i}]"), self.forge_ok0[i], 0.0, 100.0);
            chk(&format!("forge_ok7[{i}]"), self.forge_ok7[i], 0.0, 100.0);
            if self.forge_ok0[i] > self.forge_ok7[i] {
                x.push(format!("forge_ok0[{i}]: tidak boleh lebih besar dari forge_ok7[{i}]"));
            }
        }
        for (i, v) in self.forge_lvl_w.iter().enumerate() {
            chk(&format!("forge_lvl_w[{i}]"), *v, 0.0, 1.0);
        }
        for (i, v) in self.forge_split.iter().enumerate() {
            chk(&format!("forge_split[{i}]"), *v, 0.0, 100.0);
        }
        if (self.forge_split.iter().sum::<f32>() - 100.0).abs() > 0.01 {
            x.push("forge_split: gagal + orb pecah + senjata pecah + keduanya harus 100".into());
        }
        for (i, v) in self.shop_weapon_price.iter().enumerate() {
            chk(&format!("shop_weapon_price[{i}]"), *v as f32, 0.0, 1e10);
        }
        chk("dash_grace", self.dash_grace, 0.0, 2.0);
        chk("stat_per_level", self.stat_per_level as f32, 0.0, 100.0);
        chk("st_hp", self.st_hp, 0.0, 10000.0);
        chk("st_dmg_pct", self.st_dmg_pct, 0.0, 100.0);
        chk("hero_def", self.hero_def, 0.0, 95.0);
        for i in 0..crate::talents::N {
            let c = self.talent(i);
            let n = crate::talents::KEYS[i];
            chk(&format!("tl_{n}_amt"), c.amt, 0.0, 100000.0);
            chk(&format!("tl_{n}_max"), c.max as f32, 1.0, 1000.0);
            chk(&format!("tl_{n}_base"), c.base, 0.0, 1e9);
            chk(&format!("tl_{n}_g"), c.g, 0.0, 100.0);
        }
        chk("tl_gap", self.tl_gap as f32, 0.0, 1000.0);
        chk("tl_reset_cost", self.tl_reset_cost as f32, 0.0, 2e9);
        chk("tl_refund_pct", self.tl_refund_pct, 0.0, 100.0);
        chk("flat_ref_s", self.flat_ref_s, 0.05, 10.0);
        chk("st_def", self.st_def, 0.0, 100.0);
        chk("def_cap", self.def_cap, 0.0, 95.0);
        chk("buff_def_pct", self.buff_def_pct, 0.0, 90.0);
        for (n, r) in [("def_melee", &self.def_melee), ("def_ranged", &self.def_ranged)] {
            for (i, [lo, hi]) in r.iter().enumerate() {
                chk(&format!("{n}[{i}].min"), *lo, 0.0, 1000.0);
                chk(&format!("{n}[{i}].max"), *hi, *lo, 1000.0);
            }
        }
        chk("st_spd", self.st_spd, 0.0, 10.0);
        chk("st_aspd", self.st_aspd, 0.0, 10.0);
        chk("min_dmg_taken", self.min_dmg_taken, 0.0, 1000.0);
        chk("level_max", self.level_max as f32, 1.0, 200.0);
        for (n, v) in [
            ("lv_hp", self.lv_hp),
            ("lv_dmg", self.lv_dmg),
            ("lv_mus_dmg", self.lv_mus_dmg),
            ("lv_dash_dmg", self.lv_dash_dmg),
            ("lv_dash_cd", self.lv_dash_cd),
            ("lv_dash_stun", self.lv_dash_stun),
            ("lv_spd", self.lv_spd),
        ] {
            chk(n, v, 0.0, 1.0);
        }
        chk("exp_lv2", self.exp_lv2 as f32, 1.0, 1e9);
        chk("exp_easy_step", self.exp_easy_step as f32, 0.0, 1e8);
        chk("exp_easy_until", self.exp_easy_until as f32, 2.0, 200.0);
        chk("exp_hard_first", self.exp_hard_first as f32, 1.0, 1e9);
        chk("exp_hard_pct", self.exp_hard_pct, 0.0, 100.0);
        for (sn, st) in [("taman", &self.taman), ("perumahan", &self.perumahan), ("kebun", &self.kebun), ("sawah", &self.sawah), ("gudang", &self.gudang), ("rawa", &self.rawa), ("beras", &self.beras), ("kandang", &self.kandang), ("malam", &self.malam), ("sampah", &self.sampah), ("bambu", &self.bambu), ("tebu", &self.tebu), ("pasar", &self.pasar), ("kopi", &self.kopi), ("pantai", &self.pantai), ("gua", &self.gua), ("kaktus", &self.kaktus), ("sawit", &self.sawit), ("kuil", &self.kuil), ("kawah", &self.kawah)] {
            for (n, t) in [("sol", &st.sol), ("cap", &st.cap), ("boss", &st.boss)] {
                chk(&format!("{sn}.{n}.hp"), t.hp, 1.0, 1e7);
                chk(&format!("{sn}.{n}.dmg"), t.dmg, 0.0, 100000.0);
                chk(&format!("{sn}.{n}.spd"), t.spd, 0.0, 30.0);
                chk(&format!("{sn}.{n}.rng"), t.rng, 0.5, 20.0);
                chk(&format!("{sn}.{n}.aggro"), t.aggro, 1.0, 999.0);
            }
            chk(&format!("{sn}.sol_per_base"), st.sol_per_base as f32, 0.0, 200.0);
            chk(&format!("{sn}.sol_center"), st.sol_center as f32, 0.0, 300.0);
            chk(&format!("{sn}.boss_escort"), st.boss_escort as f32, 0.0, 300.0);
            chk(&format!("{sn}.max_alive"), st.max_alive as f32, 10.0, 600.0);
            chk(&format!("{sn}.stalk_spots"), st.stalk_spots as f32, 0.0, 30.0);
            chk(&format!("{sn}.stalk_per_spot"), st.stalk_per_spot as f32, 0.0, 20.0);
            chk(&format!("{sn}.mud_hero_pct"), st.mud_hero_pct, 0.0, 90.0);
            chk(&format!("{sn}.mud_enemy_pct"), st.mud_enemy_pct, 0.0, 90.0);
            chk(&format!("{sn}.cap_giveup"), st.cap_giveup, 5.0, 46.0);
            chk(&format!("{sn}.cap_leash"), st.cap_leash, 5.0, 300.0);
            chk(&format!("{sn}.boss_musou_res"), st.boss_musou_res, 0.0, 95.0);
            chk(&format!("{sn}.kb_res_sol"), st.kb_res_sol, 0.0, 95.0);
            chk(&format!("{sn}.kb_res_big"), st.kb_res_big, 0.0, 95.0);
            chk(&format!("{sn}.dmg_res"), st.dmg_res, 0.0, 95.0);
            chk(&format!("{sn}.bases"), st.bases as f32, 1.0, 12.0);
            for (n, v) in [("exp_sol", st.exp_sol), ("exp_cap", st.exp_cap), ("exp_boss", st.exp_boss), ("coin_sol", st.coin_sol), ("coin_cap", st.coin_cap), ("coin_boss", st.coin_boss)] {
                chk(&format!("{sn}.{n}"), v, 0.0, 1e6);
            }
        }
        e.append(&mut x);
        self.tower.validate(&mut e);
        if e.is_empty() {
            Ok(())
        } else {
            Err(e)
        }
    }

    /// EXP untuk naik dari level `lv` ke `lv + 1`.
    pub fn exp_to_next(&self, lv: u8) -> u64 {
        let to = lv.max(1) as u32 + 1;
        let easy = self.exp_easy_until.max(2) as u32;
        if to <= easy {
            self.exp_lv2 as u64 + self.exp_easy_step as u64 * (to - 2) as u64
        } else {
            let n = (to - easy - 1) as i32;
            (self.exp_hard_first as f64 * (1.0 + self.exp_hard_pct as f64 / 100.0).powi(n)).round().min(1e15) as u64
        }
    }
}

static CUR: OnceLock<RwLock<Arc<Tuning>>> = OnceLock::new();

fn cell() -> &'static RwLock<Arc<Tuning>> {
    CUR.get_or_init(|| RwLock::new(Arc::new(Tuning::default())))
}

/// Config aktif (murah: hanya menyalin `Arc`).
pub fn get() -> Arc<Tuning> {
    cell().read().unwrap().clone()
}

pub fn set(t: Tuning) {
    *cell().write().unwrap() = Arc::new(t);
}

#[cfg(test)]
mod tests {
    #[test]
    fn indigo_total_slow_hits_25_at_5_and_55_at_10() {
        let t = Tuning::default();
        assert!((t.ranged_slow_pct + t.fx_indigo[4] - 25.0).abs() < 1e-4);
        assert!((t.ranged_slow_pct + t.fx_indigo[9] - 55.0).abs() < 1e-4);
        assert!(t.fx_indigo.windows(2).all(|w| w[1] > w[0]));
    }

    use super::*;

    #[test]
    fn defaults_are_valid_and_curve_matches() {
        let t = Tuning::default();
        assert!(t.validate().is_ok());
        assert_eq!(t.exp_to_next(1), 500);
        assert_eq!(t.exp_to_next(2), 831);
        assert_eq!(t.exp_to_next(9), 3148);
        assert_eq!(t.exp_to_next(10), 10_000);
        assert_eq!(t.exp_to_next(11), 11_700);
        assert_eq!(t.exp_to_next(12), 13_689);
        assert_eq!((1..10).map(|l| t.exp_to_next(l)).sum::<u64>(), 16_416, "total ke Lv 10");
    }

    #[test]
    fn weapon_defense_rolls_in_range() {
        let t = Tuning::default();
        assert_eq!(t.roll_def(0, 0, 0.0), 3.0);
        assert_eq!(t.roll_def(0, 0, 0.999), 6.0);
        assert_eq!(t.roll_def(3, 5, 0.5), 37.0);
        assert_eq!(t.roll_def(4, 5, 0.999), 20.0);
        assert_eq!(t.roll_def(5, 0, 0.0), 2.0);
        for ti in 0..6u8 {
            for ci in 0..6u8 {
                let [lo, hi] = t.def_range(ci, ti);
                for k in 0..50 {
                    let v = t.roll_def(ci, ti, k as f32 / 50.0);
                    assert!(v >= lo && v <= hi && v.fract() == 0.0);
                }
            }
        }
    }

    #[test]
    fn perumahan_is_derived_from_taman() {
        let (a, b) = (StageTuning::default(), StageTuning::perumahan());
        assert!((b.sol.hp / a.sol.hp - 1.17).abs() < 1e-4 && (b.sol.dmg / a.sol.dmg - 1.13).abs() < 1e-4);
        assert!((b.cap.hp / b.sol.hp - 7.0).abs() < 1e-4 && (b.boss.hp / b.cap.hp - 5.0).abs() < 1e-4);
        assert!((b.cap.dmg / a.cap.dmg - 1.13).abs() < 1e-4 && (b.boss.dmg / a.boss.dmg - 1.13).abs() < 1e-4, "damage semua pangkat ×1,13");
        assert!((a.cap.hp / a.sol.hp - 7.0).abs() < 1e-4 && (a.boss.hp / a.cap.hp - 5.0).abs() < 1e-4);
        assert!((b.boss.spd / a.boss.spd - 1.02).abs() < 1e-4);
        assert_eq!((b.kb_res_sol, b.kb_res_big, b.dmg_res, b.bases), (0.0, 40.0, 0.0, 4));
        assert_eq!((b.sol_per_base, b.sol_center, b.boss_escort, b.max_alive), (35, 22, 43, 400));
        assert_eq!((b.coin_sol, b.coin_cap, b.coin_boss), (11.0, 33.0, 268.0));
        assert_eq!((b.exp_sol, b.exp_cap, b.exp_boss), (2.0, 4.0, 13.0));
    }

    #[test]
    fn kebun_is_derived_from_perumahan() {
        let (a, b) = (StageTuning::perumahan(), StageTuning::kebun());
        assert!((b.sol.hp - a.sol.hp * 1.17).abs() < 1e-3 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1e-3 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1e-2);
        assert_eq!((b.sol_per_base, b.sol_center, b.boss_escort, b.max_alive), (a.sol_per_base + 5, a.sol_center + 5, a.boss_escort + 5, 400));
        assert_eq!((b.exp_sol, b.exp_cap, b.exp_boss), ((a.exp_sol * 1.17).ceil(), (a.exp_cap * 1.17).ceil(), (a.exp_boss * 1.17).ceil()));
        assert_eq!((b.coin_sol, b.coin_cap, b.coin_boss), ((a.coin_sol * 1.07).ceil(), (a.coin_cap * 1.07).ceil(), (a.coin_boss * 1.07).ceil()));
        assert_eq!((b.kb_res_sol, b.kb_res_big, b.dmg_res, b.bases), (0.0, 40.0, 0.0, 4), "map 3: belum ada potongan damage & tahan knockback tambahan");
        assert!((b.boss.dmg / a.boss.dmg - 1.13).abs() < 1e-4);
        // map ke-4..6: damage −1%; map ke-6..10: tahan knockback +1; map ke-7: damage −2%
        let d = |i: u32| StageTuning::derived(i);
        assert_eq!([d(3).dmg_res, d(5).dmg_res, d(6).dmg_res, d(9).dmg_res], [1.0, 1.0, 2.0, 3.0]);
        assert_eq!([d(4).kb_res_sol, d(5).kb_res_sol, d(9).kb_res_big, d(10).kb_res_big], [0.0, 1.0, 41.0, 42.0]);
        assert_eq!(Tuning::default().stage(Stage::Kebun), &b);
        assert!(Stage::Kebun.playable() && Stage::from_id(2) == Some(Stage::Kebun));
    }

    #[test]
    fn sawah_is_derived_from_kebun_and_has_mud() {
        let (a, b) = (StageTuning::kebun(), StageTuning::sawah());
        assert!((b.sol.hp - a.sol.hp * 1.17).abs() < 1e-3 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1e-2 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1e-1);
        assert!((b.sol.hp - 816.9).abs() < 0.3 && (b.cap.hp - 5718.0).abs() < 3.0 && (b.boss.hp - 28590.0).abs() < 15.0);
        assert!((b.sol.dmg - 8.66).abs() < 0.01 && (b.cap.dmg - 43.3).abs() < 0.05 && (b.boss.dmg - 69.3).abs() < 0.05);
        assert_eq!((b.sol_per_base, b.sol_center, b.boss_escort, b.max_alive), (45, 32, 53, 400));
        assert_eq!((b.exp_sol, b.exp_cap, b.exp_boss, b.coin_sol, b.coin_cap, b.coin_boss), (4.0, 6.0, 19.0, 13.0, 39.0, 308.0));
        assert_eq!((b.kb_res_sol, b.kb_res_big, b.dmg_res, b.bases), (0.0, 40.0, 1.0, 4), "map 4: damage pemain −1%");
        assert_eq!((b.mud_hero_pct, b.mud_enemy_pct), (15.0, 7.0));
        assert_eq!((a.mud_hero_pct, StageTuning::default().mud_enemy_pct), (0.0, 0.0), "map lain tanpa lumpur");
        assert_eq!(Tuning::default().stage(Stage::Sawah), &b);
        assert!(Stage::Sawah.playable() && Stage::from_id(3) == Some(Stage::Sawah));
        assert_eq!(Stage::Sawah.name(), "Rice Field");
    }

    #[test]
    fn gudang_is_derived_from_sawah_without_mud() {
        let (a, b) = (StageTuning::sawah(), StageTuning::gudang());
        assert!((b.sol.hp - a.sol.hp * 1.17).abs() < 1e-2 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1e-2 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1e-1);
        assert!((b.sol.dmg / a.sol.dmg - 1.13).abs() < 1e-4 && (b.boss.spd / a.boss.spd - 1.02).abs() < 1e-4);
        assert_eq!((b.sol_per_base, b.sol_center, b.boss_escort, b.max_alive), (50, 37, 58, 400));
        assert_eq!((b.exp_sol, b.exp_cap, b.exp_boss, b.coin_sol, b.coin_cap, b.coin_boss), (5.0, 8.0, 23.0, 14.0, 42.0, 330.0));
        assert_eq!((b.kb_res_sol, b.kb_res_big, b.dmg_res, b.bases), (0.0, 40.0, 1.0, 4));
        assert_eq!((b.mud_hero_pct, b.mud_enemy_pct), (0.0, 0.0), "tanpa lumpur");
        assert_eq!(Tuning::default().stage(Stage::Gudang), &b);
        assert!(Stage::Gudang.playable() && Stage::from_id(4) == Some(Stage::Gudang));
        assert_eq!(Stage::Gudang.name(), "Lumber Yard");
    }

    #[test]
    fn rawa_is_derived_from_gudang_without_mud() {
        let (a, b) = (StageTuning::gudang(), StageTuning::rawa());
        assert!((b.sol.hp - a.sol.hp * 1.17).abs() < 1e-2 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1e-2 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1e-1);
        assert!((b.sol.dmg / a.sol.dmg - 1.13).abs() < 1e-4 && (b.boss.spd / a.boss.spd - 1.02).abs() < 1e-4);
        assert_eq!((b.sol_per_base, b.sol_center, b.boss_escort, b.max_alive), (55, 42, 63, 400));
        assert_eq!((b.exp_sol, b.exp_cap, b.exp_boss, b.coin_sol, b.coin_cap, b.coin_boss), (6.0, 10.0, 27.0, 15.0, 45.0, 354.0));
        assert_eq!((b.kb_res_sol, b.kb_res_big, b.dmg_res, b.bases), (1.0, 41.0, 1.0, 4));
        assert_eq!((b.mud_hero_pct, b.mud_enemy_pct), (0.0, 0.0), "tanpa lumpur");
        assert_eq!(Tuning::default().stage(Stage::Rawa), &b);
        assert!(Stage::Rawa.playable() && Stage::from_id(5) == Some(Stage::Rawa));
        assert_eq!(Stage::Rawa.name(), "Swamp");
    }

    #[test]
    fn beras_is_derived_from_rawa_without_mud() {
        let (a, b) = (StageTuning::rawa(), StageTuning::beras());
        assert!((b.sol.hp - a.sol.hp * 1.17).abs() < 1e-2 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1e-1 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1e-1);
        assert!((b.sol.dmg / a.sol.dmg - 1.13).abs() < 1e-4 && (b.boss.spd / a.boss.spd - 1.02).abs() < 1e-4);
        assert_eq!((b.sol_per_base, b.sol_center, b.boss_escort, b.max_alive), (60, 47, 68, 400));
        assert_eq!((b.exp_sol, b.exp_cap, b.exp_boss, b.coin_sol, b.coin_cap, b.coin_boss), (8.0, 12.0, 32.0, 17.0, 49.0, 379.0));
        assert_eq!((b.kb_res_sol, b.kb_res_big, b.dmg_res, b.bases), (1.0, 41.0, 2.0, 4));
        assert_eq!((b.mud_hero_pct, b.mud_enemy_pct), (0.0, 0.0), "tanpa lumpur");
        assert_eq!(Tuning::default().stage(Stage::Beras), &b);
        assert!(Stage::Beras.playable() && Stage::from_id(6) == Some(Stage::Beras) && Stage::from_id(7) == Some(Stage::Kandang));
        assert_eq!(Stage::Beras.name(), "Granary");
    }

    #[test]
    fn maps_8_to_12_follow_the_derived_ratio() {
        let list = [(Stage::Beras, StageTuning::beras()), (Stage::Kandang, StageTuning::kandang()), (Stage::Malam, StageTuning::malam()), (Stage::Sampah, StageTuning::sampah()), (Stage::Bambu, StageTuning::bambu()), (Stage::Tebu, StageTuning::tebu())];
        let names = ["Chicken Coop", "Night Garden", "Junkyard", "Bamboo Grove", "Sugarcane Field"];
        for k in 1..list.len() {
            let ((_, a), (st, b)) = (&list[k - 1], &list[k]);
            assert!((b.sol.hp / a.sol.hp - 1.17).abs() < 1e-3 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1.0 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1.0);
            assert!((b.sol.dmg / a.sol.dmg - 1.13).abs() < 1e-4 && (b.boss.spd / a.boss.spd - 1.02).abs() < 1e-4);
            assert_eq!(b.sol_per_base, a.sol_per_base + 5);
            assert!(b.exp_sol >= a.exp_sol && b.coin_boss > a.coin_boss);
            assert_eq!((b.mud_hero_pct, b.mud_enemy_pct, b.bases), (0.0, 0.0, 4));
            assert_eq!(Tuning::default().stage(*st), b);
            assert!(st.playable() && Stage::from_id(st.id()) == Some(*st));
            assert_eq!(st.name(), names[k - 1]);
        }
        assert_eq!(Stage::Tebu.id(), 11);
    }

    #[test]
    fn maps_13_to_20_follow_the_derived_ratio_and_dmg_res_stops_at_5() {
        let list = [(Stage::Tebu, StageTuning::tebu()), (Stage::Pasar, StageTuning::pasar()), (Stage::Kopi, StageTuning::kopi()), (Stage::Pantai, StageTuning::pantai()), (Stage::Gua, StageTuning::gua()), (Stage::Kaktus, StageTuning::kaktus()), (Stage::Sawit, StageTuning::sawit()), (Stage::Kuil, StageTuning::kuil()), (Stage::Kawah, StageTuning::kawah())];
        let names = ["Traditional Market", "Coffee Plantation", "Beach", "Limestone Cave", "Cactus Garden", "Palm Oil Estate", "Old Temple", "Volcano Crater"];
        for k in 1..list.len() {
            let ((_, a), (st, b)) = (&list[k - 1], &list[k]);
            assert!((b.sol.hp / a.sol.hp - 1.17).abs() < 1e-3 && (b.cap.hp - b.sol.hp * 7.0).abs() < 1.0 && (b.boss.hp - b.cap.hp * 5.0).abs() < 1.0);
            assert!((b.sol.dmg / a.sol.dmg - 1.13).abs() < 1e-4 && (b.boss.spd / a.boss.spd - 1.02).abs() < 1e-4);
            assert_eq!(b.sol_per_base, a.sol_per_base + 5);
            assert!(b.exp_sol >= a.exp_sol && b.coin_boss > a.coin_boss);
            assert_eq!((b.mud_hero_pct, b.mud_enemy_pct, b.bases), (0.0, 0.0, 4));
            assert_eq!(Tuning::default().stage(*st), b);
            assert!(st.playable() && Stage::from_id(st.id()) == Some(*st));
            assert_eq!(st.name(), names[k - 1]);
        }
        let dr: Vec<f32> = list.iter().map(|(_, t)| t.dmg_res).collect();
        assert_eq!(dr, vec![3.0, 4.0, 4.0, 4.0, 5.0, 5.0, 5.0, 5.0, 5.0], "map 12–20: naik 1% tiap 3 map, berhenti di 5% mulai map 16");
        assert_eq!(Stage::Kawah.id(), 19);
        assert!(Stage::from_id(20).is_none());
        Tuning::default().validate().expect("default valid");
    }

    #[test]
    fn partial_json_keeps_defaults_and_bad_values_are_listed() {
        // config lama (sebelum ada stage): angka musuh dipindah ke Taman
        let t = Tuning::from_json(serde_json::json!({"dash_cd": 3, "sol": {"hp": 80}, "coin_boss": 999})).unwrap();
        assert_eq!(t.dash_cd, 3.0);
        assert_eq!(t.taman.sol.hp, 80.0);
        assert_eq!(t.taman.sol.dmg, 6.0);
        assert_eq!(t.taman.coin_boss, 999.0);
        assert_eq!(t.perumahan, StageTuning::perumahan(), "perumahan memakai default");
        assert_eq!(t.musou_per_dmg, 0.0015);
        let bad = Tuning { dash_cd: -1.0, musou_radius: f32::NAN, ..Tuning::default() };
        let errs = bad.validate().unwrap_err();
        assert!(errs.iter().any(|e| e.starts_with("dash_cd")));
        assert!(errs.iter().any(|e| e.starts_with("musou_radius")));
    }
}
