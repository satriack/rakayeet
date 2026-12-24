//! Inventori akun: senjata & orb. Semua aturan (pasang, upgrade, buang) dicek di server.

use axum::{
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgPool, Row};

use crate::{
    accounts::{cookie_token, reply, ApiState, User},
    tuning::Tuning,
};

pub const KIND_WEAPON: i16 = 0;
pub const KIND_ORB: i16 = 1;

pub const CRIMSON: u8 = 0;
pub const VIOLET_MELEE: u8 = 1;
pub const VIOLET_RANGED: u8 = 2;
pub const SOLARIS: u8 = 3;
pub const VERDANT: u8 = 4;
pub const AZURE: u8 = 5;
pub const INDIGO: u8 = 6;
pub const ORB_TYPES: u8 = 7;
pub const ORB_MAX: u8 = 7;
pub const WEAPONS: u8 = 6;
pub const TIERS: u8 = 6;
pub const SLOTS: i16 = 2;

/// Orb hanya bisa dipasang ke senjata yang memakai kemampuannya.
pub fn orb_fits(orb: u8, ci: u8) -> bool {
    let melee = ci < 4;
    match orb {
        VIOLET_MELEE | AZURE => melee,
        VIOLET_RANGED | INDIGO => !melee,
        o => o < ORB_TYPES,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WeaponLoad {
    pub id: i64,
    pub ci: u8,
    pub ti: u8,
    /// (jenis, level) orb yang terpasang.
    pub orbs: Vec<(u8, u8)>,
    /// Defense dasar senjata (hasil undian).
    pub def: f32,
}

/// Efek gabungan orb pada satu senjata (persen kecuali `ms`).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq)]
pub struct OrbFx {
    pub dmg: f32,
    /// Pengurangan jeda serangan/combo (% dari jeda; beberapa orb dijumlahkan).
    pub delay: f32,
    pub spd: f32,
    pub def: f32,
    pub kb: f32,
    pub slow: f32,
    /// Tambahan durasi slow (detik) dari orb Indigo.
    pub slow_t: f32,
}

pub fn fx(t: &Tuning, ci: u8, orbs: &[(u8, u8)]) -> OrbFx {
    let mut f = OrbFx::default();
    for &(o, lv) in orbs {
        if !orb_fits(o, ci) {
            continue;
        }
        let l = lv.min(ORB_MAX) as usize;
        match o {
            CRIMSON => f.dmg += t.orb_crimson[l],
            VIOLET_MELEE => f.delay += t.orb_violet_melee_pct[l],
            VIOLET_RANGED => f.delay += if ci == 4 { t.orb_violet_bow_pct[l] } else { t.orb_violet_gun_pct[l] },
            SOLARIS => f.spd += t.orb_solaris[l],
            VERDANT => f.def += t.orb_verdant[l],
            AZURE => f.kb += t.orb_azure[l],
            INDIGO => {
                f.slow += t.orb_indigo[l];
                f.slow_t += t.orb_indigo_t[l];
            }
            _ => {}
        }
    }
    f
}

/// Jeda `base` detik dipotong `pct` persen (berlaku sama untuk jeda panjang maupun pendek),
/// tapi tidak di bawah batas minimal.
pub fn faster(t: &Tuning, base: f32, pct: f32) -> f32 {
    if pct <= 0.0 {
        return base;
    }
    (base * (1.0 - pct / 100.0)).max(base * t.orb_min_delay_pct / 100.0)
}

/// Hasil undian upgrade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UpResult {
    Ok,
    Fail,
    BreakOne,
    BreakBoth,
}

pub fn roll_upgrade(t: &Tuning, from: u8, r: f32) -> UpResult {
    let i = from.min(ORB_MAX - 1) as usize;
    let r = r * 100.0;
    if r < t.orb_up_ok[i] {
        UpResult::Ok
    } else if r < t.orb_up_ok[i] + t.orb_up_both[i] {
        UpResult::BreakBoth
    } else if r < t.orb_up_ok[i] + t.orb_up_both[i] + t.orb_up_one[i] {
        UpResult::BreakOne
    } else {
        UpResult::Fail
    }
}

/// Hasil undian gabung senjata: gagal selalu memecahkan satu atau keduanya.
pub fn roll_combine(t: &Tuning, tier: u8, r: f32, r2: f32) -> UpResult {
    let i = (tier as usize).min(4);
    if r * 100.0 < t.wcomb_ok[i] {
        UpResult::Ok
    } else if r2 * 100.0 < t.wcomb_both_pct {
        UpResult::BreakBoth
    } else {
        UpResult::BreakOne
    }
}

/// Orb level `lv` boleh dipasang di senjata tier `ti`?
pub fn orb_lvl_ok(t: &Tuning, ti: u8, lv: u8) -> bool {
    lv <= t.orb_max_lvl[(ti as usize).min(5)]
}

// ------------------------------------------------------------------ database

/// Orb yang levelnya melebihi batas tier senjatanya dikembalikan ke tas.
async fn unequip_over(db: &PgPool, uid: i64, t: &Tuning) -> Result<(), sqlx::Error> {
    let max: Vec<i16> = t.orb_max_lvl.iter().map(|&x| x as i16).collect();
    sqlx::query(
        "UPDATE items o SET on_item=NULL, slot=NULL FROM items w
         WHERE o.user_id=$1 AND o.on_item=w.id AND o.lvl > ($2::int2[])[w.lvl+1]",
    )
    .bind(uid)
    .bind(max)
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
struct Item {
    id: i64,
    kind: i16,
    sub: u8,
    lvl: u8,
    on_item: Option<i64>,
    slot: Option<i16>,
    def: Option<f32>,
}

async fn items(db: &PgPool, uid: i64) -> Result<Vec<Item>, sqlx::Error> {
    let rows = sqlx::query("SELECT id, kind, sub, lvl, on_item, slot, def FROM items WHERE user_id=$1 ORDER BY kind, sub, lvl DESC, id")
        .bind(uid)
        .fetch_all(db)
        .await?;
    Ok(rows
        .iter()
        .map(|r| Item {
            id: r.get(0),
            kind: r.get(1),
            sub: r.get::<i16, _>(2) as u8,
            lvl: r.get::<i16, _>(3) as u8,
            on_item: r.get(4),
            slot: r.get(5),
            def: r.get(6),
        })
        .collect())
}

/// Akun yang sudah ambil paket awal tapi tidak punya senjata (jaga-jaga) diberi tombak Plastik.
async fn ensure_starter(db: &PgPool, uid: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO items (user_id, kind, sub, lvl, def) SELECT $1, 0, 0, 0, $2
         WHERE (SELECT starter_done FROM users WHERE id=$1)
           AND NOT EXISTS (SELECT 1 FROM items WHERE user_id=$1 AND kind=0)",
    )
    .bind(uid)
    .bind(roll_def(0, 0))
    .execute(db)
    .await?;
    Ok(())
}

/// Masuk game tanpa memilih paket awal (client lama/dimodif): beri tombak Plastik tanpa orb.
async fn force_starter(db: &PgPool, uid: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET starter_done=true WHERE id=$1").bind(uid).execute(db).await?;
    ensure_starter(db, uid).await
}

/// Paket awal: senjata Plastik `ci` + orb `orb` +0 terpasang. None = sukses, Some(kode) = ditolak.
pub async fn claim_starter(db: &PgPool, uid: i64, ci: u8, orb: u8) -> Result<Option<&'static str>, sqlx::Error> {
    if ci >= WEAPONS || orb >= ORB_TYPES {
        return Ok(Some("bad_pick"));
    }
    if !orb_fits(orb, ci) {
        return Ok(Some("orb_not_fit"));
    }
    let mut tx = db.begin().await?;
    let r = sqlx::query("UPDATE users SET starter_done=true WHERE id=$1 AND NOT starter_done").bind(uid).execute(&mut *tx).await?;
    if r.rows_affected() != 1 {
        return Ok(Some("starter_done"));
    }
    let wid: i64 = sqlx::query_scalar("INSERT INTO items (user_id, kind, sub, lvl, def) VALUES ($1, 0, $2, 0, $3) RETURNING id")
        .bind(uid)
        .bind(ci as i16)
        .bind(roll_def(ci, 0))
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO items (user_id, kind, sub, lvl, on_item, slot) VALUES ($1, 1, $2, 0, $3, 0)")
        .bind(uid)
        .bind(orb as i16)
        .bind(wid)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(None)
}

