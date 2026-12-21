// Schedules (`#/schedules[/:id]`): the Agenda and Week forms, and one schedule with its catch-up policy,
// standing grant, Pause or Resume, Run now and per-occurrence Stop. Pause stops future runs; Stop on a
// running occurrence stops only that run. Gate: S1.1 to S1.3, S1.5 (screen contract 4.11).

import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { rerender } from "../render.js";
import { surfaceModel } from "../surfaces.js";
import { title } from "./common.js";
import { canAct, emptyState, frame, listPage, notFoundView, perform, unavailableView } from "./kit.js";

const ui = { form: "agenda" };
const TONE = { active: "ok", paused: "warn", expired: "off" };
const OCC_TONE = { done: "ok", running: "run", missed: "warn", upcoming: "off", skipped: "off" };

const dayOf = (iso) => iso.slice(0, 10);
export const scheduleHref = (id) => `#/schedules/${id}`;

export function schedulesView(route) {
  const model = surfaceModel("schedules");
  if (!model) return unavailableView("nav.schedules");
  const id = route.parts[1];
  if (route.parts.length > 2) return notFoundView();
  const items = model.items ?? [];
  if (id) {
    const item = items.find((entry) => entry.id === id);
    if (!item && model.state === "ready") return notFoundView();
    return item ? detail(model, item) : listPage(t("nav.schedules"), null, frame(model, { ready: () => null }));
  }
  return listPage(t("nav.schedules"), t("sf.sch.sub"), frame(model, { isEmpty: () => !items.length, empty: emptyState("empty", "cal", t("sf.sch.empty.title"), t("sf.sch.empty.body")), ready: () => overview(items) }));
}

function overview(items) {
  const occurrences = items.flatMap((item) => (item.occurrences ?? []).map((occurrence) => ({ ...occurrence, item }))).sort((a, b) => a.at.localeCompare(b.at));
  const days = [...new Set(occurrences.map((occurrence) => dayOf(occurrence.at)))];
  const row = (occurrence) => h("li", { class: "li", "data-occurrence": occurrence.id }, icon("cal", "s"), h("span", { class: "stack grow" }, h("a", { class: "t ell", href: scheduleHref(occurrence.item.id), "data-k": `sch-o-${occurrence.id}` }, occurrence.item.name), h("span", { class: "xs faint" }, `${dateTime(occurrence.at)} · ${occurrence.item.agent}`)), h("span", { class: `st ${OCC_TONE[occurrence.state] ?? "off"}` }, t(`sf.sch.occ.${occurrence.state}`)));
  return h(
    "div",
    { class: "stack gap-16" },
    h("div", { class: "seg", role: "group", "aria-label": t("sf.sch.form") }, ["agenda", "week"].map((form) => h("button", { type: "button", "aria-pressed": String(ui.form === form), "data-k": `sch-form-${form}`, onclick: () => ((ui.form = form), rerender()) }, t(`sf.sch.${form}`)))),
    ui.form === "agenda"
      ? h("div", { class: "stack gap-16", "data-form": "agenda" }, days.length ? days.map((day) => h("section", {}, h("h2", { class: "h3" }, day), h("ul", { class: "clean list card mt-8" }, occurrences.filter((o) => dayOf(o.at) === day).map(row)))) : h("p", { class: "faint" }, t("sf.sch.no_occurrences")))
      : h("div", { class: "wk", "data-form": "week" }, days.map((day) => h("section", { class: "card pad stack", "aria-label": day }, h("h2", { class: "h3" }, day), h("ul", { class: "clean stack" }, occurrences.filter((o) => dayOf(o.at) === day).map((o) => h("li", { class: "small", "data-occurrence": o.id }, h("a", { href: scheduleHref(o.item.id) }, o.item.name), h("span", { class: "faint" }, ` ${o.at.slice(11, 16)}`))))))),
    h("ul", { class: "clean list card", "aria-label": t("nav.schedules") }, items.map((item) => h("li", { class: "li", "data-schedule": item.id }, h("span", { class: "stack grow" }, h("a", { class: "t ell", href: scheduleHref(item.id), "data-k": `sch-${item.id}` }, item.name), h("span", { class: "xs faint" }, `${item.cadence} · ${item.tz}`)), h("span", { class: `st ${TONE[item.status] ?? "off"}` }, t(`sf.sch.status.${item.status}`))))),
    h("div", { class: "notice info" }, icon("info", "s"), h("span", { class: "grow" }, t("sf.sch.deferred"))),
  );
}

