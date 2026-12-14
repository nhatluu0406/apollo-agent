#!/usr/bin/env node
/* Apollo v0 — browserless checks (Node 18+, no dependencies).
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
/* 2. render */
for (const lang of ["en", "vi"]) {
  const { view, A } = boot(lang); A.sim.reset(); A.submit({ text: A.journeys.landing.prompt, project: "lame" }); A.sim.tick(); A.sim.tick(); A.sim.tick();
  const routes = ["#/home", "#/chat", "#/chat/task_3001", "#/tasks/task_3001", "#/inbox", "#/agents", "#/agents/coder", "#/agents/coder/skills", "#/agents/coder/mcp", "#/agents/manager/memory", "#/agents/writer/budget", "#/agents/coder/activity", "#/skills", "#/skills/excel-cleanup", "#/skills/codex-patch", "#/skills?source=native", "#/mcp", "#/mcp/github", "#/usage",
    "#/files", "#/files/lame/" + encodeURIComponent("brief/menu-mua-dong.docx"), "#/files/lame/" + encodeURIComponent("finance/doanh-thu-2026.xlsx"), "#/files/lame/" + encodeURIComponent("brief/ke-hoach-ra-mat.pptx"), "#/files/lame/" + encodeURIComponent("legal/hop-dong-thue.pdf"), "#/files/lame/" + encodeURIComponent("brief/brand-guide.md"), "#/files/site/" + encodeURIComponent("src/lib/price.ts"),
    "#/knowledge", "#/knowledge/lame/brand", "#/knowledge/lame?tab=audit", "#/labs", "#/labs/lab_site", "#/labs/lab_site?tab=changes", "#/labs/lab_site?tab=preview", "#/labs/lab_site?tab=config", "#/schedules", "#/schedules?view=month", "#/schedules?view=agenda", "#/schedules?mode=list", "#/schedules/sch_audit", "#/knowledge/lame?tab=graph", "#/activity",
    "#/settings", "#/settings/general", "#/settings/accounts", "#/settings/runner", "#/settings/documents", "#/settings/channels", "#/settings/voice", "#/settings/storage", "#/settings/about", "#/welcome", "#/states", "#/chat/task_9999", "#/nope"];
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
console.log(`verify-node (v0): ${pass} of ${pass + fails.length} checks passed`);
fails.forEach((f) => console.log("  FAIL " + f));
process.exit(fails.length ? 1 : 0);