/// Undi defense dasar senjata baru (bilangan bulat dalam rentang tier di Tuning).
fn roll_def(ci: u8, ti: u8) -> f32 {
    crate::tuning::get().roll_def(ci, ti, rand::thread_rng().gen::<f32>())
}

/// Defense senjata; data lama tanpa nilai memakai nilai tengah rentang.
fn weapon_def(w: &Item) -> f32 {
    w.def.unwrap_or_else(|| {
        let [lo, hi] = crate::tuning::get().def_range(w.sub, w.lvl);
        ((lo + hi) / 2.0).floor()
    })
}

fn weapons_of(all: &[Item]) -> Vec<WeaponLoad> {
    all.iter()
        .filter(|i| i.kind == KIND_WEAPON)
        .map(|w| {
            let mut on: Vec<&Item> = all.iter().filter(|o| o.kind == KIND_ORB && o.on_item == Some(w.id)).collect();
            on.sort_by_key(|o| o.slot);
            WeaponLoad { id: w.id, ci: w.sub, ti: w.lvl, orbs: on.iter().map(|o| (o.sub, o.lvl)).collect(), def: weapon_def(w) }
        })
        .collect()
}

/// Senjata (dengan orbnya) + jumlah barang, untuk dibawa ke dalam permainan.
pub async fn loadout(db: &PgPool, uid: i64) -> Result<(Vec<WeaponLoad>, [u32; 2]), sqlx::Error> {
    force_starter(db, uid).await?;
    unequip_over(db, uid, &crate::tuning::get()).await?;
    let all = items(db, uid).await?;
    let w = all.iter().filter(|i| i.kind == KIND_WEAPON).count() as u32;
    Ok((weapons_of(&all), [w, all.len() as u32 - w]))
}

