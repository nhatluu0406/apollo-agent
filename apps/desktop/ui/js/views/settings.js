// Settings (`#/settings/:section`, screen contract 4.7). General holds the presentation
// preferences, Runner the attach state with Stop and Start (bridge contract 3.3), Projects the
// grants and note revocation, and About the local diagnostics switch and the support summary
// (bridge contract 4.7). Provider and destination controls never appear here in v1.0.0.

import { bridge } from "../bridge.js";
import { announce, h, icon } from "../dom.js";
import { sizeText } from "../format.js";
import { dateTime, language, t } from "../i18n.js";
import { pref, prefsSaved, setPref, shownTheme, THEMES } from "../prefs.js";
import { rerender } from "../render.js";
import { runnerUi, startable, startRunner, stoppable, stopRunner, stopUnresolved } from "../runner.js";
import { attached, store } from "../state.js";
import { errorNotice, notFoundView, title, versionText } from "./common.js";
import { enterProjects, projectsSection } from "./projects.js";
import { storageSection } from "./workspace.js";
import { readWorkspace, workspaceSupported } from "../workspace.js";
import { formatsOn, formatsSection } from "./formats.js";

/** Sections in contract order. */
const ALL_SECTIONS = [
  { id: "general", label: "settings.general", icon: "gear" },
  { id: "runner", label: "settings.runner", icon: "pulse" },
  { id: "projects", label: "settings.projects", icon: "file" },
  // Offered only when the attached runner advertises the document folder (documents contract 8.1).
  { id: "storage", label: "settings.storage", icon: "folder", when: workspaceSupported },
  // Offered only while the document format source exists; production has none.
  { id: "documents", label: "settings.documents", icon: "file", when: formatsOn },
  { id: "about", label: "settings.about", icon: "info" },
];

/** The sections that exist for the attached runner. An absent one is not listed and does not open. */
export function sections() {
  return ALL_SECTIONS.filter((entry) => !entry.when || entry.when());
}

const RUNNER_CHIP = { attached: "ok", stopping: "warn", draining: "warn", stale: "warn" };

/** Status read for the attached instance: `{instance, started_at}`, or `{instance, error}`. */
let status = null;
let statusPending = null;

