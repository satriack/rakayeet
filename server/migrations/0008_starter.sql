-- Paket awal: pemain baru memilih 1 senjata Plastik + 1 orb +0 (sekali saja).
ALTER TABLE users ADD COLUMN starter_done BOOLEAN NOT NULL DEFAULT false;
UPDATE users SET starter_done = true WHERE EXISTS (SELECT 1 FROM items WHERE items.user_id = users.id);
