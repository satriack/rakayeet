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
/// Maksimal orb yang bisa ditempa ke satu senjata.
pub const FORGE_MAX: usize = 10;

/// Orb hanya bisa ditempa ke senjata yang memakai kemampuannya.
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
    /// (jenis, level saat ditempa) orb yang tertempa, urut dari yang pertama.
    pub orbs: Vec<(u8, u8)>,
    /// Defense dasar senjata (hasil undian).
    pub def: f32,
}

/// Efek gabungan orb pada satu senjata (persen).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq)]
pub struct OrbFx {
    pub dmg: f32,
    /// Pengurangan jeda serangan/combo (% dari jeda).
    pub delay: f32,
    pub spd: f32,
    pub def: f32,
    pub kb: f32,
    pub slow: f32,
    /// Tambahan durasi slow (detik) dari orb Indigo.
    pub slow_t: f32,
}

/// Jumlah orb per jenis di senjata.
pub fn orb_counts(orbs: &[(u8, u8)]) -> [usize; ORB_TYPES as usize] {
    let mut n = [0usize; ORB_TYPES as usize];
    for &(o, _) in orbs {
        if let Some(c) = n.get_mut(o as usize) {
            *c += 1;
        }
    }
    n
}

/// Efek orb tertempa: tiap jenis memakai total di tabel sesuai jumlah orb sejenis
/// (makin banyak, tambahannya makin besar). Level orb tidak berpengaruh.
pub fn fx(t: &Tuning, ci: u8, orbs: &[(u8, u8)]) -> OrbFx {
    let mut f = OrbFx::default();
    for (o, &c) in orb_counts(orbs).iter().enumerate() {
        let o = o as u8;
        if c == 0 || !orb_fits(o, ci) {
            continue;
        }
        let i = c.min(FORGE_MAX) - 1;
        match o {
            CRIMSON => f.dmg += t.fx_crimson[i],
            VIOLET_MELEE => f.delay += t.fx_violet_melee[i],
            VIOLET_RANGED => f.delay += if ci == 4 { t.fx_violet_bow[i] } else { t.fx_violet_gun[i] },
            SOLARIS => f.spd += t.fx_solaris[i],
            VERDANT => f.def += t.fx_verdant[i],
            AZURE => f.kb += t.fx_azure[i],
            INDIGO => {
                f.slow += t.fx_indigo[i];
                f.slow_t += t.fx_indigo_t[i];
            }
            _ => {}
        }
    }
    f
}

/// Efek visual sementara: 2 jenis orb terbanyak (jenis<<4 | min(7, jumlah)), 0xFF = kosong.
/// Seri jumlah: jenis yang lebih dulu ditempa didahulukan.
pub fn orb_vis(orbs: &[(u8, u8)]) -> [u8; 2] {
    let n = orb_counts(orbs);
    let mut kinds: Vec<u8> = Vec::new();
    for &(o, _) in orbs {
        if (o as usize) < n.len() && !kinds.contains(&o) {
            kinds.push(o);
        }
    }
    kinds.sort_by_key(|&o| std::cmp::Reverse(n[o as usize]));
    let mut v = [0xFF; 2];
    for (slot, &o) in v.iter_mut().zip(&kinds) {
        *slot = o << 4 | n[o as usize].min(7) as u8;
    }
    v
}

/// Jeda `base` detik dipotong `pct` persen (berlaku sama untuk jeda panjang maupun pendek),
/// tapi tidak di bawah batas minimal.
pub fn faster(t: &Tuning, base: f32, pct: f32) -> f32 {
    if pct <= 0.0 {
        return base;
    }
    (base * (1.0 - pct / 100.0)).max(base * t.orb_min_delay_pct / 100.0)
}

/// Hasil undian upgrade orb (orb + orb).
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

/// Hasil tempa orb ke senjata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forge {
    Ok,
    Fail,
    BreakOrb,
    BreakWeapon,
    BreakBoth,
}

impl Forge {
    pub fn name(self) -> &'static str {
        match self {
            Forge::Ok => "ok",
            Forge::Fail => "fail",
            Forge::BreakOrb => "break_orb",
            Forge::BreakWeapon => "break_weapon",
            Forge::BreakBoth => "break_both",
        }
    }
}

