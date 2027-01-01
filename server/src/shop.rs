//! Toko: beli senjata (semua jenis & tier), item Pelepas Orb, dan tower +0 pakai coin. Toko tidak menjual orb.

use axum::{extract::State, http::HeaderMap, http::StatusCode, response::Response, Json};
use serde::Deserialize;
use serde_json::json;

use crate::{
    accounts::{reply, ApiState},
    inventory::{err, roll_def, server_err, view_json, KIND_WEAPON, TIERS, WEAPONS},
};

#[derive(Deserialize)]
pub struct Buy {
    /// Senjata: jenis `ci` (0..5) & tier `ti` (0..5).
    weapon: Option<WeaponPick>,
    /// Item Pelepas Orb (jumlah, 1..10).
    remover: Option<u32>,
    /// Tower ketapel +0 (sekali per akun, level akun minimal).
    #[serde(default)]
    tower: bool,
}

#[derive(Deserialize)]
struct WeaponPick {
    ci: u8,
    ti: u8,
}

/// Barang yang dibeli: senjata (jenis, tier) atau sejumlah Pelepas Orb.
enum Goods {
    Weapon(u8, u8),
    Remover(u32),
    Tower,
}

pub async fn buy(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Buy>) -> Response {
    let (u, db) = match crate::inventory::who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let t = crate::tuning::get();
    let goods = match (b.weapon, b.remover, b.tower) {
        (Some(w), None, false) if w.ci < WEAPONS && w.ti < TIERS => Goods::Weapon(w.ci, w.ti),
        (None, Some(n), false) if (1..=10).contains(&n) => Goods::Remover(n),
        (None, None, true) => Goods::Tower,
        _ => return err(StatusCode::BAD_REQUEST, "bad_request"),
    };
    let (what, cost) = match goods {
        Goods::Weapon(ci, ti) => (format!("weapon:{ci}:{ti}"), t.shop_weapon_price[ti as usize] as i64),
        Goods::Remover(n) => (format!("remover:{n}"), t.remover_price as i64 * n as i64),
        Goods::Tower => ("tower".to_owned(), t.tower.price as i64),
    };
    let run = async {
        let mut tx = db.begin().await?;
        let (coins, exp, tower): (i64, i64, Option<i16>) =
            sqlx::query_as("SELECT coins, exp, tower_lvl FROM users WHERE id=$1 FOR UPDATE").bind(u.id).fetch_one(&mut *tx).await?;
        if coins < cost {
            return Ok(Some("no_coins"));
        }
        match goods {
            Goods::Weapon(ci, ti) => {
                let n: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE user_id=$1 AND kind=$2")
                    .bind(u.id)
                    .bind(KIND_WEAPON)
                    .fetch_one(&mut *tx)
                    .await?;
                if n >= t.inv_max_weapon as i64 {
                    return Ok(Some("bag_full"));
                }
                sqlx::query("INSERT INTO items (user_id, kind, sub, lvl, def) VALUES ($1, 0, $2, $3, $4)")
                    .bind(u.id)
                    .bind(ci as i16)
                    .bind(ti as i16)
                    .bind(roll_def(ci, ti))
                    .execute(&mut *tx)
                    .await?;
            }
            Goods::Remover(n) => {
                sqlx::query("UPDATE users SET orb_removers = orb_removers + $2 WHERE id=$1").bind(u.id).bind(n as i32).execute(&mut *tx).await?;
            }
            Goods::Tower => {
                if tower.is_some() {
                    return Ok(Some("tower_owned"));
                }
                if crate::coop::level_for(exp.max(0) as u64) < t.tower.min_level {
                    return Ok(Some("level_low"));
                }
                sqlx::query("UPDATE users SET tower_lvl = 0 WHERE id=$1").bind(u.id).execute(&mut *tx).await?;
            }
        }
        sqlx::query("UPDATE users SET coins = coins - $2 WHERE id=$1").bind(u.id).bind(cost).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO shop_purchases (user_id, what, cost) VALUES ($1, $2, $3)").bind(u.id).bind(&what).bind(cost).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(None)
    };
    match run.await {
        Ok(Some(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(None) => match view_json(&db, u.id).await {
            Ok(mut v) => {
                v["bought"] = json!(what);
                reply(StatusCode::OK, v)
            }
            Err(e) => server_err(e),
        },
        Err(e) => server_err(e),
    }
}
