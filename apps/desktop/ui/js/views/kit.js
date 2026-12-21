// Shared pieces of the D2.7 screens: the state frame (loading, denied, offline, error, empty), tabs,
// scope pills, meters and the guarded action call. A control that changes data is enabled only
// when the model offers the action; a model without `act` is read-only.

import { announce, h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { rerender } from "../render.js";
import { errorNotice, notFoundView, title } from "./common.js";

const SVG = "http://www.w3.org/2000/svg";

/** An SVG element, with attributes set as presentation attributes. */
export function svg(tag, attributes = {}, ...children) {
  const element = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes)) if (value !== null && value !== undefined && value !== false) element.setAttribute(name, String(value));
  for (const child of children.flat()) if (child) element.append(child);
  return element;
}

/** The direct link of a screen that production does not offer yet. Honest, with nothing to show. */
export function unavailableView(nameKey) {
  return h(
    "div",
    { class: "page narrow", "data-state": "unavailable" },
    h("div", { class: "empty" }, icon("info"), title(t(nameKey)), h("p", {}, t("sf.unavailable.body")), h("a", { class: "btn", href: "#/home", "data-k": "unavailable-home" }, t("notfound.home"))),
  );
}

/** A blocked or empty state with an icon, a title and one explanation. */
export function emptyState(kind, iconName, heading, body, ...actions) {
  return h("div", { class: "empty", "data-state": kind }, icon(iconName), h("div", { class: "t" }, heading), h("p", {}, body), actions.length ? h("div", { class: "actions" }, actions) : null);
}

/**
 * The state frame of a screen. `model.state` is `loading`, `denied`, `error`, `offline` or `ready`.
 * An offline screen keeps its last data under a notice. `isEmpty` and `empty` give the empty state.
 */
export function frame(model, { empty, isEmpty, ready }) {
  if (model.state === "loading") return h("div", { class: "skel mt-16", "data-state": "loading", "aria-busy": "true" }, h("i"), h("i"), h("i"), h("i"));
  if (model.state === "denied") return emptyState("denied", "lock", t(model.deniedTitle ?? "sf.denied.title"), t(model.deniedBody ?? "sf.denied.body"));
  if (model.state === "error") return errorNotice(model.error ?? { code: "unavailable" }, { k: "sf-error" });
  const body = isEmpty && isEmpty() ? empty : ready();
  if (model.state === "offline") return h("div", { class: "stack", "data-state": "offline" }, h("div", { class: "notice warn", role: "status", "data-k": "sf-offline" }, icon("off", "s"), h("span", { class: "grow" }, t("sf.offline"))), body);
  return h("div", { "data-state": isEmpty && isEmpty() ? "empty" : "ready" }, body);
}

export const canAct = (model, name) => typeof model.act === "function" && !(model.readOnly ?? []).includes(name);

/** Run a model action. The result is `{ok}` or `{error:{code}}`; the screen is drawn again either way. */
export async function perform(model, name, payload, message) {
  if (!canAct(model, name)) return { error: { code: "unavailable" } };
  const result = await model.act(name, payload);
  if (result?.ok && message) announce(message);
  rerender();
  return result;
}

/** `[{id, label, href}]` as a tab row; the active one has `aria-current`. */
export function tabRow(label, tabs, active, k) {
  return h("nav", { class: "tabs mt-8", "aria-label": label }, tabs.map((tab) => h("a", { class: `tab${tab.id === active ? " active" : ""}`, href: tab.href, "aria-current": tab.id === active ? "page" : false, "data-k": `${k}-${tab.id}` }, h("span", { class: "tab-main" }, tab.label))));
}

/** A shared, personal or private pill. */
export function scopePill(kind) {
  const spec = { shared: ["share", "sf.scope.shared"], personal: ["file", "sf.scope.personal"], private: ["lock", "sf.scope.private"] }[kind];
  return h("span", { class: `tag${kind === "shared" ? " ok" : ""}`, "data-scope": kind }, icon(spec[0], "xs"), t(spec[1]));
}

/** A meter whose fill is a bounded percentage set through CSSOM. */
export function meter(label, percent, text, k) {
  const value = Math.max(0, Math.min(100, Math.round(percent)));
  return h("div", { class: "stack", "data-k": k }, h("div", { class: "row small" }, h("span", { class: "grow" }, label), h("span", { class: "faint" }, text)), h("div", { class: "bar", role: "progressbar", "aria-label": label, "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(value) }, h("i", { style: { width: `${value}%` } })));
}

export function listPage(heading, sub, ...children) {
  return h("div", { class: "page" }, h("div", { class: "page-head" }, h("div", { class: "grow" }, title(heading), sub ? h("p", { class: "sub" }, sub) : null)), ...children);
}

export { notFoundView };