/// Peluang berhasil (%, bulat) menempa orb level `lvl` ke senjata yang sudah berisi `n` orb.
pub fn forge_ok(t: &Tuning, n: usize, lvl: u8) -> f32 {
    let n = n.min(FORGE_MAX - 1);
    let w = t.forge_lvl_w[(lvl.min(ORB_MAX)) as usize] as f64;
    let (lo, hi) = (t.forge_ok0[n] as f64, t.forge_ok7[n] as f64);
    // buang derau float dulu, lalu .5 dibulatkan ke genap (sama dengan tabel yang disetujui user)
    let raw = ((lo + (hi - lo) * w) * 1e4).round() / 1e4;
    raw.round_ties_even() as f32
}

/// Peluang kelima hasil (%): [berhasil, gagal, orb pecah, senjata pecah, keduanya pecah].
pub fn forge_odds(t: &Tuning, n: usize, lvl: u8) -> [f32; 5] {
    let ok = forge_ok(t, n, lvl);
    let rest = 100.0 - ok;
    let s = t.forge_split;
    [ok, rest * s[0] / 100.0, rest * s[1] / 100.0, rest * s[2] / 100.0, rest * s[3] / 100.0]
}

/// Undi hasil tempa dengan `r` ∈ [0, 1).
pub fn roll_forge(t: &Tuning, n: usize, lvl: u8, r: f32) -> Forge {
    let p = forge_odds(t, n, lvl);
    let mut x = r * 100.0;
    for (i, res) in [Forge::Ok, Forge::Fail, Forge::BreakOrb, Forge::BreakWeapon].into_iter().enumerate() {
        if x < p[i] {
            return res;
        }
        x -= p[i];
    }
    Forge::BreakBoth
}

/// Pelepas Orb: orb +`lvl` kembali sebagai 2^lvl orb +0.
pub fn unforge_count(lvl: u8) -> u32 {
    1 << lvl.min(ORB_MAX)
}

// ------------------------------------------------------------------ database

#[derive(Debug, Clone)]
struct Item {
    id: i64,
    kind: i16,
    sub: u8,
    lvl: u8,
    def: Option<f32>,
}

async fn items(db: &PgPool, uid: i64) -> Result<Vec<Item>, sqlx::Error> {
    let rows = sqlx::query("SELECT id, kind, sub, lvl, def FROM items WHERE user_id=$1 ORDER BY kind, sub, lvl DESC, id")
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
            def: r.get(4),
        })
        .collect())
}

/// Orb tertempa per senjata milik `uid`, urut dari yang pertama ditempa.
async fn forged(db: &PgPool, uid: i64) -> Result<std::collections::HashMap<i64, Vec<(u8, u8)>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT wo.weapon_id, wo.orb, wo.lvl FROM weapon_orbs wo JOIN items i ON i.id = wo.weapon_id
         WHERE i.user_id=$1 ORDER BY wo.weapon_id, wo.seq",
    )
    .bind(uid)
    .fetch_all(db)
    .await?;
    let mut m: std::collections::HashMap<i64, Vec<(u8, u8)>> = std::collections::HashMap::new();
    for r in rows {
        m.entry(r.get(0)).or_default().push((r.get::<i16, _>(1) as u8, r.get::<i16, _>(2) as u8));
    }
    Ok(m)
}

/// Akun yang sudah ambil paket awal tapi tidak punya senjata (mis. senjata terakhir pecah) diberi tombak Plastik.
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

/// Paket awal: senjata Plastik `ci` + orb `orb` +0 di tas (belum ditempa). None = sukses, Some(kode) = ditolak.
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
    sqlx::query("INSERT INTO items (user_id, kind, sub, lvl, def) VALUES ($1, 0, $2, 0, $3)")
        .bind(uid)
        .bind(ci as i16)
        .bind(roll_def(ci, 0))
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO items (user_id, kind, sub, lvl) VALUES ($1, 1, $2, 0)")
        .bind(uid)
        .bind(orb as i16)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(None)
}

/// Undi defense dasar senjata baru (bilangan bulat dalam rentang tier di Tuning).
pub(crate) fn roll_def(ci: u8, ti: u8) -> f32 {
    crate::tuning::get().roll_def(ci, ti, rand::thread_rng().gen::<f32>())
}

/// Defense senjata; data lama tanpa nilai memakai nilai tengah rentang.
fn weapon_def(w: &Item) -> f32 {
    w.def.unwrap_or_else(|| {
        let [lo, hi] = crate::tuning::get().def_range(w.sub, w.lvl);
        ((lo + hi) / 2.0).floor()
    })
}

