-- Config gameplay berversi (JSON). Baris terbaru = aktif; rollback = salin versi lama jadi baris baru.
CREATE TABLE game_config (
    id          BIGSERIAL PRIMARY KEY,
    data        JSONB NOT NULL,
    note        TEXT,
    created_by  BIGINT REFERENCES admins(id) ON DELETE SET NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
