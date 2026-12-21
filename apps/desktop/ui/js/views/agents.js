// Agents (`#/agents`, `#/agents/:id/:tab`): readiness and tested version per agent, with the Overview and
// private Memory tabs. Memory belongs to one agent: it is read only on that agent's own tab and never in
// Knowledge, search, the palette or a link from another screen. Promote to Knowledge needs a topic and a
// citation. Gate: X1.5 (readiness), AM1.1 to AM1.3 (Memory). The Skills and MCP tabs open their own screens.

import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { rerender } from "../render.js";
import { surfaceModel, surfaceOn } from "../surfaces.js";
import { title } from "./common.js";
import { canAct, emptyState, frame, listPage, meter, notFoundView, perform, scopePill, tabRow, unavailableView } from "./kit.js";

const ui = { q: "", promote: null, result: null };

const READY_TONE = { ready: "ok", signin: "warn", unknown: "off" };
export const agentHref = (id, tab = "overview") => `#/agents/${id}${tab === "overview" ? "" : `/${tab}`}`;

export function agentsView(route) {
  const model = surfaceModel("agents");
  if (!model) return unavailableView("nav.agents");
  const [, id, tab = "overview"] = route.parts;
  if (route.parts.length > 3) return notFoundView();
  const agents = model.agents ?? [];
  if (id) {
    const agent = agents.find((entry) => entry.id === id);
    if (!agent && model.state === "ready") return notFoundView();
    if (!["overview", "memory"].includes(tab)) return notFoundView();
    return agent ? agentPage(model, agent, tab) : listPage(t("nav.agents"), null, frame(model, { ready: () => null }));
  }
  return listPage(t("nav.agents"), t("sf.agents.sub"), frame(model, { isEmpty: () => !agents.length, empty: emptyState("empty", "users", t("sf.agents.empty.title"), t("sf.agents.empty.body")), ready: () => agentGrid(agents) }));
}

function readiness(agent) {
  return h("span", { class: `st ${READY_TONE[agent.ready] ?? "off"}`, "data-ready": agent.ready }, t(`sf.agents.ready.${agent.ready}`));
}

function agentGrid(agents) {
  return h(
    "div",
    { class: "stack gap-16" },
    h("ul", { class: "clean stack-cards" }, agents.map((agent) => h("li", { class: "card pad", "data-agent": agent.id }, h("div", { class: "row wrap" }, h("a", { class: "t grow", href: agentHref(agent.id), "data-k": `ag-${agent.id}` }, agent.name), readiness(agent)), h("p", { class: "small faint" }, agent.role), h("div", { class: "row wrap small" }, h("span", { class: "tag" }, agent.adapter), agent.version ? h("span", { class: "tag" }, t("sf.agents.tested", { version: agent.version })) : h("span", { class: "tag" }, t("sf.agents.version_unknown")), h("span", { class: "tag" }, t("sf.agents.memories", { n: agent.memory?.items?.length ?? 0 })))))),
    h("div", { class: "notice info" }, icon("info", "s"), h("span", { class: "grow" }, t("sf.agents.native"))),
  );
}

function agentPage(model, agent, tab) {
  const tabs = [{ id: "overview", label: t("sf.agents.overview"), href: agentHref(agent.id) }, { id: "memory", label: t("sf.agents.memory"), href: agentHref(agent.id, "memory") }];
  return h(
    "div",
    { class: "page", "data-agent-page": agent.id },
    h("a", { class: "btn sm ghost backlink", href: "#/agents", "data-k": "ag-back", "aria-label": t("sf.back") }, icon("back", "xs")),
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(agent.name), h("p", { class: "sub" }, agent.role)), readiness(agent)),
    tabRow(t("sf.agents.tabs"), tabs, tab, "ag-tab"),
    h("div", { class: "mt-16" }, frame(model, { ready: () => (tab === "overview" ? overview(agent) : memory(model, agent)) })),
  );
}

function overview(agent) {
  return h(
    "div",
    { class: "stack gap-16" },
    h("dl", { class: "kv card pad" }, h("dt", {}, t("sf.agents.adapter")), h("dd", {}, agent.adapter), h("dt", {}, t("sf.agents.model")), h("dd", {}, agent.model), h("dt", {}, t("sf.agents.version")), h("dd", {}, agent.version ?? t("sf.agents.version_unknown"))),
    agent.ready === "signin" ? h("div", { class: "notice warn", "data-k": "ag-signin" }, icon("key", "s"), h("span", { class: "grow" }, t("sf.agents.signin"))) : null,
    h("div", { class: "card pad stack" }, h("h2", { class: "h3" }, t("sf.agents.windows")), (agent.windows ?? []).length ? agent.windows.map((window) => (window.pct === null ? h("div", { class: "row small", "data-usage": "unknown" }, h("span", { class: "grow" }, window.label), h("span", { class: "tag" }, t("sf.usage.unknown"))) : meter(window.label, window.pct, `${window.pct}%`, `ag-win-${window.label}`))) : h("p", { class: "small faint" }, t("sf.agents.no_windows"))),
    h("div", { class: "row wrap" }, surfaceOn("skills") ? h("a", { class: "btn", href: "#/skills", "data-k": "ag-skills" }, icon("bolt", "xs"), t("nav.skills")) : null, surfaceOn("mcp") ? h("a", { class: "btn", href: "#/mcp", "data-k": "ag-mcp" }, icon("plug", "xs"), t("nav.mcp")) : null),
  );
}

