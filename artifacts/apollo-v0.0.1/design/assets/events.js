/* Apollo v0.0.1 — actions, keyboard, composer behaviour and boot. */
"use strict";
VIEWS = { home: vHome, chat: vChat, tasks: vTask, inbox: vInbox, agents: vAgents, skills: vSkills, mcp: vMcp, usage: vUsage, files: vFiles, knowledge: vKnowledge, labs: vLabs, schedules: vSchedules, activity: vActivity, settings: vSettings, welcome: vWelcome, states: vStates };

function focusInput(key) { const t = document.querySelector(`textarea[data-input="${CSS.escape(key)}"]`) || document.querySelector("textarea[data-input]"); if (t) { t.focus(); const n = t.value.length; t.setSelectionRange(n, n); } }
function keyOf(k) { G.n += 1; return "gui-" + G.n; }
function sendFrom(key) {
  const text = (G.drafts[key] || "").trim(); if (!text) return;
  if (key.startsWith("task:")) { const t = A.task(key.slice(5)); t.feed.push({ k: "user", text, attach: G.atts[key] || [], at: A.now() }); t.feed.push({ k: "event", text: T("Follow-up noted. In the real app the Manager replans or answers here."), at: A.now() }); G.drafts[key] = ""; G.atts[key] = []; saveG(); A.ops.updateAgent("manager", {}); return; }
  const res = A.submit({ text, project: G.project, attach: G.atts[key] || [], agentId: G.agent, key: G.keys && G.keys[key] });
  if (!res.ok) { toast(res.message); return; }
  G.drafts[key] = ""; G.atts[key] = []; saveG();
  go("#/chat/" + res.id);
}
function applyState(id, href) {
  const fresh = ["j-landing", "j-fix", "j-quota", "j-outside", "s-offline"];
  if (fresh.includes(id)) A.sim.reset();
  if (A.S.runner !== "up" && id !== "s-offline") A.sim.runner("up");
  const J = A.journeys; const set = (k) => { G.drafts.home = J[k].prompt; G.atts.home = []; G.project = J[k].project; G.agent = "auto"; };
  if (id === "j-landing") set("landing");
  if (id === "j-fix") set("fix");
  if (id === "j-quota") { set("quota"); }
  if (id === "j-outside") set("outside");
  if (id === "j-voice") { G.drafts.home = ""; setTimeout(() => { const b = document.querySelector('[data-act="rec-start"]'); if (b) b.click(); }, 50); }
  if (id === "s-offline") A.sim.runner("down");
  if (id === "s-quota") A.sim.exhaustCodex();
  if (id === "s-loading") { ui.loading = "#/home"; setTimeout(() => { ui.loading = null; render(true); }, 1000); }
  /* v0.0.1 states */
  ui.wikiEmpty = id === "d-wiki-empty"; if (A.S.revoked) A.S.revoked = null;
  if (id === "w-setup" || id === "w-denied" || id === "w-existing") { ui.wsDone = false; ui.wsPick = id === "w-setup" ? "default" : "picked"; }
  if (id === "w-missing") A.ops.workspace("missing");
  if (id === "d-cite") { A.sim.reset(); A.submit({ text: A.journeys.landing.prompt, project: "lame" }); A.sim.flush(); G.tabs = {}; G.ptab = {}; }
  if (id === "d-ingest") { setTimeout(() => actions["ingest-open"](), 60); }
  if (id === "d-file-denied") A.S.revoked = { thesis: true };
  if (id === "d-conflict-k") { A.ops.armConflict("wiki:lame/menu"); ui.edit["wiki:lame/menu"] = A.S.wiki.lame.find((x) => x.id === "menu").body + "\n\nThêm: món mới phục vụ từ 7:00."; }
  if (id === "d-conflict-f") { A.ops.armConflict("lame/brief/brand-guide.md"); ui.edit["lame/brief/brand-guide.md"] = A.file("lame", "brief/brand-guide.md").content + "\n\nThêm màu phụ: cam đất."; }
  if (id === "d-offline-edit") { ui.edit["lame/documents/ke-hoach-khai-truong.md"] = A.file("lame", "documents/ke-hoach-khai-truong.md").content + "\n- Mời 20 khách quen chạy thử."; A.sim.runner("down"); }
  /* v0.0.1 Explorer and workspace tab states */
  const later = (fn) => setTimeout(fn, 80); const firstFiles = () => XV.items.filter((x) => x.kind === "file");
  if (id === "x-denied") later(() => actions.xnew({ dataset: { k: "x-new" } }));
  if (id === "x-conflict") later(() => { const [a, b] = firstFiles(); xNavSel(xKey(a)); render(); actions.xrename({ dataset: { k: "x-rename" } }); document.getElementById("xn-name").value = A.fs.nameOf(b.e.path); actions["xn-save"](); });
  if (id === "x-move") later(() => { const [a] = firstFiles(); xNavSel(xKey(a)); render(); actions.xmove({ dataset: { k: "x-move" } }); });
  if (id === "x-trash" && !A.fs.trash().length) { const e = A.fs.list("wiki", "clippings").files[0]; A.ops.fsTrash([{ id: e.id }]); }
  if (id === "x-moved") { const e = A.fs.list("wiki", "clippings").files[2]; const old = e.path; A.ops.fsMove([{ id: e.id }], "wiki", "reference"); href = "#/files/wiki/" + enc(old); }
  if (id === "p-empty" || id === "p-picker") { G.panelNew = true; if (id === "p-picker") later(() => document.querySelector('[data-k="wp-add"]').click()); }
  if (id === "p-tabs") { A.sim.reset(); A.submit({ text: A.journeys.landing.prompt, project: "lame" }); A.sim.flush(); G.tabs = {}; G.ptab = {}; G.panel = true; const t = ptask("task_3001");
    openDoc(t, { c: "lame", p: "documents/ke-hoach-khai-truong.md" }, true); openDoc(t, { c: "lame", p: "brief/brand-guide.md" }, true); later(() => { const b = document.querySelector('[data-act="open-cite"][data-n="0"]'); if (b) b.click(); }); }
  saveG(); go(href);
}

