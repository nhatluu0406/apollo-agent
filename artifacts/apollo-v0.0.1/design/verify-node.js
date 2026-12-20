#!/usr/bin/env node
/* Apollo v0.0.1 — browserless checks (Node 18+, no dependencies).
   1. Mock client: journeys, delegation, reassignment, quota, decisions, edits.
   2. Render: every route renders with one title, unique IDs, resolving links, no empty buttons, in EN and VI.
   3. i18n coverage: every T("…") literal has a Vietnamese entry. */
"use strict";
const fs = require("fs"), path = require("path"), vm = require("vm");
const DIR = __dirname; let pass = 0; const fails = [];
const ok = (n, c, d) => { if (c) pass++; else fails.push(n + (d ? " — " + d : "")); };
function boot(lang) {
  let hash = "#/home";
  const el = () => ({ innerHTML: "", className: "", classList: { toggle() {}, add() {}, remove() {} }, dataset: {}, addEventListener() {}, setAttribute() {}, appendChild() {}, focus() {}, style: {} });
  const els = { app: el(), layer: el(), toasts: el() };
  const store = () => { const m = {}; return { getItem: (k) => (k in m ? m[k] : null), setItem: (k, v) => { m[k] = String(v); }, removeItem: (k) => { delete m[k]; } }; };
  const ctx = { console, setTimeout: () => 0, setInterval: () => 0, URLSearchParams, CSS: { escape: (s) => s }, innerWidth: 1280, innerHeight: 900, matchMedia: () => ({ matches: false, addEventListener() {} }), addEventListener() {}, localStorage: store(), sessionStorage: store(), history: { replaceState: (a, b, h) => { hash = h; } } };
  ctx.window = ctx; ctx.globalThis = ctx;
  ctx.location = { get hash() { return hash; }, set hash(v) { hash = v; }, search: "?clock=manual&lang=" + lang };
  ctx.document = { getElementById: (id) => els[id] || el(), querySelector: (s) => (s === ".skip" ? el() : null), querySelectorAll: () => [], addEventListener() {}, activeElement: null, documentElement: { dataset: {} }, body: { dataset: {} }, createElement: el };
  vm.createContext(ctx);
  const html = fs.readFileSync(path.join(DIR, "index.html"), "utf8");
  for (const m of html.matchAll(/<script src="([^"]+)"/g)) vm.runInContext(fs.readFileSync(path.join(DIR, m[1]), "utf8"), ctx, { filename: m[1] });
  return { ctx, view: (h) => { hash = h; ctx.render(true); return els.app.innerHTML; }, A: ctx.__a0.A };
}

