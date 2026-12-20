// Side-by-side captures of v0.0.0 and v0.0.1 through compare/index.html in headless Edge.
// Usage: node compare/capture.mjs --out <dir> [--scenes a,b] [--widths 720,1024] [--themes light,dark] [--langs en,vi]
//        node compare/capture.mjs --serve        (serve artifacts/ on loopback for manual review)
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createRequire } from "node:module";
import { serve, launch, sleep } from "./edge.mjs";

const arg = (k, d) => { const i = process.argv.indexOf("--" + k); return i > 0 ? process.argv[i + 1] : d; };
const { SCENES } = createRequire(import.meta.url)("./scenes.js");
const { srv, base } = await serve();
if (process.argv.includes("--serve")) { console.log(`Comparison: ${base}/apollo-v0.0.1/compare/index.html`); await new Promise(() => {}); }
const out = arg("out"); if (!out) { console.error("--out <dir> is required"); process.exit(2); }
mkdirSync(out, { recursive: true });
const pick = (k, all) => (arg(k) ? arg(k).split(",") : all);
const scenes = pick("scenes", SCENES.map((s) => s.id)), widths = pick("widths", ["720", "1024", "1180", "1280"]).map(Number), themes = pick("themes", ["light", "dark"]), langs = pick("langs", ["en", "vi"]);
const H = Number(arg("h", 760)); const edge = await launch(); const log = [];
try {
  for (const w of widths) {
    const p = await edge.page(2 * w + 30, H + 24);
    for (const theme of themes) for (const lang of langs) for (const id of scenes) {
      const url = `${base}/apollo-v0.0.1/compare/index.html?capture=1&scene=${id}&w=${w}&theme=${theme}&lang=${lang}&h=${H}`;
      await p.goto(url); const t0 = Date.now(); let ok = false;
      while (Date.now() - t0 < 20000) { if (await p.evaluate("window.__ready === true")) { ok = true; break; } await sleep(100); }
      const errs = await p.evaluate(`[...document.querySelectorAll("iframe")].map((f) => { try { const t = f.contentDocument.body.innerText; return /Something went wrong|Đã xảy ra lỗi/.test(t) ? "error" : f.contentDocument.documentElement.scrollWidth > f.contentWindow.innerWidth ? "overflow" : ""; } catch (e) { return "inaccessible"; } }).join("|")`);
      const file = `${id}-${w}-${theme}-${lang}.jpg`; writeFileSync(join(out, file), await p.shot({ x: 0, y: 0, width: 2 * w + 30, height: H + 24 }));
      log.push({ id, w, theme, lang, file, ready: ok, issues: errs }); process.stdout.write(ok && errs === "|" ? "." : "!");
    }
    await p.close();
  }
} finally { await edge.close(); srv.close(); }
writeFileSync(join(out, "captures.json"), JSON.stringify(log, null, 1));
const bad = log.filter((l) => !l.ready || l.issues !== "|");
console.log(`\n${log.length} side-by-side captures in ${out}; ${bad.length} with issues`); bad.forEach((b) => console.log(`  ${b.file}: ready=${b.ready} issues=${b.issues}`));
