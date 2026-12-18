// Settings (`#/settings/:section`, screen contract 4.7). General holds the presentation
// preferences and Runner the attach state with Stop and Start (bridge contract 3.3). Projects and
// About are listed once their tasks deliver them; provider and destination controls never appear
// here in v1.0.0.

import { bridge } from "../bridge.js";
import { h, icon } from "../dom.js";
import { language, t } from "../i18n.js";
import { pref, prefsSaved, setPref, shownTheme, THEMES } from "../prefs.js";
import { rerender } from "../render.js";
import { runnerUi, startable, startRunner, stoppable, stopRunner, stopUnresolved } from "../runner.js";
import { attached, store } from "../state.js";
import { errorNotice, notFoundView, title, versionText } from "./common.js";

/** Sections in contract order. Later tasks add `projects` and `about`. */
export const SECTIONS = [
  { id: "general", label: "settings.general", icon: "gear" },
  { id: "runner", label: "settings.runner", icon: "pulse" },
];

const RUNNER_CHIP = { attached: "ok", stopping: "warn", draining: "warn", stale: "warn" };

/** Status read for the attached instance: `{instance, started_at}`, or `{instance, error}`. */
let status = null;
let statusPending = null;

export function settingsTitle(section) {
  const entry = SECTIONS.find((item) => item.id === section);
  return entry ? `${t(entry.label)} · ${t("settings.title")}` : t("settings.title");
}

function segmented(name, label, values, current) {
  return h(
    "div",
    { class: "seg", role: "group", "aria-label": label },
    values.map(([value, text]) =>
      h(
        "button",
        { type: "button", "data-k": `pf-${name}-${value}`, "aria-pressed": String(current === value), onclick: () => setPref(name, value) },
        text,
      ),
    ),
  );
}

function setting(labelText, hint, control, k) {
  return h(
    "div",
    { class: "li set-row", "data-setting": k },
    h("span", { class: "stack grow" }, h("span", { class: "t" }, labelText), hint ? h("span", { class: "small faint" }, hint) : null),
    control,
  );
}

function generalSection() {
  const theme = pref("theme");
  const now = new Intl.DateTimeFormat(language() === "vi" ? "vi-VN" : "en-US", { dateStyle: "full", timeStyle: "short" }).format(new Date());
  return [
    h(
      "div",
      { class: "card list" },
      setting(t("lang.label"), t("settings.lang.hint"), segmented("lang", t("lang.label"), [["en", t("lang.en")], ["vi", t("lang.vi")]], pref("lang")), "lang"),
      setting(
        t("theme.label"),
        theme === "system" ? h("span", { "data-shown-theme": shownTheme() }, t("settings.theme.follows", { theme: t(`theme.${shownTheme()}`) })) : null,
        segmented("theme", t("theme.label"), THEMES.map((value) => [value, t(`theme.${value}`)]), theme),
        "theme",
      ),
      setting(t("settings.clock"), t("settings.clock.hint"), h("span", { class: "small clock", "data-clock": "" }, now), "clock"),
    ),
    prefsSaved()
      ? h("p", { class: "hint mt-12", "data-prefs": "saved" }, t("settings.saved"))
      : h("div", { class: "notice warn mt-12", "data-prefs": "unsaved" }, icon("alert", "s"), h("span", { class: "grow" }, t("settings.unsaved"))),
  ];
}

/** Read the start time once per attached instance. */
function ensureStatus() {
  const instance = store.attach?.instance_id;
  if (!attached() || !instance || status?.instance === instance || statusPending === instance) return;
  statusPending = instance;
  bridge
    .statusGet()
    .then((reading) => {
      status = { instance, started_at: reading.data.started_at };
    })
    .catch((error) => {
      status = { instance, error };
    })
    .finally(() => {
      statusPending = null;
      rerender();
    });
}

function startedText() {
  const instance = store.attach?.instance_id;
  if (!status || status.instance !== instance) return attached() ? t("loading.generic") : "—";
  if (status.error) return t("error.code", { code: status.error.code });
  const when = new Date(status.started_at);
  if (Number.isNaN(when.getTime())) return status.started_at;
  return new Intl.DateTimeFormat(language() === "vi" ? "vi-VN" : "en-US", { dateStyle: "medium", timeStyle: "medium" }).format(when);
}

function rangeText(range) {
  return range ? `${range.major}.${range.min_minor}–${range.major}.${range.max_minor}` : "?";
}

