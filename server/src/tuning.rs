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
        Self { hp: 40.0, dmg: 6.0, spd: 4.6, rng: 1.9, aggro: 26.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    // ---- karakter utama
    pub hero_max_hp: f32,
    /// Poin status per naik level & efek tiap poin.
    pub stat_per_level: u32,
    pub st_hp: f32,
    pub st_dmg: f32,
    /// Poin Damage dihitung per detik: serangan yang lebih sering dari ini (dtk) mendapat flat × (jeda ÷ ini).
    pub flat_ref_s: f32,
    pub st_def: f32,
    /// Persen per poin.
    pub st_spd: f32,
    pub st_aspd: f32,
    /// Damage minimal yang tetap masuk walau defense besar.
    pub min_dmg_taken: f32,
    pub dash_cd: f32,
    pub dash_dmg: f32,
    pub dash_stun: f32,
    /// Kebal tambahan sesudah dash selesai (detik).
    pub dash_grace: f32,
    pub dash_stun_boss: f32,
    pub musou_dmg: f32,
    /// Ratu: pengurang damage jurus (%).
    pub boss_musou_res: f32,
    /// Durasi jurus dasar & jeda antar pukulan jurus (detik).
    pub musou_t: f32,
    pub musou_tick: f32,
    /// Tambahan durasi jurus per orb di senjata: × (level orb + 1).
    pub musou_orb_t: f32,
    pub musou_radius: f32,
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
    pub gun_dmg: [f32; 6],
    /// Sebaran damage gatling per peluru: [bawah %, atas %] dari damage dasar (undian merata).
    pub gun_dmg_var: [f32; 2],
    /// Sebaran damage panah per tembakan: [bawah %, atas %].
    pub bow_dmg_var: [f32; 2],
    /// Tembakan gatling per detik.
    pub gun_rate: f32,
    /// Jangkauan tiap pukulan combo (m) [senjata][pukulan].
    pub melee_range: [[f32; 4]; 4],
    /// Jarak terpental semut per pukulan (m) [senjata][pukulan]; kapten & ratu ×0,6.
    pub melee_kb_m: [[f32; 4]; 4],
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
    /// Kapasitas tas per jenis: senjata & orb (orb yang terpasang ikut dihitung).
    pub inv_max_weapon: u32,
    pub inv_max_orb: u32,

    // ---- orb: nilai per +0..+7, indeks jenis orb (lihat `inventory::ORB_*`)
    pub orb_crimson: [f32; 8],
    pub orb_violet_melee_pct: [f32; 8],
    pub orb_violet_bow_pct: [f32; 8],
    pub orb_violet_gun_pct: [f32; 8],
    pub orb_solaris: [f32; 8],
    pub orb_verdant: [f32; 8],
    pub orb_azure: [f32; 8],
    pub orb_indigo: [f32; 8],
    /// Jeda serangan tidak boleh di bawah % ini dari aslinya.
    pub orb_min_delay_pct: f32,
    /// Biaya & peluang upgrade +N → +N+1 (indeks N).
    pub orb_up_cost: [u32; 7],
    pub orb_up_ok: [f32; 7],
    pub orb_up_both: [f32; 7],
    pub orb_up_one: [f32; 7],
    /// Level orb tertinggi yang boleh dipasang per tier senjata.
    pub orb_max_lvl: [u8; 6],
    /// Gabung 2 senjata tier N → N+1 (indeks N): biaya coin & peluang sukses.
    pub wcomb_cost: [u32; 5],
    pub wcomb_ok: [f32; 5],
    /// Saat gagal: peluang keduanya pecah (sisanya salah satu pecah).
    pub wcomb_both_pct: f32,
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
    pub exp_sol: u32,
    pub exp_cap: u32,
    pub exp_boss: u32,
    pub exp_win: u32,
    pub exp_lose: u32,
    pub coin_sol: u32,
    pub coin_cap: u32,
    pub coin_boss: u32,
    /// Kurva EXP: ke level 2 = `exp_lv2`, lalu + `exp_easy_step` per level sampai `exp_easy_until`
    /// (fase mudah). Ke level `exp_easy_until + 1` = `exp_hard_first`, lalu naik `exp_hard_pct` % per level.
    pub exp_lv2: u32,
    pub exp_easy_step: u32,
    pub exp_easy_until: u8,
    pub exp_hard_first: u32,
    pub exp_hard_pct: f32,
    // ---- musuh
    pub sol: EnemyTuning,
    pub cap: EnemyTuning,
    pub boss: EnemyTuning,
    pub sol_per_base: u32,
    pub sol_center: u32,
    pub boss_escort: u32,
    pub max_alive: u32,
    pub cap_giveup: f32,
    pub cap_leash: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            hero_max_hp: 1000.0,
            stat_per_level: 5,
            st_hp: 100.0,
            st_dmg: 2.0,
            flat_ref_s: 0.6,
            st_def: 2.0,
            st_spd: 0.2,
            st_aspd: 0.2,
            min_dmg_taken: 2.0,
            dash_cd: 5.0,
            dash_dmg: 10.0,
            dash_stun: 0.2,
            dash_grace: 0.15,
            dash_stun_boss: 0.2,
            musou_dmg: 45.0,
            boss_musou_res: 15.0,
            musou_t: 2.0,
            musou_tick: 0.1,
            musou_orb_t: 0.1,
            musou_radius: 7.5,
            hit_stun: 0.225,
            hit_stun_boss: 0.225,
            heal_box: 0.2,
            heal_small: 0.1,
            ranged_slow_pct: 10.0,
            ranged_slow_t: 0.3,
            musou_per_dmg: 0.045,
            musou_hurt_sol: 5.0,
            musou_hurt_big: 10.0,
            weapon_dmg: [
                [20.0, 20.0, 32.0, 46.0],
                [19.0, 19.0, 26.0, 42.0],
                [30.0, 30.0, 44.0, 64.0],
                [32.0, 32.0, 40.0, 76.0],
            ],
            tier_mul: [1.0, 1.1, 1.22, 1.45, 1.71, 1.9],
            bow_dmg: [6.0, 6.4, 6.9, 7.4478, 9.3843, 11.7244],
            gun_dmg_var: [-5.0, 5.0],
            bow_dmg_var: [-8.0, 3.0],
            bow_cd: [0.7, 0.6, 0.55, 0.5, 0.45, 0.4],
            gun_dmg: [1.2, 1.56, 2.28, 3.3, 4.68, 6.6],
            gun_rate: 4.0,
            melee_range: [[4.0, 4.3, 4.4, 3.8], [3.2, 3.2, 3.4, 3.7], [3.0, 3.0, 3.0, 4.2], [3.5, 3.5, 4.0, 3.2]],
            melee_kb_m: [
                [5.0 / 12.0, 5.0 / 12.0, 9.0 / 12.0, 13.0 / 12.0],
                [5.0 / 12.0, 5.0 / 12.0, 6.0 / 12.0, 10.0 / 12.0],
                [10.0 / 12.0, 10.0 / 12.0, 1.0, 15.0 / 12.0],
                [8.0 / 12.0, 8.0 / 12.0, 10.0 / 12.0, 14.0 / 12.0],
            ],
            combo_gap: [0.25, 0.2, 0.16, 0.12, 0.08, 0.05],
            combo_rec: [0.6, 0.5, 0.42, 0.34, 0.26, 0.18],
            bow_range: [10.925, 12.65, 14.375, 16.1, 17.825, 19.55],
            gun_range: [6.0, 7.0, 8.0, 9.0, 10.0, 11.0],
            gun_spread: [1.19, 1.4, 1.61, 1.82, 2.03, 2.24],
            buff_atk_t: 45.0,
            buff_def_t: 45.0,
            box_w_def: 15.0,
            box_w_atk: 15.0,
            box_w_heal: 25.0,
            box_w_orb: 45.0,
            drop_tier_pct: [23.0, 11.0, 0.0, 0.0, 0.0, 0.0],
            inv_max_weapon: 50,
            inv_max_orb: 250,
            orb_crimson: [2.0, 5.0, 8.0, 11.0, 14.0, 17.0, 20.0, 23.0],
            orb_violet_melee_pct: [1.5, 3.0, 4.5, 6.0, 8.25, 10.5, 12.75, 15.0],
            orb_violet_bow_pct: [1.5, 3.0, 4.5, 6.0, 8.25, 10.5, 12.75, 15.0],
            orb_violet_gun_pct: [1.5, 3.0, 4.5, 6.0, 8.25, 10.5, 12.75, 15.0],
            orb_solaris: [1.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0],
            orb_verdant: [1.0, 2.5, 4.0, 5.5, 7.0, 8.5, 10.0, 11.5],
            orb_azure: [3.0, 8.0, 13.0, 18.0, 23.0, 28.0, 33.0, 38.0],
            orb_indigo: [1.0, 2.5, 4.0, 5.5, 7.0, 8.5, 10.0, 11.5],
            orb_min_delay_pct: 40.0,
            orb_up_cost: [2500, 5000, 10000, 20000, 40000, 80000, 160000],
            orb_up_ok: [83.0, 73.0, 61.0, 47.0, 23.0, 11.0, 5.0],
            orb_up_both: [1.0, 5.0, 7.0, 9.0, 5.0, 7.0, 9.0],
            orb_up_one: [2.0, 7.0, 11.0, 17.0, 19.0, 23.0, 29.0],
            orb_max_lvl: [1, 2, 3, 4, 7, 7],
            wcomb_cost: [25000, 100000, 500000, 1000000, 2500000],
            wcomb_ok: [100.0, 95.0, 90.0, 85.0, 80.0],
            wcomb_both_pct: 50.0,
            level_max: 50,
            lv_hp: 0.02,
            lv_dmg: 0.005,
            lv_mus_dmg: 0.02,
            lv_dash_dmg: 0.02,
            lv_dash_cd: 0.025,
            lv_dash_stun: 0.10,
            lv_spd: 0.0015,
            exp_sol: 1,
            exp_cap: 2,
            exp_boss: 3,
            exp_win: 3,
            exp_lose: 0,
            coin_sol: 10,
            coin_cap: 30,
            coin_boss: 250,
            exp_lv2: 500,
            exp_easy_step: 331,
            exp_easy_until: 10,
            exp_hard_first: 10_000,
            exp_hard_pct: 17.0,
            sol: EnemyTuning::default(),
            cap: EnemyTuning { hp: 340.0, dmg: 30.0, spd: 5.0, rng: 2.8, aggro: 30.0 },
            boss: EnemyTuning { hp: 2600.0, dmg: 48.0, spd: 5.5, rng: 4.2, aggro: 999.0 },
            sol_per_base: 44,
            sol_center: 60,
            boss_escort: 60,
            max_alive: 340,
            cap_giveup: 34.0,
            cap_leash: 70.0,
        }
    }
}