/// Simpan barang; ditolak (false) kalau bagian tas untuk jenis itu sudah penuh.
pub async fn add_item(db: &PgPool, uid: i64, kind: i16, sub: u8, lvl: u8, max: u32) -> Result<bool, sqlx::Error> {
    let r = sqlx::query(
        "INSERT INTO items (user_id, kind, sub, lvl, def) SELECT $1, $2, $3, $4, $6
         WHERE (SELECT count(*) FROM items WHERE user_id=$1 AND kind=$2) < $5",
    )
    .bind(uid)
    .bind(kind)
    .bind(sub as i16)
    .bind(lvl as i16)
    .bind(max as i64)
    .bind((kind == KIND_WEAPON).then(|| roll_def(sub, lvl)))
    .execute(db)
    .await?;
    Ok(r.rows_affected() == 1)
}

// ------------------------------------------------------------------ API pemain

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/inv", get(inv))
        .route("/api/inv/equip", post(equip))
        .route("/api/inv/unequip", post(unequip))
        .route("/api/inv/upgrade", post(upgrade))
        .route("/api/inv/discard", post(discard))
        .route("/api/inv/discard-many", post(discard_many))
        .route("/api/inv/combine", post(combine))
        .route("/api/inv/starter", post(starter))
        .layer(middleware::from_fn_with_state(state.clone(), origin_guard))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(state)
}

/// POST hanya dari halaman game sendiri — dicek sebelum body dibaca.
async fn origin_guard(State(st): State<ApiState>, req: Request, next: Next) -> Response {
    if req.method() != axum::http::Method::GET && !crate::ws::origin_allowed(req.headers(), &st.allowed_origins) {
        return err(StatusCode::FORBIDDEN, "origin");
    }
    next.run(req).await
}

fn err(status: StatusCode, code: &str) -> Response {
    reply(status, json!({ "error": code }))
}

async fn who(st: &ApiState, h: &HeaderMap, post: bool) -> Result<(User, PgPool), Response> {
    if post && !crate::ws::origin_allowed(h, &st.allowed_origins) {
        return Err(err(StatusCode::FORBIDDEN, "origin"));
    }
    let Some(db) = st.accounts.pg().cloned() else {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "no_db"));
    };
    let u = match cookie_token(h) {
        Some(t) => st.accounts.user_for_token(&t).await,
        None => None,
    };
    match u {
        Some(u) if !u.banned() => Ok((u, db)),
        Some(_) => Err(err(StatusCode::FORBIDDEN, "banned")),
        None => Err(err(StatusCode::UNAUTHORIZED, "unauthorized")),
    }
}

