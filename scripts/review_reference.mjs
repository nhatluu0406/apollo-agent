// D2.8b v0.0.1 reference captures: the design frame of the comparison page, alone, at the sizes the
// Desktop capture matrix uses, with the same landmark measurements beside each PNG.
//
// Usage: node scripts/review_reference.mjs --out <dir> [--scenes home,files] [--widths 720,1024]
//                                          [--themes light,dark] [--langs en,vi] [--scale 1.25]
// --scale is the device pixel ratio of the Desktop capture to pair with (the PNG width over the viewport
// width in its measurement file). Default 1.
// With no --scenes it captures every reference scene the review ledger names. Loopback only: it serves
// artifacts/ and drives headless Edge, as the comparison page does. Nothing leaves the machine.
import { mkdirSync, writeFileSync, readFileSync } from "node:fs";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createRequire } from "node:module";

const here = dirname(fileURLToPath(import.meta.url));
const compare = resolve(here, "..", "artifacts", "apollo-v0.0.1", "compare");
const { serve, launch, sleep } = await import(pathToFileURL(join(compare, "edge.mjs")).href);
const { SCENES } = createRequire(import.meta.url)(join(compare, "scenes.js"));

const arg = (k, d) => { const i = process.argv.indexOf("--" + k); return i > 0 ? process.argv[i + 1] : d; };
const out = arg("out");
if (!out) { console.error("--out <dir> is required"); process.exit(2); }
const ledger = JSON.parse(readFileSync(resolve(here, "..", "apps", "desktop", "tests", "fixture", "review_ledger.json"), "utf8"));
const wanted = [...new Set(ledger.screens.map((s) => s.reference).filter(Boolean))];
const pick = (k, all) => (arg(k) ? arg(k).split(",") : all);
const scenes = pick("scenes", wanted);
const widths = pick("widths", ["720", "1024", "1180", "1280"]).map(Number);
const themes = pick("themes", ["light", "dark"]);
const langs = pick("langs", ["en", "vi"]);
const H = Number(arg("h", 760));
const SCALE = Number(arg("scale", 1));
for (const id of scenes) if (!SCENES.some((s) => s.id === id)) { console.error(`unknown reference scene ${id}`); process.exit(2); }
mkdirSync(out, { recursive: true });

// The same landmarks the Desktop page reports (apps/desktop/tests/production_ui/ui.rs `cell_metrics`).
const MEASURE = `(() => {
  const d = document.getElementById("fb").contentDocument; const w = document.getElementById("fb").contentWindow;
  const box = (sel) => { const e = d.querySelector(sel); if (!e) return null; const r = e.getBoundingClientRect();
    return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) }; };
  const named = (e) => (e.getAttribute("aria-label") || e.getAttribute("aria-labelledby") || e.title || e.textContent || e.value || e.placeholder || "").trim() !== "";
  const controls = [...d.querySelectorAll("#app button, #app a[href], #app input, #app select, #app textarea, #app [role=button], #app [role=tab]")];
  return { viewport: { w: w.innerWidth, h: w.innerHeight }, lang: d.documentElement.lang, theme: d.documentElement.dataset.theme ?? null,
    route: w.location.hash, landmarks: { side: box(".side"), topbar: box(".topbar"), main: box(".main"), view: box(".view"), panel: box(".wpanel"), composer: box(".view textarea") },
    nodes: d.querySelectorAll("#app *").length, controls: controls.length, unnamed_controls: controls.filter((e) => !named(e)).length,
    unnamed: controls.filter((e) => !named(e)).slice(0, 5).map((e) => e.tagName.toLowerCase() + "." + (e.className || "") + " " + (e.dataset.k || e.getAttribute("role") || e.type || "")),
    clip: (() => { const r = document.getElementById("fb").getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; })() };
})()`;

const { srv, base } = await serve();
const edge = await launch();
const log = [];
try {
  for (const w of widths) {
    const p = await edge.page(2 * w + 30, H + 24);
    for (const theme of themes) for (const lang of langs) for (const id of scenes) {
      const url = `${base}/apollo-v0.0.1/compare/index.html?capture=1&scene=${id}&w=${w}&theme=${theme}&lang=${lang}&h=${H}`;
      await p.goto(url);
      const t0 = Date.now(); let ready = false;
      while (Date.now() - t0 < 20000) { if (await p.evaluate("window.__ready === true")) { ready = true; break; } await sleep(100); }
      const metrics = await p.evaluate(MEASURE);
      const { clip, ...rest } = metrics;
      const shot = await p.s("Page.captureScreenshot", { format: "png", clip: { ...clip, scale: SCALE } });
      const stem = `${id}-${w}-${theme}-${lang}`;
      writeFileSync(join(out, `${stem}.png`), Buffer.from(shot.data, "base64"));
      writeFileSync(join(out, `${stem}.json`), JSON.stringify({ ...rest, scale: SCALE }, null, 2));
      log.push({ id, w, theme, lang, stem, ready });
      process.stdout.write(ready ? "." : "!");
    }
    await p.close();
  }
} finally { await edge.close(); srv.close(); }
writeFileSync(join(out, "reference-manifest.json"), JSON.stringify({ design: ledger.design, height: H, scale: SCALE, cells: log }, null, 1));
const bad = log.filter((l) => !l.ready);
console.log(`\n${log.length} reference captures in ${out}; ${bad.length} not ready`);
process.exit(bad.length ? 1 : 0);
