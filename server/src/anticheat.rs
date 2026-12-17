//! Deteksi client yang diutak-atik: server mencatat input yang tidak mungkin dikirim client asli.
//!
//! Server sudah authoritative (damage, cooldown, kecepatan dihitung di server), jadi modifikasi
//! client tidak memberi keuntungan. Yang bisa dideteksi hanya jejaknya: nilai input di luar
//! batas, bit tombol tak dikenal, kiriman terlalu sering, nomor urut lompat, pesan rusak.
//! Tidak ada ban otomatis — admin melihat skor & riwayat lalu memutuskan sendiri.
//!
//! Batas di sini dicocokkan dengan client asli (`netTick` di rakayeet.html):
//! input dikirim ≤ 20×/detik (maks 1 per frame), `mx`/`mz` = round(v×127) dibatasi ±127
//! dengan panjang vektor ≤ 1, `held` 0/1, `presses` hanya bit 1/2/4, `seq` naik 1 (65535 → 1).

use std::time::{Duration, Instant};

use sqlx::PgPool;
use tokio::sync::mpsc;

/// Hasil hitungan per koneksi dikirim ke database paling sering sekali per menit.
pub const FLUSH_EVERY: Duration = Duration::from_secs(60);
/// Kapasitas & isi ulang token bucket (pesan). Client asli ≤ 20/detik; kapasitas besar supaya
/// kiriman yang menumpuk setelah sinyal macet (TCP) tidak ikut ditandai.
const RATE_CAP: f32 = 200.0;
const RATE_REFILL: f32 = 25.0;
/// Panjang vektor gerak maksimal (client asli ≤ ~1,006 karena pembulatan).
const MAX_INPUT_LEN: f32 = 1.03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    InputRange,
    BadBits,
    InputRate,
    Seq,
    Malformed,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::InputRange, Kind::BadBits, Kind::InputRate, Kind::Seq, Kind::Malformed];

    pub fn name(self) -> &'static str {
        match self {
            Kind::InputRange => "input_range",
            Kind::BadBits => "bad_bits",
            Kind::InputRate => "input_rate",
            Kind::Seq => "seq",
            Kind::Malformed => "malformed",
        }
    }

    fn idx(self) -> usize {
        self as usize
    }
}

/// Bobot skor per baris catatan (lihat [`SCORE_SQL`]); `seq` = 1 per 10 kejadian.
pub const SUSPECT_SCORE: i64 = 5;
/// Ekspresi SQL skor 24 jam terakhir untuk satu baris `cheat_flags` (alias `f`).
pub const SCORE_SQL: &str =
    "CASE f.kind WHEN 'seq' THEN f.count / 10 WHEN 'malformed' THEN 2 ELSE 3 END";

#[derive(Debug, Clone, PartialEq)]
pub struct Flag {
    pub user_id: i64,
    pub kind: Kind,
    pub count: u32,
    pub detail: String,
}

/// Pemantau satu koneksi. Murah: beberapa perbandingan per pesan, tanpa alokasi kecuali contoh pertama.
pub struct Monitor {
    last_seq: Option<u16>,
    tokens: f32,
    refill_at: Instant,
    counts: [u32; 5],
    detail: [String; 5],
    flushed_at: Instant,
}

impl Monitor {
    pub fn new(now: Instant) -> Self {
        Self {
            last_seq: None,
            tokens: RATE_CAP,
            refill_at: now,
            counts: [0; 5],
            detail: Default::default(),
            flushed_at: now,
        }
    }

    fn hit(&mut self, k: Kind, example: impl FnOnce() -> String) {
        let i = k.idx();
        if self.counts[i] == 0 {
            self.detail[i] = example();
        }
        self.counts[i] = self.counts[i].saturating_add(1);
    }

