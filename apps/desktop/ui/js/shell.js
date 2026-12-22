// The shared frame: sidebar navigation, top bar, runner banners and the bare header of the blocking panels.

import { bridge } from "./bridge.js";
import { announce, h, icon, mark } from "./dom.js";
import { t, time } from "./i18n.js";
import { pref, setPref, THEMES } from "./prefs.js";
import { runnerUi, startable, startRunner, stopUnresolved } from "./runner.js";
import { filesSupported } from "./files.js";
import { surfaceOn } from "./surfaces.js";
import { unreadCount } from "./views/usage.js";
import { attached, store } from "./state.js";
import { pendingDecisions, summaries } from "./summaries.js";
import { errorNotice } from "./views/common.js";

/**
 * Navigation in screen-contract order (section 2). An entry is listed only when its route is
 * delivered and its gate has passed; a hidden entry is absent, not disabled. Later tasks set
 * `ready` as they deliver the route.
 */
export const NAV = [
  { id: "home", href: "#/home", label: "nav.home", icon: "home", ready: true },
  { id: "chat", href: "#/chat", label: "nav.chat", icon: "chat", ready: true },
  { id: "inbox", href: "#/inbox", label: "nav.inbox", icon: "inbox", ready: true },
  { id: "activity", href: "#/activity", label: "nav.activity", icon: "pulse", ready: true },
  // Offered only when the runner advertises documents and the folder feature (documents contract 8.1).
  { id: "files", href: "#/files", label: "nav.files", icon: "folder", ready: true, when: filesSupported },
  // The D2.7 screens appear only while a source for them is registered; production registers none.
  { id: "knowledge", href: "#/knowledge", label: "nav.knowledge", icon: "book", ready: true, when: () => surfaceOn("knowledge") },
  { id: "agents", href: "#/agents", label: "nav.agents", icon: "users", ready: true, when: () => surfaceOn("agents") },
  { id: "usage", href: "#/usage", label: "nav.usage", icon: "gauge", ready: true, when: () => surfaceOn("usage") },
  { id: "schedules", href: "#/schedules", label: "nav.schedules", icon: "cal", ready: true, when: () => surfaceOn("schedules") },
  { id: "skills", href: "#/skills", label: "nav.skills", icon: "bolt", ready: true, when: () => surfaceOn("skills") },
  { id: "mcp", href: "#/mcp", label: "nav.mcp", icon: "plug", ready: true, when: () => surfaceOn("mcp") },
  { id: "labs", href: "#/labs", label: "nav.labs", icon: "box", ready: true, when: () => surfaceOn("labs") },
];
/** Visible destinations in sidebar order. Alt+1…9 follow this list, so a hidden entry has no key. */
export function destinations() {
  return NAV.filter((entry) => entry.ready && (!entry.when || entry.when()));
}

export const FOOT_NAV = [{ id: "settings", href: "#/settings/general", label: "nav.settings", icon: "gear", ready: true }];

const RUNNER_TONE = { attached: "ok", stopping: "warn", draining: "warn", stale: "warn" };
const THEME_ICON = { system: "monitor", light: "sun", dark: "moon" };

/** Whether the sidebar shows icons only. Below 1180 CSS px it starts collapsed. */
export function sidebarCollapsed() {
  // Under 800 CSS px the toggle is not offered (`hide-800`), so a stored choice to keep the sidebar
  // open cannot be undone there: the rail shows, and the choice returns with the width.
  if (isCompact()) return true;
  return pref("sidebarCollapsed") ?? window.innerWidth < 1180;
}

/** The width under which the sidebar toggle is hidden and the rail is the only layout. */
const COMPACT = 800;

export function isCompact() {
  return window.innerWidth < COMPACT;
}

/** Language and theme buttons, shared by the top bar and the blocking panels. */
export function prefControls() {
  const lang = pref("lang");
  const theme = pref("theme");
  const nextTheme = THEMES[(THEMES.indexOf(theme) + 1) % THEMES.length];
  return [
    h(
      "button",
      {
        class: "ibtn",
        type: "button",
        "data-k": "pref-lang",
        title: t("lang.label"),
        "aria-label": `${t("lang.label")}: ${t(`lang.${lang}`)}`,
        onclick: () => {
          setPref("lang", lang === "en" ? "vi" : "en");
          announce(`${t("lang.label")}: ${t(`lang.${pref("lang")}`)}`);
        },
      },
      lang.toUpperCase(),
    ),
    h(
      "button",
      {
        class: "ibtn",
        type: "button",
        "data-k": "pref-theme",
        title: t("theme.label"),
        "aria-label": `${t("theme.label")}: ${t(`theme.${theme}`)}`,
        onclick: () => {
          setPref("theme", nextTheme);
          announce(`${t("theme.label")}: ${t(`theme.${nextTheme}`)}`);
        },
      },
      icon(THEME_ICON[theme]),
    ),
  ];
}

