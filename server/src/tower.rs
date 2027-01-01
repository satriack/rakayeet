//! Nuke Launcher: satu per akun, dibeli di toko (level akun minimal), dipasang sekali per ronde
//! di tempat karakter berdiri (tombol L / PLANT). Siap dipakai `arm_t` detik setelah dipasang.
//! Tiap kapten kalah memberi +1 misil; L lagi meluncurkan misil yang jatuh di tengah map setelah
//! hitung mundur: true damage ke semua musuh + slow global. Upgrade +L → +L+1 memakai 7 orb
//! (1 tiap jenis) berlevel +L dan coin; gagal tidak merusak launcher.

use axum::{extract::State, http::HeaderMap, http::StatusCode, response::Response, routing::post, Router};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;

use crate::{
    accounts::{reply, ApiState},
    inventory::{err, server_err, view_json, who, KIND_ORB, ORB_TYPES},
};

/// Level tower tertinggi (upgrade terakhir memakai orb +7).
pub const TOWER_MAX: u8 = 8;
const N: usize = TOWER_MAX as usize + 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TowerTuning {
    /// Harga di toko (coin) dan level akun minimal untuk membeli.
    pub price: u32,
    pub min_level: u8,
    /// True damage nuklir ke setiap musuh di map, per level launcher +0..+8.
    pub nuke_dmg: [f32; N],
    /// Detik setelah dipasang sampai launcher bisa meluncurkan misil.
    pub arm_t: f32,
    /// Hitung mundur dari luncur sampai nuklir jatuh (detik).
    pub countdown: f32,
    /// Slow semua musuh di map setelah nuklir jatuh (%), dan lamanya (detik, tidak menumpuk).
    pub slow_pct: f32,
    pub slow_t: f32,
    /// Jeda antar misil di satu map (detik), berlaku bersama untuk semua pemain di ronde itu.
    pub launch_cd: f32,
    /// Tambahan true damage per level pemain yang meluncurkan.
    pub dmg_per_level: f32,
    /// Misil hanya bisa diluncurkan bila pemain berdiri dalam radius ini (meter) dari launcher-nya.
    pub launch_radius: f32,
    /// Peluang berhasil (%) upgrade dari +0..+7.
    pub up_ok: [f32; N - 1],
    /// Biaya coin tiap percobaan upgrade dari +0..+7 (hangus berhasil atau gagal).
    pub up_cost: [u32; N - 1],
    /// Pembagian hasil gagal (bobot): 1 orb pecah, semua orb utuh, semua orb turun 1 grade.
    pub fail_break_one: f32,
    pub fail_keep: f32,
    pub fail_down: f32,
}

impl Default for TowerTuning {
    fn default() -> Self {
        Self {
            price: 100_000,
            min_level: 20,
            nuke_dmg: [2000.0, 4000.0, 6000.0, 8000.0, 10000.0, 12000.0, 14000.0, 16000.0, 18000.0],
            arm_t: 30.0,
            countdown: 10.0,
            slow_pct: 25.0,
            slow_t: 15.0,
            launch_cd: 30.0,
            dmg_per_level: 50.0,
            launch_radius: 6.0,
            up_ok: [71.0, 62.0, 53.0, 44.0, 34.0, 25.0, 16.0, 7.0],
            up_cost: [10_000, 20_000, 30_000, 40_000, 50_000, 60_000, 70_000, 80_000],
            fail_break_one: 34.0,
            fail_keep: 33.0,
            fail_down: 33.0,
        }
    }
}

