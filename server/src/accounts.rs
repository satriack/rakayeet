//! Akun pemain: daftar, masuk, keluar, dan reset password tanpa email
//! (kode pemulihan sekali pakai, atau permintaan yang disetujui admin).
//!
//! Penyimpanan: PostgreSQL kalau `DATABASE_URL` diisi, selain itu di memori
//! (hanya untuk dev/test; akun hilang saat server restart).

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use tokio::sync::Semaphore;

use crate::{
    config::TrustedProxy,
    coop::{exp_to_next, level_for, level_max, max_hp_for},
    ws,
};

/// Total EXP minimal untuk mencapai level `lv`.
fn exp_floor(lv: u8) -> u64 {
    (1..lv).map(exp_to_next).sum()
}

pub const COOKIE: &str = "rk_sess";
const SESSION_DAYS: i64 = 30;
/// Gagal login per IP sebelum ditolak sementara.
const MAX_FAILS: u32 = 10;
const FAIL_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Pendaftaran akun baru per IP per jam.
const MAX_REGISTER_PER_HOUR: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub ban_reason: Option<String>,
    /// Total EXP karakter.
    pub exp: u64,
    pub coins: u64,
}

impl User {
    pub fn banned(&self) -> bool {
        self.ban_reason.is_some()
    }
}

struct UserRow {
    user: User,
    pass_hash: String,
    recovery_hash: String,
}

#[derive(Debug, PartialEq)]
pub enum AuthError {
    BadUsername,
    BadPassword,
    Taken,
    InvalidLogin,
    InvalidCode,
    RateLimited,
    Banned(String),
    Server,
}

impl AuthError {
    fn code(&self) -> &'static str {
        match self {
            AuthError::BadUsername => "bad_username",
            AuthError::BadPassword => "bad_password",
            AuthError::Taken => "taken",
            AuthError::InvalidLogin => "invalid_login",
            AuthError::InvalidCode => "invalid_code",
            AuthError::RateLimited => "rate_limited",
            AuthError::Banned(_) => "banned",
            AuthError::Server => "server",
        }
    }
}

impl From<sqlx::Error> for AuthError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!(error = %e, "database");
        AuthError::Server
    }
}

/// Username: huruf kecil, angka, garis bawah, 3–16 karakter. Huruf besar diubah ke kecil.
pub fn normalize_username(raw: &str) -> Result<String, AuthError> {
    let u = raw.trim().to_ascii_lowercase();
    let ok = (3..=16).contains(&u.len())
        && u.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        Ok(u)
    } else {
        Err(AuthError::BadUsername)
    }
}

pub(crate) fn check_password(p: &str) -> Result<(), AuthError> {
    if (8..=128).contains(&p.len()) {
        Ok(())
    } else {
        Err(AuthError::BadPassword)
    }
}

/// Kode pemulihan: 12 karakter tanpa huruf yang mirip (0/O, 1/I/L), format XXXX-XXXX-XXXX.
pub fn new_recovery_code() -> String {
    const ABC: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    let mut raw = [0u8; 12];
    OsRng.fill_bytes(&mut raw);
    let chars: Vec<char> = raw
        .iter()
        .map(|b| ABC[*b as usize % ABC.len()] as char)
        .collect();
    format!(
        "{}-{}-{}",
        chars[0..4].iter().collect::<String>(),
        chars[4..8].iter().collect::<String>(),
        chars[8..12].iter().collect::<String>()
    )
}

