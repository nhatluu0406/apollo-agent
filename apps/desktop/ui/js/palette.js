// The command palette (Ctrl+K, screen contract section 2): the enabled routes, the commands that
// the current state permits and the Activity rows loaded in memory. An action that cannot run now is
// absent. Focus stays in the field and returns to the opener.

import { retry, retryOffered, stop, stopOffered } from "./controls.js";
import { dialogOpen } from "./dialog.js";
import { announce, h, icon } from "./dom.js";
import { t } from "./i18n.js";
import { fold, activityRows, projectName, search } from "./past.js";
import { pref, setPref, THEMES } from "./prefs.js";
import { focusAfterRender, rerender } from "./render.js";
import { shownRun } from "./run.js";
import { FOOT_NAV, NAV, openLatestChat } from "./shell.js";
import { attached, load } from "./state.js";
import { agentSearch } from "./views/agents.js";
import { knowledgeSearch } from "./views/knowledge.js";

const ROW_LIMIT = 8;

/** The open palette, or `null`. */
let open = null;

export function paletteOpen() {
  return open !== null;
}

/** The attempt that the route shows, once read. */
function onScreen() {
  const parts = location.hash.split("?")[0].slice(2).split("/");
  const runId = ["chat", "runs", "inbox"].includes(parts[0]) ? parts[1] : null;
  const state = shownRun();
  return runId && state.runId === runId && state.run ? state : null;
}

function go(hash, focus) {
  return () => {
    if (focus) focusAfterRender(focus);
    if (location.hash === hash) rerender();
    else location.hash = hash;
  };
}

async function copyLink(runId) {
  try {
    await navigator.clipboard.writeText(`#/runs/${runId}`);
    announce(t("copy.done"));
  } catch {
    announce(t("copy.failed"));
  }
}

/** `{id, label, run}` for each command that can run now. */
function commands() {
  const list = [...NAV, ...FOOT_NAV]
    .filter((entry) => entry.ready && (!entry.when || entry.when()))
    .map((entry) => ({ id: `go-${entry.id}`, icon: entry.icon, label: t("palette.go", { name: t(entry.label) }), run: entry.id === "chat" && attached() ? openLatestChat : go(entry.href) }));
  list.push({ id: "new-goal", icon: "plus", label: t("palette.new_goal"), run: go("#/chat", "goal") });
  const state = onScreen();
  if (state) {
    const { run, latest } = state;
    if (stopOffered(run)) {
      list.push({ id: "stop", icon: "stop", label: t("palette.stop"), run: (from) => stop(run.run_id, from, "state-chip") });
    }
    if (retryOffered(run, latest)) {
      // The retry is confirmed on the attempt's own route.
      list.push({
        id: "retry",
        icon: "refresh",
        label: t("palette.retry"),
        run: () => {
          if (location.hash !== `#/chat/${run.run_id}`) location.hash = `#/chat/${run.run_id}`;
          retry(run.run_id);
        },
      });
    }
    list.push({ id: "copy-link", icon: "file", label: t("palette.copy_link"), run: () => copyLink(run.run_id) });
  }
  const other = pref("lang") === "en" ? "vi" : "en";
  list.push({ id: `lang-${other}`, icon: "info", label: t("palette.language", { name: t(`lang.${other}`) }), run: () => setPref("lang", other) });
  for (const theme of THEMES.filter((value) => value !== pref("theme"))) {
    list.push({ id: `theme-${theme}`, icon: theme === "dark" ? "moon" : theme === "light" ? "sun" : "monitor", label: t("palette.theme", { name: t(`theme.${theme}`) }), run: () => setPref("theme", theme) });
  }
  return list;
}

function items(query) {
  const needle = fold(query.trim());
  const found = commands().filter((command) => fold(command.label).includes(needle));
  if (!needle) return found;
  const rows = search(activityRows(), query).slice(0, ROW_LIMIT);
  // Shared Knowledge topics and agents only. Private Agent Memory is never searched here.
  const screens = [...knowledgeSearch(needle), ...agentSearch(needle)].map((row) => ({ ...row, group: true, run: go(row.href) }));
  return found.concat(
    screens,
    rows.map((run) => ({
      id: `run-${run.run_id}`,
      icon: "pulse",
      label: run.goal,
      detail: `${projectName(run)} · ${t("run.attempt", { n: run.attempt_number })} · ${t(`run.${run.state}`)}`,
      group: true,
      run: go(`#/runs/${run.run_id}`),
    })),
  );
}