/** Runner state as text with a dot, never colour alone. */
export function runnerPill() {
  const state = store.attach?.state ?? "disconnected";
  const text = t(`runner.${state}`);
  return h(
    "span",
    { class: "status-pill", "data-k": "runner-pill", "data-runner": state, title: `${t("runner.label")}: ${text}` },
    h("span", { class: `dot ${RUNNER_TONE[state] ?? "err"}`, "aria-hidden": "true" }),
    h("span", { class: "sr" }, `${t("runner.label")}: `),
    h("span", { class: "pill-text" }, text),
  );
}

const ACTIVE = ["queued", "running", "waiting_for_input", "verifying"];

/** Chat opens the latest active attempt when there is one, else the composer. */
export async function openLatestChat() {
  const from = location.hash;
  let latest = null;
  try {
    latest = (await bridge.runSummariesQuery({ state: ACTIVE, limit: 1 })).data.items[0];
  } catch {
    // The composer is the fallback.
  }
  // A later navigation by the owner wins.
  if (location.hash === from) location.hash = latest ? `#/chat/${latest.run_id}` : "#/chat";
}

function chatLink(event) {
  if (event.button !== 0 || event.ctrlKey || event.shiftKey || !attached()) return;
  event.preventDefault();
  openLatestChat();
}

/** The pending decision count, marked as partial when more pages exist. */
function badge() {
  const count = pendingDecisions().length;
  if (!count) return null;
  const text = `${count}${summaries.inbox.page.next_cursor ? "+" : ""}`;
  return h("span", { class: "badge", "data-badge": text }, h("span", { "aria-hidden": "true" }, text), h("span", { class: "sr" }, t("nav.inbox.pending", { n: text })));
}

/** Running attempts, from the Home query that the bridge already polls. */
function liveCount() {
  const page = summaries.running?.page;
  return page ? `${page.items.length}${page.next_cursor ? "+" : ""}` : null;
}

function liveBadge() {
  const text = liveCount();
  if (!text || text === "0") return null;
  return h("span", { class: "badge live", "data-live": text }, h("span", { "aria-hidden": "true" }, text), h("span", { class: "sr" }, t("nav.chat.running", { n: text })));
}

const RECENT_LIMIT = 6;
const DOT = { queued: "run", running: "run", verifying: "run", waiting_for_input: "warn", succeeded: "ok", failed: "err", cancelled: "off", interrupted: "warn" };

/**
 * The newest attempts across the Home pages, without a query of their own. The pages are the
 * authorized ones: a revoked label is already gone from them, and they never cross profiles.
 */
export function recentRuns() {
  const seen = new Map();
  for (const query of ["inbox", "running", "recent"]) {
    for (const run of summaries[query]?.page?.items ?? []) if (!seen.has(run.run_id)) seen.set(run.run_id, run);
  }
  return [...seen.values()].sort((a, b) => (b.admitted_at ?? "").localeCompare(a.admitted_at ?? "")).slice(0, RECENT_LIMIT);
}

function recentGroup() {
  const runs = recentRuns();
  if (!runs.length) return null;
  const open = location.hash.split("?")[0];
  return [
    h("div", { class: "nav-h recent-h", "aria-hidden": "true" }, t("nav.group.recent")),
    h(
      "nav",
      { class: "nav recent", "aria-label": t("nav.group.recent"), "data-recent": String(runs.length) },
      runs.map((run) => {
        const goal = run.goal ?? t("run.goal_hidden");
        return h(
          "a",
          { href: `#/chat/${run.run_id}`, "data-k": `recent-${run.run_id}`, "data-run": run.run_id, "aria-current": open === `#/chat/${run.run_id}` ? "page" : false, title: goal },
          h("span", { class: `dot ${DOT[run.state] ?? "off"}`, "aria-hidden": "true" }),
          h("span", { class: "ell" }, goal),
          h("span", { class: "sr" }, ` (${t(`run.${run.state}`)})`),
        );
      }),
    ),
  ];
}

function sidebar(route) {
  const item = (entry) =>
    h(
      "a",
      { href: entry.href, "data-k": `nav-${entry.id}`, "aria-current": route.name === entry.id ? "page" : false, title: t(entry.label), onclick: entry.id === "chat" ? chatLink : null },
      icon(entry.icon),
      h("span", { class: "label" }, t(entry.label)),
      entry.id === "inbox" ? badge() : entry.id === "chat" ? liveBadge() : null,
    );
  const foot = FOOT_NAV.filter((entry) => entry.ready);
  return h(
    "aside",
    { class: "side", "aria-label": "Apollo" },
    h("div", { class: "side-top" }, h("a", { class: "brand", href: "#/home", "data-k": "brand", "aria-label": `Apollo, ${t("nav.home")}` }, mark(), h("span", { class: "name" }, "Apollo"))),
    h(
      "div",
      { class: "side-scroll" },
      h(
        "a",
        { class: "btn primary newbtn", href: "#/chat", "data-k": "nav-new", "aria-label": t("palette.new_goal"), title: `${t("palette.new_goal")} · Ctrl+N` },
        icon("plus", "s"),
        h("span", { class: "label" }, t("palette.new_goal")),
      ),
      h("div", { class: "nav-h first", "aria-hidden": "true" }, t("nav.group.work")),
      h("nav", { class: "nav", "aria-label": t("nav.group.work") }, destinations().map(item)),
      recentGroup(),
    ),
    foot.length ? h("div", { class: "side-foot" }, h("nav", { class: "nav", "aria-label": t("nav.settings") }, foot.map(item))) : null,
  );
}

