// Test-only view models for the second D2.7 group: Schedules, Skills, MCP, Labs and Settings ›
// Documents. They register sources in the renderer's `surfaces` registry after `space_bridge.js`.
// View shapes, not wire DTOs; each screen's gate is named in the screen contract. Nothing here ships.
import("./js/surfaces.js").then(async () => {
  const sf = window.__sf;
  if (!sf || sf.models.schedules) return "installed";
  const record = (name, payload) => sf.calls.push({ name, payload });
  const iso = (d, h) => `2026-01-${String(d).padStart(2, "0")}T${String(h).padStart(2, "0")}:00:00Z`;
  const run = "e0000000-0000-4000-8000-000000000001";

  sf.models.schedules = {
    state: "ready",
    items: [
      { id: "s1", name: "Weekly retention check", cadence: "Every Monday 09:00", tz: "Asia/Ho_Chi_Minh", status: "active", next: iso(19, 2), agent: "Manager", project: "Notes", catchup: "run_once", grantExpires: iso(28, 0), occurrences: [{ id: "o1", at: iso(12, 2), state: "done", href: `#/runs/${run}` }, { id: "o2", at: iso(19, 2), state: "upcoming" }, { id: "o3", at: iso(15, 2), state: "running", href: `#/runs/${run}` }] },
      { id: "s2", name: "Digest of new notes", cadence: "Daily 18:00", tz: "Asia/Ho_Chi_Minh", status: "paused", next: null, agent: "Researcher", project: "Notes", catchup: "skip", grantExpires: iso(28, 0), occurrences: [{ id: "o4", at: iso(14, 11), state: "missed" }] },
      { id: "s3", name: "Quarterly vendor review", cadence: "Every 3 months", tz: "Asia/Ho_Chi_Minh", status: "expired", next: null, agent: "Manager", project: "Notes", catchup: "ask", grantExpires: iso(5, 0), occurrences: [] },
    ],
    act: async (name, p) => {
      record(`schedules.${name}`, p);
      const item = sf.models.schedules.items.find((i) => i.id === p.id);
      if (name === "pause") item.status = "paused";
      if (name === "resume") item.status = "active";
      if (name === "catchup") item.catchup = p.value;
      if (name === "stop") item.occurrences.find((o) => o.id === p.occurrence).state = "skipped";
      return { ok: true };
    },
  };

  sf.models.skills = {
    state: "ready",
    skills: [
      { id: "review", name: "Code review", description: "Checks a change against the project's rules.", source: "apollo", provenance: "Apollo catalog · signed", revision: "a1b2c3d", agents: [{ id: "manager", name: "Manager", mode: "auto" }, { id: "coder", name: "Coder", mode: "always" }, { id: "researcher", name: "Researcher", mode: "block" }] },
      { id: "search", name: "Web search", description: "Native to the CLI.", source: "native", provenance: "Provided by Codex CLI", revision: "native", agents: [{ id: "manager", name: "Manager", mode: "off" }] },
    ],
    act: async (name, p) => { record(`skills.${name}`, p); const skill = sf.models.skills.skills.find((s) => s.id === p.skill); skill.agents.find((a) => a.id === p.agent).mode = p.mode; return { ok: true }; },
  };

  sf.models.mcp = {
    state: "ready",
    servers: [
      { id: "files", name: "Local files", health: "healthy", destination: "stdio: apollo-files", data: "local", tools: [{ name: "read_file", policy: "allow" }, { name: "write_file", policy: "ask" }] },
      { id: "web", name: "Web fetch", health: "unreachable", destination: "https://tools.example.test/mcp", data: "external", tools: [{ name: "fetch", policy: "deny", reason: "destination" }, { name: "post", policy: "deny", reason: "data" }] },
      { id: "wiki", name: "Wiki", health: "unknown", destination: "stdio: wiki", data: "local", tools: [] },
    ],
    act: async (name, p) => { record(`mcp.${name}`, p); const tool = sf.models.mcp.servers.find((s) => s.id === p.server).tools.find((x) => x.name === p.tool); tool.policy = p.policy; return { ok: true }; },
  };

  sf.models.labs = {
    state: "ready",
    prerequisites: { docker: "ok", isolation: "passed" },
    labs: [
      { id: "site", name: "Landing page", image: "node:20-slim", status: "running", source: "C:\\fixture\\site", net: "allow: registry.npmjs.org", cpu: 35, ram: 1.4, ramMax: 4, logs: ["$ npm test", "PASS price.test.ts", "2 passed"], tests: ["2 passed, 0 failed"], changes: [{ path: "src/lib/price.ts", added: 3, removed: 1, conflict: false }, { path: "src/menu.ts", added: 8, removed: 0, conflict: true }], preview: { state: "ready", text: "Landing page preview (fixture)" } },
      { id: "api", name: "Orders API", image: "python:3.12-slim", status: "stopped", source: "C:\\fixture\\api", net: "none", cpu: 0, ram: 0, ramMax: 4, logs: [], tests: [], changes: [], preview: { state: "failed" } },
    ],
    act: async (name, p) => { record(`labs.${name}`, p); const lab = sf.models.labs.labs.find((l) => l.id === p.id); if (name === "stop") lab.status = "stopped"; if (name === "start") lab.status = "running"; return { ok: true }; },
  };

  sf.models.documentFormats = {
    state: "ready",
    addon: "off",
    formats: [
      { id: "md", label: "Markdown and text", extensions: [".md", ".txt"], state: "ready" },
      { id: "office", label: "Word, Excel and PowerPoint", extensions: [".docx", ".xlsx", ".pptx"], state: "preview", reason: "edit_needs_addon" },
      { id: "pdf", label: "PDF", extensions: [".pdf"], state: "preview", reason: "too_large" },
      { id: "cad", label: "CAD drawings", extensions: [".dwg"], state: "unavailable" },
    ],
    act: async (name, p) => { record(`documentFormats.${name}`, p); sf.models.documentFormats.addon = p.on ? "on" : "off"; return { ok: true }; },
  };
  return "installed";
});
