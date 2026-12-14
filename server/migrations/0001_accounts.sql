-- Akun pemain, sesi login, dan permintaan reset password (disetujui admin).
CREATE TABLE users (
    id             BIGSERIAL PRIMARY KEY,
    username       TEXT NOT NULL UNIQUE CHECK (username ~ '^[a-z0-9_]{3,16}$'),
    pass_hash      TEXT NOT NULL,
    -- Kode pemulihan (sekali pakai) untuk reset password tanpa email.
    recovery_hash  TEXT NOT NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_ip     TEXT,
    last_login_at  TIMESTAMPTZ,
    last_login_ip  TEXT,
    banned_at      TIMESTAMPTZ,
    ban_reason     TEXT
);

-- Hanya hash SHA-256 token yang disimpan; token asli ada di cookie pemain.
CREATE TABLE sessions (
    token_hash  BYTEA PRIMARY KEY,
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);

-- Cadangan kalau kode pemulihan hilang: admin menyetujui password baru.
CREATE TABLE password_resets (
    id             BIGSERIAL PRIMARY KEY,
    user_id        BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    new_pass_hash  TEXT NOT NULL,
    req_ip         TEXT,
    req_ua         TEXT,
    status         TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','rejected','cancelled','expired')),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_at     TIMESTAMPTZ
);
CREATE UNIQUE INDEX password_resets_one_pending ON password_resets(user_id) WHERE status = 'pending';
