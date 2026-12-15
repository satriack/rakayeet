# Rakayeet — Arsitektur Multiplayer

Status: langkah 1 selesai (`server/`: WebSocket, game loop, protokol binary). Langkah 2 dst. belum. Diputuskan 11 Des 2026.

Rakayeet adalah game aksi 2.5D bergaya musou di browser (HTML/JS + Three.js). Dokumen ini menjelaskan rencana membuatnya multiplayer: **±50 pemain dalam satu map**.

## Ringkasan keputusan

| Area | Keputusan |
|---|---|
| Backend | Rust (`tokio` + `axum`) |
| Koneksi realtime | WebSocket (`wss://`) |
| Format pesan realtime | Binary custom (`DataView` di browser); MessagePack untuk pesan yang jarang |
| Model server | Authoritative: client hanya mengirim input, server menghitung gerak, tabrakan, dan damage |
| Tick rate | 20 Hz (bisa di-tuning dari admin) |
| Database | PostgreSQL (`sqlx`) sejak awal |
| Pemain | Guest: buka halaman lalu langsung main, tanpa login |
| Admin | Login username + password (argon2). **Prod wajib auth tambahan** |
| Tuning gameplay | Config di DB (JSONB, berversi), hot reload tanpa restart |
| Reverse proxy | Caddy (HTTPS otomatis, menyajikan file game) |
| Hosting awal | 1 VPS 1 vCPU / 1 GB, lokasi Jakarta/Singapura |

## Diagram

```
Browser pemain ──WSS──┐
                      ▼
Browser admin ─HTTPS─▶ Caddy (TLS + static files) ──▶ Rust server
                                                       ├─ /ws        game loop 20 Hz
                                                       ├─ /api/...   leaderboard, info server
                                                       └─ /admin/... tuning, pemain online (role admin)
                                                              │
                                                              ▼
                                                         PostgreSQL
```

## Struktur folder

```
rakayeet/
├─ rakayeet.html        client game (root URL "/" diarahkan ke file ini)
├─ model.js, cube-guy.glb, *.mp3, au_*.png
├─ admin.html           panel admin (belum dibuat)
├─ ARCHITECTURE.md
└─ server/              Rust (belum dibuat)
   ├─ Cargo.toml
   ├─ migrations/       SQL migrasi sqlx
   └─ src/
      ├─ main.rs        boot, cek mode prod, routing
      ├─ config.rs      env + GameConfig + validasi
      ├─ game/          state map, game loop, tabrakan, protokol binary
      ├─ ws.rs          koneksi pemain
      ├─ admin/         auth admin, API tuning
      └─ db.rs
```

## Game server

- Setiap koneksi WebSocket punya task sendiri. Input dikirim lewat `tokio::sync::mpsc` ke **satu task game loop** yang memegang seluruh state map. Karena hanya satu task yang memegang state, tidak perlu `Mutex`.
- Setiap tick: terapkan input → gerakkan pemain dan tombak → cek tabrakan (spatial grid) → hitung damage → kirim snapshot.
- **Area of interest**: tiap pemain hanya menerima entitas di sekitarnya.
- **Tombak** dikirim sekali saat dilempar (posisi, arah, kecepatan). Client menghitung lintasannya sendiri; server hanya mengirim event saat tombak kena.
- Pesan reliable (kena, mati, skor) dan pesan posisi sama-sama lewat WebSocket. WebTransport datagram baru dipertimbangkan kalau lag di jaringan buruk jadi masalah.

### Protokol binary (snapshot per pemain, 10 byte)

| Field | Tipe | Catatan |
|---|---|---|
| id | u16 | |
| x, y | i16 | presisi 0.1, batas ±3276,7; pakai i32 kalau map lebih besar |
| angle | u16 | ×100 |
| hp | u16 | 0 = sedang mati |

Byte pertama setiap pesan adalah **tipe pesan**. Semua angka big-endian (default `DataView`).

## Pemain (guest)

