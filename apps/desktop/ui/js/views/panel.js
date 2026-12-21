// The workspace panel beside Chat (D2.5): tabs for the exact report and evidence of one attempt.
//
// A tab is metadata only: which ref, and the cited line. The bytes of the active tab are read under
// the same authority as the report and evidence routes (content.js, slot `panel`), checked against
// the attempt's digest, and dropped when a grant is lost. Tabs survive a reload and a runner restart
// because only their IDs are kept, and the bytes are read again.

import { forgetContent, useContent } from "../content.js";
import { announce, h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { renderMarkdown } from "../markdown.js";
import { focusAfterRender, rerender } from "../render.js";
import { store } from "../state.js";
import { contentBody, kindText, lines, reportScope } from "./report.js";

const KEY = "apollo.panel";
const NARROW = 1024;
/** A tab link: `#/runs/:runId/report|evidence/:refId[?line=N]`. */
const LINK = /^#\/runs\/([^/?#]+)\/(report|evidence)\/([^/?#]+)(?:\?line=([1-9][0-9]{0,8}))?$/;

/** The pending close of the `+` menu: opening it again cancels it. */
let closing = null;

/** `tabs` are `{id, kind, line}`. `opener` is the Chat control that opened the panel. */
const state = { runId: null, tabs: [], active: null, open: false, opener: null, menu: false, appliedHash: null, scrolled: null };

const narrow = () => window.innerWidth < NARROW;

function save() {
  try {
    const profile = store.attach?.profile_id ?? null;
    sessionStorage.setItem(KEY, JSON.stringify({ v: 1, profile, runId: state.runId, tabs: state.tabs, active: state.active, open: state.open }));
  } catch {
    // The panel then lasts until the page reloads.
  }
}

function restore(runId) {
  Object.assign(state, { runId, tabs: [], active: null, open: false, opener: null, menu: false, appliedHash: null, scrolled: null });
  try {
    const saved = JSON.parse(sessionStorage.getItem(KEY) ?? "null");
    const profile = store.attach?.profile_id ?? null;
    if (!saved || saved.v !== 1 || saved.runId !== runId || saved.profile !== profile || !Array.isArray(saved.tabs)) return;
    const tabs = saved.tabs.filter((tab) => typeof tab?.id === "string" && (tab.kind === "report" || tab.kind === "evidence") && (tab.line === null || Number.isInteger(tab.line)));
    Object.assign(state, { tabs, active: tabs.some((tab) => tab.id === saved.active) ? saved.active : (tabs[0]?.id ?? null), open: Boolean(saved.open) });
  } catch {
    // Unreadable: start empty.
  }
}

/** Another profile never sees these tabs. */
export function forgetPanel() {
  Object.assign(state, { runId: null, tabs: [], active: null, open: false, opener: null, menu: false, appliedHash: null, scrolled: null });
  forgetContent("panel");
  try {
    sessionStorage.removeItem(KEY);
  } catch {
    // Nothing is kept either way.
  }
}

function refOf(run, tab) {
  if (tab.kind === "report") return run.report && run.report.ref_id === tab.id ? run.report : null;
  return run.evidence.find((ref) => ref.ref_id === tab.id) ?? null;
}

function label(run, tab) {
  if (tab.kind === "report") return t("panel.report");
  const index = run.evidence.findIndex((ref) => ref.ref_id === tab.id);
  return index < 0 ? t("evidence.title") : t("panel.evidence", { n: index + 1 });
}

/** The hash for this state: the active tab goes in the URL, so a copied link and a reload restore it. */
function hashFor(runId) {
  const tab = state.tabs.find((item) => item.id === state.active);
  const query = state.open && tab ? `?tab=run:${runId}/${tab.id}${tab.line ? `:${tab.line}` : ""}` : "";
  return `#/chat/${runId}${query}`;
}

/** Tab changes replace the entry: closing or switching never pushes history. */
function writeUrl() {
  const hash = hashFor(state.runId);
  state.appliedHash = hash;
  if (location.hash !== hash) history.replaceState(history.state, "", hash);
  save();
}

/** Bring the panel in line with the route: the attempt's own tabs, and `?tab=` once per link. */
export function syncPanel(run) {
  if (state.runId !== run.run_id) restore(run.run_id);
  const hash = location.hash;
  if (hash === state.appliedHash) return;
  state.appliedHash = hash;
  const wanted = new URLSearchParams(hash.split("?")[1] ?? "").get("tab");
  const match = /^run:([^/]+)\/([^/:]+)(?::([1-9][0-9]{0,8}))?$/.exec(wanted ?? "");
  if (!match || match[1] !== run.run_id) return;
  const kind = run.report?.ref_id === match[2] ? "report" : "evidence";
  addTab({ id: match[2], kind, line: match[3] ? Number(match[3]) : null });
  state.open = true;
}

function addTab(tab) {
  const found = state.tabs.find((item) => item.id === tab.id);
  if (found) found.line = tab.line ?? found.line;
  else state.tabs.push({ id: tab.id, kind: tab.kind, line: tab.line ?? null });
  state.active = tab.id;
  state.scrolled = null;
}

/** Open a ref from Chat or from a citation. `opener` is the control that asked. */
function openTab(run, kind, id, line, opener) {
  addTab({ id, kind, line });
  state.open = true;
  state.menu = false;
  if (opener) state.opener = opener;
  writeUrl();
  announce(t("panel.opened", { name: label(run, state.tabs.find((tab) => tab.id === id)) }));
  focusAfterRender(`panel-tab-${id}`);
  rerender();
}

function closeTab(run, id) {
  const at = state.tabs.findIndex((tab) => tab.id === id);
  if (at < 0) return;
  const wasActive = state.active === id;
  const [gone] = state.tabs.splice(at, 1);
  if (wasActive) state.active = (state.tabs[at] ?? state.tabs[at - 1] ?? null)?.id ?? null;
  // An inactive tab closes without touching the one that is read.
  state.scrolled = wasActive ? null : state.scrolled;
  writeUrl();
  announce(t("panel.closed", { name: label(run, gone) }));
  focusAfterRender(state.active ? `panel-tab-${state.active}` : "panel-add");
  rerender();
}

function activate(id, focus = true) {
  if (state.active === id) return;
  state.active = id;
  state.scrolled = null;
  writeUrl();
  if (focus) focusAfterRender(`panel-tab-${id}`);
  rerender();
}

/** Show or hide the panel. Hidden tabs are kept. */
export function togglePanel(open = !state.open) {
  state.open = open;
  state.menu = false;
  writeUrl();
  if (open) focusAfterRender(state.active ? `panel-tab-${state.active}` : "panel-add");
  else focusAfterRender(state.opener ?? "panel-toggle");
  rerender();
}

/** Escape in the panel returns to Chat: closing it where it covers the window, else focus only. */
export function panelEscape(event) {
  if (!state.open) return false;
  if (state.menu) {
    state.menu = false;
    focusAfterRender("panel-add");
    rerender();
    return true;
  }
  const inPanel = Boolean(event.target.closest?.(".wpanel"));
  if (narrow()) {
    togglePanel(false);
    return true;
  }
  if (!inPanel || !state.opener) return false;
  document.querySelector(`[data-k="${CSS.escape(state.opener)}"]`)?.focus();
  return true;
}

/**
 * While the panel is open, report and evidence links of this attempt open as tabs, so Chat keeps its
 * draft, route and result. With the panel closed they navigate to the exact route as before, and
 * Ctrl, Shift and middle clicks always keep the route.
 */
export function panelLinks(run, event) {
  if (!state.open || event.button !== 0 || event.ctrlKey || event.shiftKey || event.metaKey || event.altKey) return;
  const link = event.target.closest?.("a[href]");
  const match = link && LINK.exec(link.getAttribute("href"));
  if (!match || match[1] !== run.run_id) return;
  const [, , kind, id, line] = match;
  if (kind === "report" ? run.report?.ref_id !== id : !run.evidence.some((ref) => ref.ref_id === id)) return;
  event.preventDefault();
  event.stopPropagation();
  // The opener is a control of Chat. A citation inside the panel keeps the one that opened it.
  openTab(run, kind, id, line ? Number(line) : null, link.closest(".wpanel") ? null : link.dataset.k);
}

/** The control that shows or hides the panel, with the number of tabs. */
export function panelToggle() {
  return h(
    "button",
    {
      class: "btn sm",
      type: "button",
      "data-k": "panel-toggle",
      "aria-expanded": String(state.open),
      "aria-controls": "wpanel",
      onclick: () => {
        state.opener = "panel-toggle";
        togglePanel();
      },
    },
    icon("file", "xs"),
    t("panel.toggle"),
    state.tabs.length ? h("span", { class: "tag ml-8" }, String(state.tabs.length)) : null,
  );
}

function tabButton(run, tab, index) {
  const active = tab.id === state.active;
  const name = label(run, tab);
  return h(
    "div",
    { class: `tab${active ? " active" : ""}`, "data-tab": tab.id },
    h(
      "button",
      {
        class: "tab-main",
        type: "button",
        role: "tab",
        id: `tab-${tab.id}`,
        "data-k": `panel-tab-${tab.id}`,
        "aria-selected": String(active),
        "aria-controls": "tabpanel",
        tabindex: active ? "0" : "-1",
        title: name,
        onclick: () => activate(tab.id),
        onkeydown: (event) => {
          const move = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
          if (move) {
            event.preventDefault();
            activate(state.tabs[(index + move + state.tabs.length) % state.tabs.length].id);
          } else if (event.key === "Home" || event.key === "End") {
            event.preventDefault();
            activate(state.tabs[event.key === "Home" ? 0 : state.tabs.length - 1].id);
          } else if (event.key === "Delete") {
            event.preventDefault();
            closeTab(run, tab.id);
          }
        },
      },
      icon(tab.kind === "report" ? "file" : "shield", "xs"),
      h("span", { class: "ell" }, name),
    ),
    h("button", { class: "tab-x", type: "button", "data-k": `panel-close-${tab.id}`, "aria-label": t("panel.close_tab", { name }), title: t("panel.close_tab", { name }), onclick: () => closeTab(run, tab.id) }, icon("x", "xs")),
  );
}

/** The `+` menu: every report and evidence of this attempt, each opens or shows its tab. */
function menu(run) {
  const entries = [];
  if (run.report) entries.push({ kind: "report", id: run.report.ref_id, text: t("panel.report") });
  run.evidence.forEach((ref, index) => entries.push({ kind: "evidence", id: ref.ref_id, text: `${t("panel.evidence", { n: index + 1 })} · ${kindText(ref.kind)}` }));
  return h(
    "div",
    {
      class: "panel-menu card",
      role: "menu",
      "aria-label": t("panel.add"),
      "data-k": "panel-menu",
      onfocusout: (event) => {
        if (event.relatedTarget && event.currentTarget.contains(event.relatedTarget)) return;
        if (event.relatedTarget === document.querySelector('[data-k="panel-add"]')) return;
        // Not inside a render: removing the focused item fires this while the DOM is replaced.
        clearTimeout(closing);
        closing = setTimeout(() => {
          if (!state.menu || document.querySelector('[data-k="panel-menu"]')?.contains(document.activeElement)) return;
          state.menu = false;
          rerender();
        });
      },
      onkeydown: (event) => {
        const items = [...event.currentTarget.querySelectorAll('[role="menuitem"]')];
        const at = items.indexOf(document.activeElement);
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          items[(at + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
        }
      },
    },
    entries.length
      ? entries.map((entry) =>
          h(
            "button",
            { class: "menu-item", type: "button", role: "menuitem", "data-k": `panel-pick-${entry.id}`, "data-open": String(state.tabs.some((tab) => tab.id === entry.id)), onclick: () => openTab(run, entry.kind, entry.id, null, null) },
            icon(entry.kind === "report" ? "file" : "shield", "xs"),
            entry.text,
          ),
        )
      : h("p", { class: "faint small pad-x", "data-empty": "panel-refs" }, t("panel.no_refs")),
  );
}

function body(run, hidden) {
  const tab = state.tabs.find((item) => item.id === state.active);
  if (!tab) {
    forgetContent("panel");
    return h("div", { class: "empty", "data-panel-empty": "" }, icon("file"), h("p", { class: "t" }, t("panel.empty.title")), h("p", {}, t("panel.empty.body")));
  }
  const ref = refOf(run, tab);
  if (!ref) {
    forgetContent("panel");
    return h("div", { class: "notice off pad-x", "data-content-state": "not_found" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("content.not_found"))));
  }
  const shown = useContent(run.run_id, tab.kind, ref, hidden, "panel");
  if (shown.state === "denied") {
    return h("div", { class: "notice off", "data-content-state": "denied" }, icon("lock", "s"), h("div", { class: "grow" }, h("span", {}, t("error.grant_revoked")), h("span", { class: "xs faint" }, t("error.code", { code: "grant_revoked" }))));
  }
  if (shown.state === "not_found") {
    return h("div", { class: "notice off", "data-content-state": "not_found" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("content.not_found"))));
  }
  const content = contentBody(shown, () => {
    if (tab.kind === "report") return h("article", { class: "md", "data-content-body": "" }, renderMarkdown(shown.text, { ...reportScope(run, ref), keys: "panel-" }));
    const raw = tab.line === null ? null : String(tab.line);
    return lines(shown, tab.line, raw, false);
  });
  if (shown.state === "ready" && tab.kind === "evidence" && tab.line !== null && state.scrolled !== `${tab.id}:${tab.line}`) {
    state.scrolled = `${tab.id}:${tab.line}`;
    requestAnimationFrame(() => document.querySelector(".wpanel .lines .target")?.scrollIntoView({ block: "center" }));
  }
  const page = `#/runs/${run.run_id}/${tab.kind}/${tab.id}${tab.kind === "evidence" && tab.line ? `?line=${tab.line}` : ""}`;
  return h(
    "div",
    { "data-content-state": shown.state, "data-panel-tab": tab.id, "data-panel-line": tab.line ?? false },
    h("p", { class: "panel-page" }, h("a", { href: page, "data-page": "", "data-k": "panel-open-page" }, t("panel.open_page"))),
    content,
  );
}

