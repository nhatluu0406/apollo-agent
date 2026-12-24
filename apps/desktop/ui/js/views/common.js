// Shared state presentations (screen contract section 3). Each sets a stable `data-state` for tests.

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { store } from "../state.js";

/** Owner-facing text for a bridge error. The code is always shown next to it. */
export function errorText(error, vars = {}) {
  switch (error.code) {
    case "scope_escape":
      return t("error.scope_escape");
    case "already_exists":
      return t("error.already_exists", vars);
    case "pick_expired":
      return t("error.pick_expired");
    case "grant_revoked":
      return t("error.grant_revoked");
    case "diagnostics_pref_busy":
    case "diagnostics_pref_unavailable":
    case "diagnostics_pref_unconfirmed":
      return t(`error.${error.code}`);
    default:
      break;
  }
  if (error.disposition === "unavailable") return t("error.disconnected");
  return error.message || t("error.generic");
}

/** `text` replaces the owner-facing sentence when the caller has already resolved it. */
export function errorNotice(error, { vars, actions = [], k, text } = {}) {
  return h(
    "div",
    { class: "notice err", "data-error": error.code, "data-k": k },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("span", {}, text ?? errorText(error, vars)),
      h("span", { class: "xs faint" }, t("error.code", { code: error.code })),
      actions.length ? h("div", { class: "actions" }, actions) : null,
    ),
  );
}

/** The page title. Route changes move focus here. */
export function title(text, k = "page-title", props = {}) {
  return h("h1", { class: "title", tabindex: "-1", "data-title": "", "data-k": k, ...props }, text);
}

/** The disclosures the owner opened. A render replaces the view, so the choice is kept here. */
const opened = new Set();

/** A collapsed card for identifiers, digests and codes. */
export function disclosure(id, k, label, ...children) {
  return h(
    "details",
    {
      class: "card pad",
      "data-section": "details",
      open: opened.has(id),
      ontoggle: (event) => (event.currentTarget.open ? opened.add(id) : opened.delete(id)),
    },
    h("summary", { "data-k": k }, label),
    ...children,
  );
}

export function loadingView(text) {
  return h(
    "div",
    { class: "page narrow", "data-state": "loading", "aria-busy": "true" },
    title(text),
    h("div", { class: "skel mt-16" }, h("i"), h("i"), h("i"), h("i")),
  );
}

export function notFoundView() {
  return h(
    "div",
    { class: "page narrow", "data-state": "not_found" },
    h(
      "div",
      { class: "empty" },
      icon("info"),
      title(t("notfound.title")),
      h("p", {}, t("notfound.body")),
      h("a", { class: "btn", href: "#/home", "data-k": "notfound-home" }, t("notfound.home")),
    ),
  );
}

/** `Version {major, minor}` as `1.0`. */
export function versionText(version) {
  return version ? `${version.major}.${version.minor}` : "?";
}

/**
 * The two sides of a rejected handshake (contract 2.5). The runner fields come only from
 * `incompatible`, never from the attach view's own fields, which keep the last attached runner.
 */
function incompatibility(sides) {
  const range = (value) => (value ? `${value.major}.${value.min_minor}\u2013${value.major}.${value.max_minor}` : null);
  return [
    ["desktop_version", sides.desktop_version],
    ["desktop_range", range(sides.desktop_range)],
    ["desktop_schema_version", sides.desktop_schema_version],
    ["runner_version", sides.runner_version],
    ["runner_range", range(sides.runner_range)],
    ["runner_schema_version", sides.runner_schema_version],
  ].map(([name, value]) => [h("dt", {}, t(`panel.${name}`)), h("dd", { class: "mono wrap-any", "data-sides": name }, value ?? t("panel.unknown"))]);
}

/**
 * `incompatible` and `profile_error` block the app: no mutation, no stale data.
 */
export function blockingPanel(state, actions, support = []) {
  const key = state === "incompatible" ? "panel.incompatible" : "panel.profile_error";
  return h(
    "div",
    { class: "page narrow", "data-state": state },
    h(
      "div",
      { class: "panel-block" },
      title(t(`${key}.title`)),
      h("p", { class: "muted" }, t(`${key}.body`)),
      h(
        "dl",
        { class: "kv card pad" },
        h("dt", {}, t("panel.code")),
        h("dd", { class: "mono" }, store.attach?.code ?? state),
        store.attach?.incompatible ? incompatibility(store.attach.incompatible) : null,
      ),
      h("div", { class: "actions" }, h("button", { class: "btn primary", type: "button", "data-k": "panel-reconnect", onclick: actions.reconnect }, icon("refresh", "s"), t("action.reconnect"))),
      support,
    ),
  );
}