fn weapons_of(all: &[Item], forged: &std::collections::HashMap<i64, Vec<(u8, u8)>>) -> Vec<WeaponLoad> {
    all.iter()
        .filter(|i| i.kind == KIND_WEAPON)
        .map(|w| WeaponLoad { id: w.id, ci: w.sub, ti: w.lvl, orbs: forged.get(&w.id).cloned().unwrap_or_default(), def: weapon_def(w) })
        .collect()
}

/// Senjata (dengan orbnya) + jumlah barang di tas, untuk dibawa ke dalam permainan.
pub async fn loadout(db: &PgPool, uid: i64) -> Result<(Vec<WeaponLoad>, [u32; 2]), sqlx::Error> {
    force_starter(db, uid).await?;
    let all = items(db, uid).await?;
    let f = forged(db, uid).await?;
    let w = all.iter().filter(|i| i.kind == KIND_WEAPON).count() as u32;
    Ok((weapons_of(&all, &f), [w, all.len() as u32 - w]))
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
        .route("/api/inv/upgrade", post(upgrade))
        .route("/api/inv/forge", post(forge))
        .route("/api/inv/unforge", post(unforge))
        .route("/api/inv/discard", post(discard))
        .route("/api/inv/discard-many", post(discard_many))
        .route("/api/inv/starter", post(starter))
        .route("/api/shop/buy", post(crate::shop::buy))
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

pub(crate) fn err(status: StatusCode, code: &str) -> Response {
    reply(status, json!({ "error": code }))
}

pub(crate) async fn who(st: &ApiState, h: &HeaderMap, post: bool) -> Result<(User, PgPool), Response> {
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

pub(crate) fn server_err(e: sqlx::Error) -> Response {
    tracing::warn!(error = %e, "inventori gagal");
    err(StatusCode::INTERNAL_SERVER_ERROR, "server")
}

async fn view(db: &PgPool, uid: i64) -> Result<Response, sqlx::Error> {
    Ok(reply(StatusCode::OK, view_json(db, uid).await?))
}

pub(crate) async fn view_json(db: &PgPool, uid: i64) -> Result<serde_json::Value, sqlx::Error> {
    ensure_starter(db, uid).await?;
    let t = crate::tuning::get();
    let all = items(db, uid).await?;
    let fz = forged(db, uid).await?;
    let (coins, done, removers, exp, tower): (i64, bool, i32, i64, Option<i16>) =
        sqlx::query_as("SELECT coins, starter_done, orb_removers, exp, tower_lvl FROM users WHERE id=$1").bind(uid).fetch_one(db).await?;
    let weapons: Vec<_> = weapons_of(&all, &fz)
        .into_iter()
        .map(|w| {
            let n = w.orbs.len();
            json!({
                "id": w.id, "ci": w.ci, "ti": w.ti, "def": w.def, "def_rng": t.def_range(w.ci, w.ti),
                "orbs": w.orbs.iter().map(|&(o, lv)| json!({ "t": o, "lv": lv })).collect::<Vec<_>>(),
                "fx": fx(&t, w.ci, &w.orbs),
                // peluang berhasil tempa berikutnya untuk orb +0..+7 (kosong kalau sudah penuh)
                "ok": if n < FORGE_MAX { (0..=ORB_MAX).map(|l| forge_ok(&t, n, l)).collect::<Vec<_>>() } else { vec![] },
            })
        })
        .collect();
    let orbs: Vec<_> = all.iter().filter(|i| i.kind == KIND_ORB).map(|o| json!({ "id": o.id, "t": o.sub, "lv": o.lvl })).collect();
    let fx_val = [t.fx_crimson, t.fx_violet_melee, t.fx_violet_bow, t.fx_solaris, t.fx_verdant, t.fx_azure, t.fx_indigo];
    Ok(json!({
            "coins": coins.max(0), "starter": !done, "removers": removers.max(0), "count": all.len(), "count_w": all.iter().filter(|i| i.kind == KIND_WEAPON).count(), "count_o": orbs.len(), "max_w": t.inv_max_weapon, "max_o": t.inv_max_orb, "weapons": weapons, "orbs": orbs,
            "tower": tower, "level": crate::coop::level_for(exp.max(0) as u64), "tower_cfg": &t.tower,
            "cfg": {
                "cost": t.orb_up_cost, "ok": t.orb_up_ok, "both": t.orb_up_both, "one": t.orb_up_one,
                "forge_cost": t.forge_cost, "forge_max": FORGE_MAX, "remover_price": t.remover_price, "shop_weapon_price": t.shop_weapon_price,
                "min_delay_pct": t.orb_min_delay_pct, "buff_atk_t": t.buff_atk_t, "buff_def_t": t.buff_def_t,
                "combo_gap": t.combo_gap, "combo_rec": t.combo_rec, "bow_cd": t.bow_cd, "gun_cd": (0..6).map(|i| t.gun_cd(i)).collect::<Vec<_>>(), "gun_burst": crate::coop::GUN_BURST,
                "fx_val": fx_val, "fx_violet_gun": t.fx_violet_gun, "fx_indigo_t": t.fx_indigo_t,
                "weapon_dmg": t.weapon_dmg, "tier_mul": t.tier_mul, "melee_range": t.melee_range, "melee_kb_m": t.melee_kb_m, "mud_hero_pct": t.sawah.mud_hero_pct, "melee_kb_tier": t.melee_kb_tier, "bow_kb_m": t.bow_kb_m, "gun_kb_m": t.gun_kb_m, "ranged_kb_tier": t.ranged_kb_tier,
                "bow_dmg": t.bow_dmg, "gun_dmg_var": t.gun_dmg_var, "bow_dmg_var": t.bow_dmg_var, "bow_range": t.bow_range, "gun_dmg": (0..6).map(|i| t.gun_vol_dmg(i)).collect::<Vec<_>>(), "gun_range": t.gun_range, "gun_spread": t.gun_spread,
                "flat_ref": t.flat_ref_s, "def_cap": t.def_cap, "buff_def_pct": t.buff_def_pct, "st_def": t.st_def, "musou_dmg": t.musou_dmg, "boss_musou_res": t.taman.boss_musou_res, "musou_t": t.musou_t, "musou_tick": t.musou_tick, "musou_orb_t": t.musou_orb_t, "musou_radius": t.musou_radius,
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
struct One {
    id: i64,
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
/// orb yang tertempa di senjata yang dibuang ikut hilang.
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
        let rows = sqlx::query("SELECT id, sub, lvl FROM items WHERE user_id=$1 AND kind=1 AND id = ANY($2)")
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

#[derive(Deserialize)]
struct ForgeReq {
    weapon: i64,
    orb: i64,
}

/// Tempa 1 orb ke senjata. Biaya selalu hangus; hasil: berhasil (orb masuk senjata), gagal,
/// orb pecah, senjata pecah (beserta semua orb di dalamnya), atau keduanya pecah.
async fn forge(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<ForgeReq>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let coins: i64 = sqlx::query_scalar("SELECT coins FROM users WHERE id=$1 FOR UPDATE").bind(u.id).fetch_one(&mut *tx).await?;
        let w = sqlx::query("SELECT sub FROM items WHERE id=$1 AND user_id=$2 AND kind=0").bind(b.weapon).bind(u.id).fetch_optional(&mut *tx).await?;
        let o = sqlx::query("SELECT sub, lvl FROM items WHERE id=$1 AND user_id=$2 AND kind=1").bind(b.orb).bind(u.id).fetch_optional(&mut *tx).await?;
        let (Some(w), Some(o)) = (w, o) else { return Ok(Err("not_found")) };
        let (ci, ot, ol) = (w.get::<i16, _>(0) as u8, o.get::<i16, _>(0), o.get::<i16, _>(1));
        if !orb_fits(ot as u8, ci) {
            return Ok(Err("orb_not_fit"));
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM weapon_orbs WHERE weapon_id=$1").bind(b.weapon).fetch_one(&mut *tx).await?;
        if n as usize >= FORGE_MAX {
            return Ok(Err("weapon_full"));
        }
        let cost = t.forge_cost as i64;
        if coins < cost {
            return Ok(Err("no_coins"));
        }
        let res = roll_forge(&t, n as usize, ol as u8, rand::thread_rng().gen::<f32>());
        sqlx::query("UPDATE users SET coins = coins - $2 WHERE id=$1").bind(u.id).bind(cost).execute(&mut *tx).await?;
        if res == Forge::Ok {
            sqlx::query("INSERT INTO weapon_orbs (weapon_id, orb, lvl, seq) VALUES ($1, $2, $3, $4)")
                .bind(b.weapon)
                .bind(ot)
                .bind(ol)
                .bind(n as i16)
                .execute(&mut *tx)
                .await?;
        }
        let mut del = vec![];
        if matches!(res, Forge::Ok | Forge::BreakOrb | Forge::BreakBoth) {
            del.push(b.orb);
        }
        if matches!(res, Forge::BreakWeapon | Forge::BreakBoth) {
            del.push(b.weapon); // orb tertempa ikut terhapus (ON DELETE CASCADE)
        }
        if !del.is_empty() {
            sqlx::query("DELETE FROM items WHERE user_id=$1 AND id = ANY($2)").bind(u.id).bind(&del).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO weapon_forges (user_id, weapon_id, orb, orb_lvl, n_before, cost, result) VALUES ($1,$2,$3,$4,$5,$6,$7)")
            .bind(u.id)
            .bind(b.weapon)
            .bind(ot)
            .bind(ol)
            .bind(n as i16)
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

#[derive(Deserialize)]
struct UnforgeReq {
    weapon: i64,
}

/// Pakai 1 Pelepas Orb: cabut orb yang terakhir ditempa; kembali ke tas sebagai 2^level orb +0.
async fn unforge(State(st): State<ApiState>, h: HeaderMap, Json(b): Json<UnforgeReq>) -> Response {
    let (u, db) = match who(&st, &h, true).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let t = crate::tuning::get();
    let run = async {
        let mut tx = db.begin().await?;
        let removers: i32 = sqlx::query_scalar("SELECT orb_removers FROM users WHERE id=$1 FOR UPDATE").bind(u.id).fetch_one(&mut *tx).await?;
        let last = sqlx::query(
            "SELECT wo.id, wo.orb, wo.lvl FROM weapon_orbs wo JOIN items i ON i.id = wo.weapon_id
             WHERE wo.weapon_id=$1 AND i.user_id=$2 ORDER BY wo.seq DESC LIMIT 1",
        )
        .bind(b.weapon)
        .bind(u.id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(last) = last else { return Ok(Err("no_orb")) };
        if removers < 1 {
            return Ok(Err("no_remover"));
        }
        let (row, ot, ol) = (last.get::<i64, _>(0), last.get::<i16, _>(1), last.get::<i16, _>(2));
        let back = unforge_count(ol as u8) as i64;
        let have: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE user_id=$1 AND kind=1").bind(u.id).fetch_one(&mut *tx).await?;
        if have + back > t.inv_max_orb as i64 {
            return Ok(Err("bag_full"));
        }
        sqlx::query("INSERT INTO items (user_id, kind, sub, lvl) SELECT $1, 1, $2, 0 FROM generate_series(1, $3::int)")
            .bind(u.id)
            .bind(ot)
            .bind(back as i32)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM weapon_orbs WHERE id=$1").bind(row).execute(&mut *tx).await?;
        sqlx::query("UPDATE users SET orb_removers = orb_removers - 1 WHERE id=$1").bind(u.id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(back))
    };
    match run.await {
        Ok(Err(code)) => err(StatusCode::BAD_REQUEST, code),
        Ok(Ok(back)) => match view_json(&db, u.id).await {
            Ok(mut v) => {
                v["returned"] = json!(back);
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

    /// Tabel peluang berhasil yang disetujui user (30 Des 2026), baris n = 0..9, kolom orb +0..+7.
    const OK_TABLE: [[f32; 8]; 10] = [
        [90.0, 90.0, 91.0, 92.0, 92.0, 93.0, 94.0, 95.0],
        [75.0, 77.0, 79.0, 81.0, 84.0, 87.0, 91.0, 95.0],
        [61.0, 64.0, 68.0, 71.0, 76.0, 81.0, 87.0, 94.0],
        [48.0, 52.0, 57.0, 62.0, 68.0, 75.0, 84.0, 93.0],
        [36.0, 42.0, 47.0, 53.0, 61.0, 70.0, 81.0, 92.0],
        [26.0, 32.0, 39.0, 46.0, 55.0, 65.0, 78.0, 91.0],
        [17.0, 24.0, 31.0, 39.0, 49.0, 60.0, 75.0, 89.0],
        [10.0, 18.0, 26.0, 33.0, 45.0, 57.0, 72.0, 88.0],
        [5.0, 13.0, 21.0, 29.0, 41.0, 54.0, 70.0, 86.0],
        [3.0, 11.0, 19.0, 28.0, 40.0, 52.0, 69.0, 85.0],
    ];

    #[test]
    fn forge_odds_match_approved_table() {
        let t = Tuning::default();
        for (n, row) in OK_TABLE.iter().enumerate() {
            for (l, &ok) in row.iter().enumerate() {
                assert_eq!(forge_ok(&t, n, l as u8), ok, "n={n} +{l}");
                let p = forge_odds(&t, n, l as u8);
                assert!((p.iter().sum::<f32>() - 100.0).abs() < 1e-3, "n={n} +{l}: {p:?}");
            }
        }
        // contoh di rencana: n=4, orb +3 → 53 / 28,2 / 11,75 / 4,7 / 2,35
        let p = forge_odds(&t, 4, 3);
        for (a, b) in p.iter().zip([53.0, 28.2, 11.75, 4.7, 2.35]) {
            assert!((a - b).abs() < 1e-3, "{p:?}");
        }
        // senjata +9 → +10: orb +0 3%, orb +7 85%
        assert_eq!((forge_ok(&t, 9, 0), forge_ok(&t, 9, 7)), (3.0, 85.0));
    }

    #[test]
    fn forge_roll_follows_odds() {
        let t = Tuning::default();
        let mut c = [0u32; 5];
        for i in 0..100_000 {
            c[match roll_forge(&t, 4, 3, i as f32 / 100_000.0) {
                Forge::Ok => 0,
                Forge::Fail => 1,
                Forge::BreakOrb => 2,
                Forge::BreakWeapon => 3,
                Forge::BreakBoth => 4,
            }] += 1;
        }
        for (got, want) in c.iter().zip([53_000, 28_200, 11_750, 4_700, 2_350]) {
            assert!(got.abs_diff(want) <= 2, "{c:?}");
        }
        assert_eq!(roll_forge(&t, 0, 0, 0.0), Forge::Ok);
        assert_eq!(roll_forge(&t, 9, 0, 0.9999), Forge::BreakBoth);
    }

    #[test]
    fn unforge_returns_power_of_two_plain_orbs() {
        assert_eq!([0, 1, 2, 7].map(unforge_count), [1, 2, 4, 128]);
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
    fn fx_grows_with_same_kind_count_and_ignores_level_and_unfit() {
        let t = Tuning::default();
        let crim = |n: usize| fx(&t, 0, &vec![(CRIMSON, 0); n]).dmg;
        assert_eq!([1, 2, 3, 10].map(crim), [5.0, 11.0, 19.0, 157.0], "deret prima per jumlah Crimson");
        assert_eq!(fx(&t, 0, &[(CRIMSON, 7)]).dmg, 5.0, "level orb tidak menambah efek");
        let f = fx(&t, 0, &[(CRIMSON, 0), (SOLARIS, 3), (CRIMSON, 1)]);
        assert_eq!((f.dmg, f.spd), (11.0, 1.0), "jenis campur dihitung terpisah");
        let f = fx(&t, 4, &[(AZURE, 3), (INDIGO, 0), (INDIGO, 0)]);
        assert_eq!(f.kb, 0.0, "Azure tidak cocok untuk panah");
        assert!((f.slow - 5.11).abs() < 1e-4 && (f.slow_t - 0.011).abs() < 1e-6);
        assert!((fx(&t, 4, &[(VIOLET_RANGED, 0)]).delay - 1.5).abs() < 1e-4);
        assert!((fx(&t, 5, &[(VIOLET_RANGED, 0); 10]).delay - 47.1).abs() < 1e-3);
    }

    #[test]
    fn orb_visual_shows_two_most_common_kinds() {
        assert_eq!(orb_vis(&[]), [0xFF, 0xFF]);
        assert_eq!(orb_vis(&[(SOLARIS, 0)]), [SOLARIS << 4 | 1, 0xFF]);
        let v = orb_vis(&[(SOLARIS, 0), (CRIMSON, 0), (CRIMSON, 5), (VERDANT, 0), (CRIMSON, 0)]);
        assert_eq!(v, [CRIMSON << 4 | 3, SOLARIS << 4 | 1], "seri: yang lebih dulu ditempa");
        assert_eq!(orb_vis(&[(AZURE, 0); 10]), [AZURE << 4 | 7, 0xFF], "level visual maks 7");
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
