//! Talent: poin tambahan yang dibeli pakai coin (biaya naik tiap poin).
//! Aturan: setelah beli, selisih talent tertinggi − terendah (skala 100 poin) ≤ `tl_gap`.
//! Reset: bayar `tl_reset_cost`, dapat kembali `tl_refund_pct`% coin yang sudah dipakai.

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgPool, Row};

use crate::{
    accounts::{cookie_token, reply, ApiState},
    tuning::Tuning,
};

pub const N: usize = 6;
/// Nama pendek (kolom DB `tl_<key>`, field tuning `tl_<key>_*`).
pub const KEYS: [&str; N] = ["cmb", "nim", "fort", "aeg", "fleet", "leth"];

pub type Talents = [u32; N];

/// Biaya membeli poin berikutnya saat level talent `i` = `have`.
pub fn cost(t: &Tuning, i: usize, have: u32) -> i64 {
    let c = t.talent(i);
    (c.base as f64 * (1.0 + c.g as f64 / 100.0).powi(have as i32)).round() as i64
}

/// Nilai talent di skala 100 poin (maks 10 → ×10).
fn scaled(t: &Tuning, i: usize, lv: u32) -> f32 {
    lv as f32 * 100.0 / t.talent(i).max.max(1) as f32
}

/// Alasan tidak bisa beli poin talent `i`, atau None bila boleh.
pub fn can_buy(t: &Tuning, tal: &Talents, i: usize) -> Option<&'static str> {
    if tal[i] >= t.talent(i).max {
        return Some("max");
    }
    let mut next = *tal;
    next[i] += 1;
    let v: Vec<f32> = (0..N).map(|k| scaled(t, k, next[k])).collect();
    let (hi, lo) = (v.iter().cloned().fold(f32::MIN, f32::max), v.iter().cloned().fold(f32::MAX, f32::min));
    if hi - lo > t.tl_gap as f32 + 1e-3 {
        return Some("gap");
    }
    None
}

fn cols() -> String {
    KEYS.iter().map(|k| format!("tl_{k}")).collect::<Vec<_>>().join(", ")
}

fn read(r: &sqlx::postgres::PgRow, from: usize) -> Talents {
    std::array::from_fn(|i| r.get::<i32, _>(from + i).max(0) as u32)
}

pub async fn load(db: &PgPool, uid: i64) -> Result<(Talents, i64), sqlx::Error> {
    let r = sqlx::query(&format!("SELECT {}, tl_spent FROM users WHERE id=$1", cols())).bind(uid).fetch_one(db).await?;
    Ok((read(&r, 0), r.get::<i64, _>(N)))
}

/// Data untuk client: level, biaya berikutnya, alasan terkunci, config.
pub fn view(t: &Tuning, tal: &Talents, spent: i64) -> serde_json::Value {
    json!({
        "lv": tal,
        "spent": spent,
        "cost": (0..N).map(|i| if tal[i] >= t.talent(i).max { None } else { Some(cost(t, i, tal[i])) }).collect::<Vec<_>>(),
        "block": (0..N).map(|i| can_buy(t, tal, i)).collect::<Vec<_>>(),
        "amt": (0..N).map(|i| t.talent(i).amt).collect::<Vec<_>>(),
        "max": (0..N).map(|i| t.talent(i).max).collect::<Vec<_>>(),
        "gap": t.tl_gap, "reset_cost": t.tl_reset_cost, "refund_pct": t.tl_refund_pct,
        "refund": (spent as f64 * t.tl_refund_pct as f64 / 100.0).floor() as i64,
    })
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/talents/buy", post(buy))
        .route("/api/talents/reset", post(reset))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(state)
}

fn err(status: StatusCode, code: &str) -> Response {
    reply(status, json!({ "error": code }))
}

async fn who(st: &ApiState, h: &HeaderMap) -> Result<(i64, PgPool), Response> {
    if !crate::ws::origin_allowed(h, &st.allowed_origins) {
        return Err(err(StatusCode::FORBIDDEN, "origin"));
    }
    let Some(db) = st.accounts.pg().cloned() else {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "no_db"));
    };
    let u = match cookie_token(h) {
        Some(t) => st.accounts.user_for_token(&t).await,
        None => None,
    };
    match u.filter(|u| !u.banned()) {
        Some(u) => Ok((u.id, db)),
        None => Err(err(StatusCode::UNAUTHORIZED, "unauthorized")),
    }
}

#[derive(Deserialize)]
struct Buy {
    t: usize,
}

async fn locked(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, uid: i64) -> Result<(Talents, i64, i64), sqlx::Error> {
    let r = sqlx::query(&format!("SELECT {}, tl_spent, coins FROM users WHERE id=$1 FOR UPDATE", cols()))
        .bind(uid)
        .fetch_one(&mut **tx)
        .await?;
    Ok((read(&r, 0), r.get::<i64, _>(N), r.get::<i64, _>(N + 1)))
}

