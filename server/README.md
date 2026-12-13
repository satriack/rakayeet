# Rakayeet server

Server multiplayer Rakayeet (Rust, axum + WebSocket). Rancangan lengkap: [`../ARCHITECTURE.md`](../ARCHITECTURE.md).

Status: **co-op multiplayer**. Server menjalankan seluruh dunia per room (pemain dari input, semut/kapten/ratu, kotak hadiah, kastil, menang/kalah). `map.json` = rintangan & kotak yang sama dengan browser; buat ulang dengan `node tools/extract-map.mjs` (butuh Playwright) setiap map di rakayeet.html berubah.

Riwayat: langkah 1 = WebSocket, game loop 20 Hz, protokol binary, gerak, tombak, tabrakan, damage, mati/respawn. Config gameplay masih hardcode; PostgreSQL dan admin belum ada.

## Menjalankan

```bash
cd server
cargo run --release       # untuk dimainkan (≈5× lebih cepat), http://127.0.0.1:8765/
cargo run                 # dev
cargo test                # unit + integration test
```

`/` menyajikan `../rakayeet.html` (game online, tersambung ke server lewat `/ws`).

### Environment variable

| Nama | Default | Keterangan |
|---|---|---|
| `TRUSTED_PROXY` | — | IP reverse proxy (mis. `127.0.0.1` untuk Caddy di mesin yang sama); hanya dari IP ini X-Forwarded-For dipakai (entri terakhir). `any` = semua koneksi lewat proxy hosting yang IP-nya berubah-ubah (Render); **jangan** dipakai kalau server bisa diakses langsung |
| `ALLOWED_ORIGINS` | — | Origin lain yang boleh membuka WebSocket (koma). Origin dari host yang sama selalu boleh; situs lain ditolak 403 |
| `MAX_NEW_CONNS_PER_SEC` | `30` | Batas total koneksi WebSocket baru per detik (anti-banjir), lebih dari itu 503 |
| `IDLE_TIMEOUT_S` | `30` | Koneksi diputus kalau tidak ada pesan/pong selama ini; server ping tiap ⅓-nya |
| `APP_ENV` | `dev` | `dev` atau `prod`. Prod menolak start sampai MFA admin dibuat |
| `BIND_ADDR` | `127.0.0.1:8765` | Pakai `0.0.0.0:8765` supaya bisa diakses dari HP/teman di jaringan yang sama |
| `PORT` | — | Diisi hosting (Render). Kalau ada dan `BIND_ADDR` kosong → bind `0.0.0.0:$PORT` |
| `CLIENT_DIR` | `..` | Folder berisi `rakayeet.html` dan asset |
| `MAX_CONNS_PER_IP` | `3` | Batas koneksi WebSocket per IP |
| `RUST_LOG` | `info` | Level log, misalnya `debug` |

## Deploy

### Docker

```bash
# dari root repo
docker build -f server/Dockerfile -t rakayeet .
docker run --rm -p 127.0.0.1:8765:8765 rakayeet     # http://127.0.0.1:8765/
```

Image berisi binary + file game yang ada di `PUBLIC_FILES` saja (±157 MB, Debian slim, user non-root).

### Render (gratis)

1. Dashboard Render → **New → Blueprint** → repo `satriack/rakayeet` → Render membaca `render.yaml` di root.
2. Service `rakayeet`: Docker, plan free, region Singapore, auto-deploy dari `main`, env `APP_ENV=dev`, `TRUSTED_PROXY=any`.
3. Buka `https://<nama>.onrender.com/` (client otomatis pakai `wss://`).

Batasan paket gratis: service tidur setelah ±15 menit tanpa trafik (pemain pertama menunggu ±1 menit), CPU/RAM kecil, satu instance. Semua room disimpan di memori, jadi deploy/restart mengakhiri permainan yang sedang berjalan.

## Protokol (`/ws`)

Binary, byte pertama = tipe. Angka big-endian (default `DataView`). Posisi `i16` = meter × 10. Sudut `u16` = radian / 2π × 65536.

**Client → server**