export function settingsTitle(section) {
  const entry = sections().find((item) => item.id === section);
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

/**
 * Local diagnostics as the writers find it. `view` changes only with an answer from Rust, so the
 * switch never shows a choice before it took effect. `pending` is the choice being written.
 * Reads and changes run one at a time: the switch waits for a read to settle, and a read asked
 * for during a change runs after it (`reread`). `changes` counts changes started, so a read that
 * overlapped one is dropped rather than replacing the confirmed choice with what it saw before.
 */
const diag = { view: null, loading: false, readError: null, pending: null, error: null, reread: false, changes: 0, summary: null, copying: false, copied: null, copyError: null };
/** The section of the previous render, so that entering About reads the preference again. */
let shownSection = null;
addEventListener("hashchange", () => {
  if (!location.hash.startsWith(`#/settings/${shownSection}`)) shownSection = null;
});

function loadDiagnostics() {
  if (diag.loading) return;
  if (diag.pending !== null) {
    diag.reread = true;
    return;
  }
  diag.loading = true;
  const changes = diag.changes;
  bridge
    .diagnosticsGet()
    .then((view) => {
      if (changes !== diag.changes) return;
      diag.view = view;
      diag.readError = null;
    })
    .catch((error) => {
      if (changes !== diag.changes) return;
      diag.readError = error;
    })
    .finally(() => {
      diag.loading = false;
      rerender();
    });
}

/** Refresh shows the read in flight at once, so the switch is unavailable until it settles. */
function refreshDiagnostics() {
  loadDiagnostics();
  rerender();
}

function chooseDiagnostics(enabled) {
  if (diag.pending !== null || diag.loading) return;
  diag.pending = enabled ? "on" : "off";
  diag.changes += 1;
  diag.error = null;
  rerender();
  bridge
    .diagnosticsSet(enabled)
    .then((view) => {
      diag.view = view;
      announce(t(`diagnostics.now.${view.preference}`));
    })
    .catch((error) => {
      diag.error = error;
    })
    .finally(() => {
      diag.pending = null;
      // After a failure, show what the writers read now rather than the last answer. A read
      // asked for during the change starts only now, so it sees the change.
      if (diag.error || diag.reread) {
        diag.reread = false;
        loadDiagnostics();
      }
      rerender();
    });
}

/** A copy started on one surface does not show on another. */
let copyGeneration = 0;

export function resetSupport() {
  copyGeneration += 1;
  Object.assign(diag, { summary: null, copying: false, copied: null, copyError: null });
}

async function copySummary() {
  if (diag.copying) return;
  const mine = copyGeneration;
  diag.copying = true;
  diag.copied = null;
  diag.copyError = null;
  rerender();
  try {
    const text = await bridge.diagnosticsCopy();
    if (mine !== copyGeneration) return;
    diag.summary = text;
    try {
      await navigator.clipboard.writeText(text);
      diag.copied = "ok";
      announce(t("copy.done"));
    } catch {
      diag.copied = "failed";
      announce(t("copy.failed"));
    }
  } catch (error) {
    if (mine === copyGeneration) diag.copyError = error;
  } finally {
    if (mine === copyGeneration) {
      diag.copying = false;
      rerender();
    }
  }
}

function filesText(files) {
  if (!files?.files) return t("diagnostics.files.none");
  const vars = { n: files.files, size: sizeText(files.bytes), when: files.last_write ? dateTime(files.last_write) : "—" };
  return t(files.files === 1 ? "diagnostics.files.one" : "diagnostics.files.many", vars);
}

const DIAG_CHIP = { on: "ok", off: "off", unavailable: "err", busy: "warn", loading: "off" };

function diagnosticsCard() {
  const view = diag.view;
  const shown = view?.preference ?? "loading";
  const chip = DIAG_CHIP[shown] ?? "off";
  const pending = diag.pending;
  const choosable = Boolean(view?.can_choose) && pending === null && !diag.loading;
  const logs = view?.logs;
  const row = (key, value, k) => [h("dt", {}, t(key)), h("dd", { "data-field": k }, value)];
  return h(
    "div",
    { class: "card pad runner-card", "data-diagnostics": shown, "data-pending": pending ?? "" },
    h(
      "div",
      { class: "row wrap" },
      h("span", { class: "t grow" }, t("diagnostics.title")),
      h("span", { class: `st ${chip}`, "data-k": "diagnostics-state" }, h("span", { class: `dot ${chip}`, "aria-hidden": "true" }), t(`diagnostics.state.${shown}`)),
    ),
    h("p", { class: "hint" }, t("diagnostics.hint")),
    h(
      "div",
      { class: "seg", role: "group", "aria-label": t("diagnostics.title") },
      ["on", "off"].map((value) =>
        h(
          "button",
          { type: "button", "data-k": `diagnostics-${value}`, "aria-pressed": String(shown === value), disabled: !choosable, onclick: () => chooseDiagnostics(value === "on") },
          t(`diagnostics.choose.${value}`),
        ),
      ),
    ),
    pending
      ? h("p", { class: "status-line", "data-status": "diagnostics" }, h("span", { class: "spin", "aria-hidden": "true" }), t(`diagnostics.pending.${pending}`))
      : shown === "on" || shown === "off"
        ? h("p", { class: "status-line", "data-status": "diagnostics" }, t(`diagnostics.effect.${shown}`))
        : null,
    shown === "unavailable" ? h("div", { class: "notice warn", "data-warning": `diagnostics_${view.reason}` }, icon("alert", "s"), h("span", { class: "grow" }, t(`diagnostics.unavailable.${view.reason}`))) : null,
    shown === "busy" ? h("div", { class: "notice warn", "data-warning": "diagnostics_busy" }, icon("alert", "s"), h("span", { class: "grow" }, t("diagnostics.busy"))) : null,
    diag.error ? errorNotice(diag.error, { k: "diagnostics-error" }) : null,
    diag.readError ? errorNotice(diag.readError, { k: "diagnostics-read-error" }) : null,
    logs?.state === "present"
      ? h("dl", { class: "kv" }, row("diagnostics.files.runner", filesText(logs.runner), "runner_logs"), row("diagnostics.files.desktop", filesText(logs.desktop), "desktop_logs"))
      : logs
        ? h("p", { class: "hint", "data-logs": logs.state }, t(`diagnostics.logs.${logs.state}`))
        : null,
    h("p", { class: "hint" }, t("diagnostics.runner_unknown")),
    h(
      "div",
      { class: "actions" },
      h("button", { class: "btn", type: "button", "data-k": "diagnostics-refresh", disabled: diag.loading || pending !== null, onclick: refreshDiagnostics }, icon("refresh", "s"), t("diagnostics.refresh")),
    ),
  );
}

function supportCard() {
  return h(
    "div",
    { class: "card pad runner-card", "data-support": diag.summary ? "shown" : "" },
    h("span", { class: "t" }, t("support.title")),
    h("p", { class: "hint" }, t("support.hint")),
    supportControls(),
  );
}

/** Copy diagnostics, its result and the copied text. The text is the bridge's redacted summary. */
export function supportControls() {
  return [
    h(
      "div",
      { class: "actions" },
      // Not disabled while copying, so keyboard focus stays on it. A second press does nothing.
      h("button", { class: "btn", type: "button", "data-k": "diagnostics-copy", "aria-disabled": diag.copying ? "true" : false, onclick: () => copySummary() }, icon("file", "s"), t("support.copy")),
      diag.copied ? h("span", { class: "status-line", "data-copied": diag.copied }, t(diag.copied === "ok" ? "copy.done" : "copy.failed")) : null,
    ),
    diag.copyError ? errorNotice(diag.copyError, { k: "support-error" }) : null,
    diag.summary ? h("pre", { class: "mono quote wrap-any", tabindex: "0", "data-k": "support-summary", "aria-label": t("support.title") }, diag.summary) : null,
  ];
}

function aboutSection() {
  return [
    h("div", { class: "card list" }, setting(t("about.version"), null, h("span", { class: "mono", "data-field": "desktop_version" }, diag.view?.desktop_version ?? "—"), "version")),
    h("div", { class: "mt-16" }, diagnosticsCard()),
    h("div", { class: "mt-16" }, supportCard()),
  ];
}

const BODY = { general: generalSection, runner: runnerSection, projects: projectsSection, storage: storageSection, documents: formatsSection, about: aboutSection };

function listPane(section) {
  const heading = t("settings.title");
  return h(
    "aside",
    { class: "listpane" },
    h("div", { class: "lp-h" }, section ? h("h2", { class: "lp-title" }, heading) : title(heading)),
    h(
      "nav",
      { class: "lp-b list", "aria-label": t("settings.sections") },
      sections().map((entry) =>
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
  const entry = sections().find((item) => item.id === section);
  if (section && !entry) return notFoundView();
  if (entry?.id === "about" && shownSection !== "about") loadDiagnostics();
  if (entry?.id === "projects" && shownSection !== "projects") enterProjects();
  if (entry?.id === "storage" && shownSection !== "storage") queueMicrotask(() => readWorkspace());
  shownSection = entry?.id ?? null;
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
