-- Poin status permanen (5 poin per naik level, tidak bisa direset).
ALTER TABLE users
    ADD COLUMN st_hp INT NOT NULL DEFAULT 0 CHECK (st_hp >= 0),
    ADD COLUMN st_dmg INT NOT NULL DEFAULT 0 CHECK (st_dmg >= 0),
    ADD COLUMN st_def INT NOT NULL DEFAULT 0 CHECK (st_def >= 0),
    ADD COLUMN st_spd INT NOT NULL DEFAULT 0 CHECK (st_spd >= 0),
    ADD COLUMN st_aspd INT NOT NULL DEFAULT 0 CHECK (st_aspd >= 0);
