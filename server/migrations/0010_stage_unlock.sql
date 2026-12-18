-- Map (stage) tertinggi yang sudah terbuka: 0 = Taman, 1 = Perumahan (terbuka setelah ratu semut kalah).
ALTER TABLE users ADD COLUMN stage_unlocked SMALLINT NOT NULL DEFAULT 0 CHECK (stage_unlocked >= 0);
