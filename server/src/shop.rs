//! Toko: beli senjata (semua jenis & tier) dan item Pelepas Orb pakai coin. Toko tidak menjual orb.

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
}

pub async fn buy(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Buy>) -> Response {
    let (u, db) = match crate::inventory::who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let t = crate::tuning::get();
    let goods = match (b.weapon, b.remover) {
        (Some(w), None) if w.ci < WEAPONS && w.ti < TIERS => Goods::Weapon(w.ci, w.ti),
        (None, Some(n)) if (1..=10).contains(&n) => Goods::Remover(n),
        _ => return err(StatusCode::BAD_REQUEST, "bad_request"),
    };
    let (what, cost) = match goods {
        Goods::Weapon(ci, ti) => (format!("weapon:{ci}:{ti}"), t.shop_weapon_price[ti as usize] as i64),
        Goods::Remover(n) => (format!("remover:{n}"), t.remover_price as i64 * n as i64),
    };
    let run = async {
        let mut tx = db.begin().await?;
        let coins: i64 = sqlx::query_scalar("SELECT coins FROM users WHERE id=$1 FOR UPDATE").bind(u.id).fetch_one(&mut *tx).await?;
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
