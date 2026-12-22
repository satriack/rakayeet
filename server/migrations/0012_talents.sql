-- Talent (dibeli pakai coin): Combat, Nimble, Fortify, Aegis, Fleet, Lethal + total coin yang sudah dipakai.
ALTER TABLE users
    ADD COLUMN tl_cmb INT NOT NULL DEFAULT 0 CHECK (tl_cmb >= 0),
    ADD COLUMN tl_nim INT NOT NULL DEFAULT 0 CHECK (tl_nim >= 0),
    ADD COLUMN tl_fort INT NOT NULL DEFAULT 0 CHECK (tl_fort >= 0),
    ADD COLUMN tl_aeg INT NOT NULL DEFAULT 0 CHECK (tl_aeg >= 0),
    ADD COLUMN tl_fleet INT NOT NULL DEFAULT 0 CHECK (tl_fleet >= 0),
    ADD COLUMN tl_leth INT NOT NULL DEFAULT 0 CHECK (tl_leth >= 0),
    ADD COLUMN tl_spent BIGINT NOT NULL DEFAULT 0 CHECK (tl_spent >= 0);