function detail(model, item) {
  const paused = item.status === "paused";
  const can = (name) => canAct(model, name) && item.status !== "expired";
  return h(
    "div",
    { class: "page narrow", "data-schedule-page": item.id },
    h("a", { class: "btn sm ghost backlink", href: "#/schedules", "data-k": "sch-back", "aria-label": t("sf.back") }, icon("back", "xs")),
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(item.name), h("p", { class: "sub small" }, `${item.cadence} · ${item.tz}`)), h("span", { class: `st ${TONE[item.status] ?? "off"}`, "data-status": item.status }, t(`sf.sch.status.${item.status}`))),
    frame(model, {
      ready: () =>
        h(
          "div",
          { class: "stack gap-16" },
          item.status === "expired" ? h("div", { class: "notice warn", "data-k": "sch-expired" }, icon("alert", "s"), h("span", { class: "grow" }, t("sf.sch.expired"))) : null,
          h("dl", { class: "kv card pad" }, h("dt", {}, t("sf.sch.next")), h("dd", {}, paused || item.status === "expired" ? t("sf.sch.none") : dateTime(item.next)), h("dt", {}, t("sf.sch.agent")), h("dd", {}, item.agent), h("dt", {}, t("sf.sch.project")), h("dd", {}, item.project), h("dt", {}, t("sf.sch.grant")), h("dd", {}, t("sf.sch.grant_text", { at: dateTime(item.grantExpires) }))),
          h("fieldset", { class: "card pad stack", "data-k": "sch-catchup" }, h("legend", { class: "h3" }, t("sf.sch.missed")), ["run_once", "skip", "ask"].map((value) => h("label", { class: "check" }, h("input", { type: "radio", name: "catchup", value, checked: item.catchup === value, disabled: !can("catchup"), "data-k": `sch-catchup-${value}`, onchange: () => perform(model, "catchup", { id: item.id, value }, t("sf.sch.saved")) }), h("span", {}, t(`sf.sch.catchup.${value}`))))),
          h("div", { class: "row wrap" }, h("button", { class: "btn", type: "button", "data-k": paused ? "sch-resume" : "sch-pause", disabled: !can(paused ? "resume" : "pause"), onclick: () => perform(model, paused ? "resume" : "pause", { id: item.id }, t(paused ? "sf.sch.resumed" : "sf.sch.paused")) }, icon(paused ? "play" : "pause", "xs"), t(paused ? "sf.sch.resume" : "sf.sch.pause")), h("button", { class: "btn", type: "button", "data-k": "sch-run", disabled: !can("run"), onclick: () => perform(model, "run", { id: item.id }, t("sf.sch.started")) }, icon("play", "xs"), t("sf.sch.run_now"))),
          h("p", { class: "hint" }, t("sf.sch.pause_vs_stop")),
          h("section", {}, h("h2", { class: "h3" }, t("sf.sch.occurrences")), h("ul", { class: "clean list card mt-8" }, (item.occurrences ?? []).map((occurrence) => h("li", { class: "li", "data-occurrence": occurrence.id }, h("span", { class: "stack grow" }, h("span", {}, dateTime(occurrence.at)), occurrence.href ? h("a", { class: "xs", href: occurrence.href, "data-k": `sch-run-${occurrence.id}` }, t("sf.sch.open_run")) : null), h("span", { class: `st ${OCC_TONE[occurrence.state] ?? "off"}` }, t(`sf.sch.occ.${occurrence.state}`)), occurrence.state === "running" ? h("button", { class: "btn sm danger", type: "button", "data-k": `sch-stop-${occurrence.id}`, disabled: !canAct(model, "stop"), onclick: () => perform(model, "stop", { id: item.id, occurrence: occurrence.id }, t("sf.sch.stopped")) }, icon("stop", "xs"), t("sf.sch.stop")) : null)))),
        ),
    }),
  );
}
