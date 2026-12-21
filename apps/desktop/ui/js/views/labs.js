// Labs (`#/labs[/:id[/:tab]]`): isolated containers with their prerequisites, Terminal, Tests, Changes with
// per-file promotion conflicts, Preview and Config. A missing prerequisite explains itself and blocks the
// lab. Promote is offered only with the action. Gate: L1.1, L1.2, F1.4 (screen contract 4.11).

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { surfaceModel } from "../surfaces.js";
import { title } from "./common.js";
import { canAct, emptyState, frame, listPage, meter, notFoundView, perform, tabRow, unavailableView } from "./kit.js";

const TABS = ["logs", "tests", "changes", "preview", "config"];
const TONE = { running: "run", stopped: "off", failed: "err" };

export function labsView(route) {
  const model = surfaceModel("labs");
  if (!model) return unavailableView("nav.labs");
  const [, id, tab = "logs"] = route.parts;
  if (route.parts.length > 3 || !TABS.includes(tab)) return notFoundView();
  const labs = model.labs ?? [];
  const pre = model.prerequisites ?? {};
  const missing = pre.docker !== "ok";
  const banner = missing ? h("div", { class: "notice warn", "data-k": "lab-prereq", "data-prereq": pre.docker }, icon("alert", "s"), h("div", { class: "grow" }, h("b", {}, t(`sf.labs.docker.${pre.docker}`)), h("span", {}, t("sf.labs.docker_why")))) : pre.isolation !== "passed" ? h("div", { class: "notice warn", "data-k": "lab-prereq", "data-prereq": "isolation" }, icon("alert", "s"), h("span", { class: "grow" }, t(`sf.labs.isolation.${pre.isolation}`))) : h("div", { class: "notice ok", "data-k": "lab-prereq", "data-prereq": "ok" }, icon("check", "s"), h("span", { class: "grow" }, t("sf.labs.ready")));
  if (id) {
    const lab = labs.find((entry) => entry.id === id);
    if (!lab && model.state === "ready") return notFoundView();
    return lab ? labPage(model, lab, tab, banner, missing) : listPage(t("nav.labs"), null, frame(model, { ready: () => null }));
  }
  return listPage(t("nav.labs"), t("sf.labs.sub"), h("div", { class: "stack gap-16" }, frame(model, { isEmpty: () => !labs.length, empty: emptyState("empty", "box", t("sf.labs.empty.title"), t("sf.labs.empty.body")), ready: () => h("div", { class: "stack gap-16" }, banner, h("ul", { class: "clean list card" }, labs.map((lab) => h("li", { class: "li", "data-lab": lab.id }, icon("box", "s"), h("span", { class: "stack grow" }, h("a", { class: "t ell", href: `#/labs/${lab.id}`, "data-k": `lab-${lab.id}` }, lab.name), h("span", { class: "xs faint mono ell" }, lab.image)), h("span", { class: `st ${TONE[lab.status] ?? "off"}` }, t(`sf.labs.status.${lab.status}`)))))) })));
}

function labPage(model, lab, tab, banner, missing) {
  const tabs = TABS.map((id) => ({ id, label: t(`sf.labs.tab.${id}`), href: `#/labs/${lab.id}${id === "logs" ? "" : `/${id}`}` }));
  return h(
    "div",
    { class: "page", "data-lab-page": lab.id },
    h("a", { class: "btn sm ghost backlink", href: "#/labs", "data-k": "lab-back", "aria-label": t("sf.back") }, icon("back", "xs")),
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(lab.name), h("p", { class: "sub small mono" }, lab.source)), h("span", { class: `st ${TONE[lab.status] ?? "off"}` }, t(`sf.labs.status.${lab.status}`))),
    frame(model, {
      ready: () =>
        h(
          "div",
          { class: "stack gap-16" },
          banner,
          h("div", { class: "row wrap" }, h("button", { class: "btn danger", type: "button", "data-k": "lab-stop", disabled: lab.status !== "running" || !canAct(model, "stop"), onclick: () => perform(model, "stop", { id: lab.id }, t("sf.labs.stopped")) }, icon("stop", "xs"), t("sf.labs.stop")), h("button", { class: "btn", type: "button", "data-k": "lab-start", disabled: lab.status === "running" || missing || !canAct(model, "start"), onclick: () => perform(model, "start", { id: lab.id }, t("sf.labs.started")) }, icon("play", "xs"), t("sf.labs.start"))),
          h("div", { class: "row wrap" }, meter("CPU", lab.cpu, `${lab.cpu}%`, "lab-cpu"), meter("RAM", (lab.ram / lab.ramMax) * 100, `${lab.ram} / ${lab.ramMax} GB`, "lab-ram")),
          tabRow(t("sf.labs.tabs"), tabs, tab, "lab-tab"),
          h("div", { role: "tabpanel", "data-tab": tab }, panel(model, lab, tab)),
        ),
    }),
  );
}

function panel(model, lab, tab) {
  if (tab === "logs") return lab.logs.length ? h("pre", { class: "mono card pad", "aria-label": t("sf.labs.terminal") }, lab.logs.join("\n")) : emptyState("empty", "terminal", t("sf.labs.nolog.title"), t("sf.labs.nolog.body"));
  if (tab === "tests") return lab.tests.length ? h("pre", { class: "mono card pad" }, lab.tests.join("\n")) : emptyState("empty", "check", t("sf.labs.notests.title"), t("sf.labs.notests.body"));
  if (tab === "changes") {
    const changes = lab.changes ?? [];
    return changes.length
      ? h("div", { class: "stack gap-16" }, h("ul", { class: "clean list card" }, changes.map((change, index) => h("li", { class: "li", "data-change": change.path, "data-conflict": String(Boolean(change.conflict)) }, icon("file", "s"), h("span", { class: "stack grow" }, h("span", { class: "mono ell" }, change.path), h("span", { class: "xs faint" }, `+${change.added} −${change.removed}`), change.conflict ? h("span", { class: "xs", "data-k": `lab-conflict-${index}` }, t("sf.labs.conflict")) : null), change.conflict ? h("span", { class: "st warn" }, t("sf.labs.conflict_tag")) : null))), h("button", { class: "btn primary", type: "button", "data-k": "lab-promote", disabled: !canAct(model, "promote"), onclick: () => perform(model, "promote", { id: lab.id }, t("sf.labs.promoted")) }, icon("git", "xs"), t("sf.labs.promote")), h("p", { class: "hint" }, t("sf.labs.promote_note")))
      : emptyState("empty", "git", t("sf.labs.nochanges.title"), t("sf.labs.nochanges.body"));
  }
  if (tab === "preview") return lab.preview.state === "ready" ? h("div", { class: "card pad", "data-preview": "ready" }, h("p", {}, lab.preview.text)) : h("div", { class: "notice err", "data-preview": lab.preview.state, "data-k": "lab-preview-fail" }, icon("alert", "s"), h("span", { class: "grow" }, t(`sf.labs.preview.${lab.preview.state}`)));
  return h("dl", { class: "kv card pad" }, h("dt", {}, t("sf.labs.image")), h("dd", { class: "mono" }, lab.image), h("dt", {}, t("sf.labs.mounts")), h("dd", {}, t("sf.labs.no_mounts")), h("dt", {}, t("sf.labs.network")), h("dd", { class: "mono" }, lab.net));
}
