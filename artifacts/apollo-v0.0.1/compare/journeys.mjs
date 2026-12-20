// Measures the three D2.1 improvement journeys and keyboard/focus behavior in both designs with real CDP input.
// Usage: node compare/journeys.mjs [--json out.json] [--widths 720,1024,1280]
import { writeFileSync } from "node:fs";
import { serve, launch, sleep } from "./edge.mjs";

const arg = (k, d) => { const i = process.argv.indexOf("--" + k); return i > 0 ? process.argv[i + 1] : d; };
const widths = arg("widths", "720,1024,1280").split(",").map(Number);
const URLS = { "v0.0.0": "/apollo-v0.0.0/design/apollo-v0/index.html", "v0.0.1": "/apollo-v0.0.1/design/index.html" };
const { srv, base } = await serve(); const edge = await launch(); const out = { widths, results: {} };

async function open(p, d, route, lang = "en") { await p.goto(`${base}${URLS[d]}?clock=manual&fresh=1&theme=light&lang=${lang}${route}`); for (let i = 0; i < 80; i++) { if (await p.evaluate("!!(window.__a0 && document.querySelector('.view [data-title]'))")) break; await sleep(50); } }
const E = (p, js) => p.evaluate(`(async () => { const X = window.__a0, D = document; const q = (s) => D.querySelector(s); const sleep = (ms) => new Promise((r) => setTimeout(r, ms)); const act = async (el) => { el.focus(); el.click(); await sleep(60); }; ${js} })()`);
const focusK = (p) => p.evaluate("(() => { const a = document.activeElement; return a ? (a.dataset && a.dataset.k) || a.id || a.tagName.toLowerCase() : null; })()");

