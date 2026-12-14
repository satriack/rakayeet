-- EXP karakter per akun (level dihitung di server dari total EXP).
ALTER TABLE users ADD COLUMN exp BIGINT NOT NULL DEFAULT 0 CHECK (exp >= 0);