    /// Satu pesan kontrol (gerak + tombol).
    pub fn control(&mut self, now: Instant, seq: u16, mx: i8, mz: i8, held: u8, presses: u8) {
        // laju kiriman
        let dt = now.saturating_duration_since(self.refill_at).as_secs_f32();
        self.refill_at = now;
        self.tokens = (self.tokens + dt * RATE_REFILL).min(RATE_CAP);
        if self.tokens < 1.0 {
            self.hit(Kind::InputRate, || "kiriman input lebih cepat dari 25/detik".into());
        } else {
            self.tokens -= 1.0;
        }
        // nilai gerak
        let len = (mx as f32).hypot(mz as f32) / 127.0;
        if mx == i8::MIN || mz == i8::MIN || len > MAX_INPUT_LEN {
            self.hit(Kind::InputRange, || format!("mx={mx} mz={mz}"));
        }
        // bit tombol
        if held > 1 || presses & !0b111 != 0 {
            self.hit(Kind::BadBits, || format!("held={held} presses={presses:#04x}"));
        }
        // nomor urut: naik 1, 65535 → 1, tidak pernah 0; pesan pertama jadi patokan
        let bad_seq = match self.last_seq {
            _ if seq == 0 => true,
            Some(p) => seq != if p == u16::MAX { 1 } else { p + 1 },
            None => false,
        };
        if bad_seq {
            let prev = self.last_seq;
            self.hit(Kind::Seq, || format!("seq {} → {seq}", prev.map_or("-".into(), |p| p.to_string())));
        }
        self.last_seq = Some(seq);
    }

    /// Koneksi diputus karena lebih dari batas pesan per detik di `ws.rs`.
    pub fn flood(&mut self) {
        self.hit(Kind::InputRate, || "diputus: lebih dari 90 pesan/detik".into());
    }

    /// Pesan rusak / tipe tak dikenal (koneksi diputus sesudahnya).
    pub fn malformed(&mut self, detail: &str) {
        let d = detail.chars().take(80).collect::<String>();
        self.hit(Kind::Malformed, || d);
    }

    /// Ambil hitungan yang siap dicatat: tiap menit, atau semuanya kalau `force` (koneksi selesai).
    pub fn take(&mut self, now: Instant, force: bool) -> Vec<(Kind, u32, String)> {
        if !force && now.saturating_duration_since(self.flushed_at) < FLUSH_EVERY {
            return Vec::new();
        }
        self.flushed_at = now;
        let mut out = Vec::new();
        for k in Kind::ALL {
            let i = k.idx();
            if self.counts[i] > 0 {
                out.push((k, self.counts[i], std::mem::take(&mut self.detail[i])));
                self.counts[i] = 0;
            }
        }
        out
    }
}

