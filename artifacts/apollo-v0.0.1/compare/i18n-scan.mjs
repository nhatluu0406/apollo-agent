// Scans rendered Vietnamese UI for English sentences that escaped the dictionary (for example, strings built
// with interpolation). Document bodies, code and fixture user data are excluded. Prints leaks per route.
// Usage: node compare/i18n-scan.mjs [v0.0.0|v0.0.1|both] [--json out.json]
import { writeFileSync } from "node:fs";
import { serve, launch, sleep } from "./edge.mjs";

const URLS = { "v0.0.0": "/apollo-v0.0.0/design/index.html", "v0.0.1": "/apollo-v0.0.1/design/index.html" };
const ROUTES = ["#/home", "#/files", "#/files/wiki", "#/files/digest", "#/files/lame", "#/files/wiki?dir=clippings", "#/files/digest?dir=archive%2F2025%2F11&q=11-0", "#/files/lame?dir=%40source", "#/files/trash", "#/files/lame/reports%2Fso-sanh-gia-q4.md", "#/files/wiki/wikipedia%2Fca-phe-u-lanh.md",
  "#/files?tab=graph", "#/knowledge", "#/knowledge/lame", "#/knowledge/lame/menu", "#/knowledge/lame?tab=audit", "#/knowledge/lame?tab=graph", "#/knowledge/thesis/framework",
  "#/welcome", "#/welcome/recover", "#/agents/manager/memory", "#/settings/storage", "#/states"];
const which = process.argv[2] && !process.argv[2].startsWith("--") && process.argv[2] !== "both" ? [process.argv[2]] : Object.keys(URLS);
const { srv, base } = await serve(); const edge = await launch(); const out = {};
const SCAN = `(() => {
  const skip = ".md, .doc, .viewer-body, pre, code, .mono, .mem-txt, .kg-stage, .composer, textarea, input, .wiki-body, .file-notes .q";
  const EN = /\\b(the|and|your|you|is|are|this|from|with|for|to|of|will|can|not)\\b/i;
  const seen = new Set(), leaks = [];
  const w = document.createTreeWalker(document.querySelector("#app") || document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = w.nextNode());) {
    const el = n.parentElement; if (!el || el.closest(skip) || !el.getClientRects().length) continue;
    const t = n.textContent.replace(/\\s+/g, " ").trim();
    if (t.length < 14 || /[^\\x00-\\x7F]/.test(t) || t.split(" ").length < 4 || !EN.test(t) || seen.has(t)) continue;
    seen.add(t); leaks.push(t);
  }
  return leaks;
})()`;
try {
  for (const d of which) {
    const p = await edge.page(1280, 900); out[d] = {};
    for (const r of ROUTES) {
      await p.goto(`${base}${URLS[d]}?clock=manual&fresh=1&theme=light&lang=vi${r}`);
      for (let i = 0; i < 60 && !(await p.evaluate("!!(window.__a0 && document.querySelector('#app main, #app .page, #app .page-scroll'))")); i++) await sleep(50);
      await sleep(150);
      const leaks = await p.evaluate(SCAN); if (leaks.length) out[d][r] = leaks;
    }
    const n = Object.values(out[d]).reduce((a, l) => a + l.length, 0);
    console.log(`${d}: ${n} English strings in VI across ${ROUTES.length} routes`);
    for (const [r, l] of Object.entries(out[d])) for (const t of l) console.log(`  ${r}  ${t.slice(0, 140)}`);
  }
} finally { edge.close(); srv.close(); }
const j = process.argv.indexOf("--json"); if (j > 0) writeFileSync(process.argv[j + 1], JSON.stringify(out, null, 2));