const actions = {
  nav: (el) => go(el.dataset.h),
  suggest: (el) => { const j = A.journeys[el.dataset.j]; const where = el.dataset.where; G.drafts[where] = j.prompt; G.atts[where] = []; G.project = j.project; saveG(); render(); focusInput(where); },
  send: (el) => sendFrom(el.dataset.key),
  stop: (el) => { const r = A.ops.stop(el.dataset.id); if (r.ok) toast(T("Stopped · outputs so far are kept")); },
  answer: (el) => { const r = A.ops.answer(el.dataset.id, el.dataset.opt, el.dataset.via); if (!r.ok) { toast(r.message || r.code); return; } ui.restore = `dh-${el.dataset.id}-${el.dataset.via}`; render(); },
  "att-remove": (el) => { const k = el.dataset.key; G.atts[k].splice(Number(el.dataset.i), 1); saveG(); ui.restore = "in-" + k; render(); },
  "attach-menu": (el) => { const k = el.dataset.key; const fs = (A.S.files[G.project] || []).slice(0, 6);
    openMenu(el, T("Attach files"), [{ t: T("From this computer…"), icon: "upload", fn: () => toast(T("Opens the Windows file picker (fixture). Drag and drop also works.")) }, { sep: true }].concat(fs.map((f) => ({ html: `${fi(f.type)}<span class="ell">${esc(f.path)}</span>`, fn: () => { (G.atts[k] = G.atts[k] || []).push(f.path); saveG(); ui.restore = "in-" + k; render(); } })))); },
  "agent-menu": (el) => openMenu(el, T("Agent"), [{ t: T("Auto · Manager plans and routes"), check: G.agent === "auto", fn: () => { G.agent = "auto"; saveG(); render(); } }, { sep: true }].concat(A.S.agents.filter((a) => a.id !== "manager").map((a) => ({ html: `${av(a, "sm")}<span>${esc(a.name)}</span><span class="xs faint">${esc(adapterName(a.adapter))}</span>`, check: G.agent === a.id, fn: () => { G.agent = a.id; saveG(); render(); } })))),
  "project-menu": (el) => openMenu(el, T("Project"), A.projects.map((p) => ({ t: p.name, check: G.project === p.id, fn: () => { G.project = p.id; saveG(); render(); } })).concat([{ t: T("No project · Personal"), check: !G.project, fn: () => { G.project = null; saveG(); render(); } }])),
  "menu-pick": (el) => { const it = ui.menu.items[Number(el.dataset.i)]; closeLayer(); if (it.fn) it.fn(); },
  "rec-start": (el) => { ui.rec = { key: el.dataset.key, t0: Date.now() }; render(); ui.restore = null; const s = document.querySelector('[data-k="rec-stop"]'); if (s) s.focus(); },
  "rec-cancel": () => { const k = ui.rec.key; ui.rec = null; ui.restore = "mic-" + k; render(); },
  "rec-stop": () => { const k = ui.rec.key; ui.rec = null; G.drafts[k] = ((G.drafts[k] || "") + " Tóm tắt giúp mình doanh thu tháng 11 của ba chi nhánh và so sánh với tháng 10.").trim(); saveG(); ui.notice = { text: T("Transcribed locally (preview fixture). Review the text, then send. Local STT is planned."), kind: "info" }; ui.restore = "in-" + k; render(); },
  "pop-pick": (el) => pickPop(Number(el.dataset.i)),
  panel: () => { if (route().name === "chat" && !route().a) return actions["panel-new"](); G.panel = G.panel === false; saveG(); render(); },
  "panel-new": () => { G.panelNew = G.panelNew !== true; saveG(); ui.restore = G.panelNew ? (docTabs(ptask("new")).length ? "ptab-" + (G.ptab.new || "d0") : "wp-empty-open") : "panel-toggle"; render(); },
  ptab: (el) => { G.ptab[el.dataset.id] = el.dataset.tab; ui.tabOpener = ui.tabOpener || null; saveG(); ui.restore = "ptab-" + el.dataset.tab; render(); },
  "sel-art": (el) => { G.sel[el.dataset.id] = Number(el.dataset.i); saveG(); ui.restore = el.dataset.k; render(); },
  "open-art": (el) => { const t = A.task(el.dataset.id); let i;
    if (el.dataset.path) { const f = A.file(t.project, el.dataset.path); i = openDoc(t, { c: t.project, p: el.dataset.path, id: f ? f.id : undefined, rev: f ? f.rev : null }); }
    else { const a = t.artifacts[Number(el.dataset.i)]; i = a.rev ? openDoc(t, { c: t.project, p: a.path, id: a.id, rev: a.rev }) : openDoc(t, { art: Number(el.dataset.i) }); }
    ui.tabOpener = el.dataset.k; ui.restore = "ptab-d" + i; render(); },
  "open-cite": (el) => { const t = A.task(el.dataset.id); const n = Number(el.dataset.n); const c = t.result.cites[n]; const i = openDoc(t, { c: c.c, p: c.p, id: c.id, rev: c.rev, hl: c.span, n }); ui.tabOpener = el.dataset.k; ui.restore = "ptab-d" + i; render(); },
  /* Closing an inactive tab keeps the current tab, its revision and its highlighted citation; only closing the current tab moves to a neighbour. */
  "tab-close": (el) => { const t = ptask(el.dataset.id); const tabs = docTabs(t); const i = Number(el.dataset.i); const cur = G.ptab[t.id]; const ci = /^d\d+$/.test(cur || "") ? Number(cur.slice(1)) : -1; tabs.splice(i, 1);
    if (ci === i) G.ptab[t.id] = tabs.length ? "d" + Math.min(i, tabs.length - 1) : t.isNew ? null : "outputs"; else if (ci > i) G.ptab[t.id] = "d" + (ci - 1);
    saveG(); if (!t.isNew && ci === i) try { history.replaceState(null, "", "#/chat/" + t.id); } catch (e) {} ui.restore = G.ptab[t.id] ? "ptab-" + G.ptab[t.id] : "wp-add"; render(); },
  "tab-current": (el) => { const t = ptask(el.dataset.id); const d = docTabs(t)[Number(el.dataset.i)]; const cur = tabDoc(d); if (!cur) return; const i = openDoc(t, { c: cur.c, p: cur.path, id: cur.id, rev: cur.rev }, t.isNew); ui.restore = "ptab-d" + i; render(); },
  "panel-back": () => { const r = route(); G.panel = false; if (!r.a) G.panelNew = false; saveG(); try { history.replaceState(null, "", r.a ? "#/chat/" + r.a : "#/chat"); } catch (e) {} const opEl = ui.tabOpener && document.querySelector(`[data-k="${CSS.escape(ui.tabOpener)}"]`); ui.restore = opEl && !opEl.closest(".wpanel") ? ui.tabOpener : "panel-toggle"; render(); },
  "use-in-followup": (el) => { const k = "task:" + el.dataset.id; (G.atts[k] = G.atts[k] || []).push(el.dataset.path); saveG(); if (W() < 1280) G.panel = false; ui.restore = "in-" + k; render(); toast(T("Attached to your follow-up")); },
  ext: (el) => toast(T("Opens in your default browser. Apollo does not fetch or save the page.") + " " + el.dataset.url.replace(/^https?:\/\//, "").slice(0, 48)),
  "ingest-open": (el) => { ui.overlay = "ingest"; ui.ingest = null; ui.ingestUrl = ""; ui.opener = el && el.dataset ? el.dataset.k : ui.opener; renderLayer(); const i = document.getElementById("ig-url"); if (i) i.focus(); },
  "ingest-pick": (el) => { const g = D.ingest.find((x) => x.id === el.dataset.id); ui.ingest = g.id; ui.ingestUrl = g.url; renderLayer(); const b = document.querySelector(g.ok ? '[data-k="ig-save"]' : '[data-k="ig-open"]'); if (b) b.focus(); },
  "ingest-save": () => { const r = A.ops.ingest(ui.ingest); closeLayer(false); if (r.ok) { ui.notice = { text: `${T("Saved to Wiki as r1 · evidence pinned · one request made")}`, kind: "ok" }; ui.keepNotice = true; go("#/files/wiki/" + enc(r.path)); setTimeout(() => { ui.keepNotice = false; }, 0); } },
  "promote-open": (el) => { ui.overlay = "promote"; ui.promote = { agent: el.dataset.id, mid: el.dataset.mid, topic: null, cite: null }; ui.opener = el.dataset.k; renderLayer(); const s = document.getElementById("pm-topic"); if (s) s.focus(); },
  "promote-save": (el) => { const p = ui.promote; if (!p.topic || p.cite == null) { p.err = true; renderLayer(); return; } const r = A.ops.promoteMemory(p.agent, p.mid, el.dataset.pid, p.topic, p.cite); if (!r.ok) { p.err = true; renderLayer(); return; } closeLayer(); toast(`${T("Promoted to Knowledge as")} r${r.rev}`); },
  "conflict-resolve": (el) => { const r = A.ops.resolveConflict(el.dataset.key, el.dataset.v); const key = el.dataset.key; if (el.dataset.v === "discard") { ui.restore = "ed-area"; } else { delete ui.edit[key]; ui.notice = { text: `${T("Saved as revision")} r${r.rev} · ${T("both earlier revisions kept")}`, kind: "ok" }; ui.restore = "ed-start"; } render(); },
  "audit-act": (el) => { A.ops.auditAction(el.dataset.id, el.dataset.v); if (el.dataset.v === "refresh") toast(T("Refresh staged for review · nothing published yet")); },
  "publish-staged": (el) => { const rev = A.ops.publishStaged(el.dataset.p, el.dataset.id); ui.notice = { text: `${T("Published")} r${rev}`, kind: "ok" }; render(); },
  "discard-staged": (el) => { delete A.S.staged[el.dataset.id]; A.ops.updateAgent("manager", {}); toast(T("Staged revision discarded")); },
  "file-restore": (el) => { const r = A.ops.restoreFile(el.dataset.c, el.dataset.path, Number(el.dataset.rev)); if (r.ok) { ui.notice = { text: `${T("Restored as a new revision")} r${r.rev}`, kind: "ok" }; ui.keepNotice = true; go("#/files/" + el.dataset.c + "/" + enc(el.dataset.path)); setTimeout(() => { ui.keepNotice = false; }, 0); } },
  "ws-pick": (el) => { ui.wsPick = el.value; ui.restore = el.dataset.k; render(); },
  "ws-check": () => toast(T("Still not writable. Choose another folder.")),
  "ws-use": () => { A.ops.workspace(ui.wsPick === "picked" ? "picked" : "default"); ui.wsDone = true; render(); },
  "ws-recover": (el) => { const v = el.dataset.v; const w = A.ops.workspace(v); if (v === "retry") toast(T("Still not found at the last location.")); else { ui.restore = "rc-open"; render(); } },
  "ws-simulate-missing": () => { A.ops.workspace("missing"); },
  mini: () => { prefs.mini = !prefs.mini; savePrefs(); render(); },
  palette: (el) => { ui.overlay = "palette"; ui.pq = ""; ui.pi = 0; ui.opener = el ? el.dataset.k : null; renderLayer(); document.getElementById("pal").focus(); },
  "pal-go": (el) => { const h = el.dataset.h; closeLayer(false); if (h === "shortcuts") actions.shortcuts(); else if (h === "ingest") actions["ingest-open"](); else go(h); },
  shortcuts: () => { ui.overlay = "shortcuts"; renderLayer(); const b = document.querySelector('[data-k="sc-close"]'); if (b) b.focus(); },
  notes: (el) => { ui.drawer = ui.drawer === "notes" ? null : "notes"; ui.opener = "top-notes"; renderLayer(); const b = document.querySelector('[data-k="nt-close"]'); if (b) b.focus(); },
  "notes-read": () => { A.ops.readNotes(); renderLayer(); },
  "overlay-x": (el, e) => { if (e.target === el) closeLayer(); },
  "overlay-close": () => closeLayer(),
  "overlay-close-nav": () => { ui.drawer = null; renderLayer(); },
  lang: () => { prefs.lang = prefs.lang === "en" ? "vi" : "en"; savePrefs(); applyPrefs(); render(); },
  theme: (el) => openMenu(el, T("Theme"), [["system", "System", "monitor"], ["light", "Light", "sun"], ["dark", "Dark", "moon"]].map(([v, l, i]) => ({ t: T(l), icon: i, check: prefs.theme === v, fn: () => { prefs.theme = v; savePrefs(); applyPrefs(); ui.restore = "top-theme"; render(); } }))),
  pref: (el) => { prefs[el.dataset.p] = el.dataset.v; savePrefs(); applyPrefs(); render(); },
  "pref-motion": (el) => { prefs.motion = el.checked ? "reduce" : "system"; savePrefs(); applyPrefs(); },
  reconnect: () => { A.sim.runner("up"); ui.notice = { text: T("Reconnected · replayed missed events. Nothing was resubmitted."), kind: "ok" }; render(); },
  "sim-offline": () => A.sim.runner("down"),
  "notice-x": () => { ui.notice = null; render(); },
  toast: (el) => toast(el.dataset.msg),
  reset: () => { A.sim.reset(); G.drafts = {}; G.atts = {}; G.sel = {}; G.ptab = {}; saveG(); ui.edit = {}; toast(T("Demo data reset")); render(true); },
  state: (el) => applyState(el.dataset.s, el.dataset.h),
  "new-agent": (el) => { ui.overlay = "newagent"; ui.opener = el.dataset.k; renderLayer(); document.getElementById("na-name").focus(); },
  "agent-create": () => { const name = document.getElementById("na-name").value.trim() || "Agent"; const id = A.fold(name).replace(/[^a-z0-9]+/g, "-"); A.ops.createAgent({ id, name, role: document.getElementById("na-role").value, adapter: document.getElementById("na-adapter").value, model: "default" }); closeLayer(false); go("#/agents/" + id); toast(T("Agent created")); },
  "agent-test": () => toast(T("Connection OK · responded in 1.2 s (fixture)")),
  "talk-to": (el, e) => { G.agent = el.dataset.id; saveG(); },
  "skill-state": (el) => { A.ops.setSkill(el.dataset.agent, el.dataset.skill, el.dataset.state); ui.restore = el.dataset.k; },
  "agent-mcp": (el) => { const a = A.agent(el.dataset.id); const m = el.dataset.mcp; A.ops.updateAgent(a.id, { mcp: el.checked ? a.mcp.concat([m]) : a.mcp.filter((x) => x !== m) }); },
  "mem-add": (el) => { const i = document.getElementById("mem-new"); if (!i.value.trim()) return; A.ops.addMemory(el.dataset.id, i.value.trim()); ui.restore = "mem-new"; },
  "mem-del": (el) => { A.ops.removeMemory(el.dataset.id, el.dataset.mid); ui.restore = "mem-new"; toast(T("Memory deleted")); },
  "mcp-toggle": (el) => A.ops.toggleMcp(el.dataset.id),
  policy: (el) => A.ops.setPolicy({ [el.dataset.p]: el.checked }),
  "edit-start": (el) => { const k = el.dataset.key; if (k.startsWith("wiki:")) { const [pid, id] = k.slice(5).split("/"); ui.edit[k] = A.S.wiki[pid].find((x) => x.id === id).body; } else { const [pid, ...p] = k.split("/"); ui.edit[k] = A.S.files[pid].find((x) => x.path === p.join("/")).content; } ui.restore = "ed-area"; render(); },
  "edit-cancel": (el) => { delete ui.edit[el.dataset.key]; ui.restore = "ed-start"; render(); },
  "file-save": (el) => { const k = el.dataset.p + "/" + el.dataset.path; const n = document.getElementById("notify-mgr").checked; const rev = A.ops.saveFile(el.dataset.p, el.dataset.path, ui.edit[k], n, Number(el.dataset.base)); if (rev && rev.conflict) { ui.restore = "cf-h"; render(); return; } delete ui.edit[k]; ui.notice = { text: `${T("Saved as revision")} r${rev}${n ? " · " + T("Manager notified") : ""}`, kind: "ok" }; ui.restore = "ed-start"; render(); },
  "topic-save": (el) => { const k = "wiki:" + el.dataset.p + "/" + el.dataset.id; const n = document.getElementById("notify-mgr").checked; const rev = A.ops.saveTopic(el.dataset.p, el.dataset.id, ui.edit[k], n, Number(el.dataset.base)); if (rev && rev.conflict) { ui.restore = "cf-h"; render(); return; } delete ui.edit[k]; ui.notice = { text: `${T("Saved as revision")} r${rev}${n ? " · " + T("Manager notified") : ""}`, kind: "ok" }; ui.restore = "ed-start"; render(); },
  "topic-restore": (el) => { A.ops.restoreTopic(el.dataset.p, el.dataset.id, Number(el.dataset.rev)); toast(T("Restored as a new revision")); },
  "run-audit": () => A.ops.runAudit(),
  "file-chat": (el) => { G.atts.new = [el.dataset.path]; G.project = el.dataset.p; saveG(); go("#/chat"); setTimeout(() => focusInput("new"), 30); },
  "lab-stop": (el) => { A.ops.labStop(el.dataset.id); toast(T("Lab stopped")); },
  "lab-start": (el) => A.ops.labStart(el.dataset.id),
  "lab-new": () => { const id = A.ops.labCreate("github.com/linhtran/apollo-site"); go("#/labs/" + id); toast(T("Lab created from GitHub (fixture)")); },
  sched: (el) => { A.ops.schedule(el.dataset.id, el.dataset.a); toast(el.dataset.a === "run" ? T("Run started") : el.dataset.a === "pause" ? T("Schedule paused") : T("Schedule resumed")); }
};

Object.assign(actions, EXTRA_ACTIONS, KG_ACTIONS);
VIEWS.schedules = vSchedulesCal;
VIEWS.knowledge = (r) => (r.q.get("tab") === "graph" ? vGraph(r, "knowledge") : vKnowledge(r));
AFTER.push(() => { if (!ui.scrollHl) return; ui.scrollHl = false; const m = document.querySelector(".wpanel .wp-b [aria-selected], .wpanel .cite-hl"); const hl = document.querySelector(".wpanel .cite-hl"); if (hl && hl.scrollIntoView) hl.scrollIntoView({ block: "center" }); });

/* ---------- Composer popover (! @ / #) ---------- */
if (typeof XACTIONS !== "undefined") Object.assign(actions, XACTIONS);
function popCheck(el) {
  const v = el.value.slice(0, el.selectionStart); const m = v.match(/(^|\s)([!@/#])([^\s]*)$/);
  const key = el.dataset.input;
  if (m) { const same = ui.pop && ui.pop.key === key && ui.pop.sym === m[2]; ui.pop = { key, sym: m[2], q: m[3], i: same ? Math.min(ui.pop.i, Math.max(0, popItems(m[2], m[3]).length - 1)) : 0, start: v.length - m[3].length - 1 }; }
  else ui.pop = null;
}
function pickPop(i) {
  const p = ui.pop; const it = popItems(p.sym, p.q)[i]; if (!it) return;
  const k = p.key; const cur = G.drafts[k] || ""; const end = p.start + 1 + p.q.length;
  if (it.att) { (G.atts[k] = G.atts[k] || []).push(it.att); G.drafts[k] = cur.slice(0, p.start) + cur.slice(end); }
  else G.drafts[k] = cur.slice(0, p.start) + it.v + cur.slice(end);
  if (p.sym === "!" && it.av) G.agent = it.av.id;
  ui.pop = null; saveG(); ui.restore = "in-" + k; render();
}

/* ---------- DOM events ---------- */
document.addEventListener("click", (e) => {
  const k = e.target.closest("[data-k]"); if (k && !e.target.closest("#layer")) ui.back[here()] = k.dataset.k;
  if (e.target.closest('a[href^="#"]')) ui.fwd = true;
  if (ui.menu && !e.target.closest(".menu") && !e.target.closest("[aria-haspopup]")) closeLayer(false);
  const tr = e.target.closest("tr[data-href]"); if (tr && tr.dataset.href && !e.target.closest("a,button")) { go(tr.dataset.href); return; }
  const el = e.target.closest("[data-act]"); if (!el) return; const fn = actions[el.dataset.act]; if (!fn) return;
  if (el.disabled || el.getAttribute("aria-disabled") === "true") { e.preventDefault(); return; }
  if (el.tagName === "BUTTON" || el.getAttribute("role") === "option") e.preventDefault();
  fn(el, e);
});
document.addEventListener("input", (e) => {
  const el = e.target;
  if (el.dataset.input) { const k = el.dataset.input; G.drafts[k] = el.value; saveG(); grow(el); const b = document.querySelector(`[data-act="send"][data-key="${CSS.escape(k)}"]`); if (b) b.disabled = !el.value.trim() || A.S.runner !== "up";
    const before = ui.pop ? ui.pop.sym + ui.pop.q : null; popCheck(el); if ((ui.pop ? ui.pop.sym + ui.pop.q : null) !== before) render(); return; }
  if (el.dataset.edit) { ui.edit[el.dataset.edit] = el.value; const pv = el.parentElement.querySelector(".md-prev"); if (pv && pv.classList.contains("md")) pv.innerHTML = md(el.value); return; }
  if (el.dataset.filter) { ui.filter[el.dataset.filter] = el.value; render(); return; }
  if (el.dataset.agentField) { const v = el.dataset.agentField === "concurrency" ? Number(el.value) : el.value; A.ops.updateAgent(el.dataset.id, { [el.dataset.agentField]: v }); return; }
  if (el.dataset.ingest) { ui.ingestUrl = el.value; const v = A.fold(el.value); const g = D.ingest.find((x) => v.includes(A.fold(x.host))) || (/^https?:\/\/\S+\.\S+/.test(el.value) ? D.ingest.find((x) => !x.ok) : null); ui.ingest = g ? g.id : null; renderLayer(); const i = document.getElementById("ig-url"); i.focus(); i.setSelectionRange(i.value.length, i.value.length); return; }
  if (el.id === "pal") { ui.pq = el.value; ui.pi = 0; renderLayer(); const p = document.getElementById("pal"); p.focus(); p.setSelectionRange(p.value.length, p.value.length); }
});
document.addEventListener("change", (e) => {
  const el = e.target; const a = el.dataset.actChange;
  if (el.dataset.agentField && el.tagName === "SELECT") { A.ops.updateAgent(el.dataset.id, { [el.dataset.agentField]: el.dataset.agentField === "concurrency" ? Number(el.value) : el.value }); return; }
  if (!a) return;
  if (a === "files-project") go("#/files/" + el.value);
  if (a === "pm-topic") { ui.promote.topic = el.value || null; ui.promote.cite = null; ui.promote.err = false; renderLayer(); const s = document.getElementById("pm-cite"); if (s && !s.disabled) s.focus(); }
  if (a === "pm-cite") { ui.promote.cite = el.value === "" ? null : Number(el.value); ui.promote.err = false; renderLayer(); const s = document.getElementById("pm-save"); const b = document.querySelector('[data-k="pm-save"]'); if (b) b.focus(); }
  if (a === "wiki-project") go("#/knowledge/" + el.value);
  if (a === "budget") A.ops.setBudget(el.dataset.id, Number(el.value));
  if (a === "tool-tier") A.ops.setToolRisk(el.dataset.id, el.dataset.tool, el.value);
  if (a === "threshold") A.ops.setPolicy({ threshold: Number(el.value) });
  if (a === "ev-policy") { A.ops.eventAction(el.dataset.id, "policy", el.value); renderLayer(); toast(T("Catch-up policy updated")); }
});
const typing = (el) => el && (["TEXTAREA", "INPUT", "SELECT"].includes(el.tagName) || el.isContentEditable);
document.addEventListener("keydown", (e) => {
  const el = e.target; const composing = e.isComposing || e.keyCode === 229;
  if (ui.pop && el.dataset && el.dataset.input && !composing) {
    const n = popItems(ui.pop.sym, ui.pop.q).length;
    if (e.key === "ArrowDown" && n) { e.preventDefault(); ui.pop.i = (ui.pop.i + 1) % n; render(); return; }
    if (e.key === "ArrowUp" && n) { e.preventDefault(); ui.pop.i = (ui.pop.i - 1 + n) % n; render(); return; }
    if ((e.key === "Enter" || e.key === "Tab") && n) { e.preventDefault(); pickPop(ui.pop.i); return; }
    if (e.key === "Escape") { e.preventDefault(); ui.pop = null; render(); return; }
  }
  if (e.key === "Enter" && !e.shiftKey && !composing && el.dataset && el.dataset.input) { e.preventDefault(); if (A.S.runner === "up") sendFrom(el.dataset.input); return; }
  if (ui.overlay === "palette" && el.id === "pal") {
    const n = paletteItems(ui.pq || "").length;
    if (e.key === "ArrowDown") { e.preventDefault(); ui.pi = (ui.pi + 1) % Math.max(1, n); renderLayer(); document.getElementById("pal").focus(); return; }
    if (e.key === "ArrowUp") { e.preventDefault(); ui.pi = (ui.pi - 1 + n) % Math.max(1, n); renderLayer(); document.getElementById("pal").focus(); return; }
    if (e.key === "Enter") { e.preventDefault(); const o = document.querySelector(`#pal-${ui.pi}`); if (o) actions["pal-go"](o); return; }
  }
  if (ui.menu && el.closest && el.closest(".menu")) { const items = [...document.querySelectorAll("#layer .menu [role^=menuitem]")]; const i = items.indexOf(el); const to = { ArrowDown: (i + 1) % items.length, ArrowUp: (i - 1 + items.length) % items.length, Home: 0, End: items.length - 1 }[e.key]; if (to != null) { e.preventDefault(); items[to].focus(); return; } if (e.key === "Tab") e.preventDefault(); }
  if ((ui.overlay || ui.drawer) && e.key === "Tab") { const root = document.querySelector("#layer .palette, #layer .dialog, #layer .drawer"); if (root) { const f = [...root.querySelectorAll("a[href],button,input,select,textarea")].filter((x) => !x.disabled); if (f.length) { const first = f[0], last = f[f.length - 1]; if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); } else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); } } } }
  if (e.key === "Escape" && !composing) {
    if (ui.menu || ui.overlay || ui.drawer) { e.preventDefault(); closeLayer(); return; }
    if (ui.rec) { actions["rec-cancel"](); return; }
    const inPanel = el.closest && el.closest(".wpanel"); const opEl = ui.tabOpener && document.querySelector(`[data-k="${CSS.escape(ui.tabOpener)}"]`); const opener = opEl && !opEl.closest(".wpanel") ? ui.tabOpener : null;
    if (route().name === "chat" && (route().a ? G.panel !== false : G.panelNew === true) && W() < 1280 && (route().a || inPanel)) { G.panel = false; G.panelNew = false; saveG(); try { history.replaceState(null, "", route().a ? "#/chat/" + route().a : "#/chat"); } catch (e2) {} ui.restore = opener || "panel-toggle"; render(); return; }
    if (route().name === "chat" && inPanel && opener) { e.preventDefault(); document.querySelector(`[data-k="${CSS.escape(opener)}"]`).focus(); return; }
  }
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key.toLowerCase() === "k") { e.preventDefault(); actions.palette(document.querySelector('[data-k="search"]')); return; }
  if (mod && e.key.toLowerCase() === "b") { e.preventDefault(); actions.mini(); return; }
  if (mod && e.key === ".") { e.preventDefault(); actions.panel(); return; }
  if (mod && e.key.toLowerCase() === "n" && !typing(el)) { e.preventDefault(); go("#/chat"); return; }
  if (e.key === "F8") { e.preventDefault(); actions.notes(); return; }
  if (e.altKey && /^[1-9]$/.test(e.key)) { e.preventDefault(); go("#/" + NAV[Number(e.key) - 1][0]); return; }
  if (!typing(el) && !mod && !e.altKey) {
    if (e.key === "/") { const t = document.querySelector("textarea[data-input]"); if (t) { e.preventDefault(); focusInput(t.dataset.input); return; } }
    if (e.key === "?") { e.preventDefault(); actions.shortcuts(); return; }
  }
});
document.addEventListener("dragover", (e) => { if (e.target.closest && e.target.closest(".composer")) e.preventDefault(); });
document.addEventListener("drop", (e) => { const c = e.target.closest && e.target.closest(".composer"); if (!c) return; e.preventDefault(); const k = c.dataset.composer; const names = [...(e.dataTransfer.files || [])].map((f) => f.name); if (names.length) { (G.atts[k] = G.atts[k] || []).push(...names); saveG(); render(); toast(T("Attached (fixture: the file stays in this browser)")); } });
document.querySelector(".skip").addEventListener("click", (e) => { e.preventDefault(); document.getElementById("main").focus(); });
window.addEventListener("hashchange", () => { ui.tabFrom = null; ui.xdlg = null; ui.xdrawer = false; ui.xpv = null; ui.isBack = !ui.fwd; ui.fwd = false; ui.menu = null; ui.overlay = null; ui.drawer = null; ui.pop = null; ui.notice = ui.keepNotice ? ui.notice : null; if (W() < 1280 && route().name === "chat") G.panel = false; render(true); });
let band = 0; const bandOf = () => (W() >= 1280 ? 3 : W() >= 1180 ? 2 : W() >= 1024 ? 1 : 0);
window.addEventListener("resize", () => { const b = bandOf(); if (b !== band) { band = b; render(); } });
if (window.matchMedia) matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { if (prefs.theme === "system") applyPrefs(); });
setInterval(() => { const el = document.getElementById("rec-time"); if (el && ui.rec) { const s = Math.floor((Date.now() - ui.rec.t0) / 1000); el.textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; } }, 500);

/* ---------- Boot ---------- */
let composingNow = false;
document.addEventListener("compositionstart", () => { composingNow = true; });
document.addEventListener("compositionend", () => { composingNow = false; if (ui.pendingRender) { ui.pendingRender = false; render(); } });
A.subscribe(() => { if (composingNow) ui.pendingRender = true; else render(); });
applyPrefs(); band = bandOf();
if (!location.hash) history.replaceState(null, "", "#/home");
if (W() < 1280) G.panel = false;
render(true);
if (QP.get("clock") !== "manual") setInterval(() => A.sim.tick(), 750);
window.__a0 = { A, G, ui, go, render, actions, applyState, prefs };
