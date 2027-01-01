//! Poin status karakter: didapat tiap naik level, dipasang permanen (tidak bisa direset).

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgPool, Row};

use crate::{
    accounts::{cookie_token, reply, ApiState},
    coop::level_for,
    tuning::Tuning,
};

/// Jumlah poin yang dipasang di tiap status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub hp: u32,
    pub dmg: u32,
    pub def: u32,
    pub spd: u32,
    pub aspd: u32,
    /// Level talent (dibeli pakai coin), lihat `talents::KEYS`.
    #[serde(skip)]
    pub tal: crate::talents::Talents,
    /// Level tower ketapel milik akun (None = belum punya).
    #[serde(skip)]
    pub tower: Option<u8>,
}

impl Stats {
    pub fn used(&self) -> u32 {
        self.hp + self.dmg + self.def + self.spd + self.aspd
    }
}

/// Total poin dari level (level 1 = 0 poin).
pub fn earned(t: &Tuning, level: u8) -> u32 {
    (level.max(1) as u32 - 1) * t.stat_per_level
}

pub async fn load(db: &PgPool, uid: i64) -> Result<Stats, sqlx::Error> {
    let r = sqlx::query("SELECT st_hp, st_dmg, st_def, st_spd, st_aspd, tower_lvl FROM users WHERE id=$1")
        .bind(uid)
        .fetch_one(db)
        .await?;
    let g = |i: usize| r.get::<i32, _>(i).max(0) as u32;
    let (tal, _) = crate::talents::load(db, uid).await?;
    let tower = r.get::<Option<i16>, _>(5).map(|l| l.clamp(0, crate::tower::TOWER_MAX as i16) as u8);
    Ok(Stats { hp: g(0), dmg: g(1), def: g(2), spd: g(3), aspd: g(4), tal, tower })
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/stats", post(spend))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(state)
}

#[derive(Deserialize)]
struct Spend {
    stat: String,
    n: u32,
}

fn err(status: StatusCode, code: &str) -> axum::response::Response {
    reply(status, json!({ "error": code }))
}

async fn spend(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Spend>) -> axum::response::Response {
    if !crate::ws::origin_allowed(&h, &st.allowed_origins) {
        return err(StatusCode::FORBIDDEN, "origin");
    }
    let col = match b.stat.as_str() {
        "hp" => "st_hp",
        "dmg" => "st_dmg",
        "def" => "st_def",
        "spd" => "st_spd",
        "aspd" => "st_aspd",
        _ => return err(StatusCode::BAD_REQUEST, "bad_stat"),
    };
    if b.n == 0 || b.n > 1000 {
        return err(StatusCode::BAD_REQUEST, "bad_n");
    }
    let Some(db) = st.accounts.pg().cloned() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no_db");
    };
    let u = match cookie_token(&h) {
        Some(t) => st.accounts.user_for_token(&t).await,
        None => None,
    };
    let Some(u) = u.filter(|u| !u.banned()) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let exp: i64 = sqlx::query_scalar("SELECT exp FROM users WHERE id=$1 FOR UPDATE")
            .bind(u.id)
            .fetch_one(&mut *tx)
            .await?;
        let r = sqlx::query("SELECT st_hp, st_dmg, st_def, st_spd, st_aspd FROM users WHERE id=$1")
            .bind(u.id)
            .fetch_one(&mut *tx)
            .await?;
        let used: u32 = (0..5).map(|i| r.get::<i32, _>(i).max(0) as u32).sum();
        let free = earned(&t, level_for(exp.max(0) as u64)).saturating_sub(used);
        if b.n > free {
            return Ok(false);
        }
        // nama kolom dari daftar tetap di atas, bukan dari input
        sqlx::query(&format!("UPDATE users SET {col} = {col} + $2 WHERE id=$1"))
            .bind(u.id)
            .bind(b.n as i32)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    };
    match run.await {
        Ok(true) => reply(StatusCode::OK, json!({ "ok": true })),
        Ok(false) => err(StatusCode::BAD_REQUEST, "no_points"),
        Err(e) => {
            tracing::warn!(error = %e, "pasang poin gagal");
            err(StatusCode::INTERNAL_SERVER_ERROR, "server")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_points_per_level() {
        let t = Tuning::default();
        assert_eq!(earned(&t, 1), 0);
        assert_eq!(earned(&t, 2), 2);
        assert_eq!(earned(&t, 11), 20);
        assert_eq!(Stats { hp: 1, dmg: 2, def: 3, spd: 4, aspd: 5, tal: [9; 6], tower: None }.used(), 15);
    }
}