fn server_err(e: sqlx::Error) -> Response {
    tracing::warn!(error = %e, "inventori gagal");
    err(StatusCode::INTERNAL_SERVER_ERROR, "server")
}

async fn view(db: &PgPool, uid: i64) -> Result<Response, sqlx::Error> {
    Ok(reply(StatusCode::OK, view_json(db, uid).await?))
}

async fn view_json(db: &PgPool, uid: i64) -> Result<serde_json::Value, sqlx::Error> {
    ensure_starter(db, uid).await?;
    let t = crate::tuning::get();
    unequip_over(db, uid, &t).await?;
    let all = items(db, uid).await?;
    let (coins, done): (i64, bool) = sqlx::query_as("SELECT coins, starter_done FROM users WHERE id=$1").bind(uid).fetch_one(db).await?;
    let weapons: Vec<_> = all
        .iter()
        .filter(|i| i.kind == KIND_WEAPON)
        .map(|w| {
            let mut on: Vec<&Item> = all.iter().filter(|o| o.kind == KIND_ORB && o.on_item == Some(w.id)).collect();
            on.sort_by_key(|o| o.slot);
            let pairs: Vec<(u8, u8)> = on.iter().map(|o| (o.sub, o.lvl)).collect();
            json!({
                "id": w.id, "ci": w.sub, "ti": w.lvl, "def": weapon_def(w), "def_rng": t.def_range(w.sub, w.lvl),
                "orbs": on.iter().map(|o| json!({ "id": o.id, "t": o.sub, "lv": o.lvl, "slot": o.slot })).collect::<Vec<_>>(),
                "fx": fx(&t, w.sub, &pairs),
            })
        })
        .collect();
    let orbs: Vec<_> = all
        .iter()
        .filter(|i| i.kind == KIND_ORB && i.on_item.is_none())
        .map(|o| json!({ "id": o.id, "t": o.sub, "lv": o.lvl }))
        .collect();
    Ok(json!({
            "coins": coins.max(0), "starter": !done, "count": all.len(), "count_w": all.iter().filter(|i| i.kind == KIND_WEAPON).count(), "count_o": all.iter().filter(|i| i.kind == KIND_ORB).count(), "max_w": t.inv_max_weapon, "max_o": t.inv_max_orb, "weapons": weapons, "orbs": orbs,
            "cfg": {
                "cost": t.orb_up_cost, "ok": t.orb_up_ok, "both": t.orb_up_both, "one": t.orb_up_one,
                "min_delay_pct": t.orb_min_delay_pct, "buff_atk_t": t.buff_atk_t, "buff_def_t": t.buff_def_t,
                "combo_gap": t.combo_gap, "combo_rec": t.combo_rec, "bow_cd": t.bow_cd, "gun_cd": (0..6).map(|i| t.gun_cd(i)).collect::<Vec<_>>(), "gun_burst": crate::coop::GUN_BURST,
                "orb_val": [t.orb_crimson, t.orb_violet_melee_pct, t.orb_violet_bow_pct, t.orb_solaris, t.orb_verdant, t.orb_azure, t.orb_indigo],
                "orb_violet_gun_pct": t.orb_violet_gun_pct,
                "weapon_dmg": t.weapon_dmg, "tier_mul": t.tier_mul, "melee_range": t.melee_range, "melee_kb_m": t.melee_kb_m,
                "bow_dmg": t.bow_dmg, "gun_dmg_var": t.gun_dmg_var, "bow_dmg_var": t.bow_dmg_var, "bow_range": t.bow_range, "gun_dmg": (0..6).map(|i| t.gun_vol_dmg(i)).collect::<Vec<_>>(), "gun_range": t.gun_range, "gun_spread": t.gun_spread,
                "orb_max_lvl": t.orb_max_lvl, "wcomb_cost": t.wcomb_cost, "wcomb_ok": t.wcomb_ok, "wcomb_both_pct": t.wcomb_both_pct,
                "flat_ref": t.flat_ref_s, "def_cap": t.def_cap, "buff_def_pct": t.buff_def_pct, "st_def": t.st_def, "musou_dmg": t.musou_dmg, "boss_musou_res": t.taman.boss_musou_res, "orb_indigo_t": t.orb_indigo_t, "musou_t": t.musou_t, "musou_tick": t.musou_tick, "musou_orb_t": t.musou_orb_t, "musou_radius": t.musou_radius,
                "lv_hp": t.lv_hp, "lv_dmg": t.lv_dmg, "lv_mus_dmg": t.lv_mus_dmg, "lv_dash_dmg": t.lv_dash_dmg, "lv_dash_stun": t.lv_dash_stun, "lv_spd": t.lv_spd,
                "dash_cd": t.dash_cd, "lv_dash_cd": t.lv_dash_cd, "dash_dmg": t.dash_dmg, "dash_stun": t.dash_stun, "hero_max_hp": t.hero_max_hp,
                "slow_pct": t.ranged_slow_pct, "slow_t": t.ranged_slow_t,
            },
        }))
}

