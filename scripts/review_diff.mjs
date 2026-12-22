// D2.8b/D2.9: which captured cells changed between two captures of the Desktop, by route and size.
//
// Usage: node scripts/review_diff.mjs --before <dir> --after <dir> [--out <file.json>]
//          [--mean 1.5] [--over16 0.015]
// A cell is "changed" when its full-frame mean absolute difference or its share of pixels off by more
// than 16 levels exceeds the same-build tolerance of docs/frontend-verification.md. Cells present in only
// one folder are listed apart. Nothing here passes or fails a screen.
import { readdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { decodePng, diffRegion } from "./review_compare.mjs";

const SIZE = /-(\d+)-(light|dark)-(en|vi)$/;

export function diffFolders(before, after, { mean = 1.5, over16 = 0.015 } = {}) {
  const stems = (dir) => new Set(readdirSync(dir).filter((f) => f.endsWith(".png")).map((f) => f.slice(0, -4)));
  const a = stems(before), b = stems(after);
  const changed = [], same = [];
  for (const stem of [...a].filter((s) => b.has(s)).sort()) {
    const pa = decodePng(readFileSync(join(before, `${stem}.png`))), pb = decodePng(readFileSync(join(after, `${stem}.png`)));
    const d = diffRegion(pa, pb, { x: 0, y: 0, w: pa.width, h: pa.height }, { x: 0, y: 0, w: pb.width, h: pb.height });
    const row = { stem, mean_abs: d.mean_abs, over16: d.over16, size_match: d.size_match };
    (d.mean_abs > mean || d.over16 > over16 || !d.size_match ? changed : same).push(row);
  }
  const routes = {};
  for (const row of changed) { const name = row.stem.replace(SIZE, ""); routes[name] = (routes[name] ?? 0) + 1; }
  return {
    compared: changed.length + same.length, changed: changed.length, unchanged: same.length,
    only_before: [...a].filter((s) => !b.has(s)), only_after: [...b].filter((s) => !a.has(s)),
    changed_routes: routes, cells: changed,
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const arg = (k, d) => { const i = process.argv.indexOf("--" + k); return i > 0 ? process.argv[i + 1] : d; };
  const [before, after] = [arg("before"), arg("after")];
  if (!before || !after || !existsSync(before) || !existsSync(after)) { console.error("--before and --after must name existing folders"); process.exit(2); }
  const result = diffFolders(before, after, { mean: Number(arg("mean", 1.5)), over16: Number(arg("over16", 0.015)) });
  if (arg("out")) writeFileSync(arg("out"), JSON.stringify(result, null, 1));
  console.log(`${result.compared} cells compared: ${result.changed} changed, ${result.unchanged} unchanged; ${result.only_before.length} only before, ${result.only_after.length} only after`);
  for (const [route, n] of Object.entries(result.changed_routes)) console.log(`  ${route}: ${n} cells`);
}
