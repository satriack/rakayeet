-- Tempa orb ke senjata (30 Des 2026): orb tidak lagi dipasang/dilepas di slot, tapi ditempa
-- permanen (maks 10 per senjata, urutan = seq). Gabung senjata dihapus; senjata dibeli di toko.
CREATE TABLE weapon_orbs (
    id BIGSERIAL PRIMARY KEY,
    weapon_id BIGINT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    orb SMALLINT NOT NULL CHECK (orb BETWEEN 0 AND 6),
    -- level orb saat ditempa: dipakai Pelepas Orb (kembali sebagai 2^lvl orb +0)
    lvl SMALLINT NOT NULL CHECK (lvl BETWEEN 0 AND 7),
    seq SMALLINT NOT NULL CHECK (seq BETWEEN 0 AND 9),
    UNIQUE (weapon_id, seq)
);
CREATE TABLE weapon_forges (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    weapon_id BIGINT,
    orb SMALLINT NOT NULL,
    orb_lvl SMALLINT NOT NULL,
    n_before SMALLINT NOT NULL,
    cost BIGINT NOT NULL,
    result TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX weapon_forges_user ON weapon_forges(user_id, at);
CREATE TABLE shop_purchases (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    what TEXT NOT NULL,
    cost BIGINT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- Item Pelepas Orb: bertumpuk, tidak memakan tempat di tas.
ALTER TABLE users ADD COLUMN orb_removers INT NOT NULL DEFAULT 0 CHECK (orb_removers >= 0);

-- Reset senjata (prod hanya berisi akun dummy, keputusan user 30 Des 2026):
-- orb yang terpasang kembali ke tas, semua senjata dihapus, lalu tiap akun yang sudah
-- mengambil paket awal diberi 1 senjata Kayu sejenis senjata pertamanya (default tombak).
CREATE TEMP TABLE first_weapon AS
    SELECT u.id AS user_id,
           COALESCE((SELECT i.sub FROM items i WHERE i.user_id = u.id AND i.kind = 0 ORDER BY i.id LIMIT 1), 0) AS sub
    FROM users u WHERE u.starter_done;
UPDATE items SET on_item = NULL, slot = NULL WHERE on_item IS NOT NULL;
DELETE FROM items WHERE kind = 0;
INSERT INTO items (user_id, kind, sub, lvl, def)
    SELECT user_id, 0, sub, 1,
        CASE WHEN sub < 4 THEN 7 + floor(random() * 5) ELSE 4 + floor(random() * 2) END
    FROM first_weapon;
DROP TABLE first_weapon;

DROP INDEX items_slot;
ALTER TABLE items DROP COLUMN on_item, DROP COLUMN slot;
