// D2.8b paired comparison: the Desktop capture matrix against the v0.0.1 reference captures.
//
// Usage: node scripts/review_compare.mjs --desktop <dir> --reference <dir> --out <file.json> [--noise <dir>]
//
// It measures and does not judge:
//   * geometry: each shell landmark both pages report (side, topbar, main, view, panel, composer), the
//     difference in CSS px of position and size;
//   * shell pixels: the sidebar crop in both PNGs, mean absolute channel difference and the share of
//     pixels that differ by more than 16 levels. The sidebar is the one region both designs fill with
//     the same navigation, so its difference is not content;
//   * noise: with --noise, the same cell captured twice from the same build, full frame. This is the
//     floor under every visual tolerance.
// The tolerances that the review documents come from these numbers. Nothing here passes or fails a screen.
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { inflateSync } from "node:zlib";

const LANGS = ["en", "vi"], THEMES = ["light", "dark"], WIDTHS = [720, 1024, 1180, 1280];
const LANDMARKS = ["side", "topbar", "main", "view", "panel", "composer"];

export function decodePng(buf) {
  if (buf.readUInt32BE(0) !== 0x89504e47) throw new Error("not a PNG");
  let pos = 8, width = 0, height = 0, depth = 0, color = 0, interlace = 0; const idat = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos), type = buf.toString("ascii", pos + 4, pos + 8), data = buf.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") { width = data.readUInt32BE(0); height = data.readUInt32BE(4); depth = data[8]; color = data[9]; interlace = data[12]; }
    else if (type === "IDAT") idat.push(data);
    else if (type === "IEND") break;
    pos += 12 + len;
  }
  if (depth !== 8 || interlace !== 0 || (color !== 2 && color !== 6)) throw new Error(`unsupported PNG (depth ${depth}, color ${color}, interlace ${interlace})`);
  const bpp = color === 6 ? 4 : 3, stride = width * bpp, raw = inflateSync(Buffer.concat(idat));
  const out = Buffer.alloc(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)], src = y * (stride + 1) + 1, dst = y * stride;
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? out[dst + x - bpp] : 0, b = y > 0 ? out[dst - stride + x] : 0, c = x >= bpp && y > 0 ? out[dst - stride + x - bpp] : 0;
      let v = raw[src + x];
      if (filter === 1) v += a; else if (filter === 2) v += b; else if (filter === 3) v += (a + b) >> 1;
      else if (filter === 4) { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c; }
      else if (filter !== 0) throw new Error(`bad filter ${filter}`);
      out[dst + x] = v & 255;
    }
  }
  return { width, height, bpp, data: out };
}

/** Mean absolute RGB difference (0..255) and the share of pixels off by more than 16 in any channel. */
export function diffRegion(a, b, ra, rb) {
  const w = Math.min(ra.w, rb.w), h = Math.min(ra.h, rb.h);
  if (w <= 0 || h <= 0) return null;
  let sum = 0, over = 0;
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const i = ((ra.y + y) * a.width + ra.x + x) * a.bpp, j = ((rb.y + y) * b.width + rb.x + x) * b.bpp;
    let worst = 0;
    for (let k = 0; k < 3; k++) { const d = Math.abs(a.data[i + k] - b.data[j + k]); sum += d; if (d > worst) worst = d; }
    if (worst > 16) over++;
  }
  return { mean_abs: +(sum / (w * h * 3)).toFixed(3), over16: +(over / (w * h)).toFixed(5), pixels: w * h, size_match: ra.w === rb.w && ra.h === rb.h };
}