impl Tuning {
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
        chk("boss_musou_res", self.boss_musou_res, 0.0, 95.0);
        chk("musou_t", self.musou_t, 0.5, 10.0);
        chk("musou_tick", self.musou_tick, 0.03, 1.0);
        chk("musou_orb_t", self.musou_orb_t, 0.0, 1.0);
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
            chk(&format!("gun_dmg[{i}]"), self.gun_dmg[i], 0.0, 100000.0);
        }
        chk("gun_rate", self.gun_rate, 0.5, 40.0);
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
            ("orb_crimson", &self.orb_crimson, 500.0),
            ("orb_violet_melee_pct", &self.orb_violet_melee_pct, 90.0),
            ("orb_violet_bow_pct", &self.orb_violet_bow_pct, 90.0),
            ("orb_violet_gun_pct", &self.orb_violet_gun_pct, 90.0),
            ("orb_solaris", &self.orb_solaris, 300.0),
            ("orb_verdant", &self.orb_verdant, 45.0),
            ("orb_azure", &self.orb_azure, 1000.0),
            ("orb_indigo", &self.orb_indigo, 100.0),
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
        for i in 0..6 {
            chk(&format!("orb_max_lvl[{i}]"), self.orb_max_lvl[i] as f32, 0.0, 7.0);
        }
        for i in 0..5 {
            chk(&format!("wcomb_cost[{i}]"), self.wcomb_cost[i] as f32, 0.0, 1e9);
            chk(&format!("wcomb_ok[{i}]"), self.wcomb_ok[i], 0.0, 100.0);
        }
        chk("wcomb_both_pct", self.wcomb_both_pct, 0.0, 100.0);
        chk("dash_grace", self.dash_grace, 0.0, 2.0);
        chk("stat_per_level", self.stat_per_level as f32, 0.0, 100.0);
        chk("st_hp", self.st_hp, 0.0, 10000.0);
        chk("st_dmg", self.st_dmg, 0.0, 1000.0);
        chk("flat_ref_s", self.flat_ref_s, 0.05, 10.0);
        chk("st_def", self.st_def, 0.0, 1000.0);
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
        for (n, t) in [("sol", &self.sol), ("cap", &self.cap), ("boss", &self.boss)] {
            chk(&format!("{n}.hp"), t.hp, 1.0, 1e7);
            chk(&format!("{n}.dmg"), t.dmg, 0.0, 100000.0);
            chk(&format!("{n}.spd"), t.spd, 0.0, 30.0);
            chk(&format!("{n}.rng"), t.rng, 0.5, 20.0);
            chk(&format!("{n}.aggro"), t.aggro, 1.0, 999.0);
        }
        chk("sol_per_base", self.sol_per_base as f32, 0.0, 200.0);
        chk("sol_center", self.sol_center as f32, 0.0, 300.0);
        chk("boss_escort", self.boss_escort as f32, 0.0, 300.0);
        chk("max_alive", self.max_alive as f32, 10.0, 600.0);
        chk("cap_giveup", self.cap_giveup, 5.0, 46.0);
        chk("cap_leash", self.cap_leash, 5.0, 300.0);
        e.append(&mut x);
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
    fn partial_json_keeps_defaults_and_bad_values_are_listed() {
        let t: Tuning = serde_json::from_str(r#"{"dash_cd": 3, "sol": {"hp": 80}}"#).unwrap();
        assert_eq!(t.dash_cd, 3.0);
        assert_eq!(t.sol.hp, 80.0);
        assert_eq!(t.sol.dmg, 6.0);
        assert_eq!(t.musou_per_dmg, 0.045);
        let bad = Tuning { dash_cd: -1.0, musou_radius: f32::NAN, ..Tuning::default() };
        let errs = bad.validate().unwrap_err();
        assert!(errs.iter().any(|e| e.starts_with("dash_cd")));
        assert!(errs.iter().any(|e| e.starts_with("musou_radius")));
    }
}
