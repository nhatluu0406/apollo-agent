/* Apollo v0 mock client. One object stands in for the per-feature local APIs (docs/apollo-v0/API.md).
   It owns a deterministic fixture runtime: tasks with plan DAGs, agents, quotas, labs, Wiki, files and decisions.
   Nothing here calls a model, a CLI, Docker or the file system. `sim.*` methods exist only in the prototype. */
(function (root) {
  "use strict";
  const F = root.APOLLO0;
  const clone = (o) => JSON.parse(JSON.stringify(o));
  const fold = (s) => String(s || "").toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/đ/g, "d");
  const KEY = "apollo-v0-state", VERSION = 5;

  function create(storage) {
    let S, subs = [];
    const fresh = () => ({
      v: VERSION, clock: 0, tasks: {}, order: [], decisions: {}, ledger: [], notes: [], used: {},
      agents: clone(F.agents), adapters: clone(F.adapters), labs: clone(F.labs), files: clone(F.files), wiki: clone(F.wiki), audit: clone(F.audit), schedules: clone(F.schedules), mcp: clone(F.mcp), skills: clone(F.skills),
      events: clone(F.events), away: clone(F.away), awayDone: {}, awayDismissed: false, wikiRevs: {}, fileRevs: {}, history: clone(F.history), runner: "up", policy: { fallback: true, threshold: 80, askOverBudget: true }, n: 3005
    });
    const load = () => { try { const s = storage && JSON.parse(storage.getItem(KEY) || "null"); if (s && s.v === VERSION) return s; } catch (e) {} return fresh(); };
    const save = () => { try { storage && storage.setItem(KEY, JSON.stringify(S)); } catch (e) {} };
    const emit = () => { save(); subs.forEach((f) => { try { f(); } catch (e) { console.error(e); } }); };
    S = load();

    /* ---------- time ---------- */
    const hm = (sec) => { const m = 9 * 60 + 30 + Math.floor(sec / 60); return `${String(Math.floor(m / 60) % 24).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`; };
    const now = () => hm(S.clock);

    /* ---------- lookups ---------- */
    const agent = (id) => S.agents.find((a) => a.id === id);
    const adapter = (id) => S.adapters.find((a) => a.id === id);
    const project = (id) => F.projects.find((p) => p.id === id) || null;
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
        feed: [{ k: "user", text, attach: attach && attach.length ? attach : J.attach || [], at: now() }], artifacts: [], cost: 0, quota: {}, result: null, decision: null };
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
        case "art": { const s = step(t, a1); const art = Object.assign({ step: a1, agent: s.agent, at: now(), project: t.project }, a2); s.arts.push(art); t.artifacts.push(art); break; }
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
        case "result": t.result = { text: a1, checks: a2, cost: a3, at: now() }; t.status = "succeeded"; t.feed.push({ k: "result", at: now() }); notify(`Done: ${t.title}`, "#/chat/" + t.id, "ok");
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
      saveFile(pid, path, content, notifyMgr) { const f = S.files[pid].find((x) => x.path === path); (S.fileRevs[pid + "/" + path] = S.fileRevs[pid + "/" + path] || []).push({ rev: f.rev, content: f.content, by: f.by, at: f.at }); f.rev += 1; f.content = content; f.by = "Linh"; f.at = "Today " + now();
        if (notifyMgr) { notify(`Manager reviewed your edit to ${path.split("/").pop()}: no conflicts. Wiki “Thương hiệu Lá Me” refreshed.`, "#/knowledge/" + pid + "/brand", "ok"); } emit(); return f.rev; },
      saveTopic(pid, id, body, notifyMgr) { const t = S.wiki[pid].find((x) => x.id === id); (S.wikiRevs[pid + "/" + id] = S.wikiRevs[pid + "/" + id] || []).push({ rev: t.rev, body: t.body, by: t.by, at: t.at }); t.rev += 1; t.body = body; t.by = "Linh"; t.at = "Today " + now(); t.authored = "user";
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
      readNotes() { S.notes.forEach((n) => { n.read = true; }); emit(); }
    };

    const sim = {
      tick, flush,
      runner(state) { S.runner = state; emit(); },
      exhaustCodex() { adapter("cli:codex").windows[0].used = 100; notify("Codex CLI quota exhausted · resets in 2 h 10 min", "#/usage", "warn"); emit(); },
      resetQuota() { adapter("cli:codex").windows[0].used = 41; emit(); },
      reset() { S = fresh(); emit(); },
      state: () => S
    };

    return { fold, now, agent, adapter, project, lab, task, tasks, agentState, submit, ops, sim, subscribe: (f) => subs.push(f),
      get S() { return S; }, projects: F.projects, journeys: F.journeys, spend: F.spend };
  }
  root.Apollo0 = { create };
})(typeof window !== "undefined" ? window : globalThis);
