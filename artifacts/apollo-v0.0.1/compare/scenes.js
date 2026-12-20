/* Paired scenes for the D2.1 side-by-side comparison. `a` is the v0.0.0 screen, `b` the v0.0.1 screen.
   New screens have no `a`; `near` names the closest original screen. Steps run inside each design's window. */
"use strict";
const go = (h) => async (w, X) => { X.go(h); };
const click = (sel) => async (w) => { const el = w.document.querySelector(sel); if (!el) throw new Error("missing " + sel); el.focus(); el.click(); };
const landing = async (w, X) => { X.A.sim.reset(); X.A.submit({ text: X.A.journeys.landing.prompt, project: "lame" }); X.A.sim.flush(); X.go("#/chat/task_3001"); };
const fixDecision = async (w, X) => { X.A.sim.reset(); X.A.submit({ text: X.A.journeys.fix.prompt, project: "site" }); X.A.sim.flush(); X.go("#/inbox/dec_3002"); };
const state = (id, h) => async (w, X) => { X.applyState(id, h); };
const wait = (ms) => async () => new Promise((r) => setTimeout(r, ms));
const R = (route, prep, start) => ({ route, prep, start });
const SCENES = [
  { id: "home", title: "Home", a: R("#/home"), b: R("#/home") },
  { id: "result", title: "Chat result (J1)", a: R("#/chat/task_3001", [landing]), b: R("#/chat/task_3001", [landing]) },
  { id: "cite", title: "Check a citation beside Chat", a: R("#/chat/task_3001 → source in panel", [landing, click('[data-act="open-art"][data-path]')]), b: R("#/chat/task_3001 → [1]", [landing, click('[data-act="open-cite"][data-n="0"]')]) },
  { id: "files", title: "Files entry", a: R("#/files"), b: R("#/files") },
  { id: "report", title: "Project report", a: R("#/files/lame/reports%2Fphan-hoi-thang-11.md"), b: R("#/files/lame/reports%2Fphan-hoi-thang-11.md") },
  { id: "wiki", title: "Personal Wiki article", near: R("#/knowledge/lame/menu"), b: R("#/files/wiki/wikipedia%2Fca-phe-u-lanh.md") },
  { id: "knowledge", title: "Knowledge topic", a: R("#/knowledge/lame/menu"), b: R("#/knowledge/lame/menu") },
  { id: "kgraph", title: "Knowledge graph", a: R("#/knowledge/lame?tab=graph"), b: R("#/knowledge/lame?tab=graph") },
  { id: "fgraph", title: "Files graph", near: R("#/knowledge/lame?tab=graph"), b: R("#/files?tab=graph") },
  { id: "welcome", title: "First use", a: R("#/welcome"), b: R("#/welcome") },
  { id: "recover", title: "Workspace recovery", near: R("#/welcome"), b: R("#/welcome/recover", [state("w-missing", "#/welcome/recover")]) },
  { id: "ingest", title: "URL: open versus save", near: R("#/files"), b: R("#/files/wiki → Add to Wiki", [go("#/files/wiki"), click('[data-k="wc-add"]'), click('[data-k="ig-ex-arxiv"]')], "#/files/wiki") },
  { id: "memory", title: "Agent Memory", a: R("#/agents/manager/memory"), b: R("#/agents/manager/memory") },
  { id: "promote", title: "Promote memory to Knowledge", near: R("#/agents/manager/memory"), b: R("#/agents/manager/memory → Promote", [click('[data-k="mp-m1"]')], "#/agents/manager/memory") },
  { id: "audit", title: "Knowledge audit", a: R("#/knowledge/lame?tab=audit"), b: R("#/knowledge/lame?tab=audit") },
  { id: "conflict", title: "Edit conflict recovery", near: R("#/knowledge/lame/menu → Edit", [click('[data-k="ed-start"]')], "#/knowledge/lame/menu"), b: R("#/knowledge/lame/menu → Save conflict", [state("d-conflict-k", "#/knowledge/lame/menu"), click('[data-k="ed-save"]')], "#/knowledge/lame/menu") },
  { id: "denied", title: "Knowledge hidden from runs", a: R("#/knowledge/thesis/framework"), b: R("#/knowledge/thesis/framework") },
  { id: "inbox", title: "Decision in Inbox (J2)", a: R("#/inbox/dec_3002", [fixDecision]), b: R("#/inbox/dec_3002", [fixDecision]) },
  { id: "empty", title: "Empty Inbox", a: R("#/inbox"), b: R("#/inbox") },
  { id: "offline", title: "Runner offline", a: R("#/home", [async (w, X) => X.A.sim.runner("down")]), b: R("#/home", [async (w, X) => X.A.sim.runner("down")]) },
  { id: "schedules", title: "Schedules week", a: R("#/schedules?view=week"), b: R("#/schedules?view=week") },
  { id: "agents", title: "Agents", a: R("#/agents"), b: R("#/agents") },
  { id: "storage", title: "Settings › Storage", a: R("#/settings/storage"), b: R("#/settings/storage") },
  { id: "lab", title: "Lab diff", a: R("#/labs/lab_site?tab=changes"), b: R("#/labs/lab_site?tab=changes") },
  { id: "explorer-big", title: "Explorer: large folder (windowed)", near: R("#/files/lame"), b: R("#/files/wiki?dir=clippings") },
  { id: "explorer-deep", title: "Explorer: deep folder search", near: R("#/files"), b: R("#/files/digest?dir=archive%2F2025%2F11&q=11-0") },
  { id: "explorer-denied", title: "Explorer: source folder is read-only", near: R("#/files/lame"), b: R("#/files/lame?dir=%40source", [state("x-denied", "#/files/lame?dir=%40source"), wait(250)]) },
  { id: "name-conflict", title: "Rename: name already taken", near: R("#/files/lame"), b: R("#/files/wiki?dir=clippings", [state("x-conflict", "#/files/wiki?dir=clippings"), wait(250)]) },
  { id: "move", title: "Move to another folder", near: R("#/files/lame"), b: R("#/files/wiki?dir=clippings", [state("x-move", "#/files/wiki?dir=clippings"), wait(250)]) },
  { id: "trash", title: "Trash and restore", near: R("#/files"), b: R("#/files/trash", [state("x-trash", "#/files/trash"), wait(250)]) },
  { id: "moved-link", title: "Opened from an old link", near: R("#/files/wiki/wikipedia%2Fca-phe-u-lanh.md"), b: R("#/files/wiki?dir=clippings", [state("x-moved", "#/files/wiki?dir=clippings"), wait(250)]) },
  { id: "panel-empty", title: "Workspace panel: nothing open", near: R("#/chat"), b: R("#/chat", [state("p-empty", "#/chat"), wait(250)]) },
  { id: "picker", title: "Open a file in a new tab", near: R("#/chat"), b: R("#/chat", [state("p-picker", "#/chat"), wait(250)]) },
  { id: "panel-tabs", title: "Two files and a citation in tabs", a: R("#/chat/task_3001 → source in panel", [landing, click('[data-act="open-art"][data-path]')]), b: R("#/chat/task_3001", [state("p-tabs", "#/chat/task_3001"), wait(250)]) }
];
if (typeof module !== "undefined") module.exports = { SCENES };
