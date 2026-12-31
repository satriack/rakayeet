//! Panel admin: login username + password + TOTP (wajib), kelola pemain (ban, reset EXP,
//! setujui reset password), dan log audit. Hanya tersedia dengan PostgreSQL.

use std::{net::IpAddr, sync::Arc, time::Duration};

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};

use crate::{
    accounts::{new_token, reply, secure_req, sha256, Accounts},
    config::TrustedProxy,
    coop::level_for,
    protocol::err,
    totp,
    tuning::{self, Tuning},
    ws,
};

pub const COOKIE: &str = "rk_admin";
const SESSION_HOURS: i64 = 12;

/// Gagal login admin per IP sebelum ditolak sementara (lebih ketat dari pemain).
const MAX_FAILS: u32 = 5;
const FAIL_WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub struct AdminState {
    pub db: PgPool,
    pub accounts: Arc<Accounts>,
    pub trusted_proxy: TrustedProxy,
    pub allowed_origins: Arc<Vec<String>>,
    pub cookie_secure: bool,
}

#[derive(Clone, Copy)]
struct Admin {
    id: i64,
}

/// Buat admin pertama dari env (`ADMIN_USERNAME` + `ADMIN_PASSWORD`) kalau belum ada.
/// Password yang sudah tersimpan tidak ditimpa.
pub async fn bootstrap(accounts: &Accounts, username: &str, password: &str) -> anyhow::Result<()> {
    let db = accounts.pg().ok_or_else(|| anyhow::anyhow!("admin butuh DATABASE_URL"))?;
    anyhow::ensure!(password.len() >= 12, "ADMIN_PASSWORD minimal 12 karakter");
    let exists = sqlx::query("SELECT 1 FROM admins WHERE username=$1").bind(username).fetch_optional(db).await?;
    if exists.is_none() {
        let ph = accounts.hash(password.to_string()).await.map_err(|_| anyhow::anyhow!("argon2"))?;
        sqlx::query("INSERT INTO admins (username, pass_hash) VALUES ($1,$2) ON CONFLICT DO NOTHING")
            .bind(username)
            .bind(ph)
            .execute(db)
            .await?;
        tracing::info!(username, "akun admin dibuat dari ADMIN_USERNAME");
    }
    Ok(())
}

pub fn router(st: AdminState) -> Router {
    let authed = Router::new()
        .route("/admin/api/me", get(me))
        .route("/admin/api/users", get(users))
        .route("/admin/api/users/{id}/ban", post(ban))
        .route("/admin/api/users/{id}/unban", post(unban))
        .route("/admin/api/users/{id}/reset-exp", post(reset_exp))
        .route("/admin/api/users/{id}", get(user_detail))
        .route("/admin/api/users/{id}/coins", post(adjust_coins))
        .route("/admin/api/users/{id}/removers", post(adjust_removers))
        .route("/admin/api/users/{id}/items", post(give_item))
        .route("/admin/api/users/{id}/items/{item}/delete", post(remove_item))
        .route("/admin/api/resets", get(resets))
        .route("/admin/api/resets/{id}/approve", post(approve_reset))
        .route("/admin/api/resets/{id}/reject", post(reject_reset))
        .route("/admin/api/audit", get(audit))
        .route("/admin/api/tuning", get(tuning_get).post(tuning_save))
        .route("/admin/api/tuning/{id}/activate", post(tuning_activate))
        .route_layer(middleware::from_fn_with_state(st.clone(), require_admin));
    Router::new()
        .route("/admin/api/login", post(login))
        .route("/admin/api/totp/enable", post(totp_enable))
        .route("/admin/api/logout", post(logout))
        .merge(authed)
        .layer(middleware::from_fn_with_state(st.clone(), origin_guard))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(st)
}

fn fail(status: StatusCode, code: &str) -> Response {
    reply(status, json!({ "error": code }))
}

fn cookie_token(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
        .filter(|t| t.len() == 64)
}

