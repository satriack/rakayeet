-- Tower ketapel bambu (1 Jan 2027): satu per akun, dibeli di toko (level akun min. 20),
-- di-upgrade dengan 1 orb tiap jenis (7 orb) setingkat level tower. NULL = belum punya.
ALTER TABLE users ADD COLUMN tower_lvl SMALLINT CHECK (tower_lvl BETWEEN 0 AND 8);
CREATE TABLE tower_upgrades (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    from_lvl SMALLINT NOT NULL,
    cost BIGINT NOT NULL,
    result TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX tower_upgrades_user ON tower_upgrades(user_id, at);
