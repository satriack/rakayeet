-- Catatan input mencurigakan per akun (digabung per koneksi per menit). Tidak ada ban otomatis:
-- admin melihat skor 24 jam (lihat anticheat::SCORE_SQL) dan memutuskan sendiri.
CREATE TABLE cheat_flags (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    count INT NOT NULL CHECK (count > 0),
    detail TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX cheat_flags_user_time ON cheat_flags (user_id, created_at DESC);
CREATE INDEX cheat_flags_time ON cheat_flags (created_at);