function runnerSection(actions) {
  ensureStatus();
  const attach = store.attach;
  const state = attach?.state ?? "disconnected";
  const busy = runnerUi.busy;
  const stopping = state === "stopping" || state === "draining" || busy === "stop";
  const chip = RUNNER_CHIP[state] ?? (state === "stopped" ? "off" : "err");
  const row = (key, value, mono = false) => [h("dt", {}, t(key)), h("dd", { class: mono ? "mono" : null, "data-field": key.split(".").pop() }, value ?? "—")];
  const buttons = [];
  if (stoppable() || stopping) {
    buttons.push(
      h(
        "button",
        { class: "btn danger", type: "button", "data-k": "runner-stop", disabled: stopping || busy !== null, onclick: () => stopRunner() },
        stopping ? h("span", { class: "spin", "aria-hidden": "true" }) : icon("stop", "s"),
        t(stopping ? "runner.stopping" : "runner.stop.action"),
      ),
    );
  }
  if (startable()) {
    buttons.push(
      h(
        "button",
        { class: "btn primary", type: "button", "data-k": "runner-start", disabled: busy !== null, onclick: () => startRunner() },
        busy === "start" ? h("span", { class: "spin", "aria-hidden": "true" }) : icon("play", "s"),
        t("action.start_runner"),
      ),
    );
  }
  if (!attached() && !stopping) {
    buttons.push(
      h("button", { class: "btn", type: "button", "data-k": "runner-reconnect", disabled: busy !== null, onclick: actions.reconnect }, icon("refresh", "s"), t("action.reconnect")),
    );
  }
  return h(
    "div",
    { class: "card pad runner-card", "data-runner-section": state },
    h(
      "div",
      { class: "row wrap" },
      h("span", { class: `st ${chip}`, "data-k": "runner-state" }, h("span", { class: `dot ${chip}`, "aria-hidden": "true" }), t(`runner.${state}`)),
      h("span", { class: "small faint" }, t("settings.runner.keeps")),
    ),
    h(
      "dl",
      { class: "kv" },
      row("settings.runner.profile", attach?.profile_root_display, true),
      row("settings.runner.profile_id", attach?.profile_id, true),
      row("settings.runner.instance", attach?.instance_id, true),
      row("settings.runner.version", attach?.service_version),
      row("settings.runner.protocol", attach?.negotiated ? t("settings.runner.protocol.value", { negotiated: versionText(attach.negotiated), range: rangeText(attach.protocol_range) }) : null),
      row("settings.runner.schema", attach?.schema_version != null ? String(attach.schema_version) : null),
      row("settings.runner.started", startedText()),
    ),
    (attach?.warnings ?? []).includes("runner_job_bound") ? h("div", { class: "notice warn", "data-warning": "runner_job_bound" }, icon("alert", "s"), h("span", { class: "grow" }, t("settings.runner.job_bound"))) : null,
    stopUnresolved() ? h("div", { class: "notice warn", "data-warning": "shutdown_unconfirmed" }, icon("alert", "s"), h("span", { class: "grow" }, t("runner.unresolved"))) : null,
    attached() && !stoppable() ? h("p", { class: "hint", "data-warning": "no_shutdown" }, t("settings.runner.no_shutdown")) : null,
    runnerUi.error ? errorNotice(runnerUi.error, { k: "runner-error" }) : null,
    h("div", { class: "actions" }, buttons),
    runnerUi.status
      ? h("p", { class: "status-line", "data-status": "runner" }, busy ? h("span", { class: "spin", "aria-hidden": "true" }) : null, t(...runnerUi.status))
      : null,
  );
}

const BODY = { general: generalSection, runner: runnerSection };

function listPane(section) {
  const heading = t("settings.title");
  return h(
    "aside",
    { class: "listpane" },
    h("div", { class: "lp-h" }, section ? h("h2", { class: "lp-title" }, heading) : title(heading)),
    h(
      "nav",
      { class: "lp-b list", "aria-label": t("settings.sections") },
      SECTIONS.map((entry) =>
        h(
          "a",
          { class: "li", href: `#/settings/${entry.id}`, "data-k": `set-${entry.id}`, "aria-current": section === entry.id ? "page" : false },
          icon(entry.icon, "s"),
          h("span", { class: "t grow" }, t(entry.label)),
          icon("chev-r", "xs"),
        ),
      ),
    ),
  );
}

export function settingsView(actions, route) {
  const section = route.parts[1] ?? null;
  const entry = SECTIONS.find((item) => item.id === section);
  if (section && !entry) return notFoundView();
  const detail = entry
    ? h(
        "div",
        { class: "page narrow", "data-section": entry.id },
        h("a", { class: "btn sm ghost backlink", href: "#/settings", "data-k": "set-back", "aria-label": t("settings.back") }, icon("back", "xs")),
        title(t(entry.label)),
        h("div", { class: "mt-16" }, BODY[entry.id](actions)),
      )
    : h("div", { class: "empty" }, icon("gear"), h("span", { class: "t" }, t("settings.pick")));
  return h("div", { class: "split", "data-state": "ready", "data-detail": String(Boolean(entry)) }, listPane(entry?.id), h("section", { class: "detail" }, detail));
}
