-- Defense dasar per senjata (diundi saat senjata didapat / naik tier). Senjata lama diundi sekali di sini.
-- Rentang default: jarak dekat (sub 0..3) & jarak jauh (sub 4..5) per tier (lvl 0..5).
ALTER TABLE items ADD COLUMN def REAL;
UPDATE items SET def = CASE WHEN sub < 4
  THEN (ARRAY[3,7,12,18,25,33])[lvl+1] + floor(random() * ((ARRAY[6,11,17,24,32,41])[lvl+1] - (ARRAY[3,7,12,18,25,33])[lvl+1] + 1))
  ELSE (ARRAY[2,4,6,9,13,17])[lvl+1] + floor(random() * ((ARRAY[3,5,8,12,16,20])[lvl+1] - (ARRAY[2,4,6,9,13,17])[lvl+1] + 1))
END WHERE kind = 0;