async fn done(db: &PgPool, uid: i64, t: &Tuning) -> Response {
    match (load(db, uid).await, sqlx::query_scalar::<_, i64>("SELECT coins FROM users WHERE id=$1").bind(uid).fetch_one(db).await) {
        (Ok((tal, spent)), Ok(coins)) => reply(StatusCode::OK, json!({ "ok": true, "coins": coins.max(0), "talents": view(t, &tal, spent) })),
        _ => err(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

async fn buy(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Buy>) -> Response {
    let (uid, db) = match who(&st, &h).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if b.t >= N {
        return err(StatusCode::BAD_REQUEST, "bad_talent");
    }
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let (tal, _, coins) = locked(&mut tx, uid).await?;
        if let Some(why) = can_buy(&t, &tal, b.t) {
            return Ok(Err(why));
        }
        let c = cost(&t, b.t, tal[b.t]);
        if coins < c {
            return Ok(Err("no_coins"));
        }
        // nama kolom dari daftar tetap, bukan dari input
        let col = format!("tl_{}", KEYS[b.t]);
        sqlx::query(&format!("UPDATE users SET {col} = {col} + 1, coins = coins - $2, tl_spent = tl_spent + $2 WHERE id=$1"))
            .bind(uid)
            .bind(c)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(()))
    };
    match run.await {
        Ok(Ok(())) => done(&db, uid, &t).await,
        Ok(Err(code)) => err(StatusCode::BAD_REQUEST, code),
        Err(e) => {
            tracing::warn!(error = %e, "beli talent gagal");
            err(StatusCode::INTERNAL_SERVER_ERROR, "server")
        }
    }
}

async fn reset(State(st): State<ApiState>, h: HeaderMap) -> Response {
    let (uid, db) = match who(&st, &h).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let (tal, spent, coins) = locked(&mut tx, uid).await?;
        if tal.iter().all(|&x| x == 0) {
            return Ok(Err("nothing"));
        }
        let refund = (spent as f64 * t.tl_refund_pct as f64 / 100.0).floor() as i64;
        let after = coins + refund - t.tl_reset_cost as i64;
        if after < 0 {
            return Ok(Err("no_coins"));
        }
        let zero = KEYS.iter().map(|k| format!("tl_{k} = 0")).collect::<Vec<_>>().join(", ");
        sqlx::query(&format!("UPDATE users SET {zero}, tl_spent = 0, coins = $2 WHERE id=$1")).bind(uid).bind(after).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(()))
    };
    match run.await {
        Ok(Ok(())) => done(&db, uid, &t).await,
        Ok(Err(code)) => err(StatusCode::BAD_REQUEST, code),
        Err(e) => {
            tracing::warn!(error = %e, "reset talent gagal");
            err(StatusCode::INTERNAL_SERVER_ERROR, "server")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_curve() {
        let t = Tuning::default();
        assert_eq!(cost(&t, 0, 0), 10_000);
        assert_eq!(cost(&t, 0, 1), 10_250);
        assert_eq!(cost(&t, 4, 0), 12_500);
        assert_eq!(cost(&t, 4, 1), 16_875);
        assert_eq!(cost(&t, 3, 0), 12_500);
        assert_eq!(cost(&t, 2, 0), 7_500);
    }

    #[test]
    fn gap_rule_scales_ten_point_talents() {
        let t = Tuning::default();
        // contoh user: Aegis 79 → 80 dengan Fleet 5 (=50), Lethal 6 (=60) → ditolak
        let mut tal: Talents = [80, 80, 80, 79, 5, 6];
        assert_eq!(can_buy(&t, &tal, 3), Some("gap"));
        assert_eq!(can_buy(&t, &tal, 4), None, "Fleet 6 = 60 boleh");
        tal[4] = 6;
        assert_eq!(can_buy(&t, &tal, 3), None, "80 − 60 = 20 boleh");
        // dari nol: Fleet 2 (=20) boleh, Fleet 3 (=30) tidak
        let mut z: Talents = [0; N];
        assert_eq!(can_buy(&t, &z, 4), None);
        z[4] = 2;
        assert_eq!(can_buy(&t, &z, 4), Some("gap"));
        // Combat 20 → 21 butuh semua minimal 1
        let c: Talents = [20, 0, 0, 0, 0, 0];
        assert_eq!(can_buy(&t, &c, 0), Some("gap"));
    }

    #[test]
    fn max_blocks() {
        let t = Tuning::default();
        assert_eq!(can_buy(&t, &[100, 100, 100, 100, 10, 9], 4), Some("max"));
        assert_eq!(can_buy(&t, &[100, 100, 100, 100, 10, 9], 5), None);
    }

    #[test]
    fn lowest_talent_always_buyable() {
        let t = Tuning::default();
        // dari mana saja yang sah, talent terendah (yang belum maks) selalu bisa dibeli
        let mut tal: Talents = [0; N];
        for _ in 0..500 {
            let i = (0..N).filter(|&i| tal[i] < t.talent(i).max).min_by(|&a, &b| scaled(&t, a, tal[a]).total_cmp(&scaled(&t, b, tal[b])));
            let Some(i) = i else { break };
            assert_eq!(can_buy(&t, &tal, i), None, "{tal:?} → {i}");
            tal[i] += 1;
        }
        assert_eq!(tal, [100, 100, 100, 100, 10, 10]);
    }
}
