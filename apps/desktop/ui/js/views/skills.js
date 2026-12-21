// Skills (`#/skills[/:id]`) and MCP (`#/mcp[/:id]`). A skill has its source, provenance and revision pin, and a
// mode per agent: Off, Auto, Always or Block. An MCP server shows its health, destination and data policy and
// each tool's policy with the reason a tool is denied. Both are read-only without the action. Gates: SK1.1,
// SK1.2 (Skills), MCP1.1, MCP1.2 (MCP) (screen contract 4.11).

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { surfaceModel } from "../surfaces.js";
import { title } from "./common.js";
import { canAct, emptyState, frame, listPage, notFoundView, perform, unavailableView } from "./kit.js";

const MODES = ["off", "auto", "always", "block"];
const HEALTH = { healthy: "ok", unreachable: "err", unknown: "off" };

export function skillsView(route) {
  const model = surfaceModel("skills");
  if (!model) return unavailableView("nav.skills");
  const id = route.parts[1];
  if (route.parts.length > 2) return notFoundView();
  const skills = model.skills ?? [];
  if (id) {
    const skill = skills.find((entry) => entry.id === id);
    if (!skill && model.state === "ready") return notFoundView();
    return skill ? skillPage(model, skill) : listPage(t("nav.skills"), null, frame(model, { ready: () => null }));
  }
  return listPage(t("nav.skills"), t("sf.skills.sub"), frame(model, { isEmpty: () => !skills.length, empty: emptyState("empty", "bolt", t("sf.skills.empty.title"), t("sf.skills.empty.body")), ready: () => h("ul", { class: "clean list card" }, skills.map((skill) => h("li", { class: "li", "data-skill": skill.id }, icon("bolt", "s"), h("span", { class: "stack grow" }, h("a", { class: "t ell", href: `#/skills/${skill.id}`, "data-k": `sk-${skill.id}` }, skill.name), h("span", { class: "xs faint" }, `${t(`sf.skills.source.${skill.source}`)} · ${skill.revision}`)), h("span", { class: "tag" }, t("sf.skills.agents", { n: skill.agents.length }))))) }));
}

function skillPage(model, skill) {
  return h(
    "div",
    { class: "page narrow", "data-skill-page": skill.id },
    h("a", { class: "btn sm ghost backlink", href: "#/skills", "data-k": "sk-back", "aria-label": t("sf.back") }, icon("back", "xs")),
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(skill.name), h("p", { class: "sub" }, skill.description))),
    frame(model, {
      ready: () =>
        h(
          "div",
          { class: "stack gap-16" },
          h("dl", { class: "kv card pad" }, h("dt", {}, t("sf.skills.provenance")), h("dd", {}, skill.provenance), h("dt", {}, t("sf.skills.revision")), h("dd", { class: "mono" }, skill.revision), h("dt", {}, t("sf.skills.source")), h("dd", {}, t(`sf.skills.source.${skill.source}`))),
          h("div", { class: "notice info" }, icon("info", "s"), h("span", { class: "grow" }, t("sf.skills.scope"))),
          h("section", { class: "card pad stack" }, h("h2", { class: "h3" }, t("sf.skills.modes")), skill.agents.map((agent) => h("div", { class: "row wrap", "data-agent": agent.id }, h("span", { class: "grow" }, agent.name), h("div", { class: "seg", role: "radiogroup", "aria-label": t("sf.skills.mode_for", { name: agent.name }) }, MODES.map((mode) => h("button", { type: "button", role: "radio", "aria-checked": String(agent.mode === mode), "aria-pressed": String(agent.mode === mode), "data-k": `sk-${agent.id}-${mode}`, disabled: !canAct(model, "mode"), onclick: () => perform(model, "mode", { skill: skill.id, agent: agent.id, mode }, t("sf.skills.saved")) }, t(`sf.skills.mode.${mode}`))))))),
          skill.agents.some((agent) => agent.mode === "block") ? h("p", { class: "hint", "data-k": "sk-block-note" }, t("sf.skills.block_note")) : null,
          !canAct(model, "mode") ? h("p", { class: "hint", "data-k": "sk-readonly" }, t("sf.readonly")) : null,
        ),
    }),
  );
}

export function mcpView(route) {
  const model = surfaceModel("mcp");
  if (!model) return unavailableView("nav.mcp");
  const id = route.parts[1];
  if (route.parts.length > 2) return notFoundView();
  const servers = model.servers ?? [];
  if (id) {
    const server = servers.find((entry) => entry.id === id);
    if (!server && model.state === "ready") return notFoundView();
    return server ? serverPage(model, server) : listPage(t("nav.mcp"), null, frame(model, { ready: () => null }));
  }
  return listPage(t("nav.mcp"), t("sf.mcp.sub"), frame(model, { isEmpty: () => !servers.length, empty: emptyState("empty", "plug", t("sf.mcp.empty.title"), t("sf.mcp.empty.body")), ready: () => h("ul", { class: "clean list card" }, servers.map((server) => h("li", { class: "li", "data-server": server.id }, icon("plug", "s"), h("span", { class: "stack grow" }, h("a", { class: "t ell", href: `#/mcp/${server.id}`, "data-k": `mcp-${server.id}` }, server.name), h("span", { class: "xs faint" }, server.destination)), h("span", { class: `st ${HEALTH[server.health] ?? "off"}`, "data-health": server.health }, t(`sf.mcp.health.${server.health}`))))) }));
}

function serverPage(model, server) {
  const editable = canAct(model, "policy");
  return h(
    "div",
    { class: "page narrow", "data-server-page": server.id },
    h("a", { class: "btn sm ghost backlink", href: "#/mcp", "data-k": "mcp-back", "aria-label": t("sf.back") }, icon("back", "xs")),
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(server.name), h("p", { class: "sub mono small" }, server.destination)), h("span", { class: `st ${HEALTH[server.health] ?? "off"}` }, t(`sf.mcp.health.${server.health}`))),
    frame(model, {
      ready: () =>
        h(
          "div",
          { class: "stack gap-16" },
          h("dl", { class: "kv card pad" }, h("dt", {}, t("sf.mcp.data")), h("dd", {}, t(`sf.mcp.data.${server.data}`)), h("dt", {}, t("sf.mcp.destination")), h("dd", { class: "mono" }, server.destination)),
          h("div", { class: "notice info" }, icon("info", "s"), h("span", { class: "grow" }, t("sf.mcp.global"))),
          h("section", {}, h("h2", { class: "h3" }, t("sf.mcp.tools")), h("ul", { class: "clean list card mt-8" }, server.tools.map((tool) => h("li", { class: "li", "data-tool": tool.name }, h("span", { class: "stack grow" }, h("span", { class: "mono" }, tool.name), tool.reason ? h("span", { class: "xs faint", "data-k": `mcp-why-${tool.name}` }, t(`sf.mcp.reason.${tool.reason}`)) : null), h("select", { class: "input sel", "aria-label": t("sf.mcp.policy_for", { name: tool.name }), "data-k": `mcp-policy-${tool.name}`, disabled: !editable, onchange: (event) => perform(model, "policy", { server: server.id, tool: tool.name, policy: event.currentTarget.value }, t("sf.mcp.saved")) }, ["allow", "ask", "deny"].map((policy) => h("option", { value: policy, selected: tool.policy === policy }, t(`sf.mcp.policy.${policy}`)))))))),
          !editable ? h("p", { class: "hint", "data-k": "mcp-readonly" }, t("sf.mcp.readonly")) : null,
        ),
    }),
  );
}
