-- Inventori akun: senjata (kind 0, sub = jenis senjata 0..5, lvl = tier 0..5)
-- dan orb (kind 1, sub = jenis orb 0..6, lvl = +0..+7). Orb terpasang: on_item = id senjata, slot 0/1.
CREATE TABLE items (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind SMALLINT NOT NULL CHECK (kind IN (0, 1)),
    sub SMALLINT NOT NULL CHECK (sub BETWEEN 0 AND 6),
    lvl SMALLINT NOT NULL CHECK (lvl BETWEEN 0 AND 7),
    on_item BIGINT REFERENCES items(id) ON DELETE SET NULL,
    slot SMALLINT CHECK (slot IN (0, 1)),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX items_user ON items(user_id);
CREATE UNIQUE INDEX items_slot ON items(on_item, slot) WHERE on_item IS NOT NULL;
CREATE TABLE orb_upgrades (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    orb SMALLINT NOT NULL,
    from_lvl SMALLINT NOT NULL,
    cost BIGINT NOT NULL,
    result TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
