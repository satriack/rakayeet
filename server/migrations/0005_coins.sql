-- Mata uang coin per akun (dari kill musuh).
ALTER TABLE users ADD COLUMN coins BIGINT NOT NULL DEFAULT 0 CHECK (coins >= 0);