/** The panel, or nothing while it is closed. `+` stays outside the scrolling tab list. */
export function panelAside(run, hidden) {
  if (!state.open) {
    forgetContent("panel");
    return null;
  }
  const active = state.tabs.find((tab) => tab.id === state.active);
  return h(
    "aside",
    {
      class: "wpanel",
      id: "wpanel",
      "aria-label": t("panel.title"),
      "data-panel": "open",
      // The full-page link keeps its route. Citations in the report open tabs.
      onclick: (event) => {
        if (!event.target.closest?.("[data-page]")) panelLinks(run, event);
      },
    },
    h(
      "div",
      { class: "tabstrip" },
      h("div", { class: "tabs", role: "tablist", "aria-label": t("panel.tabs") }, state.tabs.map((tab, index) => tabButton(run, tab, index))),
      h(
        "div",
        { class: "tab-add-wrap" },
        h(
          "button",
          {
            class: "ibtn sm",
            type: "button",
            "data-k": "panel-add",
            "aria-haspopup": "menu",
            "aria-expanded": String(state.menu),
            "aria-label": t("panel.add"),
            title: t("panel.add"),
            onclick: () => {
              clearTimeout(closing);
              state.menu = !state.menu;
              const first = run.report?.ref_id ?? run.evidence[0]?.ref_id;
              focusAfterRender(state.menu && first ? `panel-pick-${first}` : "panel-add");
              rerender();
            },
          },
          icon("plus", "s"),
        ),
        state.menu ? menu(run) : null,
      ),
      h("button", { class: "btn sm ghost panel-back", type: "button", "data-k": "panel-back", onclick: () => togglePanel(false) }, icon("back", "xs"), t("panel.back")),
    ),
    h("div", { class: "panel-body", role: "tabpanel", id: "tabpanel", "aria-labelledby": active ? `tab-${active.id}` : null, tabindex: "-1" }, body(run, hidden)),
  );
}
