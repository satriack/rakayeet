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
await page.goto(pathToFileURL(join(root, 'rakayeet.html')).href + '?debug');
await page.waitForFunction(() => window.RK, null, { timeout: 30000 });
const out = await page.evaluate(() => {
  const { COLG, BOXES, BASES, BOSSP, boxPool } = RK();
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
  };
});
await browser.close();
writeFileSync(join(root, 'server', 'map.json'), JSON.stringify(out));
console.log(`map.json: ${out.colliders.length} rintangan, ${out.boxes.length} kotak, ${out.box_spots.length} titik calon kotak, ${out.bases.length} kastil`);
