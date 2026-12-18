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
    default:
      break;
  }
  if (error.disposition === "unavailable") return t("error.disconnected");
  return error.message || t("error.generic");
}

export function errorNotice(error, { vars, actions = [], k } = {}) {
  return h(
    "div",
    { class: "notice err", "data-error": error.code, "data-k": k },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("span", {}, errorText(error, vars)),
      h("span", { class: "xs faint" }, t("error.code", { code: error.code })),
      actions.length ? h("div", { class: "actions" }, actions) : null,
    ),
  );
}

/** The page title. Route changes move focus here. */
export function title(text, k = "page-title") {
  return h("h1", { class: "title", tabindex: "-1", "data-title": "", "data-k": k }, text);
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

/** `Range {major, min_minor, max_minor}` as `1.0–1.2`. */
function rangeText(range) {
  return range ? `${range.major}.${range.min_minor}–${range.major}.${range.max_minor}` : "?";
}

function versions() {
  const attach = store.attach;
  return t("panel.versions", { service: attach?.service_version ?? "?", range: rangeText(attach?.protocol_range) });
}

/** `incompatible` and `profile_error` block the app: no mutation, no stale data. */
export function blockingPanel(state, actions) {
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
        state === "incompatible" ? [h("dt", {}, t("runner.label")), h("dd", {}, versions())] : null,
      ),
      h("div", { class: "actions" }, h("button", { class: "btn primary", type: "button", "data-k": "panel-reconnect", onclick: actions.reconnect }, icon("refresh", "s"), t("action.reconnect"))),
    ),
  );
}
