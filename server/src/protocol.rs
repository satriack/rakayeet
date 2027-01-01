//! Protokol binary antara browser dan server.
//!
//! Byte pertama = tipe pesan. Semua angka big-endian (default `DataView`).
//! Posisi: i16 = meter × 10. Sudut: u16 = radian / 2π × 65536.

use std::f32::consts::TAU;

use bytes::{BufMut, Bytes, BytesMut};

use crate::config::GameConfig;

pub const MAX_NAME_BYTES: usize = 48;

/// Client → server.
pub mod c2s {
    /// `[0x01, len u8, name utf8, (opsional) token u64, map_hash u32]` — wajib jadi pesan pertama.
    /// `token` dari WELCOME sebelumnya (0 = baru) untuk kembali ke karakter yang sama;
    /// `map_hash` untuk memastikan map browser sama dengan server.
    pub const JOIN: u8 = 0x01;
    /// `[0x02, dx i8, dy i8, angle u16]` — arah gerak (-127..127) dan arah hadap.
    pub const INPUT: u8 = 0x02;
    /// `[0x03, angle u16]` — lempar tombak.
    pub const THROW: u8 = 0x03;
    /// `[0x04]` — host memulai room sebelum penuh.
    pub const START: u8 = 0x04;
    /// `[0x05, to u16]` — host menyerahkan host ke pemain lain di room.
    pub const TRANSFER_HOST: u8 = 0x05;
    /// `[0x07, seq u16, mx i8, mz i8, held u8, presses u8, (ax i8, az i8)]` — input co-op (±20×/detik).
    /// `ax,az` opsional: arah bidik client saat diam (0,0 = tidak ada).
    /// held bit0 = tombol serang ditahan; presses bit0 serang, bit1 jurus, bit2 dash, bit3 pasang/luncurkan Nuke Launcher.
    pub const CONTROL: u8 = 0x07;
    /// `[0x08, weapon u8, tier u8]` — ganti senjata (0 tombak, 1 pedang, 2 gada, 3 kapak,
    /// 4 panah, 5 gatling; tingkat 0–5) — hanya berlaku tanpa database.
    /// `[0x08, item u32]` — pakai senjata dari tas (id barang).
    pub const WEAPON: u8 = 0x08;
    /// `[0x09]` — tambah waktu tunggu ruang tunggu (dibatasi per pemain).
    pub const EXTEND: u8 = 0x09;
}

/// Server → client.
pub mod s2c {
    pub const WELCOME: u8 = 0x81;
    pub const SNAPSHOT: u8 = 0x82;
    pub const SPEAR: u8 = 0x83;
    pub const HIT: u8 = 0x84;
    pub const DEATH: u8 = 0x85;
    pub const LEAVE: u8 = 0x86;
    pub const PLAYER_INFO: u8 = 0x87;
    pub const LOBBY: u8 = 0x88;
    pub const GAME_START: u8 = 0x89;
    pub const WORLD: u8 = 0x8A;
    pub const BOX_OPEN: u8 = 0x8B;
    pub const EVENT: u8 = 0x8C;
    pub const MINIMAP: u8 = 0x8D;
    pub const DROP: u8 = 0x8E;
    pub const ERROR: u8 = 0x8F;
    pub const COIN: u8 = 0x90;
    /// `[0x91, n u8, (x i16, z i16, terbuka u8)×n]` — posisi kotak ronde ini.
    pub const BOXES: u8 = 0x91;
    /// `[0x92, hero u16, n u8, (enemy u16, damage u16, kill u8)×n]` — damage final pemain ini di langkah ini.
    pub const DAMAGE: u8 = 0x92;
}

