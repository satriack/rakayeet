-- Admin panel: akun admin (wajib TOTP), sesi admin, dan log audit.
CREATE TABLE admins (
    id              BIGSERIAL PRIMARY KEY,
    username        TEXT NOT NULL UNIQUE,
    pass_hash       TEXT NOT NULL,
    totp_secret     TEXT,
    totp_enabled    BOOLEAN NOT NULL DEFAULT false,
    -- Langkah TOTP terakhir yang dipakai (kode yang sama tidak bisa dipakai dua kali).
    totp_last_step  BIGINT NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE admin_sessions (
    token_hash  BYTEA PRIMARY KEY,
    admin_id    BIGINT NOT NULL REFERENCES admins(id) ON DELETE CASCADE,
    -- false = password benar tapi TOTP belum diaktifkan/diverifikasi.
    mfa_ok      BOOLEAN NOT NULL DEFAULT false,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL
);

CREATE TABLE admin_audit_log (
    id           BIGSERIAL PRIMARY KEY,
    admin_id     BIGINT REFERENCES admins(id) ON DELETE SET NULL,
    action       TEXT NOT NULL,
    target_user  BIGINT REFERENCES users(id) ON DELETE SET NULL,
    detail       TEXT,
    at           TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX admin_audit_log_at ON admin_audit_log(at DESC);

ALTER TABLE password_resets ADD COLUMN decided_by BIGINT REFERENCES admins(id) ON DELETE SET NULL;
