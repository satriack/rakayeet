// Membuat server/map.json dari rakayeet.html yang dijalankan di Chromium headless,
// supaya server memakai rintangan & kotak hadiah yang PERSIS sama dengan browser
// (pembuatan map di rakayeet.html memakai acak ber-seed tetap).
//
// Jalankan ulang setiap kali map di rakayeet.html diubah:
//   node server/tools/extract-map.mjs
// Butuh paket `playwright` (set PLAYWRIGHT_PATH kalau tidak terpasang di folder ini).
import { writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PLAYWRIGHT_PATH || 'playwright');

const browser = await chromium.launch({ channel: process.env.PW_CHANNEL, args: ['--use-gl=swiftshader', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage();
// argumen 1 = map Perumahan (map_perumahan.json), 2 = Kebun (map_kebun.json), 3 = Sawah (map_sawah.json), 4 = Gudang Kayu (map_gudang.json), 5 = Rawa (map_rawa.json), 6 = Gudang Beras (map_beras.json), 7 = Kandang Ayam (map_kandang.json), 8 = Taman Malam (map_malam.json), 9 = Tempat Sampah (map_sampah.json), 10 = Hutan Bambu (map_bambu.json), 11 = Kebun Tebu (map_tebu.json), 12–19 = Pasar, Kopi, Pantai, Gua, Kaktus, Sawit, Kuil, Kawah (map_<nama>.json) · (map_beras.json); tanpa argumen = Taman (map.json)
const STAGE = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '10', '11', '12', '13', '14', '15', '16', '17', '18', '19'].includes(process.argv[2]) ? +process.argv[2] : 0;
const OUT = ['map.json', 'map_perumahan.json', 'map_kebun.json', 'map_sawah.json', 'map_gudang.json', 'map_rawa.json', 'map_beras.json', 'map_kandang.json', 'map_malam.json', 'map_sampah.json', 'map_bambu.json', 'map_tebu.json', 'map_pasar.json', 'map_kopi.json', 'map_pantai.json', 'map_gua.json', 'map_kaktus.json', 'map_sawit.json', 'map_kuil.json', 'map_kawah.json'][STAGE];
await page.goto(pathToFileURL(join(root, 'rakayeet.html')).href + (STAGE ? `?map=${STAGE}&debug` : '?debug'));
await page.waitForFunction(() => window.RK, null, { timeout: 30000 });
const out = await page.evaluate(() => {
  const { COLG, BOXES, BASES, BOSSP, boxPool, SPAWN, CENTER, MUD } = RK();
  const seen = new Set(), colliders = [];
  for (const list of COLG.values()) for (const c of list) {
    if (seen.has(c)) continue;
    seen.add(c);
    colliders.push(c.r != null ? { x: c.x, z: c.z, r: c.r } : { x: c.x, z: c.z, hw: c.hw, hd: c.hd, c: c.c, s: c.s });
  }
  return {
    colliders,
    boxes: BOXES.map(b => ({ x: b.x, z: b.z, kind: b.kind })),
    box_spots: boxPool(),
    bases: BASES.map(b => ({ x: b.x, z: b.z })),
    boss: { x: BOSSP.x, z: BOSSP.z },
    spawn: { x: SPAWN.x, z: SPAWN.z },
    center: CENTER,
    ...(MUD.length ? { mud: MUD.map(m => ({ x: m.x, z: m.z, hw: m.hw, hd: m.hd, c: m.c, s: m.s })) } : {}),
  };
});
await browser.close();
writeFileSync(join(root, 'server', OUT), JSON.stringify(out));
console.log(`${OUT}: ${out.colliders.length} rintangan, ${out.boxes.length} kotak, ${out.box_spots.length} titik calon kotak, ${out.bases.length} kastil${out.mud ? `, ${out.mud.length} petak lumpur` : ''}`);