/// Huruf kecil, spasi, dan tanda hubung diabaikan supaya mudah diketik ulang.
fn normalize_code(c: &str) -> String {
    c.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

pub(crate) fn sha256(token: &[u8]) -> Vec<u8> {
    Sha256::digest(token).to_vec()
}

pub(crate) fn new_token() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------- penyimpanan

#[derive(Default)]
struct MemDb {
    users: Vec<(UserRow, Option<String>)>, // (user, password baru yang menunggu admin)
    sessions: HashMap<Vec<u8>, (i64, Instant)>,
}

enum Store {
    Pg(PgPool),
    Mem(Mutex<MemDb>),
}

impl Store {
    async fn create_user(&self, username: &str, ph: &str, rh: &str, ip: &str) -> Result<i64, AuthError> {
        match self {
            Store::Pg(db) => {
                let r = sqlx::query(
                    "INSERT INTO users (username, pass_hash, recovery_hash, created_ip) VALUES ($1,$2,$3,$4)
                     ON CONFLICT (username) DO NOTHING RETURNING id",
                )
                .bind(username)
                .bind(ph)
                .bind(rh)
                .bind(ip)
                .fetch_optional(db)
                .await?;
                r.map(|r| r.get::<i64, _>(0)).ok_or(AuthError::Taken)
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                if m.users.iter().any(|(u, _)| u.user.username == username) {
                    return Err(AuthError::Taken);
                }
                let id = m.users.len() as i64 + 1;
                m.users.push((
                    UserRow {
                        user: User { id, username: username.into(), ban_reason: None, exp: 0, coins: 0 },
                        pass_hash: ph.into(),
                        recovery_hash: rh.into(),
                    },
                    None,
                ));
                Ok(id)
            }
        }
    }

    async fn find(&self, username: &str) -> Result<Option<UserRow>, AuthError> {
        match self {
            Store::Pg(db) => Ok(sqlx::query(
                "SELECT id, username, ban_reason, banned_at IS NOT NULL, pass_hash, recovery_hash, exp, coins FROM users WHERE username=$1",
            )
            .bind(username)
            .fetch_optional(db)
            .await?
            .map(row_to_user)),
            Store::Mem(m) => Ok(m.lock().unwrap().users.iter().find(|(u, _)| u.user.username == username).map(|(u, _)| UserRow {
                user: u.user.clone(),
                pass_hash: u.pass_hash.clone(),
                recovery_hash: u.recovery_hash.clone(),
            })),
        }
    }

    async fn touch_login(&self, id: i64, ip: &str) -> Result<(), AuthError> {
        if let Store::Pg(db) = self {
            sqlx::query("UPDATE users SET last_login_at=now(), last_login_ip=$2 WHERE id=$1")
                .bind(id)
                .bind(ip)
                .execute(db)
                .await?;
        }
        Ok(())
    }

    async fn create_session(&self, hash: &[u8], uid: i64) -> Result<(), AuthError> {
        match self {
            Store::Pg(db) => {
                sqlx::query(
                    "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1,$2, now() + make_interval(days => $3))",
                )
                .bind(hash)
                .bind(uid)
                .bind(SESSION_DAYS as i32)
                .execute(db)
                .await?;
            }
            Store::Mem(m) => {
                let exp = Instant::now() + Duration::from_secs(SESSION_DAYS as u64 * 86400);
                m.lock().unwrap().sessions.insert(hash.to_vec(), (uid, exp));
            }
        }
        Ok(())
    }

    async fn session_user(&self, hash: &[u8]) -> Result<Option<User>, AuthError> {
        match self {
            Store::Pg(db) => Ok(sqlx::query(
                "SELECT u.id, u.username, u.ban_reason, u.banned_at IS NOT NULL, u.pass_hash, u.recovery_hash, u.exp, u.coins
                 FROM sessions s JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash=$1 AND s.expires_at > now()",
            )
            .bind(hash)
            .fetch_optional(db)
            .await?
            .map(|r| row_to_user(r).user)),
            Store::Mem(m) => {
                let m = m.lock().unwrap();
                let Some(&(uid, exp)) = m.sessions.get(hash) else { return Ok(None) };
                if exp < Instant::now() {
                    return Ok(None);
                }
                Ok(m.users.iter().find(|(u, _)| u.user.id == uid).map(|(u, _)| u.user.clone()))
            }
        }
    }

    async fn delete_session(&self, hash: &[u8]) -> Result<(), AuthError> {
        match self {
            Store::Pg(db) => {
                sqlx::query("DELETE FROM sessions WHERE token_hash=$1").bind(hash).execute(db).await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().sessions.remove(hash);
            }
        }
        Ok(())
    }

    /// Ganti password + kode pemulihan, hapus semua sesi lama dan permintaan reset yang tertunda.
    async fn replace_credentials(&self, uid: i64, ph: &str, rh: &str) -> Result<(), AuthError> {
        match self {
            Store::Pg(db) => {
                let mut tx = db.begin().await?;
                sqlx::query("UPDATE users SET pass_hash=$2, recovery_hash=$3 WHERE id=$1")
                    .bind(uid)
                    .bind(ph)
                    .bind(rh)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("DELETE FROM sessions WHERE user_id=$1").bind(uid).execute(&mut *tx).await?;
                sqlx::query("UPDATE password_resets SET status='cancelled', decided_at=now() WHERE user_id=$1 AND status='pending'")
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                if let Some((u, pending)) = m.users.iter_mut().find(|(u, _)| u.user.id == uid) {
                    u.pass_hash = ph.into();
                    u.recovery_hash = rh.into();
                    *pending = None;
                }
                m.sessions.retain(|_, (id, _)| *id != uid);
            }
        }
        Ok(())
    }

    async fn reset_pending(&self, uid: i64) -> Result<bool, AuthError> {
        match self {
            Store::Pg(db) => Ok(sqlx::query(
                "SELECT 1 FROM password_resets WHERE user_id=$1 AND status='pending' AND created_at > now() - interval '7 days'",
            )
            .bind(uid)
            .fetch_optional(db)
            .await?
            .is_some()),
            Store::Mem(m) => Ok(m.lock().unwrap().users.iter().any(|(u, p)| u.user.id == uid && p.is_some())),
        }
    }

    /// Satu permintaan tertunda per akun; permintaan baru menggantikan yang lama.
    async fn request_reset(&self, uid: i64, ph: &str, ip: &str, ua: &str) -> Result<(), AuthError> {
        match self {
            Store::Pg(db) => {
                let mut tx = db.begin().await?;
                sqlx::query("UPDATE password_resets SET status='cancelled', decided_at=now() WHERE user_id=$1 AND status='pending'")
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("INSERT INTO password_resets (user_id, new_pass_hash, req_ip, req_ua) VALUES ($1,$2,$3,$4)")
                    .bind(uid)
                    .bind(ph)
                    .bind(ip)
                    .bind(ua)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
            Store::Mem(m) => {
                if let Some((_, p)) = m.lock().unwrap().users.iter_mut().find(|(u, _)| u.user.id == uid) {
                    *p = Some(ph.into());
                }
            }
        }
        Ok(())
    }

    async fn cancel_reset(&self, uid: i64) -> Result<(), AuthError> {
        match self {
            Store::Pg(db) => {
                sqlx::query("UPDATE password_resets SET status='cancelled', decided_at=now() WHERE user_id=$1 AND status='pending'")
                    .bind(uid)
                    .execute(db)
                    .await?;
            }
            Store::Mem(m) => {
                if let Some((_, p)) = m.lock().unwrap().users.iter_mut().find(|(u, _)| u.user.id == uid) {
                    *p = None;
                }
            }
        }
        Ok(())
    }

    async fn add_exp(&self, uid: i64, n: u32, c: u32) -> Result<(), AuthError> {
        match self {
            Store::Pg(db) => {
                sqlx::query("UPDATE users SET exp = exp + $2, coins = coins + $3 WHERE id=$1")
                    .bind(uid)
                    .bind(n as i64)
                    .bind(c as i64)
                    .execute(db)
                    .await?;
            }
            Store::Mem(m) => {
                if let Some((u, _)) = m.lock().unwrap().users.iter_mut().find(|(u, _)| u.user.id == uid) {
                    u.user.exp += n as u64;
                    u.user.coins += c as u64;
                }
            }
        }
        Ok(())
    }

    async fn purge_expired_sessions(&self) {
        match self {
            Store::Pg(db) => {
                let _ = sqlx::query("DELETE FROM sessions WHERE expires_at < now()").execute(db).await;
            }
            Store::Mem(m) => {
                let now = Instant::now();
                m.lock().unwrap().sessions.retain(|_, (_, e)| *e > now);
            }
        }
    }
}

/// Migrasi berurutan, disematkan ke binary. Versi yang sudah jalan dicatat di `schema_migrations`.
const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/0001_accounts.sql")),
    (2, include_str!("../migrations/0002_exp.sql")),
    (3, include_str!("../migrations/0003_admin.sql")),
    (4, include_str!("../migrations/0004_tuning.sql")),
    (5, include_str!("../migrations/0005_coins.sql")),
    (6, include_str!("../migrations/0006_items.sql")),
    (7, include_str!("../migrations/0007_stats.sql")),
    (8, include_str!("../migrations/0008_starter.sql")),
    (9, include_str!("../migrations/0009_anticheat.sql")),
    (10, include_str!("../migrations/0010_stage_unlock.sql")),
    (11, include_str!("../migrations/0011_weapon_def.sql")),
    (12, include_str!("../migrations/0012_talents.sql")),
    (13, include_str!("../migrations/0013_forge.sql")),
    (14, include_str!("../migrations/0014_tower.sql")),
];

async fn migrate(db: &PgPool) -> anyhow::Result<()> {
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS schema_migrations (version INT PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())")
        .execute(db)
        .await?;
    for (v, sql) in MIGRATIONS {
        let mut tx = db.begin().await?;
        // Kunci supaya dua instance tidak migrasi bersamaan.
        sqlx::query("SELECT pg_advisory_xact_lock(424242)").execute(&mut *tx).await?;
        let done = sqlx::query("SELECT 1 FROM schema_migrations WHERE version=$1").bind(v).fetch_optional(&mut *tx).await?;
        if done.is_none() {
            sqlx::raw_sql(sql).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO schema_migrations (version) VALUES ($1)").bind(v).execute(&mut *tx).await?;
            tracing::info!(version = v, "migrasi database dijalankan");
        }
        tx.commit().await?;
    }
    Ok(())
}

fn row_to_user(r: sqlx::postgres::PgRow) -> UserRow {
    let banned: bool = r.get(3);
    let reason: Option<String> = r.get(2);
    UserRow {
        user: User {
            id: r.get(0),
            username: r.get(1),
            ban_reason: banned.then(|| reason.unwrap_or_default()),
            exp: r.get::<i64, _>(6).max(0) as u64,
            coins: r.get::<i64, _>(7).max(0) as u64,
        },
        pass_hash: r.get(4),
        recovery_hash: r.get(5),
    }
}

// ---------------------------------------------------------------- layanan akun

pub struct Accounts {
    store: Store,
    /// Putuskan koneksi game milik akun (id akun, kode ERROR) — dipakai saat ban / reset password.
    pub kick: tokio::sync::broadcast::Sender<(i64, u8)>,
    /// Argon2 berat untuk CPU: maks 2 sekaligus supaya game loop tetap lancar di VPS 1 vCPU.
    hashing: Semaphore,
    pub(crate) fails: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    registers: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    /// Hash palsu untuk username yang tidak ada, supaya waktu respons sama.
    dummy_hash: String,
}

/// Hasil daftar / pakai kode pemulihan: token sesi baru + kode pemulihan baru.
pub struct Issued {
    pub token: String,
    pub user: User,
    pub recovery_code: Option<String>,
}

impl Accounts {
    /// Pool Postgres (panel admin hanya tersedia dengan database).
    pub fn pg(&self) -> Option<&PgPool> {
        match &self.store {
            Store::Pg(p) => Some(p),
            Store::Mem(_) => None,
        }
    }

    pub(crate) fn dummy_hash(&self) -> String {
        self.dummy_hash.clone()
    }

    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self::with(Store::Mem(Mutex::new(MemDb::default()))))
    }

    /// Sambung ke Postgres (dicoba ulang ±30 detik) lalu jalankan migrasi.
    pub async fn postgres(url: &str) -> anyhow::Result<Arc<Self>> {
        let mut last = None;
        for _ in 0..15 {
            match PgPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(5)).connect(url).await {
                Ok(pool) => {
                    migrate(&pool).await?;
                    let me = Arc::new(Self::with(Store::Pg(pool)));
                    let bg = me.clone();
                    tokio::spawn(async move {
                        let mut t = tokio::time::interval(Duration::from_secs(3600));
                        loop {
                            t.tick().await;
                            bg.store.purge_expired_sessions().await;
                        }
                    });
                    return Ok(me);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "database belum siap, coba lagi");
                    last = Some(e);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
        Err(anyhow::anyhow!("gagal tersambung ke DATABASE_URL: {}", last.map(|e| e.to_string()).unwrap_or_default()))
    }

    fn with(store: Store) -> Self {
        let dummy_hash = hash_now("rakayeet-dummy-password").expect("argon2");
        Self {
            store,
            kick: tokio::sync::broadcast::channel(64).0,
            hashing: Semaphore::new(2),
            fails: Mutex::new(HashMap::new()),
            registers: Mutex::new(HashMap::new()),
            dummy_hash,
        }
    }

    pub(crate) async fn hash(&self, secret: String) -> Result<String, AuthError> {
        let _p = self.hashing.acquire().await.map_err(|_| AuthError::Server)?;
        tokio::task::spawn_blocking(move || hash_now(&secret))
            .await
            .map_err(|_| AuthError::Server)?
    }

    pub(crate) async fn verify(&self, secret: String, hash: String) -> bool {
        let Ok(_p) = self.hashing.acquire().await else { return false };
        tokio::task::spawn_blocking(move || {
            PasswordHash::new(&hash)
                .map(|h| Argon2::default().verify_password(secret.as_bytes(), &h).is_ok())
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    pub(crate) fn limited(map: &Mutex<HashMap<IpAddr, (Instant, u32)>>, ip: IpAddr, window: Duration, max: u32) -> bool {
        let mut m = map.lock().unwrap();
        m.retain(|_, (t, _)| t.elapsed() < window);
        m.get(&ip).is_some_and(|(_, n)| *n >= max)
    }

    pub(crate) fn bump(map: &Mutex<HashMap<IpAddr, (Instant, u32)>>, ip: IpAddr) {
        map.lock().unwrap().entry(ip).or_insert((Instant::now(), 0)).1 += 1;
    }

    async fn new_session(&self, user: &User) -> Result<String, AuthError> {
        let token = new_token();
        self.store.create_session(&sha256(token.as_bytes()), user.id).await?;
        Ok(token)
    }

    pub async fn register(&self, username: &str, password: &str, ip: IpAddr) -> Result<Issued, AuthError> {
        let username = normalize_username(username)?;
        check_password(password)?;
        if Self::limited(&self.registers, ip, Duration::from_secs(3600), MAX_REGISTER_PER_HOUR) {
            return Err(AuthError::RateLimited);
        }
        let code = new_recovery_code();
        let ph = self.hash(password.to_string()).await?;
        let rh = self.hash(normalize_code(&code)).await?;
        let id = self.store.create_user(&username, &ph, &rh, &ip.to_string()).await?;
        Self::bump(&self.registers, ip);
        let user = User { id, username, ban_reason: None, exp: 0, coins: 0 };
        self.store.touch_login(id, &ip.to_string()).await?;
        Ok(Issued { token: self.new_session(&user).await?, user, recovery_code: Some(code) })
    }

    /// Cek username + rahasia (password atau kode pemulihan). Gagal dihitung per IP.
    async fn check_secret(&self, username: &str, secret: &str, use_code: bool, ip: IpAddr) -> Result<UserRow, AuthError> {
        if Self::limited(&self.fails, ip, FAIL_WINDOW, MAX_FAILS) {
            return Err(AuthError::RateLimited);
        }
        let bad = if use_code { AuthError::InvalidCode } else { AuthError::InvalidLogin };
        let row = match normalize_username(username) {
            Ok(u) => self.store.find(&u).await?,
            Err(_) => None,
        };
        let (hash, secret) = match &row {
            Some(r) if use_code => (r.recovery_hash.clone(), normalize_code(secret)),
            Some(r) => (r.pass_hash.clone(), secret.to_string()),
            None => (self.dummy_hash.clone(), secret.to_string()),
        };
        let ok = self.verify(secret, hash).await;
        match row {
            Some(r) if ok => Ok(r),
            _ => {
                Self::bump(&self.fails, ip);
                Err(bad)
            }
        }
    }

    pub async fn login(&self, username: &str, password: &str, ip: IpAddr) -> Result<Issued, AuthError> {
        let row = self.check_secret(username, password, false, ip).await?;
        if let Some(r) = &row.user.ban_reason {
            return Err(AuthError::Banned(r.clone()));
        }
        self.store.touch_login(row.user.id, &ip.to_string()).await?;
        Ok(Issued { token: self.new_session(&row.user).await?, user: row.user, recovery_code: None })
    }

    /// Lupa password: username + kode pemulihan → password baru, kode baru, semua sesi lama keluar.
    pub async fn recover(&self, username: &str, code: &str, new_password: &str, ip: IpAddr) -> Result<Issued, AuthError> {
        check_password(new_password)?;
        let row = self.check_secret(username, code, true, ip).await?;
        let code = new_recovery_code();
        let ph = self.hash(new_password.to_string()).await?;
        let rh = self.hash(normalize_code(&code)).await?;
        self.store.replace_credentials(row.user.id, &ph, &rh).await?;
        if let Some(r) = &row.user.ban_reason {
            return Err(AuthError::Banned(r.clone()));
        }
        Ok(Issued { token: self.new_session(&row.user).await?, user: row.user, recovery_code: Some(code) })
    }

    /// Kode pemulihan juga hilang: titip password baru, menunggu persetujuan admin.
    /// Jawaban selalu sama walau username tidak ada (supaya tidak bisa dipakai menebak akun).
    pub async fn request_reset(&self, username: &str, new_password: &str, ip: IpAddr, ua: &str) -> Result<(), AuthError> {
        check_password(new_password)?;
        if Self::limited(&self.fails, ip, FAIL_WINDOW, MAX_FAILS) {
            return Err(AuthError::RateLimited);
        }
        Self::bump(&self.fails, ip);
        let ph = self.hash(new_password.to_string()).await?;
        if let Ok(u) = normalize_username(username) {
            if let Some(row) = self.store.find(&u).await? {
                let ua: String = ua.chars().take(200).collect();
                self.store.request_reset(row.user.id, &ph, &ip.to_string(), &ua).await?;
            }
        }
        Ok(())
    }

    pub async fn user_for_token(&self, token: &str) -> Option<User> {
        if token.len() != 64 {
            return None;
        }
        self.store.session_user(&sha256(token.as_bytes())).await.ok().flatten()
    }

    /// Simpan EXP dari game loop (dijalankan di task terpisah).
    pub fn spawn_exp_writer(self: &Arc<Self>) -> tokio::sync::mpsc::UnboundedSender<crate::coop::Reward> {
        use crate::coop::Reward;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Reward>();
        let me = self.clone();
        tokio::spawn(async move {
            while let Some(r) = rx.recv().await {
                match r {
                    Reward::Exp((uid, n, c)) => {
                        if me.store.add_exp(uid, n, c).await.is_err() {
                            tracing::warn!(uid, n, c, "gagal menyimpan EXP/coin");
                        }
                    }
                    Reward::Unlock(uid, stage) => {
                        let Some(db) = me.pg() else { continue };
                        if let Err(e) = sqlx::query("UPDATE users SET stage_unlocked = GREATEST(stage_unlocked, $2) WHERE id=$1")
                            .bind(uid)
                            .bind(stage as i16)
                            .execute(db)
                            .await
                        {
                            tracing::warn!(uid, stage, error = %e, "gagal membuka map");
                        }
                    }
                    Reward::Item(uid, kind, sub, lvl) => {
                        let Some(db) = me.pg() else { continue };
                        let max = crate::tuning::get().inv_cap(kind);
                        match crate::inventory::add_item(db, uid, kind, sub, lvl, max).await {
                            Ok(true) => {}
                            Ok(false) => tracing::info!(uid, kind, sub, lvl, "tas penuh, barang hilang"),
                            Err(e) => tracing::warn!(uid, error = %e, "gagal menyimpan barang"),
                        }
                    }
                }
            }
        });
        tx
    }

    pub async fn logout(&self, token: &str) {
        let _ = self.store.delete_session(&sha256(token.as_bytes())).await;
    }
}

fn hash_now(secret: &str) -> Result<String, AuthError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(secret.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|_| AuthError::Server)
}

// ---------------------------------------------------------------- HTTP

#[derive(Clone)]
pub struct ApiState {
    pub accounts: Arc<Accounts>,
    pub trusted_proxy: TrustedProxy,
    pub allowed_origins: Arc<Vec<String>>,
    /// Paksa atribut `Secure` di cookie (selain otomatis saat lewat HTTPS proxy).
    pub cookie_secure: bool,
}

pub fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/me", get(me))
        .route("/api/register", post(register))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/recover", post(recover))
        .route("/api/reset-request", post(reset_request))
        .route("/api/reset-cancel", post(reset_cancel))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(state)
}

type Peer = ConnectInfo<std::net::SocketAddr>;

#[derive(Deserialize)]
struct Creds {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct Recover {
    username: String,
    code: String,
    new_password: String,
}

#[derive(Deserialize)]
struct ResetReq {
    username: String,
    new_password: String,
}

pub(crate) fn reply(status: StatusCode, body: serde_json::Value) -> Response {
    let mut r = (status, Json(body)).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(e: AuthError) -> Response {
    let status = match e {
        AuthError::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        AuthError::Server => StatusCode::INTERNAL_SERVER_ERROR,
        AuthError::Taken => StatusCode::CONFLICT,
        AuthError::InvalidLogin | AuthError::InvalidCode => StatusCode::UNAUTHORIZED,
        AuthError::Banned(_) => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    };
    let reason = if let AuthError::Banned(r) = &e { r.clone() } else { String::new() };
    reply(status, json!({ "error": e.code(), "reason": reason }))
}

pub(crate) fn secure_req(cookie_secure: bool, tp: TrustedProxy, peer: IpAddr, h: &HeaderMap) -> bool {
    cookie_secure
        || (tp.trusts(peer)
            && h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https"))
}

fn set_cookie(r: &mut Response, token: &str, max_age: i64, secure: bool) {
    let v = format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    );
    if let Ok(v) = HeaderValue::from_str(&v) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
}

fn issued(st: &ApiState, peer: IpAddr, h: &HeaderMap, i: Issued) -> Response {
    let mut r = reply(
        StatusCode::OK,
        json!({ "username": i.user.username, "recovery_code": i.recovery_code }),
    );
    set_cookie(&mut r, &i.token, SESSION_DAYS * 86400, secure_req(st.cookie_secure, st.trusted_proxy, peer, h));
    r
}

/// POST hanya dari halaman game sendiri (cegah CSRF).
fn guard(st: &ApiState, h: &HeaderMap) -> Result<(), Response> {
    if ws::origin_allowed(h, &st.allowed_origins) {
        Ok(())
    } else {
        Err(reply(StatusCode::FORBIDDEN, json!({ "error": "origin" })))
    }
}

async fn me(State(st): State<ApiState>, h: HeaderMap) -> Response {
    let user = match cookie_token(&h) {
        Some(t) => st.accounts.user_for_token(&t).await,
        None => None,
    };
    match user {
        None => reply(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })),
        Some(u) => {
            let pending = st.accounts.store.reset_pending(u.id).await.unwrap_or(false);
            let stats = match st.accounts.pg() {
                Some(db) => crate::stats::load(db, u.id).await.unwrap_or_default(),
                None => Default::default(),
            };
            let unlocked = match st.accounts.pg() {
                Some(db) => stage_unlocked(db, u.id).await,
                None => 0,
            };
            let t = crate::tuning::get();
            let lv = level_for(u.exp);
            let stat_free = crate::stats::earned(&t, lv).saturating_sub(stats.used());
            let max_hp = max_hp_for(lv) + stats.hp as f32 * t.st_hp + stats.tal[2] as f32 * t.tl_fort_amt;
            let talents = match st.accounts.pg() {
                Some(db) => crate::talents::load(db, u.id).await.ok().map(|(tal, spent)| crate::talents::view(&t, &tal, spent)),
                None => None,
            };
            reply(
                StatusCode::OK,
                json!({
                    "username": u.username, "banned": u.banned(), "ban_reason": u.ban_reason,
                    "reset_pending": pending, "exp": u.exp, "coins": u.coins, "level": level_for(u.exp),
                    "level_exp": exp_floor(level_for(u.exp)), "next_exp": exp_floor(level_for(u.exp)) + exp_to_next(level_for(u.exp)),
                    "level_max": level_max(), "stage_unlocked": unlocked, "stages": crate::tuning::Stage::ALL.iter().map(|s| json!({ "id": s.id(), "name": s.name(), "playable": s.playable(), "unlocked": s.id() <= unlocked })).collect::<Vec<_>>(), "dash_cd": crate::coop::dash_cd_for(level_for(u.exp)), "max_hp": max_hp.round() as u32, "stats": stats, "stat_free": stat_free,
                    "talents": talents, "stat_cfg": { "hp": t.st_hp, "dmg": t.st_dmg_pct, "flat_ref": t.flat_ref_s, "hero_def": t.hero_def, "def": t.st_def, "spd": t.st_spd, "aspd": t.st_aspd, "min_dmg": t.min_dmg_taken, "per_level": t.stat_per_level },
                }),
            )
        }
    }
}

async fn register(State(st): State<ApiState>, ConnectInfo(p): Peer, h: HeaderMap, Json(c): Json<Creds>) -> Response {
    if let Err(r) = guard(&st, &h) {
        return r;
    }
    let ip = ws::client_ip(p.ip(), &h, st.trusted_proxy);
    match st.accounts.register(&c.username, &c.password, ip).await {
        Ok(i) => issued(&st, p.ip(), &h, i),
        Err(e) => fail(e),
    }
}

async fn login(State(st): State<ApiState>, ConnectInfo(p): Peer, h: HeaderMap, Json(c): Json<Creds>) -> Response {
    if let Err(r) = guard(&st, &h) {
        return r;
    }
    let ip = ws::client_ip(p.ip(), &h, st.trusted_proxy);
    match st.accounts.login(&c.username, &c.password, ip).await {
        Ok(i) => issued(&st, p.ip(), &h, i),
        Err(e) => fail(e),
    }
}

async fn logout(State(st): State<ApiState>, ConnectInfo(p): Peer, h: HeaderMap) -> Response {
    if let Err(r) = guard(&st, &h) {
        return r;
    }
    if let Some(t) = cookie_token(&h) {
        st.accounts.logout(&t).await;
    }
    let mut r = reply(StatusCode::OK, json!({}));
    set_cookie(&mut r, "", 0, secure_req(st.cookie_secure, st.trusted_proxy, p.ip(), &h));
    r
}

async fn recover(State(st): State<ApiState>, ConnectInfo(p): Peer, h: HeaderMap, Json(c): Json<Recover>) -> Response {
    if let Err(r) = guard(&st, &h) {
        return r;
    }
    let ip = ws::client_ip(p.ip(), &h, st.trusted_proxy);
    match st.accounts.recover(&c.username, &c.code, &c.new_password, ip).await {
        Ok(i) => issued(&st, p.ip(), &h, i),
        Err(e) => fail(e),
    }
}

async fn reset_request(State(st): State<ApiState>, ConnectInfo(p): Peer, h: HeaderMap, Json(c): Json<ResetReq>) -> Response {
    if let Err(r) = guard(&st, &h) {
        return r;
    }
    let ip = ws::client_ip(p.ip(), &h, st.trusted_proxy);
    let ua = h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    match st.accounts.request_reset(&c.username, &c.new_password, ip, ua).await {
        Ok(()) => reply(StatusCode::OK, json!({})),
        Err(e) => fail(e),
    }
}

async fn reset_cancel(State(st): State<ApiState>, h: HeaderMap) -> Response {
    if let Err(r) = guard(&st, &h) {
        return r;
    }
    let Some(u) = (match cookie_token(&h) {
        Some(t) => st.accounts.user_for_token(&t).await,
        None => None,
    }) else {
        return reply(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
    };
    match st.accounts.store.cancel_reset(u.id).await {
        Ok(()) => reply(StatusCode::OK, json!({})),
        Err(e) => fail(e),
    }
}

/// Map tertinggi yang sudah terbuka untuk akun (0 = Taman).
pub async fn stage_unlocked(db: &sqlx::PgPool, uid: i64) -> u8 {
    sqlx::query_scalar::<_, i16>("SELECT stage_unlocked FROM users WHERE id=$1")
        .bind(uid)
        .fetch_one(db)
        .await
        .map(|v| v.clamp(0, u8::MAX as i16) as u8)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip() -> IpAddr {
        "10.0.0.1".parse().unwrap()
    }

    #[test]
    fn usernames_are_lowercased_and_validated() {
        assert_eq!(normalize_username(" Raka_01 ").unwrap(), "raka_01");
        for bad in ["ab", "a-b-c", "seventeen_chars_x", "raka si", "ráka"] {
            assert_eq!(normalize_username(bad), Err(AuthError::BadUsername), "{bad}");
        }
    }

    #[test]
    fn recovery_codes_are_readable_and_tolerant() {
        let c = new_recovery_code();
        assert_eq!(c.len(), 14);
        assert!(!c.contains(['0', 'O', '1', 'I', 'L']));
        assert_eq!(normalize_code(&c.to_lowercase().replace('-', " ")), c.replace('-', ""));
    }

    #[test]
    fn cookie_is_read_from_header() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "a=1; rk_sess=abc; b=2".parse().unwrap());
        assert_eq!(cookie_token(&h).as_deref(), Some("abc"));
    }

    #[tokio::test]
    async fn register_login_logout() {
        let a = Accounts::in_memory();
        let r = a.register("Raka", "rahasia123", ip()).await.unwrap();
        assert!(r.recovery_code.is_some());
        assert_eq!(a.user_for_token(&r.token).await.unwrap().username, "raka");
        assert_eq!(a.register("raka", "rahasia123", ip()).await.err(), Some(AuthError::Taken));
        assert_eq!(a.register("budi", "pendek", ip()).await.err(), Some(AuthError::BadPassword));
        assert_eq!(a.login("raka", "salah12345", ip()).await.err(), Some(AuthError::InvalidLogin));
        assert_eq!(a.login("tidakada", "salah12345", ip()).await.err(), Some(AuthError::InvalidLogin));
        let l = a.login("RAKA", "rahasia123", ip()).await.unwrap();
        a.logout(&l.token).await;
        assert!(a.user_for_token(&l.token).await.is_none());
        assert!(a.user_for_token(&r.token).await.is_some(), "sesi lain tetap");
    }

    #[tokio::test]
    async fn recovery_code_resets_password_once() {
        let a = Accounts::in_memory();
        let r = a.register("raka", "rahasia123", ip()).await.unwrap();
        let code = r.recovery_code.unwrap();
        assert_eq!(a.recover("raka", "AAAA-BBBB-CCCC", "baru12345", ip()).await.err(), Some(AuthError::InvalidCode));
        let n = a.recover("raka", &code.to_lowercase(), "baru12345", ip()).await.unwrap();
        assert_ne!(n.recovery_code.as_deref(), Some(code.as_str()), "kode baru");
        assert!(a.user_for_token(&r.token).await.is_none(), "sesi lama keluar");
        assert!(a.login("raka", "rahasia123", ip()).await.is_err());
        assert!(a.login("raka", "baru12345", ip()).await.is_ok());
        assert_eq!(a.recover("raka", &code, "lagi12345", ip()).await.err(), Some(AuthError::InvalidCode), "sekali pakai");
    }

    #[tokio::test]
    async fn reset_request_is_pending_and_cancellable() {
        let a = Accounts::in_memory();
        let r = a.register("raka", "rahasia123", ip()).await.unwrap();
        a.request_reset("raka", "baru12345", ip(), "ua").await.unwrap();
        a.request_reset("hantu", "baru12345", ip(), "ua").await.unwrap();
        assert!(a.store.reset_pending(r.user.id).await.unwrap());
        a.store.cancel_reset(r.user.id).await.unwrap();
        assert!(!a.store.reset_pending(r.user.id).await.unwrap());
        assert!(a.login("raka", "rahasia123", ip()).await.is_ok(), "password lama tetap");
    }

    #[tokio::test]
    async fn too_many_failures_are_rate_limited_per_ip() {
        let a = Accounts::in_memory();
        a.register("raka", "rahasia123", ip()).await.unwrap();
        for _ in 0..MAX_FAILS {
            let _ = a.login("raka", "salah12345", ip()).await;
        }
        assert_eq!(a.login("raka", "rahasia123", ip()).await.err(), Some(AuthError::RateLimited));
        let other: IpAddr = "10.0.0.2".parse().unwrap();
        assert!(a.login("raka", "rahasia123", other).await.is_ok(), "IP lain tidak terkunci");
    }
}