function memory(model, agent) {
  const mem = agent.memory;
  if (!mem || mem.state === "denied") return emptyState("denied", "lock", t("sf.memory.denied.title"), t("sf.memory.denied.body"));
  const needle = ui.q.trim().toLowerCase();
  const items = mem.items.filter((item) => !needle || item.text.toLowerCase().includes(needle));
  const topics = model.topics ?? [];
  return h(
    "div",
    { class: "stack gap-16", "data-memory": agent.id },
    h("div", { class: "row wrap" }, scopePill("private"), h("span", { class: "small faint" }, t("sf.memory.private", { name: agent.name }))),
    mem.receipt ? h("div", { class: "notice info", "data-k": "mem-receipt" }, icon("info", "s"), h("span", { class: "grow" }, t("sf.memory.receipt", { n: mem.receipt.count, at: dateTime(mem.receipt.at) }))) : h("div", { class: "notice off", "data-k": "mem-receipt" }, icon("info", "s"), h("span", { class: "grow" }, t("sf.memory.no_receipt"))),
    ui.result ? h("div", { class: `notice ${ui.result.ok ? "ok" : "err"}`, role: "status", "data-k": "mem-result" }, icon(ui.result.ok ? "check" : "alert", "s"), h("span", { class: "grow" }, ui.result.ok ? t("sf.memory.promoted") : t("sf.memory.promote_failed"))) : null,
    h("label", { class: "field" }, h("span", { class: "sr-only" }, t("sf.memory.search", { name: agent.name })), h("input", { class: "input", type: "search", "data-k": "mem-search", placeholder: t("sf.memory.search", { name: agent.name }), value: ui.q, oninput: (event) => ((ui.q = event.currentTarget.value), rerender()) })),
    mem.items.length
      ? items.length
        ? h("ul", { class: "clean list card", "aria-label": t("sf.agents.memory") }, items.map((item) => h("li", { class: "li", "data-memory-item": item.id }, icon("brain", "s"), h("span", { class: "stack grow" }, h("span", {}, item.text), h("span", { class: "xs faint" }, `${dateTime(item.at)}${item.source ? ` · ${item.source}` : ""}`)), h("button", { class: "btn sm", type: "button", "data-k": `mem-promote-${item.id}`, disabled: !canAct(model, "promote"), onclick: () => ((ui.promote = { item: item.id, topic: "", citation: item.source ?? "" }), (ui.result = null), rerender()) }, t("sf.memory.promote")))))
        : h("div", { class: "empty", "data-state": "no_match" }, h("div", { class: "t" }, t("sf.knowledge.nomatch")))
      : emptyState("empty", "brain", t("sf.memory.empty.title"), t("sf.memory.empty.body")),
    ui.promote ? promoteForm(model, agent, topics) : null,
  );
}

function promoteForm(model, agent, topics) {
  const form = ui.promote;
  const ready = form.topic && form.citation.trim();
  return h(
    "form",
    { class: "card pad stack", "data-k": "mem-form", "aria-label": t("sf.memory.promote_title"), onsubmit: async (event) => {
      event.preventDefault();
      if (!ready) return;
      ui.result = await perform(model, "promote", { agent: agent.id, ...form });
      if (ui.result.ok) ui.promote = null;
      rerender();
    } },
    h("h2", { class: "h3" }, t("sf.memory.promote_title")),
    h("p", { class: "small faint" }, t("sf.memory.promote_body")),
    h("label", { class: "field" }, h("span", {}, t("sf.memory.topic")), h("select", { class: "input", "data-k": "mem-topic", onchange: (event) => ((form.topic = event.currentTarget.value), rerender()) }, h("option", { value: "" }, t("sf.memory.choose")), topics.map((topic) => h("option", { value: topic.id, selected: form.topic === topic.id }, topic.title)))),
    h("label", { class: "field" }, h("span", {}, t("sf.memory.citation")), h("input", { class: "input", "data-k": "mem-citation", value: form.citation, oninput: (event) => { form.citation = event.currentTarget.value; event.currentTarget.form.querySelector("[data-k=mem-confirm]").disabled = !(form.topic && form.citation.trim()); } })),
    h("div", { class: "actions" }, h("button", { class: "btn primary", type: "submit", "data-k": "mem-confirm", disabled: !ready }, t("sf.memory.confirm")), h("button", { class: "btn", type: "button", "data-k": "mem-cancel", onclick: () => ((ui.promote = null), rerender()) }, t("workspace.action.cancel"))),
  );
}

/** Agents for the palette. Never memory text. */
export function agentSearch(needle) {
  const model = surfaceModel("agents");
  if (!model || model.state !== "ready") return [];
  return (model.agents ?? []).filter((agent) => `${agent.name} ${agent.role}`.toLowerCase().includes(needle)).map((agent) => ({ id: `agent-${agent.id}`, icon: "users", label: agent.name, detail: t("nav.agents"), href: agentHref(agent.id) }));
}