try {
  for (const w of widths) for (const d of Object.keys(URLS)) {
    const p = await edge.page(w, 860); const R = {};
    /* Journey 1: find a project report */
    await open(p, d, "#/home");
    R.report = await E(p, `let n = 0; await act(q('[data-k="nav-files"]')); n++; await sleep(80);
      const inTree = [...D.querySelectorAll(".tree a, .listpane a, .page a")].filter((a) => a.getClientRects().length && /reports(%2F|\\/)/.test(a.getAttribute("href") || ""));
      const projects = new Set(inTree.map((a) => (a.getAttribute("href").match(/#\\/files\\/([^/]+)/) || [])[1]));
      const visibleReports = new Set(inTree.map((a) => a.getAttribute("href"))).size;
      const target = inTree[0]; if (target) { await act(target); n++; } await sleep(80);
      const origin = !!q('[data-k="fv-origin"]'); const exact = / r\\d+/.test((q(".viewer-h") || {}).innerText || "");
      const pal = X.actions.palette(q('[data-k="search"]')); await sleep(40); const pi = q("#pal"); pi.value = "report"; pi.dispatchEvent(new Event("input", { bubbles: true })); await sleep(60);
      const palHits = [...D.querySelectorAll("#pal-list [role=option]")].filter((o) => /reports\\/|report/i.test(o.innerText)).length; X.actions["overlay-close"]();
      return { activations: n, reportsVisibleOnFilesEntry: visibleReports, projectsCovered: projects.size, opensWithOriginTask: origin, showsRevision: exact, paletteHitsForReport: palHits };`);
    /* Journey 2: check a citation and return to Chat */
    await open(p, d, "#/home");
    await E(p, `X.A.sim.reset(); X.A.submit({ text: X.A.journeys.landing.prompt, project: "lame" }); X.A.sim.flush(); X.go("#/chat/task_3001"); await sleep(120); return true;`);
    R.cite = await E(p, `const cites = [...D.querySelectorAll('.blk.result .prose [data-act="open-cite"], .blk.result .prose a.cite')].length; return { citationsInResult: cites };`);
    let opener = await E(p, `const el = q('.blk.result [data-act="open-cite"]') || q('[data-act="open-art"][data-path]'); if (!el) return null; el.focus(); return el.dataset.k;`);
    if (opener) { await p.key("Enter"); await sleep(200); }
    Object.assign(R.cite, await E(p, `return { opensBesideChat: !!q(".wpanel"), chatRouteKept: /^#\\/chat\\/task_3001/.test(location.hash), pinnedRevisionShown: /r\\d/.test(((q(".wpanel .doc-h") || q(".wpanel .row.mb") || {}).innerText) || ""), passageHighlighted: !!q(".wpanel .cite-hl"), deepLink: /tab=/.test(location.hash) };`));
    R.cite.focusAfterOpen = await focusK(p);
    await p.key("Escape"); await sleep(150); R.cite.focusAfterEsc = await focusK(p); R.cite.focusReturnsToOpener = R.cite.focusAfterEsc === opener; R.cite.opener = opener;
    R.cite.activationsToCheckAndReturn = opener ? 2 : null;
    /* Journey 3: distinguish Personal Wiki from Knowledge */
    await open(p, d, "#/home");
    R.scope = await E(p, `const nav = [...D.querySelectorAll(".side a[data-k^='nav-']")].map((a) => a.getAttribute("title") || "");
      const grouped = [...D.querySelectorAll(".side .nav-h")].map((h) => h.innerText.trim());
      X.go("#/knowledge/lame/menu"); await sleep(80); const kScope = !!q(".page-head .scope.shared"), kReaders = !!q(".kread");
      X.go("#/files/wiki"); await sleep(80); const wikiExists = !/Not found|Select a file/.test(q(".view").innerText) && !!q(".scope.personal");
      const pal = (s) => { X.actions.palette(q('[data-k="search"]')); const pi = q("#pal"); pi.value = s; pi.dispatchEvent(new Event("input", { bubbles: true })); const g = [...D.querySelectorAll("#pal-list [role=option] .xs")].map((x) => x.innerText); X.actions["overlay-close"](); return [...new Set(g)]; };
      await sleep(30); const groupsK = pal("Thực đơn"), groupsW = pal("ca-phe");
      let graphs = 0; X.go("#/knowledge/lame?tab=graph"); await sleep(80); if (q("#kg")) graphs++; X.go("#/files?tab=graph"); await sleep(80); if (q("#kg") && /Files graph/.test(q("[data-title]").innerText)) graphs++;
      return { personalWikiDestination: wikiExists, knowledgeShowsSharedScope: kScope, knowledgeNamesReaders: kReaders, contentGroupInNav: grouped.includes("CONTENT") || grouped.includes("Content"), navTooltips: nav.filter((t) => / · /.test(t)).length, paletteGroupsKnowledge: groupsK, paletteGroupsWiki: groupsW, separateGraphs: graphs };`);
    /* Keyboard: native Tab order from the skip link on Home, and a Tab wrap inside the overlay */
    await open(p, d, "#/home"); await E(p, "q('.skip').focus(); return true;"); const order = [await focusK(p) || "skip"];
    for (let i = 0; i < 8; i++) { await p.key("Tab"); order.push(await focusK(p)); }
    R.keyboard = { tabOrderFromTop: order };
    await p.key("k", 2); await sleep(120); R.keyboard.paletteFocus = await focusK(p); await p.key("Escape"); await sleep(80); R.keyboard.afterPaletteEsc = await focusK(p);
    if (d === "v0.0.1") { await open(p, d, "#/files/wiki"); await E(p, "q('[data-k=\"wc-add\"]').focus(); return true;"); await p.key("Enter"); await sleep(150); R.keyboard.ingestFocus = await focusK(p); for (let i = 0; i < 12; i++) await p.key("Tab"); R.keyboard.ingestFocusStaysInDialog = await E(p, "return !!D.activeElement.closest('.dialog');"); await p.key("Escape"); await sleep(80); R.keyboard.afterIngestEsc = await focusK(p); }
    out.results[`${d}@${w}`] = R; process.stdout.write(".");
    await p.close();
  }
} finally { await edge.close(); srv.close(); }
const json = arg("json"); if (json) writeFileSync(json, JSON.stringify(out, null, 1));
for (const [k, r] of Object.entries(out.results)) console.log(`\n${k}\n  report  ${JSON.stringify(r.report)}\n  cite    ${JSON.stringify(r.cite)}\n  scope   ${JSON.stringify(r.scope)}\n  keys    ${JSON.stringify(r.keyboard)}`);
