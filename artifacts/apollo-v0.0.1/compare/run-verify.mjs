// Runs a design's in-browser verifier (verify.html) in headless Edge and prints the totals.
// Usage: node compare/run-verify.mjs [v0.0.0|v0.0.1|both] [--json out.json]
import { writeFileSync } from "node:fs";
import { serve, launch, sleep } from "./edge.mjs";

const DESIGNS = { "v0.0.0": "/apollo-v0.0.0/design/apollo-v0/verify.html", "v0.0.1": "/apollo-v0.0.1/design/verify.html" };
const which = process.argv[2] && process.argv[2] !== "both" ? [process.argv[2]] : Object.keys(DESIGNS);
const jsonAt = process.argv.indexOf("--json");
const { srv, base } = await serve(); const edge = await launch(); const out = {};
try {
  for (const d of which) {
    const p = await edge.page(1400, 1000); await p.goto(base + DESIGNS[d]);
    const t0 = Date.now(); let r = null;
    while (Date.now() - t0 < 600000) { r = await p.evaluate("window.__verify && window.__verify.done ? JSON.stringify(window.__verify) : null"); if (r) break; await sleep(500); }
    if (!r) throw new Error(d + ": verifier did not finish");
    const v = JSON.parse(r); out[d] = v;
    console.log(`${d}: ${v.total - v.failed} of ${v.total} checks passed across ${v.cells.length} cells`);
    v.cells.forEach((c) => c.failures.forEach((f) => console.log(`  FAIL [${c.theme} ${c.width} ${c.lang}] ${f}`)));
    await p.close();
  }
} finally { await edge.close(); srv.close(); }
if (jsonAt > 0) writeFileSync(process.argv[jsonAt + 1], JSON.stringify(out, null, 1));
process.exit(Object.values(out).some((v) => v.failed) ? 1 : 0);
