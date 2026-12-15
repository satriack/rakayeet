//! TOTP (RFC 6238) untuk login admin: kode 6 digit, langkah 30 detik, HMAC-SHA1
//! (cocok dengan Google Authenticator, Authy, 1Password, dll.).

use hmac::{Hmac, Mac};
use rand::RngCore;
use sha1::Sha1;

const STEP: u64 = 30;
const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let v = B32.iter().position(|&x| x as char == c.to_ascii_uppercase())? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

/// Rahasia baru 160 bit (base32).
pub fn new_secret() -> String {
    let mut b = [0u8; 20];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base32_encode(&b)
}

pub fn code_at(secret: &[u8], step: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("hmac menerima panjang apa pun");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let o = (h[19] & 0xf) as usize;
    let bin = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]);
    bin % 1_000_000
}

pub fn now_step() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / STEP)
        .unwrap_or(0)
}

/// Cek kode (toleransi ±1 langkah untuk jam yang sedikit beda). Mengembalikan langkah yang
/// cocok; langkah ≤ `last_step` ditolak supaya kode yang sama tidak bisa dipakai ulang.
pub fn verify(secret_b32: &str, code: &str, now: u64, last_step: u64) -> Option<u64> {
    let code = code.trim().replace(' ', "");
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let want: u32 = code.parse().ok()?;
    let secret = base32_decode(secret_b32)?;
    [now.saturating_sub(1), now, now + 1]
        .into_iter()
        .find(|&s| s > last_step && code_at(&secret, s) == want)
}

/// URI untuk aplikasi authenticator (juga isi QR).
pub fn otpauth_uri(issuer: &str, account: &str, secret_b32: &str) -> String {
    format!("otpauth://totp/{issuer}:{account}?secret={secret_b32}&issuer={issuer}&algorithm=SHA1&digits=6&period=30")
}

pub fn qr_svg(data: &str) -> String {
    qrcode::QrCode::new(data.as_bytes())
        .map(|c| {
            c.render::<qrcode::render::svg::Color>()
                .min_dimensions(200, 200)
                .quiet_zone(true)
                .build()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vector() {
        // RFC 6238 lampiran B (SHA1, rahasia "12345678901234567890"), T=59 → 94287082 → 6 digit 287082.
        assert_eq!(code_at(b"12345678901234567890", 59 / 30), 287082);
        assert_eq!(code_at(b"12345678901234567890", 1111111109 / 30), 81804);
    }

    #[test]
    fn base32_roundtrip() {
        assert_eq!(base32_encode(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let s = new_secret();
        assert_eq!(s.len(), 32);
        assert_eq!(base32_encode(&base32_decode(&s).unwrap()), s);
    }

    #[test]
    fn verify_window_and_replay() {
        let s = base32_encode(b"12345678901234567890");
        let raw = b"12345678901234567890";
        let now = 1000;
        let c = format!("{:06}", code_at(raw, now - 1));
        assert_eq!(verify(&s, &c, now, 0), Some(now - 1));
        assert_eq!(verify(&s, &c, now, now - 1), None, "tidak bisa dipakai ulang");
        let old = format!("{:06}", code_at(raw, now - 3));
        assert_eq!(verify(&s, &old, now, 0), None, "terlalu lama");
        assert_eq!(verify(&s, "12a456", now, 0), None);
    }
}