1. Buka halaman. Nickname opsional; kalau kosong, server memberi nama acak (`Tombak#4821`).
2. Server membuat session ID acak, lalu browser menyimpannya di `localStorage` agar bisa reconnect ke karakter yang sama selama masa tenggang.
3. State pemain hanya ada di RAM.
4. Perlindungan: batas koneksi per IP, rate limit pesan, filter nickname, dan `max_players` (penuh = antre/ditolak).

## Admin

- Halaman `/admin` (admin.html, JS polos, CSP ketat, tidak bisa di-iframe). Hanya aktif bila `DATABASE_URL` diisi.
- Akun admin pertama dibuat saat start dari env `ADMIN_USERNAME` + `ADMIN_PASSWORD` (min. 12 karakter) bila belum ada; password tersimpan tidak ditimpa. **Tidak ada endpoint register.**
- **TOTP 2FA wajib**: login pertama menampilkan QR; sebelum kode pertama diverifikasi, sesi tidak bisa mengakses apa pun. Kode yang sama tidak bisa dipakai ulang.
- Sesi = token opak (hash SHA-256 di `admin_sessions`), cookie `rk_admin` `Path=/admin`, 12 jam. Gagal login 5×/15 menit per IP → ditolak sementara.
- Setiap aksi dicatat di `admin_audit_log`. Ban dan persetujuan reset password langsung memutus koneksi game pemain (ERROR 5 / 6).
- Lupa TOTP: hapus baris admin di DB (`DELETE FROM admins WHERE username='...'`), restart server → dibuat ulang dari env, lalu pindai QR baru.

### API admin (`/admin/api/...`)

| Method | Endpoint | Fungsi |
|---|---|---|
| POST | `/login` | Username + password (+ `code` TOTP) |
| POST | `/totp/enable` | Aktifkan TOTP (login pertama) |
| POST | `/logout` | Keluar |
| GET | `/users?q=&filter=banned\|reset` | Daftar pemain |
| POST | `/users/{id}/ban` `{reason}` · `/unban` · `/reset-exp` | Kelola pemain |
| GET | `/resets` · POST `/resets/{id}/approve` · `/reject` | Permintaan reset password |
| GET | `/audit` | Log audit |

| GET | `/tuning` | Config aktif + default + riwayat |
| POST | `/tuning` `{data, note}` | Simpan versi baru (divalidasi), langsung aktif |
| POST | `/tuning/{id}/activate` | Rollback ke versi lama |

Config gameplay (`server/src/tuning.rs`) disimpan berversi di `game_config`, dimuat saat start, dan langsung dipakai game loop setelah disimpan.

Belum: penanda anti-cheat.

Leaderboard memakai nickname, jadi nickname tidak unik. Ini diterima untuk tahap awal.

## Mode dev vs prod

`APP_ENV=dev|prod`. Saat start dengan `APP_ENV=prod`, server **menolak jalan** jika:

- `DATABASE_URL` kosong (akun pemain & admin wajib di database).

Admin selalu wajib TOTP (tidak bisa dimatikan).

Tambahan yang disarankan di VPS: `/admin` dibatasi IP/VPN di Caddy.

## Perkiraan kapasitas (50 pemain)

| | Perkiraan |
|---|---|
| RAM server Rust | ~5–10 MB state + runtime, jauh di bawah 1 GB |
| CPU | 1 vCPU cukup, dengan spatial grid untuk tabrakan |
| Bandwidth | ~450 byte/snapshot × 20 Hz × 50 client ≈ 3,6 Mbps; dengan area of interest dan delta ≈ 1–3 Mbps |

Semua angka di atas adalah perkiraan, belum diukur.

## Crate Rust

`tokio`, `axum` (fitur `ws`), `sqlx` (`postgres`, `runtime-tokio`, `json`, `migrate`), `serde`, `serde_json`, `validator`, `argon2`, `jsonwebtoken`, `tower-http`, `tracing`, `arc-swap`, `rand`; untuk prod: `totp-rs`.

## Urutan pengerjaan