/** The notifications link, with the unread count, only while the screen has a source. */
function bell() {
  const unread = unreadCount();
  if (unread === null) return null;
  return h("a", { class: "ibtn", href: "#/notifications", "data-k": "bell", title: t("nav.notifications"), "aria-label": unread ? t("sf.notes.bell_unread", { n: unread }) : t("nav.notifications") }, icon("bell"), unread ? h("span", { class: "badge", "data-k": "bell-count" }, String(unread)) : null);
}

function topbar(route, actions) {
  const collapsed = sidebarCollapsed();
  return h(
    "header",
    { class: "topbar" },
    h(
      "button",
      {
        class: "ibtn hide-800",
        type: "button",
        "data-k": "sidebar-toggle",
        "aria-expanded": String(!collapsed),
        "aria-label": t(collapsed ? "nav.expand" : "nav.collapse"),
        title: `${t(collapsed ? "nav.expand" : "nav.collapse")} · Ctrl+B`,
        onclick: actions.toggleSidebar,
      },
      icon("sidebar"),
    ),
    h("div", { class: "crumbs" }, h("span", { class: "cur" }, route.title)),
    runnerPill(),
    bell(),
    h(
      "button",
      { class: "search-btn", type: "button", "data-k": "palette-open", "aria-haspopup": "dialog", "aria-label": t("palette.trigger"), "aria-keyshortcuts": "Control+K", title: `${t("palette.title")} · Ctrl+K`, onclick: actions.openPalette },
      icon("search"),
      h("span", { class: "search-text" }, t("palette.trigger")),
      h("kbd", { class: "search-kbd", "aria-hidden": "true" }, "Ctrl K"),
    ),
    prefControls(),
  );
}

/** The runner banner for a lost or stopping runner. Last-known data stays below it. */
export function banners(actions, route) {
  const state = store.attach?.state;
  if (!state || state === "attached" || state === "incompatible" || state === "profile_error") return null;
  if (state === "stopping" || state === "draining") {
    return h("div", { class: "banner warn", role: "status", "data-banner": state }, icon("off", "s"), h("span", { class: "grow" }, h("b", {}, t("banner.stopping"))));
  }
  const stopped = state === "stopped";
  return h(
    "div",
    { class: "banner err", role: "status", "data-banner": stopped ? "stopped" : "disconnected" },
    icon("off", "s"),
    h(
      "span",
      { class: "grow" },
      h("b", {}, t(stopped ? "banner.stopped" : "banner.disconnected")),
      store.lastSeen ? ` ${t("banner.last_seen", { time: time(store.lastSeen) })}` : null,
      stopUnresolved() ? h("span", { class: "small", "data-warning": "shutdown_unconfirmed" }, ` ${t("runner.unresolved")}`) : null,
    ),
    // Settings, Runner has its own Start next to the runner details.
    startable() && route?.name !== "settings"
      ? h("button", { class: "btn sm primary", type: "button", "data-k": "banner-start", disabled: runnerUi.busy !== null, onclick: () => startRunner("page-title") }, icon("play", "xs"), t("action.start_runner"))
      : null,
    h("button", { class: "btn sm", type: "button", "data-k": "banner-reconnect", disabled: runnerUi.busy !== null, onclick: actions.reconnect }, icon("refresh", "xs"), t("action.reconnect")),
    // A failed Start is shown where it was pressed, also on Home for a first launch.
    runnerUi.error && route?.name !== "settings" ? h("div", { class: "grow-100" }, errorNotice(runnerUi.error, { k: "runner-error" })) : null,
  );
}

/** The full frame for routes inside the app. */
export function frame(route, view, actions) {
  return [
    sidebar(route),
    h("main", { class: "main", id: "main", tabindex: "-1" }, topbar(route, actions), banners(actions, route), h("div", { class: "view", "data-view": route.name }, view)),
  ];
}

/** The frame for the blocking panels: brand, language and theme only. */
export function bareFrame(route, view) {
  return [
    h(
      "main",
      { class: "main", id: "main", tabindex: "-1" },
      h("header", { class: "bare-head" }, h("span", { class: "brand" }, mark(), h("span", { class: "name" }, "Apollo")), h("span", { class: "grow" }), prefControls()),
      h("div", { class: "view", "data-view": route.name }, view),
    ),
  ];
}