/* 1. client */
{
  const { A } = boot("en"); A.sim.reset();
  const r1 = A.submit({ text: A.journeys.landing.prompt, project: "lame", key: "k1" });
  ok("landing accepted", r1.ok && r1.id === "task_3001");
  ok("idempotent replay", A.submit({ text: A.journeys.landing.prompt, project: "lame", key: "k1" }).replay === true);
  A.sim.flush(); const t = A.task("task_3001");
  ok("landing succeeded", t.status === "succeeded", t.status);
  ok("4 steps, reviewer reassigned to writer", t.plan.length === 4 && t.plan[2].from === "reviewer" && t.plan[2].agent === "writer");
  ok("artifacts from 3 agents", new Set(t.artifacts.map((a) => a.agent)).size === 3);
  ok("lab created and idled", A.lab("lab_lame") && A.lab("lab_lame").status === "idle");
  ok("wiki revision bumped", A.S.wiki.lame.find((x) => x.id === "menu").rev === 4);
  ok("codex quota consumed", A.adapter("cli:codex").windows[0].used === 47);
  ok("deepseek spend recorded", t.cost > 0 && A.S.ledger.some((l) => l.task === t.id && l.unit === "USD"));
  ok("no decision for in-project work", !Object.values(A.S.decisions).some((d) => d.task === t.id));
  const r2 = A.submit({ text: A.journeys.fix.prompt, project: "site" }); A.sim.flush(); const t2 = A.task(r2.id);
  ok("direct task waits on T3 decision", t2.mode === "direct" && t2.status === "waiting" && A.S.decisions.dec_3002.status === "pending");
  ok("answer resumes", A.ops.answer("dec_3002", "push", "Inbox").ok); A.sim.flush();
  ok("direct task succeeded with PR", t2.status === "succeeded" && t2.artifacts.some((a) => a.name.startsWith("PR")));
  ok("second different answer refused", A.ops.answer("dec_3002", "skip").code === "decision_resolved");
  const r3 = A.submit({ text: A.journeys.quota.prompt, project: "site" }); A.sim.flush(); const t3 = A.task(r3.id);
  ok("quota → reassigned to researcher", t3.status === "succeeded" && t3.plan[0].from === "coder" && t3.plan[0].agent === "research" && A.adapter("cli:codex").windows[0].used === 100);
  const r4 = A.submit({ text: A.journeys.outside.prompt, project: "lame" }); A.sim.flush();
  ok("outside-project asks", A.task(r4.id).status === "waiting"); A.ops.answer("dec_3004", "deny"); A.sim.flush(); ok("deny path completes", A.task(r4.id).status === "succeeded");
  const r5 = A.submit({ text: "Hôm nay thời tiết thế nào?" }); A.sim.flush(); ok("quick question single step", A.task(r5.id).status === "succeeded" && A.task(r5.id).plan.length === 1);
  const r6 = A.submit({ text: "!research tóm tắt chương 2", project: "thesis" }); ok("! routes to agent", A.task(r6.id).mode === "direct" && A.task(r6.id).agent === "research");
  A.sim.runner("down"); ok("offline refuses submit", A.submit({ text: "x" }).code === "runner_unavailable"); A.sim.runner("up");
  const rev = A.ops.saveTopic("lame", "glossary", "Mới", true); ok("topic edit revision + notify", rev === 2 && A.S.notes[0].text.includes("Manager"));
  A.ops.restoreTopic("lame", "glossary", 1); ok("restore creates new revision", A.S.wiki.lame.find((x) => x.id === "glossary").rev === 3);
  A.ops.setSkill("coder", "excel-cleanup", "auto"); ok("skill state", A.agent("coder").skills.auto.includes("excel-cleanup"));
  ok("away summary present", A.S.away.items.length === 6 && !A.S.awayDismissed);
  A.ops.awayAction("aw4", "run"); ok("overdue report run from catch-up", A.S.events.find((e) => e.id === "ev_report").status === "done");
  A.ops.awayAction("aw5", "skip"); ok("price log skipped", A.S.events.find((e) => e.id === "ev_price").status === "skipped");
  A.ops.addEvent({ title: "X", agent: "writer", day: 6, start: 18, dur: 1, policy: "ask" }); ok("dated task added", A.S.events.some((e) => e.title === "X" && e.policy === "ask"));
  A.ops.eventAction("ev_deps", "move", { day: 3, start: 9.5 }); ok("event moved", A.S.events.find((e) => e.id === "ev_deps").day === 3);
}
/* 1b. v0.0.1 workspace and document operations */
{
  const { A, ctx } = boot("en"); A.sim.reset();
  ok("v001 storage key is separate", !/apollo-v0-state/.test(fs.readFileSync(path.join(DIR, "assets/client.js"), "utf8")));
  ok("workspace default", A.S.workspace.state === "ok" && /data\\workspace$/.test(A.S.workspace.root));
  ok("wiki and digest collections", A.S.files.wiki.length >= 5 && A.S.files.digest.length === 2 && A.collection("wiki").kind === "personal_files");
  const r = A.submit({ text: A.journeys.landing.prompt, project: "lame" }); A.sim.flush(); const t = A.task(r.id);
  const rep = A.file("lame", "reports/tom-tat-landing.md");
  ok("run report saved under its project with origin", rep && rep.rev === 1 && rep.origin.task === t.id);
  ok("result carries exact citations", t.result.cites.length === 2 && t.result.cites.every((c) => c.rev && c.span));
  ok("cited spans exist in the pinned revisions", t.result.cites.every((c) => { const f = A.fileAt(c.c, c.p, c.rev); return f && JSON.stringify(f.content).includes(c.span); }));
  ok("report artifact records its revision", t.artifacts.find((a) => a.path === "reports/tom-tat-landing.md").rev === 1);
  A.ops.saveFile("lame", "brief/brand-guide.md", "# x", false); ok("older cited revision stays readable", A.fileAt("lame", "brief/brand-guide.md", 4).rev === 4 && A.file("lame", "brief/brand-guide.md").rev === 5);
  ok("restore file as new revision", A.ops.restoreFile("lame", "brief/brand-guide.md", 3).rev === 6);
  A.ops.armConflict("wiki:lame/menu"); const c = A.ops.saveTopic("lame", "menu", "Bản sửa của mình", true, 3);
  ok("stale parent becomes a typed conflict", c && c.conflict === "wiki:lame/menu" && A.S.conflicts["wiki:lame/menu"].base === 3);
  ok("conflict keeps both sides", A.S.conflicts["wiki:lame/menu"].mine === "Bản sửa của mình" && A.S.wiki.lame.find((x) => x.id === "menu").rev === 5);
  const rr = A.ops.resolveConflict("wiki:lame/menu", "both"); ok("resolving creates a new revision", rr.ok && rr.rev === 6 && !A.S.conflicts["wiki:lame/menu"]);
  A.ops.armConflict("lame/brief/brand-guide.md"); ok("external edit conflict on a file", A.ops.saveFile("lame", "brief/brand-guide.md", "y", false, 6).conflict === "lame/brief/brand-guide.md");
  ok("discard keeps the current revision", A.ops.resolveConflict("lame/brief/brand-guide.md", "discard").kept === "draft");
  ok("unsupported URL is refused", A.ops.ingest("web").code === "destination_not_approved" && A.S.files.wiki.length === 5);
  const ig = A.ops.ingest("arxiv"); ok("approved URL saved as a pinned Wiki document", ig.ok && A.file("wiki", ig.path).rev === 1 && /pinned/.test(A.file("wiki", ig.path).meta.pin));
  ok("ingest replay is idempotent", A.ops.ingest("arxiv").replay === true);
  ok("promotion without a citation is refused", A.ops.promoteMemory("manager", "m1", "lame", "brand", null).code === "citation_required");
  const pr = A.ops.promoteMemory("manager", "m1", "lame", "brand", 0); ok("promotion creates a cited Knowledge revision", pr.ok && A.S.promoted.length === 1 && A.agent("manager").memory.some((m) => m.id === "m1"));
  A.ops.workspace("missing"); ok("missing workspace state", A.S.workspace.state === "missing"); A.ops.workspace("restore"); ok("restore from backup reconnects", A.S.workspace.state === "ok" && A.S.workspace.restored);
  A.ops.workspace("missing"); A.ops.workspace("new"); ok("new workspace keeps the old location", A.S.workspace.previous && A.S.workspace.state === "ok");
  A.ops.auditAction("au3", "refresh"); ok("audit refresh stages, not publishes", A.S.staged.decisions === true && A.S.wiki.lame.find((x) => x.id === "decisions").stale);
  ok("publish staged clears stale", A.ops.publishStaged("lame", "decisions") === 5 && !A.S.wiki.lame.find((x) => x.id === "decisions").stale);
  const items = vm.runInContext("paletteItems('')", ctx).concat(vm.runInContext("paletteItems('lessons')", ctx), vm.runInContext("paletteItems('Codex 5-hour')", ctx));
  const memTexts = A.S.agents.flatMap((a) => a.memory.map((m) => m.text)); ok("Agent Memory never appears in the palette", !items.some((x) => memTexts.includes(x.t)));
  ok("palette keeps Files and Knowledge apart", /Knowledge \(shared\)/.test(vm.runInContext("paletteItems('Thực đơn')", ctx).map((x) => x.g).join("|")) && /Files › Wiki/.test(vm.runInContext("paletteItems('ca-phe')", ctx).map((x) => x.g).join("|")) && /Project reports/.test(vm.runInContext("paletteItems('so-sanh')", ctx).map((x) => x.g).join("|")));
}
/* 1b. path reuse (D2.1 closeout): saved revision links and workspace tabs keep their document, not their old path */
{
  const P = "wikipedia/ca-phe-u-lanh.md", P2 = "wikipedia/cold-brew.md";
  /* Case 1, as reported: the old path is reused by notes/y-tuong-menu-tet.md (r4). */
  {
    const { A } = boot("en"); A.sim.reset(); const orig = A.file("wiki", P); const id0 = orig.id; const body0 = orig.content;
    const y = A.file("wiki", "notes/y-tuong-menu-tet.md");
    ok("reuse: exact lookup before reuse", A.fileAt("wiki", P, 3, id0) && A.fileAt("wiki", P, 3, id0).id === id0);
    ok("reuse: rename keeps the ID", A.ops.fsRename({ id: id0 }, "cold-brew.md").ok && A.fs.byId(id0).path === P2);
    ok("reuse: move then rename into the old path", A.ops.fsMove([{ id: y.id }], "wiki", "wikipedia").ok && A.ops.fsRename({ id: y.id }, "ca-phe-u-lanh.md").ok && A.file("wiki", P).id === y.id);
    const f = A.fileAt("wiki", P, 3, id0); ok("reuse: doc ID + r3 still resolves the original after reuse", f && f.id === id0 && f.content === body0, f && f.id);
    ok("reuse: the live path opens its new occupant", A.fileAt("wiki", P).id === y.id);
  }
  /* Case 2: the replacement (documents/ke-hoach-khai-truong.md) is also at r3, so path + rev alone would return the wrong content. */
  for (const lang of ["en", "vi"]) {
    const { A, ctx, view } = boot(lang); A.sim.reset(); const run = (js) => vm.runInContext(js, ctx);
    const orig = A.file("wiki", P); const id0 = orig.id; const body0 = orig.content; const cite = orig.cites[0];
    const link = run(`citeHref(${JSON.stringify(cite)})`);
    ok(`[${lang}] reuse: saved citation link carries the document ID`, link.includes("doc=" + id0) && link.includes("rev=3"), link);
    run(`G.tabs = {}; G.ptab = {}; openDoc(ptask("new"), { c: "wiki", p: ${JSON.stringify(P)}, rev: 3, hl: "1:8", n: 0 }, true)`);
    const k = A.file("lame", "documents/ke-hoach-khai-truong.md"); const bodyK = k.content; const idK = k.id;
    A.ops.fsRename({ id: id0 }, "cold-brew.md"); A.ops.fsMove([{ id: idK }], "wiki", "wikipedia"); A.ops.fsRename({ id: idK }, "ca-phe-u-lanh.md");
    ok(`[${lang}] reuse: replacement holds the old path at an overlapping r3`, A.file("wiki", P).id === idK && A.file("wiki", P).rev === 3);
    const viaLink = A.fileAt("wiki", P, 3, id0); ok(`[${lang}] reuse: link lookup compares identity and content`, viaLink.id === id0 && viaLink.content === body0 && viaLink.content !== bodyK);
    const page = view(link); ok(`[${lang}] reuse: saved link renders the original document`, page.includes(id0) && page.includes("cold-brew.md") && page.includes('data-k="fv-moved"') && !page.includes("Thảo Điền"), page.length);
    const plain = view("#/files/wiki/" + encodeURIComponent(P)); ok(`[${lang}] reuse: ordinary navigation opens the new occupant`, plain.includes("Thảo Điền") && !plain.includes('data-k="fv-moved"'));
    const tab0 = run(`docBody(ptask("new"), docTabs(ptask("new"))[0], 0)`);
    ok(`[${lang}] reuse: open tab keeps its document and revision`, run(`docTabs(ptask("new"))[0].id`) === id0 && tab0.includes("cold-brew.md") && !tab0.includes("Thảo Điền") && /r3/.test(tab0));
    ok(`[${lang}] reuse: tab label follows the document`, run(`tabName(ptask("new"), docTabs(ptask("new"))[0])`) === "cold-brew.md");
    const i2 = run(`openDoc(ptask("new"), { c: "wiki", p: ${JSON.stringify(P)}, rev: 3 }, true)`);
    ok(`[${lang}] reuse: the occupant at r3 opens as a separate tab`, i2 === 1 && run(`docTabs(ptask("new"))[1].id`) === idK && run(`docBody(ptask("new"), docTabs(ptask("new"))[1], 1)`).includes("Thảo Điền"));
    run(`G.ptab.new = "d0"; document.querySelector = () => null`);
    run(`actions["tab-close"]({ dataset: { id: "new", i: "1" } })`);
    ok(`[${lang}] close inactive tab keeps the current tab and citation`, run(`G.ptab.new`) === "d0" && run(`docTabs(ptask("new")).length`) === 1 && run(`docTabs(ptask("new"))[0].hl`) === "1:8");
  }
}
/* 2. render */
for (const lang of ["en", "vi"]) {
  const { view, A } = boot(lang); A.sim.reset(); A.submit({ text: A.journeys.landing.prompt, project: "lame" }); A.sim.tick(); A.sim.tick(); A.sim.tick();
  const routes = ["#/home", "#/chat", "#/chat/task_3001", "#/tasks/task_3001", "#/inbox", "#/agents", "#/agents/coder", "#/agents/coder/skills", "#/agents/coder/mcp", "#/agents/manager/memory", "#/agents/writer/budget", "#/agents/coder/activity", "#/skills", "#/skills/excel-cleanup", "#/skills/codex-patch", "#/skills?source=native", "#/mcp", "#/mcp/github", "#/usage",
    "#/files", "#/files/lame/" + encodeURIComponent("brief/menu-mua-dong.docx"), "#/files/lame/" + encodeURIComponent("finance/doanh-thu-2026.xlsx"), "#/files/lame/" + encodeURIComponent("brief/ke-hoach-ra-mat.pptx"), "#/files/lame/" + encodeURIComponent("legal/hop-dong-thue.pdf"), "#/files/lame/" + encodeURIComponent("brief/brand-guide.md"), "#/files/site/" + encodeURIComponent("src/lib/price.ts"),
    "#/knowledge", "#/knowledge/lame/brand", "#/knowledge/lame?tab=audit", "#/labs", "#/labs/lab_site", "#/labs/lab_site?tab=changes", "#/labs/lab_site?tab=preview", "#/labs/lab_site?tab=config", "#/schedules", "#/schedules?view=month", "#/schedules?view=agenda", "#/schedules?mode=list", "#/schedules/sch_audit", "#/knowledge/lame?tab=graph", "#/activity",
    "#/settings", "#/settings/general", "#/settings/accounts", "#/settings/runner", "#/settings/documents", "#/settings/channels", "#/settings/voice", "#/settings/storage", "#/settings/about", "#/welcome", "#/states", "#/chat/task_9999", "#/nope",
    "#/files/wiki", "#/files/digest", "#/files/lame", "#/files/wiki?dir=clippings", "#/files/digest?dir=" + encodeURIComponent("archive/2025/11") + "&q=11-0", "#/files/lame?dir=%40source", "#/files/trash", "#/files/wiki/" + encodeURIComponent("wikipedia/ca-phe-u-lanh.md"), "#/files/wiki/" + encodeURIComponent("00-index.md"), "#/files/digest/" + encodeURIComponent("2026-12-20-hacker-news.md"),
    "#/files/lame/" + encodeURIComponent("reports/so-sanh-gia-q4.md") + "?rev=1", "#/files/lame/" + encodeURIComponent("brief/menu-mua-dong.docx") + "?rev=2&hl=" + encodeURIComponent("Cold brew cam sả") + "&from=task_3001", "#/files?tab=graph", "#/files/nope",
    "#/knowledge/thesis/framework", "#/knowledge/lame/menu?rev=2", "#/welcome?ws=denied", "#/welcome?ws=existing", "#/welcome/recover", "#/chat/task_3001?tab=" + encodeURIComponent("lame:brief/menu-mua-dong.docx@2")];
  A.sim.flush(); A.submit({ text: A.journeys.fix.prompt, project: "site" }); A.sim.flush();
  routes.concat(["#/inbox/dec_3002", "#/chat/task_3002"]).forEach((h) => {
    const out = view(h);
    ok(`[${lang}] render ${h}`, !/Something went wrong|Đã xảy ra lỗi/.test(out) && (out.match(/data-title/g) || []).length === 1, (out.match(/class="sub">([^<]*)/) || [])[1] + " titles=" + (out.match(/data-title/g) || []).length);
    const ids = [...out.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1]); const dup = ids.filter((x, i) => ids.indexOf(x) !== i); ok(`[${lang}] unique ids ${h}`, !dup.length, dup.join());
    ok(`[${lang}] no empty buttons ${h}`, ![...out.matchAll(/<button([^>]*)>\s*<\/button>/g)].length);
    const known = ["home", "chat", "tasks", "inbox", "agents", "skills", "mcp", "usage", "files", "knowledge", "labs", "schedules", "activity", "settings", "welcome", "states"];
    const bad = [...out.matchAll(/href="#\/([^"?/]*)/g)].map((m) => m[1]).filter((n) => n && !known.includes(n)); ok(`[${lang}] links ${h}`, !bad.length, bad.join());
  });
}
/* 3. i18n coverage */
{
  const { ctx } = boot("vi"); const src = fs.readdirSync(path.join(DIR, "assets")).filter((f) => f.endsWith(".js")).map((f) => fs.readFileSync(path.join(DIR, "assets", f), "utf8")).join("\n");
  const keys = [...new Set([...src.matchAll(/\bT\("((?:[^"\\]|\\.)*)"\)/g)].map((m) => m[1]))];
  const miss = keys.filter((k) => !(k in vm.runInContext("VI", ctx)) && !/^[A-Z][a-z]+ [A-Z]$/.test(k));
  ok("i18n: every literal has Vietnamese", !miss.length, miss.length + " missing: " + miss.slice(0, 12).join(" | "));
}
console.log(`verify-node (v0.0.1): ${pass} of ${pass + fails.length} checks passed`);
fails.forEach((f) => console.log("  FAIL " + f));
process.exit(fails.length ? 1 : 0);