/// Kode di pesan ERROR.
pub mod err {
    pub const SERVER_FULL: u8 = 1;
    pub const BAD_MESSAGE: u8 = 2;
    pub const JOIN_TIMEOUT: u8 = 3;
    /// Map browser berbeda dengan server (versi game lama): refresh halaman.
    pub const MAP_MISMATCH: u8 = 4;
    /// Akun diblokir admin.
    pub const BANNED: u8 = 5;
    /// Belum login (atau sesi kedaluwarsa).
    pub const UNAUTHORIZED: u8 = 6;
    /// Map yang dipilih belum terbuka untuk akun ini / belum tersedia.
    pub const STAGE_LOCKED: u8 = 7;
    /// Kode room tidak ada / sudah bubar.
    pub const ROOM_NOT_FOUND: u8 = 8;
    /// Room dengan kode itu sudah mulai.
    pub const ROOM_STARTED: u8 = 9;
    /// Room dengan kode itu penuh.
    pub const ROOM_FULL: u8 = 10;
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientMsg {
    Join {
        name: String,
        token: u64,
        map_hash: Option<u32>,
        /// Map (stage) pilihan pemain; 0 = Taman.
        stage: u8,
        /// Kode room dari teman (5 huruf); None = room terbuka mana saja.
        code: Option<String>,
    },
    Input {
        dx: i8,
        dy: i8,
        angle: f32,
    },
    Throw {
        angle: f32,
    },
    Start,
    Extend,
    TransferHost {
        to: u16,
    },
    Control {
        seq: u16,
        mx: i8,
        mz: i8,
        held: u8,
        presses: u8,
        /// Arah bidik client (sesuai posisi musuh yang tampil di layarnya); `None` = server membidik sendiri.
        aim: Option<(i8, i8)>,
    },
    Weapon {
        weapon: u8,
        tier: u8,
    },
    WeaponItem {
        item: u32,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Empty,
    UnknownType(u8),
    BadLength,
    BadUtf8,
}

pub fn decode_client(buf: &[u8]) -> Result<ClientMsg, DecodeError> {
    let (&kind, rest) = buf.split_first().ok_or(DecodeError::Empty)?;
    match kind {
        c2s::JOIN => {
            let (&len, body) = rest.split_first().ok_or(DecodeError::BadLength)?;
            let len = len as usize;
            if len > MAX_NAME_BYTES || body.len() < len {
                return Err(DecodeError::BadLength);
            }
            let (name, extra) = body.split_at(len);
            let name = std::str::from_utf8(name).map_err(|_| DecodeError::BadUtf8)?;
            let (token, map_hash, stage, code) = match extra.len() {
                0 => (0, None, 0, None),
                12 | 13 | 18 => (
                    u64::from_be_bytes(extra[..8].try_into().expect("8 byte")),
                    Some(u32::from_be_bytes(extra[8..12].try_into().expect("4 byte"))),
                    extra.get(12).copied().unwrap_or(0),
                    match extra.get(13..18) {
                        Some(c) if c.iter().all(|b| b.is_ascii_alphanumeric()) => Some(String::from_utf8_lossy(c).to_ascii_uppercase()),
                        Some(_) => return Err(DecodeError::BadUtf8),
                        None => None,
                    },
                ),
                _ => return Err(DecodeError::BadLength),
            };
            Ok(ClientMsg::Join {
                name: name.to_owned(),
                token,
                map_hash,
                stage,
                code,
            })
        }
        c2s::INPUT => {
            let [dx, dy, a0, a1] = rest else {
                return Err(DecodeError::BadLength);
            };
            Ok(ClientMsg::Input {
                dx: *dx as i8,
                dy: *dy as i8,
                angle: angle_from_u16(u16::from_be_bytes([*a0, *a1])),
            })
        }
        c2s::THROW => {
            let [a0, a1] = rest else {
                return Err(DecodeError::BadLength);
            };
            Ok(ClientMsg::Throw {
                angle: angle_from_u16(u16::from_be_bytes([*a0, *a1])),
            })
        }
        c2s::START if rest.is_empty() => Ok(ClientMsg::Start),
        c2s::START => Err(DecodeError::BadLength),
        c2s::EXTEND if rest.is_empty() => Ok(ClientMsg::Extend),
        c2s::EXTEND => Err(DecodeError::BadLength),
        c2s::TRANSFER_HOST => {
            let [t0, t1] = rest else {
                return Err(DecodeError::BadLength);
            };
            Ok(ClientMsg::TransferHost {
                to: u16::from_be_bytes([*t0, *t1]),
            })
        }
        c2s::CONTROL => {
            let (base, aim) = match rest {
                [b @ .., ax, az] if rest.len() == 8 => (b, Some((*ax as i8, *az as i8)).filter(|a| *a != (0, 0))),
                b if b.len() == 6 => (b, None),
                _ => return Err(DecodeError::BadLength),
            };
            let [s0, s1, mx, mz, held, presses] = base else {
                return Err(DecodeError::BadLength);
            };
            Ok(ClientMsg::Control {
                seq: u16::from_be_bytes([*s0, *s1]),
                mx: *mx as i8,
                mz: *mz as i8,
                held: *held,
                presses: *presses,
                aim,
            })
        }
        c2s::WEAPON => {
            match rest {
                [weapon, tier] => Ok(ClientMsg::Weapon {
                    weapon: *weapon,
                    tier: *tier,
                }),
                [a, b, c, d] => Ok(ClientMsg::WeaponItem {
                    item: u32::from_be_bytes([*a, *b, *c, *d]),
                }),
                _ => Err(DecodeError::BadLength),
            }
        }
        other => Err(DecodeError::UnknownType(other)),
    }
}

pub fn angle_to_u16(rad: f32) -> u16 {
    let turn = rad.rem_euclid(TAU) / TAU;
    ((turn * 65536.0) as u32 & 0xFFFF) as u16
}

pub fn angle_from_u16(v: u16) -> f32 {
    v as f32 / 65536.0 * TAU
}

pub fn pos_to_i16(meters: f32) -> i16 {
    (meters * 10.0)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

// ---------- encoder server → client ----------

/// `[0x81, id u16, tick_rate u8, map_size f32, move_speed f32, attack_cooldown_ms u32,
///   spear_speed f32, spear_lifetime_s f32, max_hp u16, max_players u8]`
pub fn welcome(id: u16, cfg: &GameConfig) -> Bytes {
    let mut b = BytesMut::with_capacity(27);
    b.put_u8(s2c::WELCOME);
    b.put_u16(id);
    b.put_u8(cfg.tick_rate);
    b.put_f32(cfg.map_size);
    b.put_f32(cfg.move_speed);
    b.put_u32(cfg.attack_cooldown_ms);
    b.put_f32(cfg.spear_speed);
    b.put_f32(cfg.spear_lifetime_s);
    b.put_u16(cfg.max_hp);
    b.put_u8(cfg.max_players);
    b.freeze()
}

#[derive(Debug, Clone, Copy)]
pub struct PlayerSnap {
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub angle: f32,
    pub hp: u16,
    pub anim: u8,
}

pub const SNAPSHOT_ENTRY_BYTES: usize = 11;

/// `[0x82, tick u32, count u8, count × (id u16, x i16, y i16, angle u16, hp u16, anim u8)]`.
/// hp 0 = sedang mati/menunggu respawn. anim = kode animasi dari client (lihat README).
pub fn snapshot(tick: u32, players: &[PlayerSnap]) -> Bytes {
    debug_assert!(players.len() <= u8::MAX as usize);
    let mut b = BytesMut::with_capacity(6 + players.len() * SNAPSHOT_ENTRY_BYTES);
    b.put_u8(s2c::SNAPSHOT);
    b.put_u32(tick);
    b.put_u8(players.len() as u8);
    for p in players {
        b.put_u16(p.id);
        b.put_i16(pos_to_i16(p.x));
        b.put_i16(pos_to_i16(p.y));
        b.put_u16(angle_to_u16(p.angle));
        b.put_u16(p.hp);
        b.put_u8(p.anim);
    }
    b.freeze()
}

/// `[0x83, spear_id u16, owner u16, x i16, y i16, angle u16]` — dikirim sekali saat dilempar.
/// Client menghitung lintasannya sendiri dengan spear_speed dari WELCOME.
pub fn spear(spear_id: u16, owner: u16, x: f32, y: f32, angle: f32) -> Bytes {
    let mut b = BytesMut::with_capacity(11);
    b.put_u8(s2c::SPEAR);
    b.put_u16(spear_id);
    b.put_u16(owner);
    b.put_i16(pos_to_i16(x));
    b.put_i16(pos_to_i16(y));
    b.put_u16(angle_to_u16(angle));
    b.freeze()
}

/// `[0x84, spear_id u16, victim u16, hp_left u16]`
pub fn hit(spear_id: u16, victim: u16, hp_left: u16) -> Bytes {
    let mut b = BytesMut::with_capacity(7);
    b.put_u8(s2c::HIT);
    b.put_u16(spear_id);
    b.put_u16(victim);
    b.put_u16(hp_left);
    b.freeze()
}

/// `[0x85, victim u16, killer u16]`
pub fn death(victim: u16, killer: u16) -> Bytes {
    let mut b = BytesMut::with_capacity(5);
    b.put_u8(s2c::DEATH);
    b.put_u16(victim);
    b.put_u16(killer);
    b.freeze()
}

/// `[0x86, id u16]`
pub fn leave(id: u16) -> Bytes {
    let mut b = BytesMut::with_capacity(3);
    b.put_u8(s2c::LEAVE);
    b.put_u16(id);
    b.freeze()
}

/// `[0x87, id u16, len u8, name utf8]`
pub fn player_info(id: u16, name: &str) -> Bytes {
    let name = &name.as_bytes()[..name.len().min(MAX_NAME_BYTES)];
    let mut b = BytesMut::with_capacity(4 + name.len());
    b.put_u8(s2c::PLAYER_INFO);
    b.put_u16(id);
    b.put_u8(name.len() as u8);
    b.put_slice(name);
    b.freeze()
}

pub const ROOM_WAITING: u8 = 0;
pub const ROOM_PLAYING: u8 = 1;

/// `[0x88, room_id u16, state u8 (0 menunggu, 1 main), host u16, capacity u8, count u8,
///   count × id u16, countdown u16]` — id urut sesuai waktu masuk; countdown = sisa waktu
///   tunggu dalam desidetik (0,1 s) saat pesan dibuat.
/// Seperti [`lobby`] ditambah kode room (5 huruf ASCII) di akhir pesan.
pub fn lobby_with_code(code: &str, room_id: u16, state: u8, host: u16, capacity: u8, members: &[u16], countdown_s: f32) -> Bytes {
    let mut b = BytesMut::from(&lobby(room_id, state, host, capacity, members, countdown_s)[..]);
    b.extend_from_slice(code.as_bytes());
    b.freeze()
}

pub fn lobby(
    room_id: u16,
    state: u8,
    host: u16,
    capacity: u8,
    members: &[u16],
    countdown_s: f32,
) -> Bytes {
    let mut b = BytesMut::with_capacity(10 + members.len() * 2);
    b.put_u8(s2c::LOBBY);
    b.put_u16(room_id);
    b.put_u8(state);
    b.put_u16(host);
    b.put_u8(capacity);
    b.put_u8(members.len() as u8);
    for &id in members {
        b.put_u16(id);
    }
    b.put_u16((countdown_s.max(0.0) * 10.0).ceil().min(u16::MAX as f32) as u16);
    b.freeze()
}

pub fn encode_extend() -> Vec<u8> {
    vec![c2s::EXTEND]
}

/// `[0x89, room_id u16]` — room mulai main.
pub fn game_start(room_id: u16) -> Bytes {
    let mut b = BytesMut::with_capacity(3);
    b.put_u8(s2c::GAME_START);
    b.put_u16(room_id);
    b.freeze()
}

/// `[0x81, id u16, mode u8 = 1 (co-op), token u64]` — simpan token untuk kembali setelah refresh.
pub fn welcome_coop(id: u16, token: u64) -> Bytes {
    let mut b = BytesMut::with_capacity(12);
    b.put_u8(s2c::WELCOME);
    b.put_u16(id);
    b.put_u8(1);
    b.put_u64(token);
    b.freeze()
}

/// `[0x8B, box u8, result u8, opener u16]`
pub fn box_open(index: u8, result: u8, opener: u16) -> Bytes {
    let mut b = BytesMut::with_capacity(5);
    b.put_u8(s2c::BOX_OPEN);
    b.put_u8(index);
    b.put_u8(result);
    b.put_u16(opener);
    b.freeze()
}

/// `[0x8E, pemain u16, jenis u8 (0 senjata, 1 orb), sub u8, level u8, tas_penuh u8]`
pub fn drop_msg(hero: u16, kind: u8, sub: u8, lvl: u8, full: bool) -> Bytes {
    let mut b = BytesMut::with_capacity(7);
    b.put_u8(s2c::DROP);
    b.put_u16(hero);
    b.put_u8(kind);
    b.put_u8(sub);
    b.put_u8(lvl);
    b.put_u8(full as u8);
    b.freeze()
}

/// `[0x90, hero u16, coin ronde ini u32]` — dihitung server dari kill.
pub fn coin_msg(hero: u16, round: u32) -> Bytes {
    let mut b = BytesMut::with_capacity(7);
    b.put_u8(s2c::COIN);
    b.put_u16(hero);
    b.put_u32(round);
    b.freeze()
}

/// Damage final (sebelum dipotong sisa HP) yang dikeluarkan `hero` ke tiap musuh selama satu langkah,
/// dijumlahkan per musuh (8 peluru gatling = satu angka). Paling banyak 255 musuh per pesan.
pub fn damage_msg(hero: u16, hits: &[(u16, f32, bool)]) -> Bytes {
    let n = hits.len().min(255);
    let mut b = BytesMut::with_capacity(4 + n * 5);
    b.put_u8(s2c::DAMAGE);
    b.put_u16(hero);
    b.put_u8(n as u8);
    for &(id, d, kill) in &hits[..n] {
        b.put_u16(id);
        b.put_u16(d.max(0.0).min(65535.0) as u16);
        b.put_u8(kill as u8);
    }
    b.freeze()
}

/// `[0x8C, kind u8, arg u16]`
pub fn coop_event(kind: u8, arg: u16) -> Bytes {
    let mut b = BytesMut::with_capacity(4);
    b.put_u8(s2c::EVENT);
    b.put_u8(kind);
    b.put_u16(arg);
    b.freeze()
}

/// `[0x8F, code u8]`
pub fn error(code: u8) -> Bytes {
    Bytes::from(vec![s2c::ERROR, code])
}

// ---------- encoder client → server (dipakai test & sebagai referensi client JS) ----------

pub fn encode_join(name: &str) -> Vec<u8> {
    let name = &name.as_bytes()[..name.len().min(MAX_NAME_BYTES)];
    let mut v = vec![c2s::JOIN, name.len() as u8];
    v.extend_from_slice(name);
    v
}

pub fn encode_join_with(name: &str, token: u64, map_hash: u32) -> Vec<u8> {
    let mut v = encode_join(name);
    v.extend_from_slice(&token.to_be_bytes());
    v.extend_from_slice(&map_hash.to_be_bytes());
    v
}

pub fn encode_input(dx: i8, dy: i8, angle: f32) -> Vec<u8> {
    let a = angle_to_u16(angle).to_be_bytes();
    vec![c2s::INPUT, dx as u8, dy as u8, a[0], a[1]]
}

pub fn encode_start() -> Vec<u8> {
    vec![c2s::START]
}

pub fn encode_transfer_host(to: u16) -> Vec<u8> {
    let t = to.to_be_bytes();
    vec![c2s::TRANSFER_HOST, t[0], t[1]]
}

pub fn encode_control(seq: u16, mx: i8, mz: i8, held: u8, presses: u8) -> Vec<u8> {
    let q = seq.to_be_bytes();
    vec![c2s::CONTROL, q[0], q[1], mx as u8, mz as u8, held, presses]
}

pub fn encode_weapon(weapon: u8, tier: u8) -> Vec<u8> {
    vec![c2s::WEAPON, weapon, tier]
}

pub fn encode_throw(angle: f32) -> Vec<u8> {
    let a = angle_to_u16(angle).to_be_bytes();
    vec![c2s::THROW, a[0], a[1]]
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;

    use super::*;

    #[test]
    fn client_messages_round_trip() {
        assert_eq!(
            decode_client(&encode_join("Raka")).unwrap(),
            ClientMsg::Join {
                name: "Raka".into(),
                token: 0,
                map_hash: None,
                stage: 0,
                code: None
            }
        );
        assert_eq!(
            decode_client(&encode_join_with("Raka", 0xDEAD_BEEF_0123_4567, 77)).unwrap(),
            ClientMsg::Join {
                name: "Raka".into(),
                token: 0xDEAD_BEEF_0123_4567,
                map_hash: Some(77),
                stage: 0,
                code: None
            }
        );
        let mut with_stage = encode_join_with("Raka", 1, 77);
        with_stage.push(1);
        assert!(matches!(decode_client(&with_stage).unwrap(), ClientMsg::Join { stage: 1, .. }));
        with_stage.extend_from_slice(b"ab3kq");
        assert!(matches!(decode_client(&with_stage).unwrap(), ClientMsg::Join { stage: 1, code: Some(c), .. } if c == "AB3KQ"));
        let mut bad = encode_join("Raka");
        bad.push(1);
        assert_eq!(decode_client(&bad), Err(DecodeError::BadLength));
        match decode_client(&encode_input(-127, 64, PI)).unwrap() {
            ClientMsg::Input { dx, dy, angle } => {
                assert_eq!((dx, dy), (-127, 64));
                assert!((angle - PI).abs() < 1e-3);
            }
            other => panic!("{other:?}"),
        }
        match decode_client(&encode_throw(PI / 2.0)).unwrap() {
            ClientMsg::Throw { angle } => assert!((angle - PI / 2.0).abs() < 1e-3),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn lobby_messages_round_trip() {
        assert_eq!(decode_client(&encode_start()).unwrap(), ClientMsg::Start);
        assert_eq!(
            decode_client(&encode_transfer_host(513)).unwrap(),
            ClientMsg::TransferHost { to: 513 }
        );
        assert_eq!(decode_client(&[c2s::START, 0]), Err(DecodeError::BadLength));
        assert_eq!(
            decode_client(&[c2s::TRANSFER_HOST, 1]),
            Err(DecodeError::BadLength)
        );
    }

    #[test]
    fn weapon_item_decodes_u32() {
        assert_eq!(decode_client(&[c2s::WEAPON, 0, 0, 1, 2]).unwrap(), ClientMsg::WeaponItem { item: 258 });
        assert!(decode_client(&[c2s::WEAPON, 0, 1, 2]).is_err());
    }

    #[test]
    fn control_and_weapon_round_trip() {
        assert_eq!(
            decode_client(&encode_control(300, -127, 64, 1, 5)).unwrap(),
            ClientMsg::Control {
                seq: 300,
                mx: -127,
                mz: 64,
                held: 1,
                presses: 5,
                aim: None
            }
        );
        let mut b = encode_control(1, 0, 0, 1, 0);
        b.extend([90u8, (-40i8) as u8]);
        assert!(matches!(decode_client(&b), Ok(ClientMsg::Control { aim: Some((90, -40)), .. })));
        b.truncate(7);
        b.extend([0, 0]);
        assert!(matches!(decode_client(&b), Ok(ClientMsg::Control { aim: None, .. })));
        b.push(0);
        assert!(decode_client(&b).is_err());
        assert_eq!(
            decode_client(&encode_weapon(4, 5)).unwrap(),
            ClientMsg::Weapon { weapon: 4, tier: 5 }
        );
        assert_eq!(
            decode_client(&[c2s::CONTROL, 0, 0]),
            Err(DecodeError::BadLength)
        );
    }

    #[test]
    fn lobby_layout() {
        let l = lobby(7, ROOM_WAITING, 2, 4, &[2, 5], 29.95);
        assert_eq!(
            &l[..],
            &[s2c::LOBBY, 0, 7, 0, 0, 2, 4, 2, 0, 2, 0, 5, 1, 44]
        );
        assert_eq!(decode_client(&encode_extend()).unwrap(), ClientMsg::Extend);
    }

    #[test]
    fn malformed_messages_are_rejected() {
        assert_eq!(decode_client(&[]), Err(DecodeError::Empty));
        assert_eq!(decode_client(&[0x7F]), Err(DecodeError::UnknownType(0x7F)));
        assert_eq!(
            decode_client(&[c2s::INPUT, 1, 2]),
            Err(DecodeError::BadLength)
        );
        assert_eq!(
            decode_client(&[c2s::THROW, 1, 2, 3]),
            Err(DecodeError::BadLength)
        );
        assert_eq!(
            decode_client(&[c2s::JOIN, 5, b'a']),
            Err(DecodeError::BadLength)
        );
        assert_eq!(
            decode_client(&[c2s::JOIN, 2, 0xFF, 0xFE]),
            Err(DecodeError::BadUtf8)
        );
        let mut long = vec![c2s::JOIN, 49];
        long.extend(std::iter::repeat_n(b'a', 49));
        assert_eq!(decode_client(&long), Err(DecodeError::BadLength));
    }

    #[test]
    fn angles_wrap_into_one_turn() {
        assert_eq!(angle_to_u16(0.0), 0);
        assert_eq!(angle_to_u16(TAU), 0);
        assert_eq!(angle_to_u16(-PI / 2.0), angle_to_u16(1.5 * PI));
        assert_eq!(angle_to_u16(PI), 32768);
    }

    #[test]
    fn positions_are_tenths_of_a_meter_and_saturate() {
        assert_eq!(pos_to_i16(12.34), 123);
        assert_eq!(pos_to_i16(-1.0), -10);
        assert_eq!(pos_to_i16(1e9), i16::MAX);
    }

    #[test]
    fn snapshot_layout() {
        let s = snapshot(
            7,
            &[PlayerSnap {
                id: 3,
                x: 1.5,
                y: 2.0,
                angle: PI,
                hp: 80,
                anim: 5,
            }],
        );
        assert_eq!(s.len(), 6 + SNAPSHOT_ENTRY_BYTES);
        assert_eq!(s[0], s2c::SNAPSHOT);
        assert_eq!(&s[1..5], &7u32.to_be_bytes());
        assert_eq!(s[5], 1);
        assert_eq!(&s[6..8], &3u16.to_be_bytes());
        assert_eq!(&s[8..10], &15i16.to_be_bytes());
        assert_eq!(&s[10..12], &20i16.to_be_bytes());
        assert_eq!(&s[12..14], &32768u16.to_be_bytes());
        assert_eq!(&s[14..16], &80u16.to_be_bytes());
        assert_eq!(s[16], 5);
    }

    #[test]
    fn welcome_layout() {
        let w = welcome(9, &GameConfig::default());
        assert_eq!(w.len(), 27);
        assert_eq!(w[0], s2c::WELCOME);
        assert_eq!(&w[1..3], &9u16.to_be_bytes());
        assert_eq!(w[3], 20);
    }
}