async fn inv(State(st): State<ApiState>, h: HeaderMap) -> Response {
    match who(&st, &h, false).await {
        Err(r) => r,
        Ok((u, db)) => view(&db, u.id).await.unwrap_or_else(server_err),
    }
}

#[derive(Deserialize)]
struct Equip {
    orb: i64,
    weapon: i64,
    slot: i16,
}

async fn equip(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Equip>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if !(0..SLOTS).contains(&b.slot) {
        return err(StatusCode::BAD_REQUEST, "bad_slot");
    }
    let run = async {
        let mut tx = db.begin().await?;
        sqlx::query("SELECT 1 FROM users WHERE id=$1 FOR UPDATE").bind(u.id).execute(&mut *tx).await?;
        let w = sqlx::query("SELECT sub, lvl FROM items WHERE id=$1 AND user_id=$2 AND kind=0")
            .bind(b.weapon)
            .bind(u.id)
            .fetch_optional(&mut *tx)
            .await?;
        let o = sqlx::query("SELECT sub, lvl FROM items WHERE id=$1 AND user_id=$2 AND kind=1")
            .bind(b.orb)
            .bind(u.id)
            .fetch_optional(&mut *tx)
            .await?;
        let (Some(w), Some(o)) = (w, o) else { return Ok(Some("not_found")) };
        if !orb_fits(o.get::<i16, _>(0) as u8, w.get::<i16, _>(0) as u8) {
            return Ok(Some("orb_not_fit"));
        }
        if !orb_lvl_ok(&crate::tuning::get(), w.get::<i16, _>(1) as u8, o.get::<i16, _>(1) as u8) {
            return Ok(Some("orb_level_too_high"));
        }
        // Slot yang terisi: orb lama kembali ke tas.
        sqlx::query("UPDATE items SET on_item=NULL, slot=NULL WHERE user_id=$1 AND ((on_item=$2 AND slot=$3) OR id=$4)")
            .bind(u.id)
            .bind(b.weapon)
            .bind(b.slot)
            .bind(b.orb)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE items SET on_item=$2, slot=$3 WHERE id=$1")
            .bind(b.orb)
            .bind(b.weapon)
            .bind(b.slot)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(None)
    };
    match run.await {
        Ok(Some(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(None) => view(&db, u.id).await.unwrap_or_else(server_err),
        Err(e) => server_err(e),
    }
}

#[derive(Deserialize)]
struct One {
    id: i64,
}

async fn unequip(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<One>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    match sqlx::query("UPDATE items SET on_item=NULL, slot=NULL WHERE id=$1 AND user_id=$2 AND kind=1")
        .bind(b.id)
        .bind(u.id)
        .execute(&db)
        .await
    {
        Ok(_) => view(&db, u.id).await.unwrap_or_else(server_err),
        Err(e) => server_err(e),
    }
}

#[derive(Deserialize)]
struct Starter {
    ci: u8,
    orb: u8,
}

async fn starter(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Starter>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    match claim_starter(&db, u.id, b.ci, b.orb).await {
        Ok(None) => view(&db, u.id).await.unwrap_or_else(server_err),
        Ok(Some(code)) => err(if code == "starter_done" { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST }, code),
        Err(e) => server_err(e),
    }
}

#[derive(Deserialize)]
struct Many {
    ids: Vec<i64>,
}

/// Buang banyak barang sekaligus (satu transaksi). Minimal 1 senjata harus tersisa;
/// orb yang terpasang di senjata yang dibuang kembali ke tas.
async fn discard_many(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Many>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let mut ids = b.ids;
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() > 300 {
        return err(StatusCode::BAD_REQUEST, "bad_request");
    }
    let run = async {
        let mut tx = db.begin().await?;
        sqlx::query("SELECT 1 FROM users WHERE id=$1 FOR UPDATE").bind(u.id).execute(&mut *tx).await?;
        let mine: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE user_id=$1 AND id = ANY($2)")
            .bind(u.id)
            .bind(&ids)
            .fetch_one(&mut *tx)
            .await?;
        if mine != ids.len() as i64 {
            return Ok(Some("not_found"));
        }
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE user_id=$1 AND kind=0 AND NOT (id = ANY($2))")
            .bind(u.id)
            .bind(&ids)
            .fetch_one(&mut *tx)
            .await?;
        if left < 1 {
            return Ok(Some("last_weapon"));
        }
        sqlx::query("UPDATE items SET on_item=NULL, slot=NULL WHERE on_item = ANY($1) AND NOT (id = ANY($1))").bind(&ids).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM items WHERE user_id=$1 AND id = ANY($2)").bind(u.id).bind(&ids).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(None)
    };
    match run.await {
        Ok(None) => view(&db, u.id).await.unwrap_or_else(server_err),
        Ok(Some(code)) => err(StatusCode::BAD_REQUEST, code),
        Err(e) => server_err(e),
    }
}

async fn discard(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<One>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let run = async {
        let mut tx = db.begin().await?;
        sqlx::query("SELECT 1 FROM users WHERE id=$1 FOR UPDATE").bind(u.id).execute(&mut *tx).await?;
        let Some(kind) = sqlx::query_scalar::<_, i16>("SELECT kind FROM items WHERE id=$1 AND user_id=$2")
            .bind(b.id)
            .bind(u.id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(Some("not_found"));
        };
        if kind == KIND_WEAPON {
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE user_id=$1 AND kind=0")
                .bind(u.id)
                .fetch_one(&mut *tx)
                .await?;
            if n <= 1 {
                return Ok(Some("last_weapon"));
            }
            sqlx::query("UPDATE items SET on_item=NULL, slot=NULL WHERE on_item=$1").bind(b.id).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM items WHERE id=$1").bind(b.id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(None)
    };
    match run.await {
        Ok(Some(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(None) => view(&db, u.id).await.unwrap_or_else(server_err),
        Err(e) => server_err(e),
    }
}

#[derive(Deserialize)]
struct Upgrade {
    a: i64,
    b: i64,
}

async fn upgrade(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Upgrade>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if b.a == b.b {
        return err(StatusCode::BAD_REQUEST, "same_item");
    }
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let coins: i64 = sqlx::query_scalar("SELECT coins FROM users WHERE id=$1 FOR UPDATE")
            .bind(u.id)
            .fetch_one(&mut *tx)
            .await?;
        let rows = sqlx::query("SELECT id, sub, lvl FROM items WHERE user_id=$1 AND kind=1 AND on_item IS NULL AND id = ANY($2)")
            .bind(u.id)
            .bind(vec![b.a, b.b])
            .fetch_all(&mut *tx)
            .await?;
        if rows.len() != 2 {
            return Ok(Err("not_found"));
        }
        let (s0, l0) = (rows[0].get::<i16, _>(1), rows[0].get::<i16, _>(2));
        if (s0, l0) != (rows[1].get::<i16, _>(1), rows[1].get::<i16, _>(2)) {
            return Ok(Err("not_same"));
        }
        if l0 as u8 >= ORB_MAX {
            return Ok(Err("max_level"));
        }
        let cost = t.orb_up_cost[l0 as usize] as i64;
        if coins < cost {
            return Ok(Err("no_coins"));
        }
        let res = roll_upgrade(&t, l0 as u8, rand::thread_rng().gen::<f32>());
        sqlx::query("UPDATE users SET coins = coins - $2 WHERE id=$1").bind(u.id).bind(cost).execute(&mut *tx).await?;
        let (keep, del): (Option<i64>, Vec<i64>) = match res {
            UpResult::Ok => (Some(b.a), vec![b.b]),
            UpResult::Fail => (None, vec![]),
            UpResult::BreakOne => (None, vec![b.b]),
            UpResult::BreakBoth => (None, vec![b.a, b.b]),
        };
        if let Some(k) = keep {
            sqlx::query("UPDATE items SET lvl = lvl + 1 WHERE id=$1").bind(k).execute(&mut *tx).await?;
        }
        if !del.is_empty() {
            sqlx::query("DELETE FROM items WHERE id = ANY($1)").bind(&del).execute(&mut *tx).await?;
        }
        let name = match res {
            UpResult::Ok => "ok",
            UpResult::Fail => "fail",
            UpResult::BreakOne => "break_one",
            UpResult::BreakBoth => "break_both",
        };
        sqlx::query("INSERT INTO orb_upgrades (user_id, orb, from_lvl, cost, result) VALUES ($1,$2,$3,$4,$5)")
            .bind(u.id)
            .bind(s0)
            .bind(l0)
            .bind(cost)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(name))
    };
    match run.await {
        Ok(Err(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(Ok(result)) => match view_json(&db, u.id).await {
            Ok(mut v) => {
                v["result"] = json!(result);
                reply(StatusCode::OK, v)
            }
            Err(e) => server_err(e),
        },
        Err(e) => server_err(e),
    }
}

/// Gabung 2 senjata jenis & tier sama → 1 senjata tier berikutnya. Orb yang
/// terpasang selalu kembali ke tas (tidak menambah jumlah barang).
async fn combine(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<Upgrade>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if b.a == b.b {
        return err(StatusCode::BAD_REQUEST, "same_item");
    }
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let coins: i64 = sqlx::query_scalar("SELECT coins FROM users WHERE id=$1 FOR UPDATE")
            .bind(u.id)
            .fetch_one(&mut *tx)
            .await?;
        let rows = sqlx::query("SELECT id, sub, lvl FROM items WHERE user_id=$1 AND kind=0 AND id = ANY($2)")
            .bind(u.id)
            .bind(vec![b.a, b.b])
            .fetch_all(&mut *tx)
            .await?;
        if rows.len() != 2 {
            return Ok(Err("not_found"));
        }
        let (s0, l0) = (rows[0].get::<i16, _>(1), rows[0].get::<i16, _>(2));
        if (s0, l0) != (rows[1].get::<i16, _>(1), rows[1].get::<i16, _>(2)) {
            return Ok(Err("not_same"));
        }
        if l0 as u8 >= TIERS - 1 {
            return Ok(Err("max_level"));
        }
        let cost = t.wcomb_cost[l0 as usize] as i64;
        if coins < cost {
            return Ok(Err("no_coins"));
        }
        let res = {
            let mut g = rand::thread_rng();
            roll_combine(&t, l0 as u8, g.gen::<f32>(), g.gen::<f32>())
        };
        sqlx::query("UPDATE users SET coins = coins - $2 WHERE id=$1").bind(u.id).bind(cost).execute(&mut *tx).await?;
        sqlx::query("UPDATE items SET on_item=NULL, slot=NULL WHERE on_item = ANY($1)")
            .bind(vec![b.a, b.b])
            .execute(&mut *tx)
            .await?;
        let (keep, del): (Option<i64>, Vec<i64>) = match res {
            UpResult::Ok => (Some(b.a), vec![b.b]),
            UpResult::BreakBoth => (None, vec![b.a, b.b]),
            _ => (None, vec![b.b]),
        };
        if let Some(k) = keep {
            // naik tier: defense diundi ulang di rentang tier baru
            sqlx::query("UPDATE items SET lvl = lvl + 1, def = $2 WHERE id=$1").bind(k).bind(roll_def(s0 as u8, l0 as u8 + 1)).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM items WHERE id = ANY($1)").bind(&del).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(match res {
            UpResult::Ok => "ok",
            UpResult::BreakBoth => "break_both",
            _ => "break_one",
        }))
    };
    match run.await {
        Ok(Err(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(Ok(result)) => match view_json(&db, u.id).await {
            Ok(mut v) => {
                v["result"] = json!(result);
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
    fn combine_odds_and_orb_level_caps() {
        let t = Tuning::default();
        assert_eq!(roll_combine(&t, 0, 0.999, 0.0), UpResult::Ok); // tier 0 = 100%
        assert_eq!(roll_combine(&t, 0, 0.99, 0.9), UpResult::Ok);
        assert_eq!(roll_combine(&t, 1, 0.94, 0.9), UpResult::Ok);
        assert_eq!(roll_combine(&t, 1, 0.96, 0.9), UpResult::BreakOne);
        assert_eq!(roll_combine(&t, 4, 0.81, 0.1), UpResult::BreakBoth);
        assert!(orb_lvl_ok(&t, 0, 1) && !orb_lvl_ok(&t, 0, 2));
        assert!(orb_lvl_ok(&t, 1, 2) && !orb_lvl_ok(&t, 1, 3));
        assert!(!orb_lvl_ok(&t, 3, 7) && orb_lvl_ok(&t, 4, 7) && orb_lvl_ok(&t, 5, 7));
    }

    #[test]
    fn orb_fit_rules() {
        for ci in 0..4 {
            assert!(orb_fits(VIOLET_MELEE, ci) && orb_fits(AZURE, ci));
            assert!(!orb_fits(VIOLET_RANGED, ci) && !orb_fits(INDIGO, ci));
        }
        for ci in 4..6 {
            assert!(!orb_fits(VIOLET_MELEE, ci) && !orb_fits(AZURE, ci));
            assert!(orb_fits(VIOLET_RANGED, ci) && orb_fits(INDIGO, ci));
        }
        for o in [CRIMSON, SOLARIS, VERDANT] {
            assert!((0..6).all(|ci| orb_fits(o, ci)));
        }
        assert!(!orb_fits(7, 0));
    }

    #[test]
    fn fx_stacks_same_orbs_and_ignores_unfit() {
        let t = Tuning::default();
        let f = fx(&t, 0, &[(CRIMSON, 7), (CRIMSON, 7)]);
        assert!((f.dmg - 46.0).abs() < 1e-4);
        let f = fx(&t, 4, &[(AZURE, 3), (INDIGO, 0)]);
        assert_eq!(f.kb, 0.0);
        assert!((f.slow - 1.0).abs() < 1e-4);
        assert_eq!(fx(&t, 4, &[(VIOLET_RANGED, 7)]).delay, 15.0);
        assert_eq!(fx(&t, 5, &[(VIOLET_RANGED, 7)]).delay, 15.0);
        assert_eq!(fx(&t, 5, &[(VIOLET_RANGED, 7), (VIOLET_RANGED, 7)]).delay, 30.0, "dua orb dijumlahkan");
    }

    #[test]
    fn delay_has_floor() {
        let t = Tuning::default();
        assert!((faster(&t, 0.18, 30.0) - 0.126).abs() < 1e-6, "30% lebih cepat");
        assert!((faster(&t, 0.18, 80.0) - 0.072).abs() < 1e-6, "min 40%");
        assert!((faster(&t, 0.5, 15.0) - 0.425).abs() < 1e-6, "persen sama di jeda panjang & pendek");
        assert_eq!(faster(&t, 0.3, 0.0), 0.3);
    }

    #[test]
    fn upgrade_odds_follow_table() {
        let t = Tuning::default();
        assert_eq!(roll_upgrade(&t, 0, 0.0), UpResult::Ok);
        assert_eq!(roll_upgrade(&t, 0, 0.829), UpResult::Ok);
        assert_eq!(roll_upgrade(&t, 0, 0.835), UpResult::BreakBoth);
        assert_eq!(roll_upgrade(&t, 0, 0.85), UpResult::BreakOne);
        assert_eq!(roll_upgrade(&t, 0, 0.87), UpResult::Fail);
        assert_eq!(roll_upgrade(&t, 6, 0.049), UpResult::Ok);
        assert_eq!(roll_upgrade(&t, 6, 0.10), UpResult::BreakBoth);
        assert_eq!(roll_upgrade(&t, 6, 0.40), UpResult::BreakOne);
        assert_eq!(roll_upgrade(&t, 6, 0.44), UpResult::Fail);
        // distribusi
        let mut n = [0u32; 4];
        for i in 0..100_000 {
            n[match roll_upgrade(&t, 3, i as f32 / 100_000.0) {
                UpResult::Ok => 0,
                UpResult::BreakBoth => 1,
                UpResult::BreakOne => 2,
                UpResult::Fail => 3,
            }] += 1;
        }
        assert_eq!(n, [47_000, 9_000, 17_000, 27_000]);
    }
}
