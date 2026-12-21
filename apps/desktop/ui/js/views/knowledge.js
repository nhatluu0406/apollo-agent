// Knowledge (`#/knowledge`): shared project topics with their readers, the audit list with one action
// per item, staged refresh with Publish or Discard, and the Knowledge graph. Private Agent Memory never
// appears here, in search or in a direct link. Gate: W1.1 to W1.4 (screen contract 4.10).

import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { rerender } from "../render.js";
import { surfaceModel } from "../surfaces.js";
import { graphPanel } from "./graph.js";
import { canAct, frame, listPage, notFoundView, perform, scopePill, tabRow, unavailableView } from "./kit.js";
import { title } from "./common.js";

const ui = { q: "" };

export const knowledgeHref = (project, tab, topic) => `#/knowledge/${project}${tab === "topics" ? "" : `/${tab}${topic ? `/${topic}` : ""}`}`;

export function knowledgeView(route) {
  const model = surfaceModel("knowledge");
  if (!model) return unavailableView("nav.knowledge");
  const [, projectId, tab = "topics", topicId] = route.parts;
  const projects = model.projects ?? [];
  const project = projects.find((entry) => entry.id === (projectId ?? projects[0]?.id)) ?? null;
  if (projectId && !project && model.state === "ready") return notFoundView();
  if (!["topics", "audit", "graph", "t"].includes(tab) || route.parts.length > 4) return notFoundView();

  const topics = (model.topics ?? []).filter((topic) => topic.project === project?.id);
  const audit = (model.audit ?? []).filter((item) => item.project === project?.id);
  const body = () => {
    if (tab === "t") return topicPage(model, project, topics.find((topic) => topic.id === topicId));
    return h(
      "div",
      {},
      tabRow(t("sf.knowledge.tabs"), [{ id: "topics", label: t("sf.knowledge.topics"), href: knowledgeHref(project.id, "topics") }, { id: "audit", label: `${t("sf.knowledge.audit")} (${audit.length})`, href: knowledgeHref(project.id, "audit") }, { id: "graph", label: t("sf.knowledge.graph"), href: knowledgeHref(project.id, "graph") }], tab, "kn-tab"),
      h("div", { class: "mt-16" }, tab === "topics" ? topicList(topics, project) : tab === "audit" ? auditList(model, audit) : graphPanel(model.graphs?.[project.id] ?? { nodes: [], edges: [] }, `kg-${project.id}`)),
    );
  };
  return listPage(t("nav.knowledge"), project ? h("span", { class: "row wrap" }, h("span", {}, project.name), scopePill("shared")) : null, frame(model, { isEmpty: () => !projects.length, empty: h("div", { class: "empty", "data-state": "empty" }, icon("book"), h("div", { class: "t" }, t("sf.knowledge.empty.title")), h("p", {}, t("sf.knowledge.empty.body"))), ready: body }));
}

function topicList(topics, project) {
  const needle = ui.q.trim().toLowerCase();
  const rows = topics.filter((topic) => !needle || `${topic.title} ${(topic.body ?? []).join(" ")}`.toLowerCase().includes(needle));
  return h(
    "div",
    { class: "stack gap-16" },
    h("label", { class: "field" }, h("span", { class: "sr-only" }, t("sf.knowledge.search")), h("input", { class: "input", type: "search", "data-k": "kn-search", placeholder: t("sf.knowledge.search"), value: ui.q, oninput: (event) => ((ui.q = event.currentTarget.value), rerender()) })),
    rows.length
      ? h("ul", { class: "clean list card" }, rows.map((topic) => h("li", { class: "li", "data-topic": topic.id }, icon("book", "s"), h("span", { class: "stack grow" }, h("a", { class: "t ell", href: knowledgeHref(project.id, "t", topic.id), "data-k": `kn-topic-${topic.id}` }, topic.title), h("span", { class: "xs faint" }, `${t("sf.knowledge.readers")}: ${topic.readers.length ? topic.readers.join(", ") : t("sf.knowledge.no_readers")} · ${dateTime(topic.updated)}`)), topic.status !== "published" ? h("span", { class: `st ${topic.status === "disputed" ? "warn" : "run"}` }, t(`sf.knowledge.status.${topic.status}`)) : null)))
      : h("div", { class: "empty", "data-state": "no_match" }, h("div", { class: "t" }, t("sf.knowledge.nomatch"))),
  );
}