1. Server Rust + WebSocket + game loop, config hardcode. Beberapa pemain bisa bergerak dan melempar tombak.
2. Protokol binary untuk posisi dan tombak; ubah `rakayeet.html` agar terhubung ke server.
3. PostgreSQL + migrasi + `game_configs`; config dimuat dari DB.
4. Login admin + API tuning + hot reload.
5. `admin.html`.
6. `match_results` + leaderboard.
7. Auth tambahan admin (TOTP) + pembatasan IP → syarat deploy prod.
8. Deploy ke VPS dengan Caddy + HTTPS.

## Mode permainan

Diputuskan 12 Des 2026: konten single-player (kastil, semut, bos) **tetap ada**. Multiplayer dikerjakan dulu sebagai **co-op (PvE)**: tombak tidak melukai pemain lain (`pvp_enabled: false`). **PvP menyusul** nanti.

Konsekuensi: musuh (semut, bos) dan status kastil harus dipindah ke server supaya semua pemain melihat dunia yang sama.

## Room & ruang tunggu

Diputuskan 12 Des 2026:
- **4 pemain per room** (`room_size`, bisa di-tuning). Room mulai otomatis saat penuh.
- Klik "Ayo Main!" → masuk ruang tunggu. **Host = pemain pertama di room**. Host bisa **mulai sekarang** tanpa menunggu penuh (boleh sendirian), dan bisa **menyerahkan host** ke pemain lain. Host keluar → host pindah ke pemain paling lama.
- **Tidak ada late join**: room yang sudah main tertutup; pemain baru masuk ruang tunggu room baru.
- `max_players` = batas total pemain di seluruh server.
- **Hitung mundur** (12 Des 2026): ruang tunggu mulai otomatis setelah 30 s. Pemain bisa menambah +15 s, maks 2× per pemain, sisa waktu ≤ 120 s, supaya room tidak bisa digantung host.
- **Tidak ada mode offline** (diputuskan 12 Des 2026): kalau server tidak tersambung atau penuh, layar menampilkan pesan dan tombol "Coba Lagi". Simulasi musuh lokal di rakayeet.html sudah dihapus.

## Dunia co-op di server (12 Des 2026)

- Server menjalankan dunia setiap room (`server/src/coop.rs`, port dari `step()` di rakayeet.html): gerak pemain dari input (bukan posisi dari client), combo 6 senjata × 6 tingkat, panah, gatling, dash, jurus, semut/kapten/ratu, kotak hadiah, spawn, kastil, menang (ratu mati) / kalah (semua pemain tumbang).
- **HP musuh satu angka di server**: damage dari beberapa pemain menumpuk (HP 100 − 13 − 8 = 79).
- Map dibuat dengan acak ber-seed tetap; `server/map.json` diekstrak dari browser sungguhan (`server/tools/extract-map.mjs`).
- Client memprediksi gerak sendiri lalu dikoreksi ke posisi server (`ack_seq`). Musuh, KO, kastil, ratu, HP, musou, buff selalu dari server.
- Pemain yang tumbang menonton sampai room selesai.
- **Robustness**: putus di tengah permainan → karakter ditahan 15 s; refresh/join dengan token sesi → kembali ke karakter yang sama. Server ping tiap 10 s, putus kalau 30 s tanpa respons. Di belakang Caddy set `TRUSTED_PROXY`. Map browser dicek dengan sidik map (beda → "muat ulang halaman").
- Bandwidth: WORLD hanya berisi musuh ≤ 60 m dari penerima dan yang berubah; MINIMAP terpisah 2×/detik. Terukur 22,4 → 3,7 KB/s per pemain.
- Efek serangan pemain lain (tebasan, jurus, panah, peluru gatling) dan posisi mereka di minimap tampil di semua layar; server mengirim penghitung `shots`/`strikes` per pemain.

## Belum diputuskan

- Ukuran map.
- Pilihan auth tambahan final untuk prod (rekomendasi: TOTP + batas IP).
- Domain dan penyedia VPS.
