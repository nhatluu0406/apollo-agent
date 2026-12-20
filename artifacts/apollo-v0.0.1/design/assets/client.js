/* Apollo v0.0.1 mock client (forked from v0.0.0). One object stands in for the per-feature local APIs (docs/apollo-v0/API.md).
   It owns a deterministic fixture runtime: tasks with plan DAGs, agents, quotas, labs, Wiki, files and decisions.
   Nothing here calls a model, a CLI, Docker or the file system. `sim.*` methods exist only in the prototype. */
(function (root) {
  "use strict";
  const F = root.APOLLO0;
  const clone = (o) => JSON.parse(JSON.stringify(o));
  const fold = (s) => String(s || "").toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/đ/g, "d");
  const KEY = "apollo-v001-state", VERSION = 2;

  function create(storage) {
    let S, subs = [];
    const fresh = () => ({
      v: VERSION, clock: 0, tasks: {}, order: [], decisions: {}, ledger: [], notes: [], used: {},
      agents: clone(F.agents), adapters: clone(F.adapters), labs: clone(F.labs), files: clone(F.files), wiki: clone(F.wiki), audit: clone(F.audit), schedules: clone(F.schedules), mcp: clone(F.mcp), skills: clone(F.skills),
      events: clone(F.events), away: clone(F.away), awayDone: {}, awayDismissed: false, wikiRevs: {}, fileRevs: clone(F.fileHistory || {}), history: clone(F.history), runner: "up", policy: { fallback: true, threshold: 80, askOverBudget: true }, n: 3005,
      workspace: Object.assign({ state: "ok" }, clone(F.workspace)), conflicts: {}, arm: null, ingested: [], promoted: [], auditDone: {}, staged: {},
      fs: { ops: {}, trash: [], folders: [], alias: {}, pins: clone(F.pins || []), n: 0 }
    });
    const load = () => { try { const s = storage && JSON.parse(storage.getItem(KEY) || "null"); if (s && s.v === VERSION) return s; } catch (e) {} return fresh(); };
    const save = () => { try { storage && storage.setItem(KEY, JSON.stringify(S)); } catch (e) {} };
    const emit = () => { IDX = null; save(); subs.forEach((f) => { try { f(); } catch (e) { console.error(e); } }); };
    S = load();

    /* ---------- time ---------- */
    const hm = (sec) => { const m = 9 * 60 + 30 + Math.floor(sec / 60); return `${String(Math.floor(m / 60) % 24).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`; };
    const now = () => hm(S.clock);

    /* ---------- lookups ---------- */
    const agent = (id) => S.agents.find((a) => a.id === id);
    const adapter = (id) => S.adapters.find((a) => a.id === id);
    const project = (id) => F.projects.find((p) => p.id === id) || null;
    const collection = (id) => (F.collections[id] ? Object.assign({ id }, F.collections[id]) : project(id));
    /* Files resolve by path, then by the alias left behind when a document was renamed or moved: document IDs stay stable. */
    const file = (c, path) => { const real = (S.files[c] || []).find((x) => x.path === path); if (real) return real; const ix = index(); const hit = ix.byKey[c + "/" + path]; if (hit) return hit; const id = S.fs.alias[c + "/" + path]; return id ? ix.byId[id] || null : null; };
    /* Pinned links and workspace tabs pass the document ID: an exact revision stays with its document even after another document reuses the old path. */
    const fileAt = (c, path, rev, id) => { const f = id ? index().byId[id] || null : file(c, path); if (!f) return null; if (rev == null || rev === f.rev) return f; const old = (S.fileRevs[f.c + "/" + f.path] || []).find((r) => r.rev === rev); return old ? Object.assign({}, f, old, { current: f.rev }) : null; };

    /* ---------- Workspace file system (FD1.1 layout, F1.2 managed folders, F1.3 Explorer) ---------- */
    const BULK = F.bulk || []; const MAT = {}; let IDX = null;
    const isProj = (c) => !!project(c);
    const isSrcPath = (c, path) => isProj(c) && !/^(reports|documents)(\/|$)/.test(path);
    const parentOf = (p) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");
    const nameOf = (p) => p.split("/").pop();
    const isSrcDir = (dir) => dir === "@source" || dir.startsWith("@source/");
    const dirOf = (c, path) => { const par = parentOf(path); return isSrcPath(c, path) ? "@source" + (par ? "/" + par : "") : par; };
    const parentDir = (dir) => (dir === "@source" ? "" : isSrcDir(dir) ? (parentOf(dir.slice(8)) ? "@source/" + parentOf(dir.slice(8)) : "@source") : parentOf(dir));
    const pathFor = (c, dir, name) => (isSrcDir(dir) ? (dir.slice(8) ? dir.slice(8) + "/" : "") : dir ? dir + "/" : "") + name;
    const inDir = (e, c, dir) => e.c === c && (dir === "" || dirOf(e.c, e.path) === dir || dirOf(e.c, e.path).startsWith(dir + "/"));
    function bulkContent(b) {
      const name = nameOf(b.path).replace(/\.[^.]+$/, ""); const where = "files/" + (isProj(b.c) ? "projects/" + b.c + "/" : b.c + "/") + parentOf(b.path);
      if (b.type === "pdf") return [name.replace(/-/g, " ").toUpperCase(), "Synthetic fixture PDF for the Explorer.", "Folder: " + where, "Pages: " + (2 + (b.rev % 5))];
      if (b.type === "docx") return { title: name, blocks: [["h1", name.replace(/-/g, " ")], ["p", "Synthetic fixture document in " + where + "."]] };
      const dm = b.path.match(/(\d{4})-(\d{2})-(\d{2})-hacker-news/);
      if (dm) return `# Hacker News · ${dm[3]}/${dm[2]}/${dm[1]}\n\n1. **Local-first sync notes** — 210 điểm.\n2. **Markdown as a database** — 144 điểm.\n3. **Small models on laptops** — 98 điểm.\n\nNguồn: snapshot 07:30, mục 30 bài đầu.`;
      return `# ${name.replace(/-\d{3}$/, "").replace(/-/g, " ")}\n\n> Synthetic fixture document for the Explorer.\n\n- Folder: \`${where}\`\n- Document ID: \`${b.id}\`\n- Revision: r${b.rev}`;
    }
    function mat(b) { const o = S.fs.ops[b.id]; const m = MAT[b.id] || (MAT[b.id] = Object.assign({}, b, { content: bulkContent(b) })); m.c = o && o.c ? o.c : b.c; m.path = o && o.path ? o.path : b.path; return m; }
    function index() {
      if (IDX) return IDX;
      const all = [], byKey = {}, byId = {}, folders = {};
      const ensure = (c, dir) => { const k = c + "|" + dir; if (folders[k]) return folders[k]; const f = folders[k] = { c, dir, name: dir === "@source" ? "@source" : nameOf(dir), subs: [], files: [] }; if (dir) { const p = ensure(c, parentDir(dir)); if (!p.subs.includes(dir)) p.subs.push(dir); } return f; };
      Object.keys(F.collections).forEach((c) => ensure(c, "")); F.projects.forEach((p) => ["reports", "documents", "@source"].forEach((z) => ensure(p.id, z)));
      const put = (e) => { e.day = F.dayOfAt(e.at); all.push(e); byKey[e.c + "/" + e.path] = e; byId[e.id] = e; ensure(e.c, dirOf(e.c, e.path)).files.push(e.id); };
      Object.entries(S.files).forEach(([c, list]) => list.forEach((x) => { x.c = c; x.id = x.id || F.docId(c, x.path); put(x); }));
      BULK.forEach((b) => { const o = S.fs.ops[b.id]; if (!(o && o.trashed)) put(mat(b)); });
      S.fs.folders.forEach((k) => { const i = k.indexOf("|"); ensure(k.slice(0, i), k.slice(i + 1)); });
      return (IDX = { all, byKey, byId, folders });
    }
    const dirty = () => { IDX = null; };
    /* A new document never inherits the ID of an earlier document that once lived at the same path. */
    const newId = (c, path) => { const used = (id) => index().byId[id] || S.fs.trash.some((r) => r.files.some((f) => f.id === id)); let id = F.docId(c, path); for (let i = 2; used(id); i++) id = F.docId(c, path + "#" + i); return id; };
    const folderAt = (c, dir) => index().folders[c + "|" + dir] || null;
    const FIXED = (c, dir) => dir === "" || (isProj(c) && ["reports", "documents", "@source"].includes(dir));
    function canWrite(c, dir) {
      if (!collection(c)) return { ok: false, code: "not_found" };
      if (isSrcDir(dir)) return { ok: false, code: "denied", reason: "read_grant", grant: (project(c) || {}).grant || "" };
      if (isProj(c) && dir === "") return { ok: false, code: "denied", reason: "layout" };
      return { ok: true };
    }
    const badName = (n) => (!n || !n.trim() ? "empty" : /[\\/:*?"<>|]/.test(n) || /^\.+$/.test(n.trim()) || /[. ]$/.test(n) ? "chars" : n.length > 120 ? "long" : null);
    const childNames = (c, dir) => { const f = folderAt(c, dir); if (!f) return []; const ix = index(); return f.subs.map((d) => nameOf(d)).concat(f.files.map((id) => nameOf(ix.byId[id].path))); };
    const taken = (c, dir, name, own) => childNames(c, dir).some((n) => n.toLowerCase() === name.toLowerCase() && !(own && n.toLowerCase() === own.toLowerCase()));
    const suggest = (c, dir, name, folder) => { const m = folder ? [name, name, ""] : name.match(/^(.+?)(\.[^.]+)?$/); const stem = m[1], ext = m[2] || ""; for (let i = 2; i < 9999; i++) { const n = `${stem} (${i})${ext}`; if (!taken(c, dir, n)) return n; } return name; };
    function relocate(e, c2, p2) {
      const k1 = e.c + "/" + e.path, k2 = c2 + "/" + p2; if (k1 === k2) return; S.fs.alias[k1] = e.id; if (S.fs.alias[k2] === e.id) delete S.fs.alias[k2];
      if (e.bulk) S.fs.ops[e.id] = { c: c2, path: p2 };
      else { if (e.c !== c2) { S.files[e.c] = S.files[e.c].filter((x) => x !== e); (S.files[c2] = S.files[c2] || []).push(e); }
        if (S.fileRevs[k1]) { S.fileRevs[k2] = S.fileRevs[k1]; delete S.fileRevs[k1]; } if (S.conflicts[k1]) { S.conflicts[k2] = Object.assign(S.conflicts[k1], { pid: c2, id: p2 }); delete S.conflicts[k1]; } }
      e.c = c2; e.path = p2;
    }
    function moveTree(c, dir, c2, dir2) {
      index().all.filter((e) => inDir(e, c, dir)).forEach((e) => relocate(e, c2, dir2 + "/" + e.path.slice(dir.length + 1)));
      S.fs.folders = S.fs.folders.map((k) => { const i = k.indexOf("|"), fc = k.slice(0, i), fd = k.slice(i + 1); return fc === c && (fd === dir || fd.startsWith(dir + "/")) ? c2 + "|" + dir2 + fd.slice(dir.length) : k; });
      if (!S.fs.folders.includes(c2 + "|" + dir2)) S.fs.folders.push(c2 + "|" + dir2);
      S.fs.pins = S.fs.pins.map(([pc, pd]) => (pc === c && (pd === dir || pd.startsWith(dir + "/")) ? [c2, dir2 + pd.slice(dir.length)] : [pc, pd]));
    }
    const itemDir = (it) => (it.id ? dirOf(index().byId[it.id].c, index().byId[it.id].path) : parentDir(it.dir));
    const itemC = (it) => (it.id ? index().byId[it.id].c : it.c);
    const itemName = (it) => (it.id ? nameOf(index().byId[it.id].path) : nameOf(it.dir));
    function itemAuthority(it) { const c = itemC(it), d = itemDir(it); if (!it.id && FIXED(c, it.dir)) return { ok: false, code: "denied", reason: "layout" }; return canWrite(c, d); }
    const fs = {
      index, folderAt, canWrite, dirOf, parentDir, nameOf, pathFor, isSrcDir, inDir,
      byId: (id) => index().byId[id] || null, total: () => index().all.length,
      list(c, dir) { const f = folderAt(c, dir); if (!f) return null; const ix = index(); return { folder: f, subs: f.subs.map((d) => { const s = folderAt(c, d); return { c, dir: d, name: nameOf(d), count: s.subs.length + s.files.length }; }), files: f.files.map((id) => ix.byId[id]) }; },
      search(c, dir, q, scope) { const v = fold(q || "").trim(); if (!v) return []; return index().all.filter((e) => (scope === "all" || inDir(e, c, dir)) && fold(e.path).includes(v)); },
      trash: () => S.fs.trash, pins: () => S.fs.pins, alias: (c, path) => S.fs.alias[c + "/" + path] || null,
      trashedById: (id) => S.fs.trash.find((r) => r.files.some((f) => f.id === id)) || null,
      trashedAt: (c, path) => S.fs.trash.find((r) => r.files.some((f) => f.c === c && f.path === path)) || null,
      suggest, badName
    };

    const lab = (id) => S.labs.find((l) => l.id === id);
    const task = (id) => S.tasks[id];
    const tasks = () => S.order.map((id) => S.tasks[id]);
    const notify = (text, href, kind) => { S.notes.unshift({ id: "n" + (S.notes.length + 1), text, href, kind: kind || "info", at: now(), read: false }); };
    const agentState = (a) => { const ad = adapter(a.adapter); if (S.runner !== "up") return "offline"; if (!ad || ad.status === "signin") return "signin";
      if (tasks().some((t) => ["running", "planning"].includes(t.status) && t.plan.some((s) => s.agent === a.id && s.status === "running"))) return "busy";
      if (ad.windows && ad.windows.some((w) => w.used >= 100)) return "quota"; if (a.budget.type === "money" && a.budget.spent >= a.budget.cap) return "budget"; return "ready"; };

    /* ---------- submission ---------- */
    function pick(text) {
      const f = fold(text);
      const rules = [["fix", /fix|failing test|pull request|\bpr\b/], ["landing", /landing|trang|menu/], ["quota", /dark mode/], ["outside", /thue|to khai|[a-z]:\\/]];
      for (const [k, re] of rules) if (!S.used[k] && re.test(f)) return k;
      return "quick";
    }
    function submit({ text, project: pid, attach, agentId, key }) {
      if (S.runner !== "up") return { ok: false, code: "runner_unavailable", message: "Runner is offline. Your draft is kept." };
      text = String(text || "").trim(); if (!text) return { ok: false, code: "invalid_input", message: "Write a message first." };
      if (key && S.used["key:" + key]) return { ok: true, replay: true, id: S.used["key:" + key] };
      const m = text.match(/^!(\w+)/); const direct = m ? S.agents.find((a) => fold(a.name).startsWith(fold(m[1])) || a.id === m[1] || (m[1] === "codex" && a.id === "coder")) : agentId && agentId !== "manager" ? agent(agentId) : null;
      const jk = pick(text); const J = clone(F.journeys[jk]);
      let id = J.id; if (S.used[jk] || jk === "quick") { S.n += 1; id = "task_" + S.n; }
      S.used[jk] = true; if (key) S.used["key:" + key] = id;
      const t = { id, journey: jk, title: jk === "quick" ? (text.length > 48 ? text.slice(0, 46) + "…" : text) : J.title, project: pid !== undefined ? pid : J.project, mode: direct ? "direct" : J.mode, agent: direct ? direct.id : J.agent || null,
        created: S.clock, at: now(), status: "planning", beat: 0, beats: J.beats, branches: J.branches || {}, plan: J.plan.map((s) => Object.assign({ status: "todo", progress: 0, note: "", arts: [] }, s)),
        feed: [{ k: "user", text, attach: attach && attach.length ? attach : J.attach || [], at: now() }], artifacts: [], cost: 0, quota: {}, result: null, decision: null, cites: (J.cites || []).map((x) => Object.assign({ id: (file(x.c, x.p) || {}).id }, x)), report: J.report || null };
      if (direct && jk === "quick") t.plan[0].agent = direct.id;
      if (direct && J.mode !== "direct") t.plan.forEach((s) => { if (s.agent !== direct.id && t.plan.length === 1) s.agent = direct.id; });
      S.tasks[id] = t; S.order.unshift(id); emit(); return { ok: true, id };
    }

    /* ---------- engine ---------- */
    function step(t, id) { return t.plan.find((s) => s.id === id); }
    function beat(t) {
      const b = t.beats[t.beat]; if (!b) return false; const [k, a1, a2, a3, a4] = b;
      if (t.status === "waiting" && t.decision && S.decisions[t.decision].status === "pending") return false;
      t.beat += 1; S.clock += 8;
      if (t.status === "planning") t.status = "running";
      switch (k) {
        case "say": t.feed.push({ k: "say", agent: a1, text: a2, at: now() }); break;
        case "plan": t.feed.push({ k: "plan", at: now() }); break;
        case "skill": t.feed.push({ k: "skill", agent: a1, skill: a2, why: a3, on: a4, at: now() }); break;
        case "start": { const s = step(t, a1); s.status = "running"; s.progress = 10; s.started = now(); break; }
        case "progress": { const s = step(t, a1); s.progress = a2; s.note = a3; break; }
        case "art": { const s = step(t, a1); const art = Object.assign({ step: a1, agent: s.agent, at: now(), project: t.project }, a2); s.arts.push(art); t.artifacts.push(art);
          if (t.project && /^reports\//.test(art.path) && !file(t.project, art.path)) { art.rev = 1; art.id = newId(t.project, art.path); S.files[t.project].push({ id: art.id, c: t.project, path: art.path, type: art.type, size: "1 KB", rev: 1, by: (agent(s.agent) || {}).name, at: "Today " + now(), origin: { task: t.id, title: t.title, at: "Today " + now() }, cites: t.cites || [], content: (F.reports || {})[art.path] || "" }); }
          break; }
        case "usage": { const ad = adapter(a1); const s = t.plan.find((x) => x.status === "running") || t.plan[0];
          if (ad.kind === "prepaid") { ad.balance = +(ad.balance - a2).toFixed(4); ad.month = +(ad.month + a2).toFixed(4); const ag = agent(s.agent); if (ag && ag.budget.type === "money") ag.budget.spent = +(ag.budget.spent + a2).toFixed(4); t.cost = +(t.cost + a2).toFixed(4); }
          else if (ad.windows && ad.windows[0]) { ad.windows.forEach((w, i) => { w.used = Math.min(100, w.used + (i === 0 ? a2 : Math.ceil(a2 / 3))); }); t.quota[a1] = (t.quota[a1] || 0) + a2; }
          S.ledger.unshift({ at: now(), task: t.id, agent: s.agent, adapter: a1, amount: a2, unit: ad.kind === "prepaid" ? "USD" : "% window" });
          const w = ad.windows && ad.windows[0]; if (w && w.used >= S.policy.threshold && w.used - a2 < S.policy.threshold) notify(`${ad.name} is at ${w.used}% of its ${w.name}`, "#/usage", "warn");
          break; }
        case "done": { const s = step(t, a1); s.status = "done"; s.progress = 100; s.note = ""; break; }
        case "skipstep": { const s = step(t, a1); s.status = "skipped"; break; }
        case "lab": { let l = lab(a1); if (!l) { l = { id: a1, name: "Cà phê Lá Me · landing", project: t.project, image: "node:22-bookworm", source: "copy of D:\\Work\\ca-phe-la-me\\site", status: a2, cpu: 0.4, ram: 0.7, ramMax: 4, net: "registry.npmjs.org", created: "Today " + now(), agent: "coder" }; S.labs.unshift(l); }
          l.status = a2; l.task = t.id; if (a2 === "running") { l.cpu = 0.6; l.ram = 0.9; } break; }
        case "receipt": t.feed.push({ k: "receipt", text: a1, at: now() }); break;
        case "reassign": { const s = step(t, a1); s.from = s.agent; s.agent = a2; s.status = "todo"; s.note = ""; break; }
        case "waitquota": { const s = step(t, a1); s.status = "waiting"; s.note = a2; const ad = adapter("cli:codex"); ad.windows[0].used = 100; t.feed.push({ k: "event", text: a2, at: now() }); notify("Codex CLI quota exhausted · resets in 2 h 10 min", "#/usage", "warn"); break; }
        case "wiki": { const topic = S.wiki[a1].find((x) => x.id === a2); const from = topic.rev; (S.wikiRevs[a1 + "/" + a2] = S.wikiRevs[a1 + "/" + a2] || []).push({ rev: from, body: topic.body, by: topic.by, at: topic.at }); topic.rev += 1; topic.by = "Manager"; topic.at = "Today " + now(); topic.body += "\n\nLanding page: site/index.html (2 món mới được đánh dấu ★) [2]."; topic.sources = topic.sources.concat(["site/index.html@lab_lame"]);
          t.feed.push({ k: "wiki", project: a1, topic: a2, text: a3, from, to: topic.rev, at: now() }); break; }
        case "decision": { S.decisions[a1.id] = Object.assign({ status: "pending", task: t.id, at: now(), project: t.project }, a1); t.decision = a1.id; t.status = "waiting"; t.feed.push({ k: "decision", id: a1.id, at: now() }); notify("Decision needed: " + a1.title, "#/chat/" + t.id, "warn"); break; }
        case "branch": { const d = S.decisions[t.decision]; t.beats = t.beats.slice(0, t.beat).concat(t.branches[d.answer] || []); break; }
        case "result": t.result = { text: a1, checks: a2, cost: a3, at: now(), cites: t.cites || [] }; t.status = "succeeded"; t.feed.push({ k: "result", at: now() }); notify(`Done: ${t.title}`, "#/chat/" + t.id, "ok");
          S.history.unshift({ id: t.id, title: t.title, project: t.project, status: "succeeded", agents: [...new Set(t.plan.filter((s) => s.status === "done").map((s) => s.agent))], at: "Today " + now(), cost: t.cost, result: t.artifacts[0] ? t.artifacts[0].path : "Answer" });
          S.labs.forEach((l) => { if (l.task === t.id && l.status === "running") { l.status = "idle"; l.cpu = 0; } }); break;
      }
      return true;
    }
    function tick() { if (S.runner !== "up") return false; let moved = false; tasks().forEach((t) => { if (["planning", "running", "waiting"].includes(t.status) && beat(t)) moved = true; }); if (moved) emit(); return moved; }
    function flush() { let n = 0; while (n++ < 400) { let moved = false; tasks().forEach((t) => { if (["planning", "running", "waiting"].includes(t.status) && beat(t)) moved = true; }); if (!moved) break; } emit(); }

    /* ---------- operations ---------- */
    const ops = {
      stop(id) { const t = task(id); if (!t || !["planning", "running", "waiting"].includes(t.status)) return { ok: false, code: "not_active" }; t.status = "cancelled"; t.plan.forEach((s) => { if (s.status === "running" || s.status === "waiting") s.status = "stopped"; }); if (t.decision && S.decisions[t.decision].status === "pending") S.decisions[t.decision].status = "withdrawn"; t.feed.push({ k: "event", text: "Stopped by you · artifacts so far are kept", at: now() }); S.labs.forEach((l) => { if (l.task === id && l.status === "running") l.status = "idle"; }); emit(); return { ok: true }; },
      answer(id, opt, via) { const d = S.decisions[id]; if (!d) return { ok: false, code: "not_found" }; if (d.status !== "pending") return d.answer === opt ? { ok: true, replay: true } : { ok: false, code: "decision_resolved", message: "Already answered" + (d.via ? " in " + d.via : "") };
        d.status = "resolved"; d.answer = opt; d.via = via || "Chat"; d.answered = now(); const t = task(d.task); t.status = "running"; t.feed.push({ k: "event", text: `Answered “${d.options.find((o) => o[0] === opt)[1]}” in ${d.via}`, at: now() }); emit(); return { ok: true }; },
      updateAgent(id, patch) { Object.assign(agent(id), patch); emit(); },
      createAgent(a) { S.agents.push(Object.assign({ av: a.name[0].toUpperCase(), cls: "writer", role: "Custom agent", instructions: "", skills: { assigned: [], auto: [], blocked: [] }, mcp: [], tier: "T1", concurrency: 1, budget: { type: "money", cap: 2, spent: 0 }, memory: [] }, a)); emit(); },
      setSkill(agentId, skillId, state) { const a = agent(agentId); ["assigned", "auto", "blocked"].forEach((k) => { a.skills[k] = a.skills[k].filter((x) => x !== skillId); }); if (state !== "off") a.skills[state].push(skillId); emit(); },
      addMemory(agentId, text) { const a = agent(agentId); a.memory.unshift({ id: "m" + Date.now().toString(36), text, src: "Added by you · " + now() }); emit(); },
      removeMemory(agentId, mid) { const a = agent(agentId); a.memory = a.memory.filter((m) => m.id !== mid); emit(); },
      toggleMcp(id) { const m = S.mcp.find((x) => x.id === id); m.status = m.status === "off" ? "ready" : "off"; emit(); },
      setToolRisk(id, tool, tier) { const m = S.mcp.find((x) => x.id === id); m.tools.find((x) => x[0] === tool)[2] = tier; emit(); },
      setBudget(agentId, cap) { agent(agentId).budget.cap = cap; emit(); },
      setPolicy(p) { Object.assign(S.policy, p); emit(); },
      saveFile(pid, path, content, notifyMgr, base) { const f = S.files[pid].find((x) => x.path === path); if (S.arm === pid + "/" + path) return conflictOn("file", pid, path, f, content, base); (S.fileRevs[pid + "/" + path] = S.fileRevs[pid + "/" + path] || []).push({ rev: f.rev, content: f.content, by: f.by, at: f.at }); f.rev += 1; f.content = content; f.by = "Linh"; f.at = "Today " + now();
        if (notifyMgr) { notify(`Manager reviewed your edit to ${path.split("/").pop()}: no conflicts. Wiki “Thương hiệu Lá Me” refreshed.`, "#/knowledge/" + pid + "/brand", "ok"); } emit(); return f.rev; },
      saveTopic(pid, id, body, notifyMgr, base) { const t = S.wiki[pid].find((x) => x.id === id); if (S.arm === "wiki:" + pid + "/" + id) return conflictOn("topic", pid, id, t, body, base); (S.wikiRevs[pid + "/" + id] = S.wikiRevs[pid + "/" + id] || []).push({ rev: t.rev, body: t.body, by: t.by, at: t.at }); t.rev += 1; t.body = body; t.by = "Linh"; t.at = "Today " + now(); t.authored = "user";
        if (notifyMgr) notify(`Manager checked your edit to “${t.title}” against its sources: consistent. Related topics unchanged.`, "#/knowledge/" + pid + "/" + id, "ok"); emit(); return t.rev; },
      restoreTopic(pid, id, rev) { const t = S.wiki[pid].find((x) => x.id === id); const old = (S.wikiRevs[pid + "/" + id] || []).find((r) => r.rev === rev); if (!old) return; S.wikiRevs[pid + "/" + id].push({ rev: t.rev, body: t.body, by: t.by, at: t.at }); t.rev += 1; t.body = old.body; t.by = "Linh (restored r" + rev + ")"; t.at = "Today " + now(); emit(); },
      runAudit() { S.audit.at = "Today " + now(); S.audit.fixed += 1; S.audit.items.unshift(["fixed", "Refreshed catalog index.md after your edits", null]); notify("Wiki audit finished · 1 fix applied, 1 stale source, 1 disagreement kept", "#/knowledge?tab=audit", "ok"); emit(); },
      labStop(id) { const l = lab(id); l.status = "stopped"; l.cpu = 0; l.ram = 0; emit(); },
      labStart(id) { const l = lab(id); l.status = "running"; l.cpu = 0.3; l.ram = 0.6; emit(); },
      labCreate(repo) { const id = "lab_" + (S.labs.length + 1); S.labs.unshift({ id, name: repo.split("/").pop() + " · new lab", project: "site", image: "node:22-bookworm", source: "git clone " + repo, status: "running", cpu: 0.2, ram: 0.5, ramMax: 4, net: "registry.npmjs.org, github.com", created: "Today " + now(), agent: "coder" }); emit(); return id; },
      schedule(id, action) { const s = S.schedules.find((x) => x.id === id); if (action === "pause") s.status = "paused"; if (action === "resume") s.status = "active"; if (action === "run" && id === "sch_audit") ops.runAudit(); else emit(); },
      addEvent(ev) { S.events.push(Object.assign({ id: "ev_" + Date.now().toString(36), kind: "dated", status: "planned", policy: "run_once" }, ev)); emit(); },
      eventAction(id, a, v) { const e = S.events.find((x) => x.id === id); if (!e) return; if (a === "run") { e.status = "done"; e.note = "Ran now at " + now(); } if (a === "skip") e.status = "skipped"; if (a === "policy") e.policy = v; if (a === "move") { e.day = v.day; e.start = v.start; if (e.status === "overdue") e.status = "planned"; } emit(); },
      awayAction(id, a) { S.awayDone[id] = a; const map = { aw4: "ev_report", aw5: "ev_price" }; const e = S.events.find((x) => x.id === map[id]); if (e) { if (a === "run" || a === "once") { e.status = "done"; e.note = (a === "once" ? "Ran once (coalesced)" : "Ran now") + " · " + now(); } if (a === "skip") e.status = "skipped"; if (a === "resched") { e.day = Math.min(6, e.day + 1); e.status = "planned"; } } emit(); },
      dismissAway() { S.awayDismissed = true; emit(); },
      readNotes() { S.notes.forEach((n) => { n.read = true; }); emit(); },
      /* ---------- Explorer operations (F1.2): managed folders only; source folders follow their grant ---------- */
      fsNewFolder(c, dir, name) { const w = canWrite(c, dir); if (!w.ok) return w; const bad = badName(name); if (bad) return { ok: false, code: "invalid_name", why: bad }; name = name.trim();
        if (taken(c, dir, name)) return { ok: false, code: "name_conflict", name, suggestion: suggest(c, dir, name, true) }; const nd = dir ? dir + "/" + name : name; S.fs.folders.push(c + "|" + nd); emit(); return { ok: true, c, dir: nd }; },
      fsRename(it, name) { const w = itemAuthority(it); if (!w.ok) return w; const bad = badName(name); if (bad) return { ok: false, code: "invalid_name", why: bad }; name = name.trim(); const c = itemC(it), d = itemDir(it), old = itemName(it);
        if (name === old) return { ok: true, same: true }; if (taken(c, d, name, old)) return { ok: false, code: "name_conflict", name, suggestion: suggest(c, d, name, !it.id) };
        if (it.id) { const e = index().byId[it.id]; relocate(e, c, pathFor(c, d, name)); emit(); return { ok: true, id: e.id, c: e.c, path: e.path }; }
        const nd = d ? d + "/" + name : name; moveTree(c, it.dir, c, nd); emit(); return { ok: true, c, dir: nd }; },
      fsMove(items, c2, dir2, opts) { opts = opts || {}; const w = canWrite(c2, dir2); if (!w.ok) return Object.assign({ target: true }, w);
        for (const it of items) { const a = itemAuthority(it); if (!a.ok) return a; if (!it.id && it.c === c2 && (dir2 === it.dir || dir2.startsWith(it.dir + "/"))) return { ok: false, code: "into_itself" }; }
        const plan = items.filter((it) => !(itemC(it) === c2 && itemDir(it) === dir2)); const clash = plan.filter((it) => taken(c2, dir2, itemName(it)));
        if (clash.length && !opts.keepBoth) return { ok: false, code: "name_conflict", names: clash.map(itemName), suggestion: suggest(c2, dir2, itemName(clash[0]), !clash[0].id) };
        plan.forEach((it) => { const n = taken(c2, dir2, itemName(it)) ? suggest(c2, dir2, itemName(it), !it.id) : itemName(it);
          if (it.id) { relocate(index().byId[it.id], c2, pathFor(c2, dir2, n)); dirty(); } else { moveTree(it.c, it.dir, c2, dir2 ? dir2 + "/" + n : n); dirty(); } });
        emit(); return { ok: true, moved: plan.length, c: c2, dir: dir2 }; },
      fsTrash(items) { for (const it of items) { const a = itemAuthority(it); if (!a.ok) return a; } const tids = [];
        items.forEach((it) => { const c = itemC(it), dir = itemDir(it); const tid = "tr_" + (++S.fs.n); const rec = { tid, kind: it.id ? "file" : "folder", name: itemName(it), c, dir, at: "Today " + now(), files: [], folders: [] };
          const es = it.id ? [index().byId[it.id]] : index().all.filter((e) => inDir(e, it.c, it.dir));
          es.forEach((e) => { rec.files.push({ id: e.id, c: e.c, path: e.path, obj: e.bulk ? null : e }); if (e.bulk) S.fs.ops[e.id] = { c: e.c, path: e.path, trashed: tid }; else S.files[e.c] = S.files[e.c].filter((x) => x !== e); });
          if (!it.id) { rec.folders = S.fs.folders.filter((k) => k === c + "|" + it.dir || k.startsWith(c + "|" + it.dir + "/")); S.fs.folders = S.fs.folders.filter((k) => !rec.folders.includes(k)); rec.root = it.dir; S.fs.pins = S.fs.pins.filter(([pc, pd]) => !(pc === c && (pd === it.dir || pd.startsWith(it.dir + "/")))); }
          S.fs.trash.unshift(rec); tids.push(tid); dirty(); });
        emit(); return { ok: true, tids }; },
      fsRestore(tid, opts) { opts = opts || {}; const rec = S.fs.trash.find((r) => r.tid === tid); if (!rec) return { ok: false, code: "not_found" }; const w = canWrite(rec.c, rec.dir); if (!w.ok) return w;
        const name = opts.as || rec.name; if (taken(rec.c, rec.dir, name)) return { ok: false, code: "name_conflict", name, suggestion: suggest(rec.c, rec.dir, name, rec.kind === "folder") };
        const newRoot = rec.kind === "folder" ? (rec.dir ? rec.dir + "/" : "") + name : null;
        rec.files.forEach((f) => { const p2 = rec.kind === "file" ? pathFor(rec.c, rec.dir, name) : newRoot + f.path.slice(rec.root.length); if (p2 !== f.path) S.fs.alias[f.c + "/" + f.path] = f.id;
          if (f.obj) { f.obj.path = p2; f.obj.c = rec.c; (S.files[rec.c] = S.files[rec.c] || []).push(f.obj); } else S.fs.ops[f.id] = { c: rec.c, path: p2 }; });
        if (rec.kind === "folder") { rec.folders.forEach((k) => S.fs.folders.push(rec.c + "|" + newRoot + k.slice((rec.c + "|" + rec.root).length))); if (!S.fs.folders.includes(rec.c + "|" + newRoot)) S.fs.folders.push(rec.c + "|" + newRoot); }
        S.fs.trash = S.fs.trash.filter((r) => r !== rec); emit(); return rec.kind === "file" ? { ok: true, c: rec.c, path: pathFor(rec.c, rec.dir, name), id: rec.files[0].id } : { ok: true, c: rec.c, dir: newRoot }; },
      fsPin(c, dir) { const i = S.fs.pins.findIndex(([pc, pd]) => pc === c && pd === dir); if (i >= 0) S.fs.pins.splice(i, 1); else S.fs.pins.push([c, dir]); emit(); return { ok: true, pinned: i < 0 }; },
      /* ---------- v0.0.1 operations ---------- */
      restoreFile(c, path, rev) { const f = file(c, path); const old = (S.fileRevs[c + "/" + path] || []).find((r) => r.rev === rev); if (!f || !old) return { ok: false, code: "not_found" }; S.fileRevs[c + "/" + path].push({ rev: f.rev, content: f.content, by: f.by, at: f.at }); f.rev += 1; f.content = old.content; f.by = "Linh (restored r" + rev + ")"; f.at = "Today " + now(); emit(); return { ok: true, rev: f.rev }; },
      armConflict(key) { S.arm = key; emit(); },
      resolveConflict(key, choice) { const c = S.conflicts[key]; if (!c) return { ok: false, code: "not_found" }; const tgt = c.kind === "topic" ? S.wiki[c.pid].find((x) => x.id === c.id) : file(c.pid, c.id); const field = c.kind === "topic" ? "body" : "content"; const revs = c.kind === "topic" ? (S.wikiRevs[c.pid + "/" + c.id] = S.wikiRevs[c.pid + "/" + c.id] || []) : (S.fileRevs[c.pid + "/" + c.id] = S.fileRevs[c.pid + "/" + c.id] || []);
        if (choice === "discard") { delete S.conflicts[key]; emit(); return { ok: true, rev: tgt.rev, kept: "draft" }; }
        const body = choice === "mine" ? c.mine : c.theirs.body.trimEnd() + "\n\n" + c.mineOnly;
        revs.push({ rev: tgt.rev, [field]: tgt[field], body: tgt[field], content: tgt[field], by: tgt.by, at: tgt.at }); tgt.rev += 1; tgt[field] = body; tgt.by = "Linh"; tgt.at = "Today " + now(); if (c.kind === "topic") tgt.authored = "user";
        S.audit.items.unshift(["fixed", `Conflict on “${c.title}” resolved by you · r${c.base} + r${c.theirs.rev} → r${tgt.rev}`, c.kind === "topic" ? c.id : null, "Both parent revisions stay in history.", "au-c" + tgt.rev]); delete S.conflicts[key]; emit(); return { ok: true, rev: tgt.rev }; },
      ingest(id) { const g = (F.ingest || []).find((x) => x.id === id); if (!g || !g.ok) return { ok: false, code: "destination_not_approved" }; const path = g.dest.replace(/^wiki\//, "") + g.slug + ".md"; if (file("wiki", path)) return { ok: true, path, replay: true };
        S.files.wiki.push({ id: newId("wiki", path), c: "wiki", path, type: "md", size: "2 KB", rev: 1, by: "Researcher", at: "Today " + now(), meta: { source: g.id === "wiki" ? "wikipedia" : g.id, url: g.url, pin: g.pin.split(" and ")[0] + " (pinned)", captured: "Today " + now(), summary: "Saved from an approved source with its evidence pin." }, sections: [["Ý chính", "agent"]], content: `# ${g.title}\n\n## Ý chính\n\n- Bản tóm tắt được tạo từ nguồn đã ghim, kèm trích dẫn.\n- Sửa phần nào, phần đó thành của bạn.` });
        S.ingested.push(path); S.ledger.unshift({ at: now(), task: "ingest", agent: "research", adapter: "cli:antigravity", amount: 1, unit: "% window" }); notify(`Saved to Wiki: ${g.title} · 1 request to ${g.host}`, "#/files/wiki/" + encodeURIComponent(path), "ok"); emit(); return { ok: true, path }; },
      promoteMemory(agentId, mid, pid, topicId, cite) { const a = agent(agentId); const m = a && a.memory.find((x) => x.id === mid); const t = S.wiki[pid] && S.wiki[pid].find((x) => x.id === topicId); if (!m || !t) return { ok: false, code: "not_found" }; if (cite == null || !t.sources[cite]) return { ok: false, code: "citation_required" };
        (S.wikiRevs[pid + "/" + topicId] = S.wikiRevs[pid + "/" + topicId] || []).push({ rev: t.rev, body: t.body, by: t.by, at: t.at }); t.rev += 1; t.body += `\n\n${m.text} [${cite + 1}]`; t.by = "You · promoted from " + a.name + " memory"; t.at = "Today " + now();
        S.promoted.push({ agent: agentId, mid, pid, topic: topicId, rev: t.rev }); notify(`Promoted to Knowledge “${t.title}” r${t.rev} · promoted_from ${a.name} ${mid} r${m.rev}`, "#/knowledge/" + pid + "/" + topicId, "ok"); emit(); return { ok: true, rev: t.rev }; },
      auditAction(id, action) { const it = S.audit.items.find((x) => x[4] === id); if (!it) return { ok: false }; S.auditDone[id] = action; if (action === "refresh") { S.staged[it[2]] = true; } emit(); return { ok: true }; },
      publishStaged(pid, id) { const t = S.wiki[pid].find((x) => x.id === id); delete S.staged[id]; (S.wikiRevs[pid + "/" + id] = S.wikiRevs[pid + "/" + id] || []).push({ rev: t.rev, body: t.body, by: t.by, at: t.at }); t.rev += 1; t.by = "Manager (checked)"; t.at = "Today " + now(); t.stale = false; t.sources = t.sources.map((s) => s.replace("2026-w50.md@r1", "2026-w50.md@r2")); emit(); return t.rev; },
      workspace(action) { const w = S.workspace; if (action === "default") { w.root = "E:\\Apollo\\data\\workspace"; w.kind = "portable"; w.state = "ok"; } if (action === "picked") { w.root = F.workspace.picked; w.kind = "custom"; w.state = "ok"; } if (action === "missing") w.state = "missing"; if (action === "retry") w.state = "missing"; if (action === "locate") { w.root = "F:\\Apollo\\data\\workspace"; w.state = "ok"; } if (action === "restore") { w.state = "ok"; w.restored = F.workspace.backup; } if (action === "new") { w.state = "ok"; w.root = "E:\\Apollo\\data\\workspace-new"; w.previous = "E:\\Apollo\\data\\workspace"; } emit(); return w; }
    };
    function conflictOn(kind, pid, id, tgt, mine, base) {
      const key = (kind === "topic" ? "wiki:" : "") + pid + "/" + id; const field = kind === "topic" ? "body" : "content"; S.arm = null;
      const theirs = { rev: tgt.rev + 1, by: kind === "topic" ? "Researcher" : "VS Code (external edit)", at: "Today " + now(), body: tgt[field] + (kind === "topic" ? "\n\nGiá Cold brew cam sả size L điều chỉnh còn 50k từ 21/12 [1]." : "\n\n## Ghi chú\n\nCập nhật logo mới (sửa ngoài Apollo).") };
      const revs = kind === "topic" ? (S.wikiRevs[pid + "/" + id] = S.wikiRevs[pid + "/" + id] || []) : (S.fileRevs[pid + "/" + id] = S.fileRevs[pid + "/" + id] || []);
      revs.push({ rev: tgt.rev, body: tgt[field], content: tgt[field], by: tgt.by, at: tgt.at }); const baseRev = base || tgt.rev; tgt.rev = theirs.rev; tgt[field] = theirs.body; tgt.by = theirs.by; tgt.at = theirs.at;
      const mineOnly = mine.split("\n").filter((l) => l.trim() && !theirs.body.includes(l)).join("\n");
      S.conflicts[key] = { kind, pid, id, title: kind === "topic" ? tgt.title : id.split("/").pop(), base: baseRev, mine, mineOnly, theirs, at: now() };
      notify(`Save paused: “${S.conflicts[key].title}” changed to r${theirs.rev} while you edited. Your text is kept.`, kind === "topic" ? `#/knowledge/${pid}/${id}?conflict=1` : `#/files/${pid}/${encodeURIComponent(id)}?conflict=1`, "warn"); emit(); return { conflict: key };
    }

    const sim = {
      tick, flush,
      runner(state) { S.runner = state; emit(); },
      exhaustCodex() { adapter("cli:codex").windows[0].used = 100; notify("Codex CLI quota exhausted · resets in 2 h 10 min", "#/usage", "warn"); emit(); },
      resetQuota() { adapter("cli:codex").windows[0].used = 41; emit(); },
      reset() { S = fresh(); emit(); },
      state: () => S
    };

    return { fold, now, agent, adapter, project, collection, file, fileAt, fs, lab, task, tasks, agentState, submit, ops, sim, subscribe: (f) => subs.push(f),
      get S() { return S; }, projects: F.projects, journeys: F.journeys, spend: F.spend };
  }
  root.Apollo0 = { create };
})(typeof window !== "undefined" ? window : globalThis);