function auditList(model, items) {
  if (!items.length) return h("div", { class: "empty", "data-state": "empty" }, icon("check"), h("div", { class: "t" }, t("sf.knowledge.audit.empty")));
  return h(
    "ul",
    { class: "clean list card", "aria-label": t("sf.knowledge.audit") },
    items.map((item) => h("li", { class: "li", "data-audit": item.id }, icon("alert", "s"), h("span", { class: "stack grow" }, h("span", { class: "t" }, item.text), h("span", { class: "xs faint" }, t(`sf.audit.${item.kind}`))), h("button", { class: "btn sm", type: "button", "data-k": `kn-audit-${item.id}`, disabled: !canAct(model, "audit"), onclick: () => perform(model, "audit", { id: item.id }, t("sf.knowledge.audit.done")) }, t(`sf.audit.action.${item.kind}`)))),
  );
}

function topicPage(model, project, topic) {
  if (!topic) return notFoundView();
  const staged = topic.status === "staged";
  return h(
    "div",
    { class: "stack gap-16 mt-16", "data-topic-page": topic.id },
    h("a", { class: "btn sm ghost backlink", href: knowledgeHref(project.id, "topics"), "data-k": "kn-back", "aria-label": t("sf.back") }, icon("back", "xs")),
    title(topic.title),
    h("div", { class: "row wrap" }, scopePill("shared"), h("span", { class: "xs faint" }, `${t("sf.knowledge.readers")}: ${topic.readers.join(", ") || t("sf.knowledge.no_readers")}`)),
    staged ? h("div", { class: "notice info", "data-k": "kn-staged" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("sf.knowledge.staged")), h("div", { class: "actions" }, h("button", { class: "btn sm primary", type: "button", "data-k": "kn-publish", disabled: !canAct(model, "publish"), onclick: () => perform(model, "publish", { id: topic.id }, t("sf.knowledge.published")) }, t("sf.knowledge.publish")), h("button", { class: "btn sm", type: "button", "data-k": "kn-discard", disabled: !canAct(model, "discard"), onclick: () => perform(model, "discard", { id: topic.id }, t("sf.knowledge.discarded")) }, t("sf.knowledge.discard"))))) : null,
    topic.status === "disputed" ? h("div", { class: "notice warn", "data-k": "kn-disputed" }, icon("alert", "s"), h("span", { class: "grow" }, t("sf.knowledge.disputed"))) : null,
    h("div", { class: "md" }, (topic.body ?? []).map((paragraph) => h("p", { class: "md-p" }, paragraph))),
    h("section", {}, h("h2", { class: "h3" }, t("sf.knowledge.sources")), h("ul", { class: "clean small" }, (topic.sources ?? []).map((source) => h("li", { class: "row", "data-source": "" }, icon("file", "xs"), h("a", { href: source.href, "data-k": `kn-src-${source.id}` }, source.label), h("span", { class: "faint" }, source.revision))))),
  );
}

/** The Files graph (`#/files/graph`): the links between documents in the managed folder. Gate: K1.4. */
export function filesGraphView() {
  const model = surfaceModel("filesGraph");
  if (!model) return unavailableView("sf.files_graph");
  return listPage(t("sf.files_graph"), t("sf.files_graph.sub"), h("div", {}, h("a", { class: "btn sm ghost backlink", href: "#/files", "data-k": "fg-back", "aria-label": t("files.back") }, icon("back", "xs")), frame(model, { isEmpty: () => !model.nodes?.length, empty: h("div", { class: "empty", "data-state": "empty" }, icon("graph"), h("div", { class: "t" }, t("sf.graph.empty.title")), h("p", {}, t("sf.graph.empty.body"))), ready: () => graphPanel({ nodes: model.nodes ?? [], edges: model.edges ?? [] }, "fg") })));
}

/** Topics for the palette: shared topics only. Memory is never a topic. */
export function knowledgeSearch(needle) {
  const model = surfaceModel("knowledge");
  if (!model || model.state !== "ready") return [];
  return (model.topics ?? []).filter((topic) => `${topic.title} ${(topic.body ?? []).join(" ")}`.toLowerCase().includes(needle)).map((topic) => ({ id: `topic-${topic.id}`, icon: "book", label: topic.title, detail: t("nav.knowledge"), href: knowledgeHref(topic.project, "t", topic.id) }));
}
