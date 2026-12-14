use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};

use anyhow::{bail, ensure, Context};

/// MFA admin belum dibuat. Selama `false`, server tidak bisa start di mode prod.
const ADMIN_MFA_IMPLEMENTED: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Dev,
    Prod,
}

/// Proxy di depan server yang dipercaya mengisi X-Forwarded-For.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustedProxy {
    /// Tidak ada proxy: IP koneksi = IP pemain.
    None,
    /// Satu proxy dengan IP tetap (mis. Caddy di 127.0.0.1).
    Ip(IpAddr),
    /// Semua koneksi lewat proxy hosting yang IP-nya berubah-ubah (mis. Render).
    /// Hanya aman kalau server TIDAK bisa diakses langsung tanpa proxy itu.
    Any,
}

impl TrustedProxy {
    pub fn trusts(&self, peer: IpAddr) -> bool {
        match self {
            TrustedProxy::None => false,
            TrustedProxy::Ip(ip) => *ip == peer,
            TrustedProxy::Any => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub app_env: AppEnv,
    pub bind_addr: SocketAddr,
    /// Folder berisi rakayeet.html dan asset game.
    pub client_dir: PathBuf,
    pub max_conns_per_ip: u32,
    /// IP reverse proxy (mis. Caddy) yang dipercaya mengisi X-Forwarded-For.
    pub trusted_proxy: TrustedProxy,
    /// Koneksi diputus kalau tidak ada pesan/pong selama ini (detik).
    pub idle_timeout_s: u64,
    /// Origin lain yang boleh membuka WebSocket (pisahkan koma).
    pub allowed_origins: Vec<String>,
    /// Batas total koneksi WebSocket baru per detik.
    pub max_new_conns_per_sec: u32,
    pub admin_mfa_required: bool,
    pub jwt_secret: Option<String>,
    /// Postgres untuk akun pemain. Kosong = akun disimpan di memori (hanya dev).
    pub database_url: Option<String>,
    /// Wajib login sebelum main (default true; test boleh mematikan).
    pub auth_required: bool,
    /// Paksa cookie `Secure` (otomatis juga kalau proxy tepercaya bilang HTTPS).
    pub cookie_secure: bool,
}

impl ServerConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let app_env = match get("APP_ENV").as_deref() {
            None | Some("dev") => AppEnv::Dev,
            Some("prod") => AppEnv::Prod,
            Some(other) => bail!("APP_ENV tidak dikenal: {other} (pakai dev atau prod)"),
        };
        // Hosting seperti Render memberi port lewat PORT dan butuh bind ke semua interface.
        let bind_addr = match (get("BIND_ADDR"), get("PORT")) {
            (Some(b), _) => b,
            (None, Some(port)) => format!("0.0.0.0:{port}"),
            (None, None) => "127.0.0.1:8765".into(),
        }
        .parse()
        .context("BIND_ADDR/PORT tidak valid")?;
        let client_dir = PathBuf::from(get("CLIENT_DIR").unwrap_or_else(|| "..".into()));
        let max_conns_per_ip = match get("MAX_CONNS_PER_IP") {
            Some(v) => v.parse().context("MAX_CONNS_PER_IP harus angka")?,
            None => 3,
        };
        Ok(Self {
            app_env,
            bind_addr,
            client_dir,
            max_conns_per_ip,
            trusted_proxy: match get("TRUSTED_PROXY").as_deref() {
                None | Some("") => TrustedProxy::None,
                Some("any") => TrustedProxy::Any,
                Some(v) => TrustedProxy::Ip(
                    v.parse()
                        .context("TRUSTED_PROXY harus alamat IP atau \"any\"")?,
                ),
            },
            allowed_origins: get("ALLOWED_ORIGINS")
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            max_new_conns_per_sec: match get("MAX_NEW_CONNS_PER_SEC") {
                Some(v) => v.parse().context("MAX_NEW_CONNS_PER_SEC harus angka")?,
                None => 30,
            },
            idle_timeout_s: match get("IDLE_TIMEOUT_S") {
                Some(v) => v.parse().context("IDLE_TIMEOUT_S harus angka")?,
                None => 30,
            },
            admin_mfa_required: get("ADMIN_MFA_REQUIRED").as_deref() == Some("true"),
            jwt_secret: get("JWT_SECRET"),
            database_url: get("DATABASE_URL").filter(|v| !v.is_empty()),
            auth_required: get("AUTH_REQUIRED").as_deref() != Some("false"),
            cookie_secure: get("COOKIE_SECURE").as_deref() == Some("true"),
        })
    }

