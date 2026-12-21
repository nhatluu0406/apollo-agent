// Test-only view models for the D2.7 screens, registered as sources in the renderer's `surfaces`
// registry. Production registers none. The shapes are the renderer's own view models, not wire
// DTOs, and each screen's integration gate is named in the screen contract. Nothing here ships.
import("./js/surfaces.js").then(async (module) => {
  if (window.__sf) return "installed";
  const { surfaces } = module;
  const { rerender } = await import("./js/render.js");
  const at = (n) => `2026-01-${String(10 + n).padStart(2, "0")}T09:00:00Z`;
  const sf = (window.__sf = { calls: [], models: {} });
  const record = (name, payload) => sf.calls.push({ name, payload });

  const area = ["policy", "ops", "vendors"];
  const nodes = (prefix, n) => Array.from({ length: n }, (_, i) => ({ id: `${prefix}${i}`, label: `${prefix === "k" ? "Topic" : "Doc"} ${i} ${area[i % 3]}`, group: area[i % 3], href: prefix === "k" ? `#/knowledge/notes/t/t${i % 4}` : `#/files/doc/d0000000-0000-4000-8000-00000000000${1 + (i % 3)}`, evidence: i % 4 === 0 }));
  const edges = (prefix, n) => Array.from({ length: n }, (_, i) => ({ from: `${prefix}${i}`, to: `${prefix}${(i * 3 + 1) % n}` })).filter((e) => e.from !== e.to);

  sf.models.knowledge = {
    state: "ready",
    projects: [{ id: "notes", name: "Notes" }, { id: "lame", name: "Cà phê Lá Me" }],
    topics: [
      { id: "t0", project: "notes", title: "Retention policy", readers: ["Manager", "Researcher"], updated: at(1), status: "published", body: ["Backups are kept for 90 days.", "Older copies are removed after review."], sources: [{ id: "s1", label: "Retention.md", href: "#/files/doc/d0000000-0000-4000-8000-000000000001", revision: "r4" }] },
      { id: "t1", project: "notes", title: "Backup schedule", readers: ["Manager"], updated: at(2), status: "staged", body: ["Nightly at 02:00."], sources: [] },
      { id: "t2", project: "notes", title: "Vendor terms", readers: [], updated: at(3), status: "disputed", body: ["Terms changed in March."], sources: [] },
      { id: "t3", project: "notes", title: "Glossary", readers: ["Manager", "Coder"], updated: at(4), status: "published", body: ["Terms used across the project."], sources: [] },
      { id: "l0", project: "lame", title: "Menu notes", readers: ["Researcher"], updated: at(5), status: "published", body: ["Seasonal menu."], sources: [] },
    ],
    audit: [
      { id: "a1", project: "notes", topic: "t0", kind: "stale", text: "Retention policy" },
      { id: "a2", project: "notes", topic: "t3", kind: "uncited", text: "Glossary" },
      { id: "a3", project: "notes", topic: "t2", kind: "revoked", text: "Vendor terms" },
    ],
    graphs: { notes: { nodes: nodes("k", 12), edges: edges("k", 12) }, lame: { nodes: [], edges: [] } },
    act: async (name, p) => {
      record(`knowledge.${name}`, p);
      const m = sf.models.knowledge;
      if (name === "audit") m.audit = m.audit.filter((a) => a.id !== p.id);
      if (name === "publish" || name === "discard") m.topics.find((x) => x.id === p.id).status = "published";
      return { ok: true };
    },
  };

  sf.models.filesGraph = { state: "ready", nodes: nodes("f", 14), edges: edges("f", 14) };

  const secret = "SECRET-MEMORY-PHRASE";
  sf.models.agents = {
    state: "ready",
    topics: [{ id: "t0", title: "Retention policy" }, { id: "t3", title: "Glossary" }],
    agents: [
      { id: "manager", name: "Manager", role: "Plans and routes the work", adapter: "Codex CLI", model: "default", ready: "ready", version: "0.4.1", windows: [{ label: "5-hour window", pct: 42 }, { label: "Weekly", pct: null }], memory: { receipt: { count: 3, at: at(2) }, items: [{ id: "m1", text: "Owner prefers short reports.", at: at(1), source: "Chat 12 Jan" }, { id: "m2", text: "Retention is 90 days.", at: at(2), source: "Retention.md r4" }, { id: "m3", text: "Reports go to the project folder.", at: at(3), source: "" }] } },
      { id: "coder", name: "Coder", role: "Writes and tests code", adapter: "Claude Code", model: "sonnet", ready: "signin", version: "2.1.0", windows: [], memory: { receipt: null, items: [{ id: "m9", text: `${secret} deploy key rotation`, at: at(3), source: "Task 7" }] } },
      { id: "researcher", name: "Researcher", role: "Finds and cites sources", adapter: "Antigravity", model: "default", ready: "unknown", version: null, windows: [], memory: { state: "denied", items: [] } },
    ],
    act: async (name, p) => { record(`agents.${name}`, p); return sf.models.agents.failPromote ? { error: { code: "revision_conflict" } } : { ok: true }; },
  };

  sf.models.usage = {
    state: "ready",
    agents: [
      { id: "manager", name: "Manager", rows: [{ id: "w5", label: "5-hour window", kind: "actual", used: 42, limit: 100, unit: "%", resets: at(5) }, { id: "wk", label: "Weekly", kind: "unknown" }, { id: "tok", label: "Tokens this run", kind: "estimated", used: 18000, limit: 60000, unit: "tokens" }] },
      { id: "coder", name: "Coder", rows: [{ id: "w5", label: "5-hour window", kind: "unknown" }] },
    ],
  };

  sf.models.notifications = {
    state: "ready",
    items: [
      { id: "n1", kind: "decision", text: "Push to the repository needs your decision", href: "#/inbox", at: at(5), unread: true },
      { id: "n2", kind: "result", text: "Compare retention policy finished", href: "#/activity", at: at(4), unread: true },
      { id: "n3", kind: "quota", text: "Codex quota resets tomorrow", href: "#/usage", at: at(3), unread: false },
    ],
    act: async (name, p) => { record(`notifications.${name}`, p); sf.models.notifications.items.find((i) => i.id === p.id).unread = false; return { ok: true }; },
  };

  sf.enable = (ids) => { for (const id of ids) surfaces.sources[id] = () => sf.models[id]; rerender(); };
  sf.disable = (ids) => { for (const id of ids) delete surfaces.sources[id]; rerender(); };
  sf.redraw = rerender;
  return "installed";
});