impl TowerTuning {
    pub fn validate(&self, e: &mut Vec<String>) {
        let mut chk = |name: String, v: f32, lo: f32, hi: f32| {
            if !v.is_finite() || v < lo || v > hi {
                e.push(format!("{name}: harus {lo}–{hi}"));
            }
        };
        chk("tower.price".into(), self.price as f32, 0.0, 1e9);
        chk("tower.min_level".into(), self.min_level as f32, 1.0, 255.0);
        for i in 0..N {
            chk(format!("tower.nuke_dmg[{i}]"), self.nuke_dmg[i], 0.0, 1e7);
        }
        chk("tower.arm_t".into(), self.arm_t, 0.0, 600.0);
        chk("tower.countdown".into(), self.countdown, 0.0, 60.0);
        chk("tower.slow_pct".into(), self.slow_pct, 0.0, 100.0);
        chk("tower.slow_t".into(), self.slow_t, 0.0, 600.0);
        chk("tower.launch_cd".into(), self.launch_cd, 0.0, 600.0);
        chk("tower.dmg_per_level".into(), self.dmg_per_level, 0.0, 1e6);
        chk("tower.launch_radius".into(), self.launch_radius, 1.0, 300.0);
        for i in 0..N - 1 {
            chk(format!("tower.up_ok[{i}]"), self.up_ok[i], 0.0, 100.0);
            chk(format!("tower.up_cost[{i}]"), self.up_cost[i] as f32, 0.0, 1e9);
        }
        for (k, v) in [("fail_break_one", self.fail_break_one), ("fail_keep", self.fail_keep), ("fail_down", self.fail_down)] {
            chk(format!("tower.{k}"), v, 0.0, 100.0);
        }
        if self.fail_break_one + self.fail_keep + self.fail_down <= 0.0 {
            e.push("tower.fail_*: jumlah bobot harus > 0".into());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TowerUp {
    Ok,
    /// Salah satu dari 7 orb pecah.
    BreakOne,
    /// Semua orb utuh.
    Keep,
    /// Semua orb turun 1 grade.
    Down,
}

impl TowerUp {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::BreakOne => "break_one",
            Self::Keep => "keep",
            Self::Down => "down",
        }
    }
}

/// `r` acak 0..1. Orb +0 tidak bisa turun grade, jadi hasil "turun" dari +0 menjadi "utuh".
pub fn roll_up(t: &TowerTuning, from: u8, r: f32) -> TowerUp {
    let ok = t.up_ok[from.min(TOWER_MAX - 1) as usize] / 100.0;
    if r < ok {
        return TowerUp::Ok;
    }
    let total = t.fail_break_one + t.fail_keep + t.fail_down;
    let f = (r - ok) / (1.0 - ok).max(1e-6) * total;
    let res = if f < t.fail_break_one {
        TowerUp::BreakOne
    } else if f < t.fail_break_one + t.fail_keep {
        TowerUp::Keep
    } else {
        TowerUp::Down
    };
    if res == TowerUp::Down && from == 0 {
        TowerUp::Keep
    } else {
        res
    }
}

/// Nuke Launcher yang sudah dipasang di ronde ini.
#[derive(Debug, Clone)]
pub struct Placed {
    pub x: f32,
    pub z: f32,
    pub lvl: u8,
    /// Sisa detik sampai bisa meluncurkan misil.
    pub arm: f32,
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/tower/upgrade", post(upgrade))
        .layer(axum::extract::DefaultBodyLimit::max(1024))
        .with_state(state)
}

/// Upgrade tower: server memilih sendiri 1 orb tiap jenis setingkat level tower.
async fn upgrade(State(st): State<ApiState>, h: HeaderMap) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let t = crate::tuning::get();
    let tt = &t.tower;
    // angka acak diambil sebelum await (ThreadRng tidak Send)
    let (r_roll, r_pick): (f32, f32) = {
        let mut rng = rand::thread_rng();
        (rng.gen(), rng.gen())
    };
    let run = async {
        let mut tx = db.begin().await?;
        let (coins, lvl): (i64, Option<i16>) =
            sqlx::query_as("SELECT coins, tower_lvl FROM users WHERE id=$1 FOR UPDATE").bind(u.id).fetch_one(&mut *tx).await?;
        let Some(lvl) = lvl else { return Ok(Err("no_tower")) };
        if lvl as u8 >= TOWER_MAX {
            return Ok(Err("tower_max"));
        }
        let rows = sqlx::query(
            "SELECT DISTINCT ON (sub) id FROM items WHERE user_id=$1 AND kind=$2 AND lvl=$3 ORDER BY sub, id",
        )
        .bind(u.id)
        .bind(KIND_ORB)
        .bind(lvl)
        .fetch_all(&mut *tx)
        .await?;
        if rows.len() < ORB_TYPES as usize {
            return Ok(Err("need_orbs"));
        }
        let ids: Vec<i64> = rows.iter().map(|r| r.get(0)).collect();
        let cost = tt.up_cost[lvl as usize] as i64;
        if coins < cost {
            return Ok(Err("no_coins"));
        }
        let res = roll_up(tt, lvl as u8, r_roll);
        sqlx::query("UPDATE users SET coins = coins - $2 WHERE id=$1").bind(u.id).bind(cost).execute(&mut *tx).await?;
        match res {
            TowerUp::Ok => {
                sqlx::query("UPDATE users SET tower_lvl = tower_lvl + 1 WHERE id=$1").bind(u.id).execute(&mut *tx).await?;
                sqlx::query("DELETE FROM items WHERE user_id=$1 AND id = ANY($2)").bind(u.id).bind(&ids).execute(&mut *tx).await?;
            }
            TowerUp::BreakOne => {
                let one = ids[((r_pick * ids.len() as f32) as usize).min(ids.len() - 1)];
                sqlx::query("DELETE FROM items WHERE user_id=$1 AND id=$2").bind(u.id).bind(one).execute(&mut *tx).await?;
            }
            TowerUp::Keep => {}
            TowerUp::Down => {
                sqlx::query("UPDATE items SET lvl = lvl - 1 WHERE user_id=$1 AND id = ANY($2) AND lvl > 0")
                    .bind(u.id)
                    .bind(&ids)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sqlx::query("INSERT INTO tower_upgrades (user_id, from_lvl, cost, result) VALUES ($1,$2,$3,$4)")
            .bind(u.id)
            .bind(lvl)
            .bind(cost)
            .bind(res.name())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(res))
    };
    match run.await {
        Ok(Err(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(Ok(res)) => match view_json(&db, u.id).await {
            Ok(mut v) => {
                v["result"] = json!(res.name());
                reply(StatusCode::OK, v)
            }
            Err(e) => server_err(e),
        },
        Err(e) => server_err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_odds_fall_from_71_to_7() {
        let t = TowerTuning::default();
        assert_eq!(t.up_ok[0], 71.0);
        assert_eq!(t.up_ok[7], 7.0);
        assert!(t.up_ok.windows(2).all(|w| w[0] > w[1]));
        let mut e = vec![];
        t.validate(&mut e);
        assert!(e.is_empty(), "{e:?}");
    }

    #[test]
    fn roll_splits_failures_and_plus0_never_downgrades() {
        let t = TowerTuning::default();
        assert_eq!(roll_up(&t, 0, 0.70), TowerUp::Ok);
        assert_eq!(roll_up(&t, 0, 0.72), TowerUp::BreakOne);
        // di +0 bagian "turun grade" jadi "utuh"
        assert_eq!(roll_up(&t, 0, 0.999), TowerUp::Keep);
        assert_eq!(roll_up(&t, 3, 0.999), TowerUp::Down);
        assert_eq!(roll_up(&t, 7, 0.06), TowerUp::Ok);
        assert_ne!(roll_up(&t, 7, 0.08), TowerUp::Ok);
        let mut n = [0u32; 3];
        for i in 0..100_000 {
            match roll_up(&t, 5, i as f32 / 100_000.0) {
                TowerUp::Ok => {}
                TowerUp::BreakOne => n[0] += 1,
                TowerUp::Keep => n[1] += 1,
                TowerUp::Down => n[2] += 1,
            }
        }
        let fail = (n[0] + n[1] + n[2]) as f32;
        assert!((fail / 100_000.0 - 0.75).abs() < 0.01);
        assert!((n[0] as f32 / fail - 0.34).abs() < 0.01);
    }

    #[test]
    fn nuke_damage_adds_2000_per_level() {
        let t = TowerTuning::default();
        assert!(t.nuke_dmg.iter().enumerate().all(|(l, d)| *d == 2000.0 * (l + 1) as f32));
    }
}