    /// Di prod, server menolak start sampai syarat keamanan admin terpenuhi.
    pub fn check_prod(&self) -> anyhow::Result<()> {
        if self.app_env != AppEnv::Prod {
            return Ok(());
        }
        ensure!(
            ADMIN_MFA_IMPLEMENTED,
            "PROD wajib auth tambahan untuk admin, tapi MFA belum dibuat"
        );
        ensure!(
            self.admin_mfa_required,
            "PROD wajib ADMIN_MFA_REQUIRED=true"
        );
        let secret_len = self.jwt_secret.as_deref().map_or(0, str::len);
        ensure!(
            secret_len >= 32,
            "PROD wajib JWT_SECRET minimal 32 karakter"
        );
        Ok(())
    }
}

/// Nilai gameplay yang nanti bisa di-tuning dari admin.
#[derive(Debug, Clone, PartialEq)]
pub struct GameConfig {
    pub move_speed: f32,
    pub max_hp: u16,
    pub respawn_delay_s: f32,
    pub spear_damage: u16,
    pub attack_cooldown_ms: u32,
    pub spear_speed: f32,
    pub spear_lifetime_s: f32,
    pub spear_hitbox_radius: f32,
    /// Panjang sisi map (persegi). Maks 3000 karena posisi dikirim sebagai i16 × 10.
    pub map_size: f32,
    pub tick_rate: u8,
    /// Batas total pemain di seluruh server (semua room).
    pub max_players: u8,
    /// Pemain per room. Room otomatis mulai saat penuh.
    pub room_size: u8,
    /// Ruang tunggu mulai otomatis setelah hitung mundur ini (detik).
    pub lobby_countdown_s: f32,
    /// Tambahan waktu sekali tekan "tambah waktu".
    pub lobby_extend_s: f32,
    /// Berapa kali tiap pemain boleh menambah waktu.
    pub lobby_extend_max: u8,
    /// Sisa hitung mundur tidak boleh melebihi ini (cegah room sengaja digantung).
    pub lobby_countdown_max_s: f32,
    /// Tombak bisa melukai pemain lain. Mati dulu: mode sekarang co-op (PvE), PvP menyusul.
    pub pvp_enabled: bool,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            move_speed: 6.0,
            max_hp: 100,
            respawn_delay_s: 3.0,
            spear_damage: 25,
            attack_cooldown_ms: 600,
            spear_speed: 30.0,
            spear_lifetime_s: 1.5,
            spear_hitbox_radius: 0.4,
            map_size: 200.0,
            tick_rate: 20,
            max_players: 50,
            room_size: 4,
            lobby_countdown_s: 30.0,
            lobby_extend_s: 15.0,
            lobby_extend_max: 2,
            lobby_countdown_max_s: 120.0,
            pvp_enabled: false,
        }
    }
}

