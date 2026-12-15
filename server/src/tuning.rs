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
    pub dash_cd: f32,
    pub dash_dmg: f32,
    pub dash_stun: f32,
    pub dash_stun_boss: f32,
    pub musou_dmg: f32,
    pub musou_dmg_boss: f32,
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
    /// Tembakan gatling per detik.
    pub gun_rate: f32,
    // ---- level & EXP
    pub level_max: u8,
    pub lv_hp: f32,
    pub lv_dmg: f32,
    pub lv_mus_dmg: f32,
    pub lv_dash_dmg: f32,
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
    /// EXP ke level N = exp_base × (N−1) ÷ pembagi; pembagi ke level 3 = `exp_div_start`,
    /// turun `exp_div_step` per level sampai level `exp_div_until`, sesudahnya 1 (ke level 2 juga 1).
    pub exp_base: u32,
    pub exp_div_start: f32,
    pub exp_div_step: f32,
    pub exp_div_until: u8,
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
            dash_cd: 5.0,
            dash_dmg: 10.0,
            dash_stun: 0.2,
            dash_stun_boss: 0.06,
            musou_dmg: 45.0,
            musou_dmg_boss: 30.0,
            musou_radius: 7.5,
            hit_stun: 0.225,
            hit_stun_boss: 0.06,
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
            tier_mul: [0.7, 1.0, 1.2, 1.45, 1.75, 2.1],
            bow_dmg: [22.4, 24.0, 33.0, 43.2, 55.2, 69.0],
            bow_cd: [0.7, 0.6, 0.55, 0.5, 0.45, 0.4],
            gun_dmg: [2.0, 2.6, 3.8, 5.5, 7.8, 11.0],
            gun_rate: 11.875,
            level_max: 50,
            lv_hp: 0.02,
            lv_dmg: 0.005,
            lv_mus_dmg: 0.02,
            lv_dash_dmg: 0.02,
            lv_dash_stun: 0.10,
            lv_spd: 0.0015,
            exp_sol: 1,
            exp_cap: 2,
            exp_boss: 3,
            exp_win: 3,
            exp_lose: 0,
            coin_sol: 100,
            coin_cap: 300,
            coin_boss: 700,
            exp_base: 1000,
            exp_div_start: 1.9,
            exp_div_step: 0.1,
            exp_div_until: 11,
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
    /// Semua angka harus masuk akal; daftar error lengkap (per field) supaya mudah diperbaiki di panel.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut e = Vec::new();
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
        chk("musou_dmg_boss", self.musou_dmg_boss, 0.0, 100000.0);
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
        chk("level_max", self.level_max as f32, 1.0, 200.0);
        for (n, v) in [
            ("lv_hp", self.lv_hp),
            ("lv_dmg", self.lv_dmg),
            ("lv_mus_dmg", self.lv_mus_dmg),
            ("lv_dash_dmg", self.lv_dash_dmg),
            ("lv_dash_stun", self.lv_dash_stun),
            ("lv_spd", self.lv_spd),
        ] {
            chk(n, v, 0.0, 1.0);
        }
        chk("exp_base", self.exp_base as f32, 1.0, 1e9);
        chk("exp_div_step", self.exp_div_step, 0.0, 10.0);
        chk("exp_div_until", self.exp_div_until as f32, 2.0, 200.0);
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
        let last = self.exp_div_start - self.exp_div_step * (self.exp_div_until.max(3) - 3) as f32;
        if !(self.exp_div_start.is_finite() && self.exp_div_start <= 100.0 && last >= 0.1) {
            e.push("exp_div_start: pembagi terakhir harus ≥ 0,1".into());
        }
        if e.is_empty() {
            Ok(())
        } else {
            Err(e)
        }
    }

    /// EXP untuk naik dari level `lv` ke `lv + 1`.
    pub fn exp_to_next(&self, lv: u8) -> u64 {
        let lv = lv.max(1);
        let to = lv as u32 + 1;
        let div = if (3..=self.exp_div_until as u32).contains(&to) {
            self.exp_div_start - self.exp_div_step * (to - 3) as f32
        } else {
            1.0
        };
        (self.exp_base as f64 * lv as f64 / div.max(0.1) as f64).round() as u64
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
        assert_eq!(t.exp_to_next(1), 1000);
        assert_eq!(t.exp_to_next(2), 1053);
        assert_eq!(t.exp_to_next(9), 7500);
        assert_eq!(t.exp_to_next(10), 9091);
        assert_eq!(t.exp_to_next(11), 11000);
        assert_eq!(t.exp_to_next(49), 49000);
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