/** Rebuild the options for the current state and query, keeping the selection when it remains. */
function list() {
  const { field, results } = open;
  const shown = items(field.value);
  open.items = shown;
  if (!shown.some((item) => item.id === open.selected)) open.selected = shown[0]?.id ?? null;
  const rows = [];
  let grouped = false;
  for (const item of shown) {
    if (item.group && !grouped) {
      grouped = true;
      rows.push(h("li", { class: "pal-group", role: "presentation" }, t("palette.activity")));
    }
    rows.push(
      h(
        "li",
        {
          class: "pal-item",
          id: `pal-${item.id}`,
          role: "option",
          "data-command": item.id,
          "aria-selected": String(item.id === open.selected),
          onclick: () => invoke(item),
        },
        icon(item.icon, "s"),
        h("span", { class: "stack grow" }, h("span", { class: "ell" }, item.label), item.detail ? h("span", { class: "xs faint ell" }, item.detail) : null),
      ),
    );
  }
  results.replaceChildren(...rows);
  results.setAttribute("aria-label", t("palette.title"));
  open.empty.textContent = shown.length ? "" : t("palette.empty");
  if (open.selected) field.setAttribute("aria-activedescendant", `pal-${open.selected}`);
  else field.removeAttribute("aria-activedescendant");
}

function select(step) {
  const { items: shown, results } = open;
  if (!shown.length) return;
  const at = shown.findIndex((item) => item.id === open.selected);
  open.selected = shown[(at + step + shown.length) % shown.length].id;
  list();
  results.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
}

function invoke(item) {
  // The state may have changed since the option was drawn.
  const current = open && items(open.field.value).find((other) => other.id === item.id);
  if (!current) return open && list();
  const from = open.from;
  // Back to the opener first: a command that leaves the page then focuses the new title.
  closePalette();
  current.run(from);
}

export function closePalette({ restore = true } = {}) {
  if (!open) return;
  const { layer, onKey, from, opener } = open;
  open = null;
  document.removeEventListener("keydown", onKey, true);
  layer.replaceChildren();
  if (!restore) return;
  const target = (from && document.querySelector(`[data-k="${CSS.escape(from)}"]`)) || (opener?.isConnected ? opener : null);
  target?.focus();
}

/** Keep an open palette true to the state after each render. */
export function refreshPalette() {
  if (open) list();
}

export function openPalette() {
  if (open || dialogOpen() || document.querySelector(".app.bare")) return;
  const layer = document.getElementById("layer");
  const opener = document.activeElement;
  const field = h("input", {
    type: "text",
    class: "pal-field",
    "data-k": "palette-field",
    role: "combobox",
    "aria-expanded": "true",
    "aria-controls": "pal-list",
    "aria-autocomplete": "list",
    "aria-label": t("palette.search"),
    placeholder: t("palette.search"),
    autocomplete: "off",
    spellcheck: "false",
  });
  const results = h("ul", { class: "clean pal-list", id: "pal-list", role: "listbox" });
  const empty = h("p", { class: "faint small pad-x", role: "status" });
  const overlay = h("div", { class: "overlay", "data-state": "palette" }, h("div", { class: "dialog palette", role: "dialog", "aria-modal": "true", "aria-label": t("palette.title") }, field, results, empty));
  // A press on the list keeps focus in the field, and one outside closes.
  overlay.addEventListener("mousedown", (event) => {
    if (event.target === field) return;
    event.preventDefault();
    if (event.target === overlay) closePalette();
  });
  const onKey = (event) => {
    // Keys of an input method belong to it.
    if (event.isComposing || event.keyCode === 229) return;
    const handled = {
      Escape: () => closePalette(),
      Tab: () => {},
      ArrowDown: () => select(1),
      ArrowUp: () => select(-1),
      Enter: () => {
        const item = open.items.find((other) => other.id === open.selected);
        if (item && !event.repeat) invoke(item);
      },
    }[event.key];
    if (!handled) return;
    event.preventDefault();
    event.stopPropagation();
    handled();
  };
  field.addEventListener("input", () => {
    open.selected = null;
    list();
  });
  open = { layer, field, results, empty, onKey, opener, from: opener?.dataset?.k ?? null, selected: null, items: [] };
  document.addEventListener("keydown", onKey, true);
  layer.replaceChildren(overlay);
  list();
  field.focus();
  // Rows loaded earlier may name a grant that is gone: a lost one is seen here.
  if (attached()) load();
}