impl GameConfig {
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        let mut check = |name: &str, ok: bool, range: &str| {
            if !ok {
                errs.push(format!("{name} harus di rentang {range}"));
            }
        };
        check(
            "move_speed",
            (1.0..=20.0).contains(&self.move_speed),
            "1–20",
        );
        check("max_hp", (1..=1000).contains(&self.max_hp), "1–1000");
        check(
            "respawn_delay_s",
            (0.0..=30.0).contains(&self.respawn_delay_s),
            "0–30",
        );
        check(
            "spear_damage",
            (1..=500).contains(&self.spear_damage),
            "1–500",
        );
        check(
            "attack_cooldown_ms",
            (50..=5000).contains(&self.attack_cooldown_ms),
            "50–5000",
        );
        check(
            "spear_speed",
            (1.0..=100.0).contains(&self.spear_speed),
            "1–100",
        );
        check(
            "spear_lifetime_s",
            (0.5..=10.0).contains(&self.spear_lifetime_s),
            "0.5–10",
        );
        check(
            "spear_hitbox_radius",
            (0.1..=3.0).contains(&self.spear_hitbox_radius),
            "0.1–3",
        );
        check(
            "map_size",
            (20.0..=3000.0).contains(&self.map_size),
            "20–3000",
        );
        check("tick_rate", (10..=60).contains(&self.tick_rate), "10–60");
        check(
            "max_players",
            (2..=100).contains(&self.max_players),
            "2–100",
        );
        check(
            "room_size",
            (1..=50).contains(&self.room_size) && self.room_size <= self.max_players,
            "1–50 dan ≤ max_players",
        );
        check(
            "lobby_countdown_s",
            (5.0..=300.0).contains(&self.lobby_countdown_s),
            "5–300",
        );
        check(
            "lobby_extend_s",
            (1.0..=120.0).contains(&self.lobby_extend_s),
            "1–120",
        );
        check("lobby_extend_max", self.lobby_extend_max <= 10, "0–10");
        check(
            "lobby_countdown_max_s",
            (self.lobby_countdown_s..=600.0).contains(&self.lobby_countdown_max_s),
            "lobby_countdown_s–600",
        );
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn defaults_are_dev_on_localhost() {
        let c = ServerConfig::from_lookup(lookup(&[])).unwrap();
        assert_eq!(c.app_env, AppEnv::Dev);
        assert_eq!(c.bind_addr.to_string(), "127.0.0.1:8765");
        assert_eq!(c.max_conns_per_ip, 3);
        assert!(c.check_prod().is_ok());
    }

    #[test]
    fn hosting_port_and_proxy_settings() {
        let c = ServerConfig::from_lookup(lookup(&[("PORT", "10000"), ("TRUSTED_PROXY", "any")]))
            .unwrap();
        assert_eq!(c.bind_addr.to_string(), "0.0.0.0:10000");
        assert_eq!(c.trusted_proxy, TrustedProxy::Any);
        let c = ServerConfig::from_lookup(lookup(&[
            ("PORT", "10000"),
            ("BIND_ADDR", "127.0.0.1:9000"),
            ("TRUSTED_PROXY", "127.0.0.1"),
        ]))
        .unwrap();
        assert_eq!(
            c.bind_addr.to_string(),
            "127.0.0.1:9000",
            "BIND_ADDR menang"
        );
        assert_eq!(
            c.trusted_proxy,
            TrustedProxy::Ip("127.0.0.1".parse().unwrap())
        );
        assert!(ServerConfig::from_lookup(lookup(&[("TRUSTED_PROXY", "x")])).is_err());
    }

    #[test]
    fn unknown_app_env_is_rejected() {
        assert!(ServerConfig::from_lookup(lookup(&[("APP_ENV", "staging")])).is_err());
    }

    #[test]
    fn prod_refuses_to_start_without_admin_mfa() {
        let c = ServerConfig::from_lookup(lookup(&[
            ("APP_ENV", "prod"),
            ("ADMIN_MFA_REQUIRED", "true"),
            ("JWT_SECRET", "0123456789abcdef0123456789abcdef"),
        ]))
        .unwrap();
        let err = c.check_prod().unwrap_err().to_string();
        assert!(err.contains("MFA"), "{err}");
    }

    #[test]
    fn default_game_config_is_valid() {
        assert!(GameConfig::default().validate().is_ok());
    }

    #[test]
    fn out_of_range_game_config_lists_every_error() {
        let cfg = GameConfig {
            spear_damage: 0,
            map_size: 5000.0,
            ..GameConfig::default()
        };
        let errs = cfg.validate().unwrap_err();
        assert_eq!(errs.len(), 2);
        assert!(errs[0].starts_with("spear_damage"));
        assert!(errs[1].starts_with("map_size"));
    }
}