fn set_cookie(r: &mut Response, token: &str, max_age: i64, secure: bool) {
    let v = format!(
        "{COOKIE}={token}; Path=/admin; HttpOnly; SameSite=Strict; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    );
    if let Ok(v) = HeaderValue::from_str(&v) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
}

/// Semua permintaan admin (termasuk GET) wajib dari halaman sendiri.
async fn origin_guard(State(st): State<AdminState>, req: Request, next: Next) -> Response {
    if req.method() != axum::http::Method::GET && !ws::origin_allowed(req.headers(), &st.allowed_origins) {
        return fail(StatusCode::FORBIDDEN, "origin");
    }
    next.run(req).await
}

/// Sesi admin yang sudah lolos TOTP.
async fn session(st: &AdminState, h: &HeaderMap, need_mfa: bool) -> Option<(Admin, Vec<u8>)> {
    let hash = sha256(cookie_token(h)?.as_bytes());
    let r = sqlx::query("SELECT admin_id, mfa_ok FROM admin_sessions WHERE token_hash=$1 AND expires_at > now()")
        .bind(&hash)
        .fetch_optional(&st.db)
        .await
        .ok()??;
    let mfa: bool = r.get(1);
    (mfa || !need_mfa).then(|| (Admin { id: r.get(0) }, hash))
}

async fn require_admin(State(st): State<AdminState>, mut req: Request, next: Next) -> Response {
    match session(&st, req.headers(), true).await {
        Some((a, _)) => {
            req.extensions_mut().insert(a);
            next.run(req).await
        }
        None => fail(StatusCode::UNAUTHORIZED, "unauthorized"),
    }
}

async fn log(db: &PgPool, admin: i64, action: &str, target: Option<i64>, detail: &str) {
    let _ = sqlx::query("INSERT INTO admin_audit_log (admin_id, action, target_user, detail) VALUES ($1,$2,$3,$4)")
        .bind(admin)
        .bind(action)
        .bind(target)
        .bind(detail)
        .execute(db)
        .await;
}

type Peer = ConnectInfo<std::net::SocketAddr>;

#[derive(Deserialize)]
struct LoginReq {
    username: String,
    password: String,
    #[serde(default)]
    code: String,
}

async fn login(State(st): State<AdminState>, ConnectInfo(p): Peer, h: HeaderMap, Json(c): Json<LoginReq>) -> Response {
    let ip: IpAddr = ws::client_ip(p.ip(), &h, st.trusted_proxy);
    let acc = &st.accounts;
    if Accounts::limited(&acc.fails, ip, FAIL_WINDOW, MAX_FAILS) {
        return fail(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    }
    let row = sqlx::query("SELECT id, pass_hash, totp_secret, totp_enabled, totp_last_step FROM admins WHERE username=$1")
        .bind(c.username.trim())
        .fetch_optional(&st.db)
        .await;
    let Ok(row) = row else { return fail(StatusCode::INTERNAL_SERVER_ERROR, "server") };
    let hash = row.as_ref().map(|r| r.get::<String, _>(1)).unwrap_or_else(|| acc.dummy_hash());
    let ok = acc.verify(c.password.clone(), hash).await;
    let Some(row) = row.filter(|_| ok) else {
        Accounts::bump(&acc.fails, ip);
        tracing::warn!(%ip, "login admin gagal");
        return fail(StatusCode::UNAUTHORIZED, "invalid_login");
    };
    let id: i64 = row.get(0);
    let enabled: bool = row.get(3);
    let mut secret: Option<String> = row.get(2);
    let mut setup = Value::Null;
    if enabled {
        if c.code.trim().is_empty() {
            return fail(StatusCode::UNAUTHORIZED, "totp_required");
        }
        let last: i64 = row.get(4);
        let Some(step) = totp::verify(secret.as_deref().unwrap_or(""), &c.code, totp::now_step(), last.max(0) as u64) else {
            Accounts::bump(&acc.fails, ip);
            return fail(StatusCode::UNAUTHORIZED, "invalid_code");
        };
        let _ = sqlx::query("UPDATE admins SET totp_last_step=$2 WHERE id=$1").bind(id).bind(step as i64).execute(&st.db).await;
    } else {
        // Belum pernah aktifkan TOTP: buat rahasia (sekali) lalu minta dipindai.
        if secret.is_none() {
            let s = totp::new_secret();
            if sqlx::query("UPDATE admins SET totp_secret=$2 WHERE id=$1").bind(id).bind(&s).execute(&st.db).await.is_err() {
                return fail(StatusCode::INTERNAL_SERVER_ERROR, "server");
            }
            secret = Some(s);
        }
        let s = secret.unwrap_or_default();
        let uri = totp::otpauth_uri("Rakayeet", c.username.trim(), &s);
        setup = json!({ "secret": s, "uri": uri, "qr_svg": totp::qr_svg(&uri) });
    }
    let token = new_token();
    let r = sqlx::query(
        "INSERT INTO admin_sessions (token_hash, admin_id, mfa_ok, expires_at) VALUES ($1,$2,$3, now() + make_interval(hours => $4))",
    )
    .bind(sha256(token.as_bytes()))
    .bind(id)
    .bind(enabled)
    .bind(SESSION_HOURS as i32)
    .execute(&st.db)
    .await;
    if r.is_err() {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "server");
    }
    if enabled {
        log(&st.db, id, "login", None, &ip.to_string()).await;
    }
    let mut res = reply(StatusCode::OK, json!({ "mfa_ok": enabled, "setup": setup }));
    set_cookie(&mut res, &token, SESSION_HOURS * 3600, secure_req(st.cookie_secure, st.trusted_proxy, p.ip(), &h));
    res
}

#[derive(Deserialize)]
struct CodeReq {
    code: String,
}

/// Aktifkan TOTP: sesi setengah jadi (password benar) + kode pertama dari aplikasi.
async fn totp_enable(State(st): State<AdminState>, ConnectInfo(p): Peer, h: HeaderMap, Json(c): Json<CodeReq>) -> Response {
    let ip = ws::client_ip(p.ip(), &h, st.trusted_proxy);
    let Some((a, hash)) = session(&st, &h, false).await else {
        return fail(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let Ok(Some(r)) = sqlx::query("SELECT totp_secret, totp_enabled FROM admins WHERE id=$1")
        .bind(a.id)
        .fetch_optional(&st.db)
        .await
    else {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "server");
    };
    let (secret, enabled): (Option<String>, bool) = (r.get(0), r.get(1));
    if enabled {
        return fail(StatusCode::CONFLICT, "already_enabled");
    }
    let Some(step) = totp::verify(secret.as_deref().unwrap_or(""), &c.code, totp::now_step(), 0) else {
        Accounts::bump(&st.accounts.fails, ip);
        return fail(StatusCode::UNAUTHORIZED, "invalid_code");
    };
    let ok = async {
        let mut tx = st.db.begin().await?;
        sqlx::query("UPDATE admins SET totp_enabled=true, totp_last_step=$2 WHERE id=$1")
            .bind(a.id)
            .bind(step as i64)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE admin_sessions SET mfa_ok=true WHERE token_hash=$1").bind(&hash).execute(&mut *tx).await?;
        tx.commit().await
    }
    .await;
    if ok.is_err() {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "server");
    }
    log(&st.db, a.id, "totp_enabled", None, &ip.to_string()).await;
    reply(StatusCode::OK, json!({ "mfa_ok": true }))
}

async fn logout(State(st): State<AdminState>, ConnectInfo(p): Peer, h: HeaderMap) -> Response {
    if let Some(t) = cookie_token(&h) {
        let _ = sqlx::query("DELETE FROM admin_sessions WHERE token_hash=$1").bind(sha256(t.as_bytes())).execute(&st.db).await;
    }
    let mut r = reply(StatusCode::OK, json!({}));
    set_cookie(&mut r, "", 0, secure_req(st.cookie_secure, st.trusted_proxy, p.ip(), &h));
    r
}

async fn me(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>) -> Response {
    match sqlx::query("SELECT username FROM admins WHERE id=$1").bind(a.id).fetch_one(&st.db).await {
        Ok(r) => reply(StatusCode::OK, json!({ "username": r.get::<String, _>(0) })),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

#[derive(Deserialize)]
struct UserQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    filter: String,
}

fn ts(r: &sqlx::postgres::PgRow, i: usize) -> Option<i64> {
    r.try_get::<Option<f64>, _>(i).ok().flatten().map(|v| v as i64)
}

async fn users(State(st): State<AdminState>, Query(q): Query<UserQuery>) -> Response {
    let esc = q.q.trim().to_ascii_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let pat = format!("%{esc}%");
    let (filter, order) = match q.filter.as_str() {
        "banned" => ("AND u.banned_at IS NOT NULL", ""),
        "reset" => ("AND r.id IS NOT NULL", ""),
        "suspect" => ("AND sc.score >= $2", "sc.score DESC,"),
        _ => ("", ""),
    };
    let score = crate::anticheat::SCORE_SQL;
    let sql = format!(
        "SELECT u.id, u.username, u.exp, extract(epoch from u.created_at)::float8, extract(epoch from u.last_login_at)::float8,
                u.last_login_ip, u.banned_at IS NOT NULL, u.ban_reason, r.id IS NOT NULL, u.coins, ic.n, sc.score
         FROM users u
         LEFT JOIN password_resets r ON r.user_id=u.id AND r.status='pending' AND r.created_at > now() - interval '7 days'
         LEFT JOIN LATERAL (SELECT count(*)::bigint AS n FROM items i WHERE i.user_id=u.id) ic ON true
         LEFT JOIN LATERAL (SELECT COALESCE(SUM({score}), 0)::bigint AS score FROM cheat_flags f
                            WHERE f.user_id=u.id AND f.created_at > now() - interval '24 hours') sc ON true
         WHERE u.username LIKE $1 {filter}
         ORDER BY {order} u.last_login_at DESC NULLS LAST LIMIT 200"
    );
    let mut query = sqlx::query(&sql).bind(pat);
    if q.filter == "suspect" {
        query = query.bind(crate::anticheat::SUSPECT_SCORE);
    }
    match query.fetch_all(&st.db).await {
        Ok(rows) => {
            let list: Vec<Value> = rows
                .iter()
                .map(|r| {
                    let exp = r.get::<i64, _>(2).max(0) as u64;
                    json!({
                        "id": r.get::<i64, _>(0), "username": r.get::<String, _>(1), "exp": exp, "level": level_for(exp),
                        "created_at": ts(r, 3), "last_login_at": ts(r, 4), "last_login_ip": r.get::<Option<String>, _>(5),
                        "banned": r.get::<bool, _>(6), "ban_reason": r.get::<Option<String>, _>(7), "reset_pending": r.get::<bool, _>(8),
                        "coins": r.get::<i64, _>(9).max(0), "items": r.get::<i64, _>(10), "score": r.get::<i64, _>(11),
                        "suspect": r.get::<i64, _>(11) >= crate::anticheat::SUSPECT_SCORE,
                    })
                })
                .collect();
            reply(StatusCode::OK, json!({ "users": list }))
        }
        Err(e) => {
            tracing::error!(error = %e, "admin users");
            fail(StatusCode::INTERNAL_SERVER_ERROR, "server")
        }
    }
}

#[derive(Deserialize)]
struct BanReq {
    reason: String,
}

async fn ban(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>, Json(b): Json<BanReq>) -> Response {
    let reason: String = b.reason.trim().chars().take(200).collect();
    if reason.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "reason_required");
    }
    let ok = async {
        let mut tx = st.db.begin().await?;
        let n = sqlx::query("UPDATE users SET banned_at=now(), ban_reason=$2 WHERE id=$1")
            .bind(id)
            .bind(&reason)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        sqlx::query("DELETE FROM sessions WHERE user_id=$1").bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(n)
    }
    .await;
    match ok {
        Ok(0) => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(_) => {
            let _ = st.accounts.kick.send((id, err::BANNED));
            log(&st.db, a.id, "ban", Some(id), &reason).await;
            reply(StatusCode::OK, json!({}))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

async fn unban(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>) -> Response {
    match sqlx::query("UPDATE users SET banned_at=NULL, ban_reason=NULL WHERE id=$1").bind(id).execute(&st.db).await {
        Ok(r) if r.rows_affected() == 0 => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(_) => {
            log(&st.db, a.id, "unban", Some(id), "").await;
            reply(StatusCode::OK, json!({}))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

async fn reset_exp(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>) -> Response {
    match sqlx::query("UPDATE users SET exp=0 WHERE id=$1 RETURNING (SELECT exp FROM users WHERE id=$1)")
        .bind(id)
        .fetch_optional(&st.db)
        .await
    {
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(Some(r)) => {
            let before: i64 = r.get(0);
            log(&st.db, a.id, "reset_exp", Some(id), &format!("exp sebelumnya {before}")).await;
            reply(StatusCode::OK, json!({}))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

/// Detail satu pemain: coin, poin status, isi tas, dan catatan anti-cheat.
async fn user_detail(State(st): State<AdminState>, Path(id): Path<i64>) -> Response {
    let res = async {
        let score = crate::anticheat::SCORE_SQL;
        let Some(u) = sqlx::query(&format!(
            "SELECT u.username, u.exp, u.coins, u.st_hp, u.st_dmg, u.st_def, u.st_spd, u.st_aspd,
                    (SELECT COALESCE(SUM({score}), 0)::bigint FROM cheat_flags f WHERE f.user_id=u.id AND f.created_at > now() - interval '24 hours'),
                    u.orb_removers
             FROM users u WHERE u.id=$1"
        ))
        .bind(id)
        .fetch_optional(&st.db)
        .await?
        else {
            return Ok(None);
        };
        let items = sqlx::query(
            "SELECT i.id, i.kind, i.sub, i.lvl,
                    COALESCE((SELECT json_agg(json_build_object('t', wo.orb, 'lv', wo.lvl) ORDER BY wo.seq)::text FROM weapon_orbs wo WHERE wo.weapon_id=i.id), '[]')
             FROM items i WHERE i.user_id=$1 ORDER BY i.kind, i.sub, i.lvl DESC, i.id",
        )
        .bind(id)
        .fetch_all(&st.db)
        .await?;
        let flags = sqlx::query(
            "SELECT kind, count, detail, extract(epoch from created_at)::float8 FROM cheat_flags WHERE user_id=$1 ORDER BY created_at DESC LIMIT 100",
        )
        .bind(id)
        .fetch_all(&st.db)
        .await?;
        let exp = u.get::<i64, _>(1).max(0) as u64;
        let score: i64 = u.get(8);
        Ok::<_, sqlx::Error>(Some(json!({
            "id": id, "username": u.get::<String, _>(0), "exp": exp, "level": level_for(exp), "coins": u.get::<i64, _>(2).max(0),
            "stats": { "hp": u.get::<i32, _>(3), "dmg": u.get::<i32, _>(4), "def": u.get::<i32, _>(5), "spd": u.get::<i32, _>(6), "aspd": u.get::<i32, _>(7) },
            "score": score, "suspect": score >= crate::anticheat::SUSPECT_SCORE, "suspect_at": crate::anticheat::SUSPECT_SCORE,
            "inv_max_weapon": tuning::get().inv_max_weapon, "inv_max_orb": tuning::get().inv_max_orb,
            "removers": u.get::<i32, _>(9),
            "items": items.iter().map(|r| json!({
                "id": r.get::<i64, _>(0), "kind": r.get::<i16, _>(1), "sub": r.get::<i16, _>(2), "lvl": r.get::<i16, _>(3),
                // orb yang tertempa (senjata saja), urut dari yang pertama
                "orbs": serde_json::from_str::<serde_json::Value>(&r.get::<String, _>(4)).unwrap_or_default(),
            })).collect::<Vec<_>>(),
            "flags": flags.iter().map(|r| json!({
                "kind": r.get::<String, _>(0), "count": r.get::<i32, _>(1), "detail": r.get::<String, _>(2), "at": ts(r, 3),
            })).collect::<Vec<_>>(),
        })))
    }
    .await;
    match res {
        Ok(Some(v)) => reply(StatusCode::OK, v),
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => {
            tracing::error!(error = %e, "admin detail pemain");
            fail(StatusCode::INTERNAL_SERVER_ERROR, "server")
        }
    }
}

/// Alasan wajib untuk semua perubahan data pemain (masuk log audit).
fn reason_of(r: &str) -> Option<String> {
    let r: String = r.trim().chars().take(200).collect();
    (!r.is_empty()).then_some(r)
}

#[derive(Deserialize)]
struct CoinReq {
    delta: i64,
    reason: String,
}

/// Tambah/kurangi coin (relatif, supaya tidak bentrok dengan coin yang masuk dari ronde berjalan).
async fn adjust_coins(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>, Json(b): Json<CoinReq>) -> Response {
    let Some(reason) = reason_of(&b.reason) else { return fail(StatusCode::BAD_REQUEST, "reason_required") };
    if b.delta == 0 || b.delta.abs() > 1_000_000_000 {
        return fail(StatusCode::BAD_REQUEST, "bad_amount");
    }
    let r = sqlx::query("UPDATE users SET coins = GREATEST(0, coins + $2) WHERE id=$1 RETURNING coins")
        .bind(id)
        .bind(b.delta)
        .fetch_optional(&st.db)
        .await;
    match r {
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(Some(row)) => {
            let now: i64 = row.get(0);
            log(&st.db, a.id, "coins", Some(id), &format!("{:+} → {now}: {reason}", b.delta)).await;
            reply(StatusCode::OK, json!({ "coins": now }))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

#[derive(Deserialize)]
struct RemoverReq {
    delta: i32,
    reason: String,
}

/// Tambah/kurangi item Pelepas Orb (relatif, tidak di bawah 0).
async fn adjust_removers(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>, Json(b): Json<RemoverReq>) -> Response {
    let Some(reason) = reason_of(&b.reason) else { return fail(StatusCode::BAD_REQUEST, "reason_required") };
    if b.delta == 0 || b.delta.abs() > 10_000 {
        return fail(StatusCode::BAD_REQUEST, "bad_amount");
    }
    let r = sqlx::query("UPDATE users SET orb_removers = GREATEST(0, orb_removers + $2) WHERE id=$1 RETURNING orb_removers")
        .bind(id)
        .bind(b.delta)
        .fetch_optional(&st.db)
        .await;
    match r {
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(Some(row)) => {
            let now: i32 = row.get(0);
            log(&st.db, a.id, "removers", Some(id), &format!("{:+} → {now}: {reason}", b.delta)).await;
            reply(StatusCode::OK, json!({ "removers": now }))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

#[derive(Deserialize)]
struct ItemReq {
    kind: i16,
    sub: u8,
    lvl: u8,
    reason: String,
}

fn item_name(kind: i16, sub: i16, lvl: i16) -> String {
    const W: [&str; 6] = ["Tombak", "Pedang", "Gada", "Kapak", "Panah", "Gatling"];
    const T: [&str; 6] = ["Plastik", "Kayu", "Besi", "Perak", "Emas", "Kristal"];
    const O: [&str; 7] = ["Crimson", "Violet", "Illusory", "Solaris", "Verdant", "Azure", "Indigo"];
    if kind == crate::inventory::KIND_WEAPON {
        format!("{} {}", W.get(sub as usize).unwrap_or(&"?"), T.get(lvl as usize).unwrap_or(&"?"))
    } else {
        format!("Orb {} +{lvl}", O.get(sub as usize).unwrap_or(&"?"))
    }
}

/// Beri item ke tas pemain (tetap tunduk batas tas). Berlaku di ronde berikutnya.
async fn give_item(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>, Json(b): Json<ItemReq>) -> Response {
    use crate::inventory::{KIND_ORB, KIND_WEAPON, ORB_MAX, ORB_TYPES, TIERS, WEAPONS};
    let Some(reason) = reason_of(&b.reason) else { return fail(StatusCode::BAD_REQUEST, "reason_required") };
    let valid = match b.kind {
        KIND_WEAPON => b.sub < WEAPONS && b.lvl < TIERS,
        KIND_ORB => b.sub < ORB_TYPES && b.lvl <= ORB_MAX,
        _ => false,
    };
    if !valid {
        return fail(StatusCode::BAD_REQUEST, "bad_item");
    }
    let exists = sqlx::query("SELECT 1 FROM users WHERE id=$1").bind(id).fetch_optional(&st.db).await;
    match exists {
        Ok(Some(_)) => {}
        Ok(None) => return fail(StatusCode::NOT_FOUND, "not_found"),
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
    match crate::inventory::add_item(&st.db, id, b.kind, b.sub, b.lvl, tuning::get().inv_cap(b.kind)).await {
        Ok(true) => {
            let name = item_name(b.kind, b.sub as i16, b.lvl as i16);
            log(&st.db, a.id, "item_give", Some(id), &format!("{name}: {reason}")).await;
            reply(StatusCode::OK, json!({}))
        }
        Ok(false) => fail(StatusCode::CONFLICT, "bag_full"),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

#[derive(Deserialize)]
struct ReasonReq {
    reason: String,
}

/// Hapus satu item; orb yang tertempa di senjata itu ikut hilang.
async fn remove_item(
    State(st): State<AdminState>,
    axum::Extension(a): axum::Extension<Admin>,
    Path((id, item)): Path<(i64, i64)>,
    Json(b): Json<ReasonReq>,
) -> Response {
    let Some(reason) = reason_of(&b.reason) else { return fail(StatusCode::BAD_REQUEST, "reason_required") };
    let res = async {
        let mut tx = st.db.begin().await?;
        let Some(r) = sqlx::query("SELECT kind, sub, lvl FROM items WHERE id=$1 AND user_id=$2 FOR UPDATE")
            .bind(item)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(None);
        };
        let (kind, sub, lvl): (i16, i16, i16) = (r.get(0), r.get(1), r.get(2));
        sqlx::query("DELETE FROM items WHERE id=$1").bind(item).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Some(item_name(kind, sub, lvl)))
    }
    .await;
    match res {
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(Some(name)) => {
            log(&st.db, a.id, "item_remove", Some(id), &format!("{name} (#{item}): {reason}")).await;
            reply(StatusCode::OK, json!({}))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

async fn resets(State(st): State<AdminState>) -> Response {
    let rows = sqlx::query(
        "SELECT r.id, u.id, u.username, r.req_ip, r.req_ua, extract(epoch from r.created_at)::float8,
                u.last_login_ip, extract(epoch from u.last_login_at)::float8, extract(epoch from u.created_at)::float8, u.created_ip
         FROM password_resets r JOIN users u ON u.id=r.user_id
         WHERE r.status='pending' AND r.created_at > now() - interval '7 days'
         ORDER BY r.created_at",
    )
    .fetch_all(&st.db)
    .await;
    match rows {
        Ok(rows) => {
            let list: Vec<Value> = rows
                .iter()
                .map(|r| {
                    json!({
                        "id": r.get::<i64, _>(0), "user_id": r.get::<i64, _>(1), "username": r.get::<String, _>(2),
                        "req_ip": r.get::<Option<String>, _>(3), "req_ua": r.get::<Option<String>, _>(4), "created_at": ts(r, 5),
                        "last_login_ip": r.get::<Option<String>, _>(6), "last_login_at": ts(r, 7),
                        "user_created_at": ts(r, 8), "created_ip": r.get::<Option<String>, _>(9),
                    })
                })
                .collect();
            reply(StatusCode::OK, json!({ "resets": list }))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

async fn decide_reset(st: &AdminState, admin: i64, id: i64, approve: bool) -> Response {
    let res = async {
        let mut tx = st.db.begin().await?;
        let Some(r) = sqlx::query(
            "SELECT user_id, new_pass_hash FROM password_resets
             WHERE id=$1 AND status='pending' AND created_at > now() - interval '7 days' FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        let uid: i64 = r.get(0);
        if approve {
            sqlx::query("UPDATE users SET pass_hash=$2 WHERE id=$1").bind(uid).bind(r.get::<String, _>(1)).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM sessions WHERE user_id=$1").bind(uid).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE password_resets SET status=$2, decided_at=now(), decided_by=$3 WHERE id=$1")
            .bind(id)
            .bind(if approve { "approved" } else { "rejected" })
            .bind(admin)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Some(uid))
    }
    .await;
    match res {
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Ok(Some(uid)) => {
            if approve {
                let _ = st.accounts.kick.send((uid, err::UNAUTHORIZED));
            }
            log(&st.db, admin, if approve { "reset_approve" } else { "reset_reject" }, Some(uid), "").await;
            reply(StatusCode::OK, json!({}))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

async fn approve_reset(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>) -> Response {
    decide_reset(&st, a.id, id, true).await
}

async fn reject_reset(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>) -> Response {
    decide_reset(&st, a.id, id, false).await
}

async fn audit(State(st): State<AdminState>) -> Response {
    let rows = sqlx::query(
        "SELECT l.id, a.username, l.action, u.username, l.detail, extract(epoch from l.at)::float8
         FROM admin_audit_log l LEFT JOIN admins a ON a.id=l.admin_id LEFT JOIN users u ON u.id=l.target_user
         ORDER BY l.at DESC LIMIT 200",
    )
    .fetch_all(&st.db)
    .await;
    match rows {
        Ok(rows) => {
            let list: Vec<Value> = rows
                .iter()
                .map(|r| {
                    json!({
                        "id": r.get::<i64, _>(0), "admin": r.get::<Option<String>, _>(1), "action": r.get::<String, _>(2),
                        "target": r.get::<Option<String>, _>(3), "detail": r.get::<Option<String>, _>(4), "at": ts(r, 5),
                    })
                })
                .collect();
            reply(StatusCode::OK, json!({ "audit": list }))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

/// Muat config gameplay terbaru dari database (dipanggil saat server start).
pub async fn load_tuning(db: &PgPool) {
    let row = sqlx::query("SELECT id, data::text FROM game_config ORDER BY id DESC LIMIT 1").fetch_optional(db).await;
    match row {
        Ok(Some(r)) => match serde_json::from_str::<serde_json::Value>(&r.get::<String, _>(1)).and_then(Tuning::from_json) {
            Ok(t) if t.validate().is_ok() => {
                tracing::info!(version = r.get::<i64, _>(0), "config gameplay dimuat");
                tuning::set(t);
            }
            _ => tracing::error!("config gameplay di database tidak valid; pakai default"),
        },
        Ok(None) => tracing::info!("belum ada config gameplay di database; pakai default"),
        Err(e) => tracing::error!(error = %e, "gagal memuat config gameplay"),
    }
}

async fn tuning_history(db: &PgPool) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT g.id, g.note, a.username, extract(epoch from g.created_at)::float8
         FROM game_config g LEFT JOIN admins a ON a.id=g.created_by ORDER BY g.id DESC LIMIT 50",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| json!({ "id": r.get::<i64, _>(0), "note": r.get::<Option<String>, _>(1), "admin": r.get::<Option<String>, _>(2), "at": ts(r, 3) }))
        .collect())
}

async fn tuning_get(State(st): State<AdminState>) -> Response {
    match tuning_history(&st.db).await {
        Ok(h) => reply(StatusCode::OK, json!({ "current": *tuning::get(), "defaults": Tuning::default(), "history": h })),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

#[derive(Deserialize)]
struct TuningReq {
    data: Value,
    #[serde(default)]
    note: String,
}

async fn store_tuning(st: &AdminState, admin: i64, t: Tuning, note: &str, action: &str) -> Response {
    if let Err(errs) = t.validate() {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "invalid", "errors": errs }));
    }
    let note: String = note.trim().chars().take(200).collect();
    let r = sqlx::query("INSERT INTO game_config (data, note, created_by) VALUES ($1::jsonb, $2, $3) RETURNING id")
        .bind(serde_json::to_string(&t).unwrap_or_default())
        .bind(&note)
        .bind(admin)
        .fetch_one(&st.db)
        .await;
    match r {
        Ok(r) => {
            let id: i64 = r.get(0);
            tuning::set(t);
            log(&st.db, admin, action, None, &format!("versi {id} {note}")).await;
            reply(StatusCode::OK, json!({ "id": id }))
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

/// Simpan versi baru (field yang tidak dikirim memakai nilai default) lalu langsung aktif.
async fn tuning_save(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Json(b): Json<TuningReq>) -> Response {
    match Tuning::from_json(b.data) {
        Ok(t) => store_tuning(&st, a.id, t, &b.note, "tuning_save").await,
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": "invalid", "errors": [e.to_string()] })),
    }
}

/// Rollback: versi lama disalin jadi versi baru.
async fn tuning_activate(State(st): State<AdminState>, axum::Extension(a): axum::Extension<Admin>, Path(id): Path<i64>) -> Response {
    let row = sqlx::query("SELECT data::text FROM game_config WHERE id=$1").bind(id).fetch_optional(&st.db).await;
    match row {
        Ok(Some(r)) => match serde_json::from_str::<serde_json::Value>(&r.get::<String, _>(0)).and_then(Tuning::from_json) {
            Ok(t) => store_tuning(&st, a.id, t, &format!("rollback ke versi {id}"), "tuning_rollback").await,
            Err(_) => fail(StatusCode::BAD_REQUEST, "invalid"),
        },
        Ok(None) => fail(StatusCode::NOT_FOUND, "not_found"),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "server"),
    }
}

/// Halaman admin: header keamanan ketat (tanpa skrip/gaya dari luar, tidak bisa di-iframe).
pub async fn page(State(html): State<Arc<String>>) -> Response {
    let mut r = (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html.as_str().to_owned()).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_cookie_needs_full_token() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "rk_admin=abc".parse().unwrap());
        assert!(cookie_token(&h).is_none());
        let t = "a".repeat(64);
        h.insert(header::COOKIE, format!("rk_sess=x; rk_admin={t}").parse().unwrap());
        assert_eq!(cookie_token(&h), Some(t));
    }
}