| Tipe | Isi | Catatan |
|---|---|---|
| `0x01` JOIN | `len u8, name utf8, (opsional) token u64, map_hash u32` | Wajib pesan pertama, dalam 5 detik. `token` dari WELCOME → kembali ke karakter yang sama (masa tenggang 15 s setelah putus). `map_hash` beda → ERROR 4 |
| `0x02` INPUT | `dx i8, dy i8, angle u16` | Arah gerak −127..127, arah hadap |
| `0x03` THROW | `angle u16` | Lempar tombak (cooldown dicek server) |
| `0x04` START | — | Host memulai room sebelum penuh |
| `0x05` TRANSFER_HOST | `to u16` | Host menyerahkan host |
| `0x07` CONTROL | `seq u16, mx i8, mz i8, held u8, presses u8` | Input co-op ±20×/detik. held bit0 = J ditahan; presses bit0 J, bit1 K (jurus), bit2 L/Spasi (dash). Server yang menghitung posisi |
| `0x09` EXTEND | — | Tambah waktu tunggu ruang tunggu (+15 s, maks 2× per pemain, sisa ≤ 120 s) |
| `0x08` WEAPON | `weapon u8, tier u8` | 0 tombak, 1 pedang, 2 gada, 3 kapak, 4 panah, 5 gatling; tingkat 0–5 |

**Server → client**

| Tipe | Isi |
|---|---|
| `0x81` WELCOME (co-op) | `id u16, mode u8 = 1, token u64` |
| `0x81` WELCOME (PvP, belum aktif) | `id u16, tick_rate u8, map_size f32, move_speed f32, attack_cooldown_ms u32, spear_speed f32, spear_lifetime_s f32, max_hp u16, max_players u8` |
| `0x82` SNAPSHOT | `tick u32, count u8`, lalu per pemain `id u16, x i16, y i16, angle u16, hp u16, anim u8` (hp 0 = mati; anim 0 diam, 1 lari, 2 dash, 3 jurus, 4 mati, 5 serang, 6 tembak) |
| `0x83` SPEAR | `spear_id u16, owner u16, x i16, y i16, angle u16`; lintasan dihitung client |
| `0x84` HIT | `spear_id u16, victim u16, hp_left u16` |
| `0x85` DEATH | `victim u16, killer u16` |
| `0x86` LEAVE | `id u16` |
| `0x87` PLAYER_INFO | `id u16, len u8, name utf8` |
| `0x88` LOBBY | `room_id u16, state u8 (0 menunggu/1 main), host u16, capacity u8, count u8, count × id u16, countdown u16 (desidetik)` |
| `0x89` GAME_START | `room_id u16` |
| `0x8A` WORLD | Co-op, tiap tick: `tick u32, ko u16, flags u8 (bit0–2 kastil direbut, bit3 ratu muncul, bit4 ratu mati), boss_hp u16, n u8`, lalu per pemain (19 byte) `id u16, x i16, z i16, yaw u16, hp u16, anim u8, musou u8, buffs u8 (bit0 serang, bit1 tahan, bit2 terputus), ack_seq u16, weapon<<4\|tier u8, combo u8 (255 = tidak), shots u8, strikes u8` (penghitung wrapping untuk efek tembakan/tebasan di layar lain), lalu `m u16` dan per musuh (11 byte; hanya musuh ≤ 60 m dari penerima, dan yang tidak berubah dilewati kecuali tiap 1 detik) `id u16, type u8 (0 semut, 1 kapten, 2 ratu), x i16, z i16, yaw u8, hp% u8 (0–255), flags u8 (bit0 jalan, bit1 ancang-ancang, bit2 terjang, bit3 pusing, bit4 kena, bit5 mati), y u8 (×20)` |
| `0x8B` BOX_OPEN | `box u8, hasil u8 (0 +20% darah, 1 +10% darah, 2 serangan, 3 pertahanan), pembuka u16` |
| `0x8D` MINIMAP | 2×/detik: `n u16, n × (id u16, x i8, z i8, type u8)` semua musuh hidup |
| `0x8C` EVENT | `kind u8, arg u16`: 1 kastil direbut (arg = indeks), 2 ratu muncul, 3 menang (arg = KO), 4 kalah (arg = KO), 5 pemain tumbang (arg = id) |
| `0x8F` ERROR | `code u8`: 1 server penuh, 2 pesan tidak valid, 3 timeout JOIN, 4 versi map beda; lalu koneksi ditutup |

Koneksi diputus kalau mengirim lebih dari 60 pesan/detik atau pesan tidak valid.

## Belum ada (sesuai urutan di ARCHITECTURE.md)

- Langkah 2: `rakayeet.html` tersambung ke server
- Area of interest & delta (sekarang snapshot berisi semua pemain; cukup untuk 50)
- Reconnect ke karakter yang sama lewat session ID
- PostgreSQL, admin, hot reload config, leaderboard
- IP asli dari `X-Forwarded-For` saat di belakang Caddy

## Keamanan produksi

- Wajib HTTPS lewat Caddy (`Caddyfile.example`), set `TRUSTED_PROXY=127.0.0.1` dan `ALLOWED_ORIGINS`.
- Token rejoin dari `/dev/urandom`.
- Jalankan `cargo audit` rutin.