export function routeSlug(hash) {
  const isUuid = (p) => /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/.test(p);
  return hash.replace(/^#\//, "").split(/[^A-Za-z0-9-]/).filter(Boolean).map((p) => (isUuid(p) ? "id" : p)).join("_");
}

export function pairs(ledger) {
  const out = [];
  for (const screen of ledger.screens) {
    if (!screen.reference) continue;
    const names = new Set();
    for (const a of screen.actions) if (a.visual.startsWith("capture:")) names.add(a.visual.slice(8));
    // A screen that shares its route with another (first use, the panel, the palette) pairs by capture name only.
    if (screen.pair_routes !== false) for (const r of screen.routes) if (!r.dynamic) names.add(routeSlug(r.hash));
    for (const name of names) out.push({ screen: screen.id, reference: screen.reference, desktop: name });
  }
  return out;
}

const pct = (v, f) => { const s = [...v].sort((x, y) => x - y); return s.length ? s[Math.min(s.length - 1, Math.round(f * (s.length - 1)))] : null; };
const stats = (v) => (v.length ? { n: v.length, median: +pct(v, 0.5).toFixed(3), p95: +pct(v, 0.95).toFixed(3), max: +Math.max(...v).toFixed(3) } : { n: 0 });
const readJson = (p) => JSON.parse(readFileSync(p, "utf8"));

export function compare({ desktop, reference, noise, ledger }) {
  const geometry = {}, side = {}, noiseStats = [], cells = [], skipped = [];
  const png = (dir, stem) => decodePng(readFileSync(join(dir, `${stem}.png`)));
  for (const pair of pairs(ledger)) for (const lang of LANGS) for (const theme of THEMES) for (const w of WIDTHS) {
    const dStem = `${pair.desktop}-${w}-${theme}-${lang}`, rStem = `${pair.reference}-${w}-${theme}-${lang}`;
    if (!existsSync(join(desktop, `${dStem}.json`)) || !existsSync(join(reference, `${rStem}.json`))) { skipped.push(dStem); continue; }
    const dm = readJson(join(desktop, `${dStem}.json`)), rm = readJson(join(reference, `${rStem}.json`));
    const cell = { ...pair, w, theme, lang, geometry: {} };
    for (const lm of LANDMARKS) {
      const a = dm.landmarks?.[lm], b = rm.landmarks?.[lm];
      if (!a || !b) continue;
      const d = { x: Math.abs(a.x - b.x), y: Math.abs(a.y - b.y), w: Math.abs(a.w - b.w), h: Math.abs(a.h - b.h) };
      cell.geometry[lm] = d;
      for (const k of Object.keys(d)) (geometry[`${lm}.${k}@${w}`] ??= []).push(d[k]);
    }
    try {
      const dp = png(desktop, dStem), rp = png(reference, rStem);
      const dpr = dp.width / dm.viewport.w; cell.dpr = +dpr.toFixed(3);
      const rs = rm.landmarks?.side, ds = dm.landmarks?.side, px = (r, s) => ({ x: Math.round(r.x * s), y: Math.round(r.y * s), w: Math.round(r.w * s), h: Math.round(r.h * s) });
      if (Math.abs((rm.scale ?? 1) - dpr) > 0.01) { cell.side_pixels = `skipped: the reference was captured at scale ${rm.scale ?? 1} and the Desktop at ${dpr.toFixed(3)}`; }
      else if (rs && ds) { cell.side_pixels = diffRegion(dp, rp, px(ds, dpr), px(rs, dpr)); if (cell.side_pixels) { (side[`mean_abs@${w}`] ??= []).push(cell.side_pixels.mean_abs); (side[`over16@${w}`] ??= []).push(cell.side_pixels.over16); } }
    } catch (e) { cell.side_pixels = `skipped: ${e.message}`; }
    cells.push(cell);
  }
  if (noise) for (const lang of LANGS) for (const theme of THEMES) for (const w of WIDTHS) {
    for (const name of new Set(pairs(ledger).map((p) => p.desktop))) {
      const stem = `${name}-${w}-${theme}-${lang}`;
      if (!existsSync(join(desktop, `${stem}.png`)) || !existsSync(join(noise, `${stem}.png`))) continue;
      const a = png(desktop, stem), b = png(noise, stem);
      const d = diffRegion(a, b, { x: 0, y: 0, w: a.width, h: a.height }, { x: 0, y: 0, w: b.width, h: b.height });
      if (d) noiseStats.push({ stem, ...d });
    }
  }
  const summarize = (obj) => Object.fromEntries(Object.entries(obj).map(([k, v]) => [k, stats(v)]));
  return {
    cells_compared: cells.length, cells_skipped: skipped.length,
    geometry_px: summarize(geometry), side_pixels: summarize(side),
    noise: noise ? { cells: noiseStats.length, mean_abs: stats(noiseStats.map((n) => n.mean_abs)), over16: stats(noiseStats.map((n) => n.over16)), size_mismatch: noiseStats.filter((n) => !n.size_match).length } : null,
    cells,
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const arg = (k) => { const i = process.argv.indexOf("--" + k); return i > 0 ? process.argv[i + 1] : undefined; };
  const here = dirname(fileURLToPath(import.meta.url));
  const ledger = readJson(resolve(here, "..", "apps", "desktop", "tests", "fixture", "review_ledger.json"));
  const [desktop, reference, out] = ["desktop", "reference", "out"].map(arg);
  if (!desktop || !reference || !out) { console.error("--desktop, --reference and --out are required"); process.exit(2); }
  const result = compare({ desktop, reference, noise: arg("noise"), ledger });
  writeFileSync(out, JSON.stringify(result, null, 1));
  console.log(`${result.cells_compared} cells compared, ${result.cells_skipped} skipped; report ${out}`);
}