/// Penulis catatan ke database. Antrean terbatas: kalau penuh, catatan dibuang
/// (game tidak pernah menunggu database).
pub fn spawn_writer(db: PgPool) -> mpsc::Sender<Flag> {
    let (tx, mut rx) = mpsc::channel::<Flag>(512);
    tokio::spawn(async move {
        while let Some(f) = rx.recv().await {
            let r = sqlx::query("INSERT INTO cheat_flags (user_id, kind, count, detail) VALUES ($1,$2,$3,$4)")
                .bind(f.user_id)
                .bind(f.kind.name())
                .bind(f.count.min(i32::MAX as u32) as i32)
                .bind(&f.detail)
                .execute(&db)
                .await;
            match r {
                Ok(_) => tracing::warn!(user = f.user_id, kind = f.kind.name(), count = f.count, detail = %f.detail, "input mencurigakan"),
                Err(e) => tracing::warn!(error = %e, "gagal menyimpan catatan anti-cheat"),
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kuantisasi client asli: `Math.max(-127, Math.min(127, Math.round(v*127)))`.
    fn q(v: f32) -> i8 {
        (v * 127.0).round().clamp(-127.0, 127.0) as i8
    }

    fn all(m: &mut Monitor, now: Instant) -> Vec<(Kind, u32, String)> {
        m.take(now, true)
    }

    #[test]
    fn genuine_client_session_raises_nothing() {
        let t0 = Instant::now();
        let mut m = Monitor::new(t0);
        let mut seq: u16 = 65000; // patokan di tengah, supaya putaran 65535 → 1 ikut teruji
        let mut t = t0;
        let send = |m: &mut Monitor, t: Instant, seq: &mut u16, mx: f32, mz: f32, held: u8, p: u8| {
            *seq = if *seq == u16::MAX { 1 } else { *seq + 1 };
            m.control(t, *seq, q(mx), q(mz), held, p);
        };
        let d = std::f32::consts::FRAC_1_SQRT_2;
        // 60 detik main normal 20/detik: jalan diagonal, serang ditahan, dash, jurus, berhenti
        for i in 0..1200u32 {
            t += Duration::from_millis(50);
            let (mx, mz) = match i % 4 {
                0 => (d, d),
                1 => (-d, d),
                2 => (1.0, 0.0),
                _ => (0.0, 0.0),
            };
            let presses = match i % 37 {
                0 => 1,
                5 => 4,
                9 => 2,
                13 => 1 | 4,
                _ => 0,
            };
            send(&mut m, t, &mut seq, mx, mz, (i % 3 == 0) as u8, presses);
        }
        // joystick HP penuh ke sudut (dinormalisasi client) & tab di latar belakang lalu kembali
        send(&mut m, t, &mut seq, 0.6, 0.8, 0, 0);
        t += Duration::from_secs(20);
        send(&mut m, t, &mut seq, 0.0, -1.0, 0, 0);
        // sinyal macet 3 detik lalu 60 pesan tiba bersamaan (TCP)
        t += Duration::from_secs(3);
        for _ in 0..60 {
            send(&mut m, t, &mut seq, 0.0, 1.0, 1, 0);
        }
        assert!(seq < 2000, "putaran nomor urut ikut teruji");
        assert_eq!(all(&mut m, t), vec![], "client asli tidak boleh ditandai");
    }

    #[test]
    fn tampered_inputs_are_flagged() {
        let t0 = Instant::now();
        let mut m = Monitor::new(t0);
        m.control(t0, 10, 127, 127, 0, 0); // panjang 1,41 → speed hack
        m.control(t0, 11, i8::MIN, 0, 0, 0);
        m.control(t0, 12, 0, 0, 2, 0);
        m.control(t0, 13, 0, 0, 0, 0x08);
        m.control(t0, 20, 0, 0, 0, 0); // lompat
        m.control(t0, 0, 0, 0, 0, 0); // 0 tidak pernah dipakai client
        m.malformed("tipe 0x55");
        let got = all(&mut m, t0);
        let count = |k: Kind| got.iter().find(|x| x.0 == k).map_or(0, |x| x.1);
        assert_eq!(count(Kind::InputRange), 2);
        assert_eq!(count(Kind::BadBits), 2);
        assert_eq!(count(Kind::Seq), 2);
        assert_eq!(count(Kind::Malformed), 1);
        assert_eq!(count(Kind::InputRate), 0);
        assert!(got.iter().any(|x| x.0 == Kind::InputRange && x.2 == "mx=127 mz=127"), "contoh pertama disimpan");
    }

    #[test]
    fn flooding_is_flagged_but_flush_waits_a_minute() {
        let t0 = Instant::now();
        let mut m = Monitor::new(t0);
        for s in 1..=400u16 {
            m.control(t0, s, 0, 0, 0, 0); // 400 pesan dalam sekejap
        }
        assert!(m.take(t0 + Duration::from_secs(5), false).is_empty(), "belum semenit");
        let got = m.take(t0 + FLUSH_EVERY, false);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].0, got[0].1), (Kind::InputRate, 200));
        assert!(m.take(t0 + FLUSH_EVERY * 2, false).is_empty(), "hitungan direset setelah dicatat");
    }
}
