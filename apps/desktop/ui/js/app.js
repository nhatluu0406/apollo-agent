// Boot, hash routing and the render loop.
//
// Routes are hash-addressable (screen contract section 1). Rendering rebuilds the view from the
// store and restores keyboard focus by `data-k`, so a refresh never strands focus.

import { ATTACH_EVENT, bridge, listen, SUMMARIES_EVENT, WATCH_EVENT } from "./bridge.js";
import { forgetContent, refreshContent } from "./content.js";
import { forgetControls, reconcileRetry } from "./controls.js";
import { forgetDecisions, refreshSources } from "./decision.js";
import { dialogOpen } from "./dialog.js";
import { h } from "./dom.js";
import { t } from "./i18n.js";
import { closePalette, openPalette, paletteOpen, refreshPalette } from "./palette.js";
import { forgetActivity, queueRefresh } from "./past.js";
import { apply, onPrefChange, pref, setPref } from "./prefs.js";
import { focusAfterRender, setRenderer, takeFocusRequest } from "./render.js";
import { refreshProfiles } from "./report-request.js";
import { applyWatch, refreshRun, releaseRun } from "./run.js";
import { bareFrame, destinations, frame, isCompact, openLatestChat, sidebarCollapsed } from "./shell.js";
import { attached, changed, load, onChange, onProfileChange, onRevocation, setAttach, store } from "./state.js";
import { reconcileSubmit, wantsReport } from "./submit.js";
import { hideLabels, HOME_SURFACES, readSummaries, syncProfile, takeSummaries } from "./summaries.js";
import { attemptView } from "./views/attempt.js";
import { forgetPanel, panelEscape } from "./views/panel.js";
import { blockingPanel, loadingView, notFoundView } from "./views/common.js";
import { holdRender } from "./views/composer.js";
import { holdSearch, activityView } from "./views/activity.js";
import { homeView, newGoalView } from "./views/home.js";
import { inboxView, noteNavigation } from "./views/inbox.js";
import { evidenceView, reportView, runDetailsView } from "./views/report.js";
import { resetSupport, settingsTitle, settingsView, supportControls } from "./views/settings.js";
import { firstUseView } from "./views/workspace.js";
import { forgetFileContent } from "./files.js";
import { documentView } from "./views/document.js";
import { agentsView } from "./views/agents.js";
import { filesGraphView, knowledgeView } from "./views/knowledge.js";
import { notificationsView, usageView } from "./views/usage.js";
import { schedulesView } from "./views/schedules.js";
import { mcpView, skillsView } from "./views/skills.js";
import { labsView } from "./views/labs.js";
import { explorerView, filesOverview, trashView } from "./views/files.js";
import { needsFirstUse, readWorkspace, workspace, workspaceSupported } from "./workspace.js";

const ROUTES = {
  home: { bare: false, title: () => t("home.title"), view: homeView },
  chat: {
    bare: false,
    title: (route) => t(route.parts[1] ? "attempt.title" : "chat.new"),
    view: (actions, route) => (route.parts[1] ? attemptView(actions, route) : newGoalView()),
  },
  inbox: { bare: false, title: () => t("nav.inbox"), view: inboxView },
  activity: { bare: false, title: () => t("nav.activity"), view: activityView },
  runs: { bare: false, title: (route) => t(RUN_PAGES[route.parts[2] ?? ""]?.title ?? "notfound.title"), view: (actions, route) => (RUN_PAGES[route.parts[2] ?? ""]?.view ?? notFoundView)(actions, route) },
  files: { bare: false, title: () => t("files.title"), view: (actions, route) => (FILES_PAGES[route.parts[1] ?? ""] ?? notFoundView)(route) },
  settings: { bare: false, title: (route) => settingsTitle(route.parts[1]), view: settingsView },
  // D2.7 screens. Each reads a registered source and shows the unavailable view without one.
  knowledge: { bare: false, title: () => t("nav.knowledge"), view: (actions, route) => knowledgeView(route) },
  agents: { bare: false, title: () => t("nav.agents"), view: (actions, route) => agentsView(route) },
  usage: { bare: false, title: () => t("nav.usage"), view: () => usageView() },
  notifications: { bare: false, title: () => t("nav.notifications"), view: () => notificationsView() },
  schedules: { bare: false, title: () => t("nav.schedules"), view: (actions, route) => schedulesView(route) },
  skills: { bare: false, title: () => t("nav.skills"), view: (actions, route) => skillsView(route) },
  mcp: { bare: false, title: () => t("nav.mcp"), view: (actions, route) => mcpView(route) },
  labs: { bare: false, title: () => t("nav.labs"), view: (actions, route) => labsView(route) },
};

/** `#/files`, `#/files/c/:collection`, `#/files/doc/:document[/:revision]` and `#/files/trash`. */
const FILES_PAGES = { "": filesOverview, c: explorerView, doc: documentView, trash: trashView, graph: filesGraphView };

/** `#/runs/:runId`, `.../report/:refId` and `.../evidence/:refId`. */
const RUN_PAGES = {
  "": { title: "details.title", view: (actions, route) => (route.parts.length === 2 ? runDetailsView(actions, route) : notFoundView()) },
  report: { title: "report.title", view: (actions, route) => (route.parts.length === 4 ? reportView(actions, route) : notFoundView()) },
  evidence: { title: "evidence.title", view: (actions, route) => (route.parts.length === 4 ? evidenceView(actions, route) : notFoundView()) },
};

let booted = false;
/** The `data-k` of the link that left this history entry, to focus again when Back returns here. */
let pendingReturn = null;
let lastRoute = null;
/** What was last reported to the bridge: the polled surfaces and the document visibility. */
let reported = "";
/** Whether the last render showed an `incompatible` or `profile_error` panel. */
let lastBlocked = false;

function parse() {
  const hash = location.hash;
  if (!hash.startsWith("#/")) return { name: "", parts: [], hash };
  const parts = hash.slice(2).split("?")[0].split("/").filter(Boolean);
  return { name: parts[0] ?? "", parts, hash };
}

function replace(hash) {
  history.replaceState(null, "", hash);
}

/** Home is always reachable. The old Welcome route and the empty route open it. */
function resolve() {
  const route = parse();
  if (!booted || store.projects === null) return route;
  if (route.name === "" || route.name === "welcome") {
    replace("#/home");
    return parse();
  }
  return route;
}

const actions = {
  async reconnect() {
    try {
      setAttach(await bridge.attachRetry());
    } catch (error) {
      // The banner keeps the last attach state.
      void error;
    }
    if (attached()) await load();
    changed();
  },
  reload: () => load(),
  toggleSidebar() {
    // The render keeps the focus where it is, on the toggle too. Under the compact width the rail is
    // forced and the stored choice stays as it is, so Ctrl+B there must not rewrite it.
    if (isCompact()) return;
    setPref("sidebarCollapsed", !sidebarCollapsed());
  },
  openPalette,
};

/**
 * The surfaces on screen. The frame of every route inside the app shows the Inbox badge, the
 * running count and the Recent rail, which read the Inbox, running and recent pages.
 */
const FRAME_SURFACES = ["inbox_badge", "home_running", "home_recent"];
function surfaces(name) {
  const spec = ROUTES[name];
  if (!attached() || spec?.bare) return [];
  return name === "home" ? ["inbox_badge", ...HOME_SURFACES] : FRAME_SURFACES;
}

/** Tell the bridge what is visible, and read the pages when a surface appears. */
function reportSurfaces() {
  const name = parse().name;
  const shown = surfaces(name);
  const visible = document.visibilityState === "visible";
  const key = `${name === "home" || name === "inbox" ? name : ""}:${shown.join()}:${visible}`;
  if (key === reported) return;
  reported = key;
  bridge.surfacesSet(shown, visible).catch(() => {});
  if (shown.length && visible) readSummaries(changed);
}

/** A control is pressed, and whether a render waits for its release. */
let pressed = false;
let renderHeld = false;

/** A render replaces the controls, so one between a press and its release would lose the click. */
function holdPresses() {
  const press = () => {
    pressed = true;
  };
  const release = () => {
    if (!pressed) return;
    pressed = false;
    // The click follows the release in the same task.
    if (renderHeld) setTimeout(render);
    renderHeld = false;
  };
  // A click from the space bar lands on release, unlike Enter.
  const space = (event) => event.key === " " && event.target.matches?.("button, input[type=radio], input[type=checkbox]");
  document.addEventListener("pointerdown", (event) => event.button === 0 && press(), true);
  document.addEventListener("keydown", (event) => space(event) && press(), true);
  document.addEventListener("keyup", (event) => event.key === " " && release(), true);
  document.addEventListener("pointerup", release, true);
  document.addEventListener("pointercancel", release, true);
  // A release outside the window may never arrive.
  window.addEventListener("blur", release);
}

function render() {
  // A composition in the goal field finishes before the view is rebuilt, and so does a press.
  if (holdRender() || holdSearch()) return;
  if (pressed) {
    renderHeld = true;
    return;
  }
  const route = resolve();
  // The Activity filter and search change the hash without leaving the page.
  const at = route.name === "activity" ? "#/activity" : route.name === "chat" ? route.hash.split("?")[0] : route.hash;
  const navigated = lastRoute !== at;
  if (navigated) noteNavigation(lastRoute, at);
  lastRoute = at;
  // Chat's preview and panel bytes are not kept once the route leaves Chat.
  // Document bytes are not kept once the route leaves Files.
  if (route.name !== "files") forgetFileContent();
  if (route.name !== "chat") {
    forgetContent("preview");
    forgetContent("panel");
  }
  if (navigated && route.name === "activity") queueRefresh();

  const activeKey = document.activeElement?.dataset?.k;
  const state = store.attach?.state;
  const blocked = state === "incompatible" || state === "profile_error";
  const enteredBlock = blocked && !lastBlocked;
  // A support copy never carries over between a blocking panel and the app.
  if (blocked !== lastBlocked) resetSupport();
  lastBlocked = blocked;
  const spec = ROUTES[route.name];
  const app = document.getElementById("app");

  // Leaving an attempt closes its watch. Report and evidence bytes live only on their own route.
  const showsRun = (route.name === "chat" && route.parts[1]) || (route.name === "inbox" && route.parts[2]) || (route.name === "runs" && route.parts[1]);
  if (navigated) {
    pendingReturn = history.state?.opener ?? null;
    // Each entry reads the bytes again, under the authority of that moment.
    forgetContent();
  }
  if (navigated && !showsRun) releaseRun();
  // Entering an attempt reads it again, also when the last route showed the same one.
  else if (navigated) queueMicrotask(() => refreshRun());
  let view;
  let bare = true;
  const routeInfo = { name: route.name, title: spec ? spec.title(route) : t("notfound.title") };
  const waitingForWorkspace = booted && !blocked && workspaceSupported() && workspace.status === null && workspace.readError === null;
  if (!booted) view = loadingView(t("loading.attach"));
  else if (waitingForWorkspace) view = loadingView(t("loading.generic"));
  else if (!blocked && needsFirstUse()) {
    // The one confirmation comes before Home. Nothing else opens until it is answered.
    view = firstUseView();
    routeInfo.title = t("workspace.first.title");
  } else if (blocked) view = blockingPanel(state, actions, state === "incompatible" ? supportControls() : []);
  else if (!spec) {
    view = notFoundView();
    bare = false;
  } else {
    view = spec.view(actions, route);
    bare = spec.bare;
  }

  app.className = bare ? "app bare" : sidebarCollapsed() ? "app mini" : "app";
  app.dataset.state = view.dataset.state ?? "ready";
  document.body.dataset.route = route.hash;
  document.title = `${routeInfo.title} · Apollo`;
  document.querySelector(".skip").textContent = t("skip");
  const SCROLLERS = [".view", ".chat-main", ".panel-body"];
  const scroll = SCROLLERS.map((selector) => (navigated ? 0 : (app.querySelector(selector)?.scrollTop ?? 0)));
  app.replaceChildren(...(bare ? bareFrame(routeInfo, view) : frame(routeInfo, view, actions)));
  SCROLLERS.forEach((selector, index) => {
    const element = scroll[index] && app.querySelector(selector);
    if (element) element.scrollTop = scroll[index];
  });

  const request = takeFocusRequest();
  const requested = request?.key;
  // The opener may appear only once its content has been read, after the route's first render.
  const opener = pendingReturn && app.querySelector(`[data-k="${CSS.escape(pendingReturn)}"]`);
  // Only while focus has not moved on from where the route put it.
  const free = navigated || !activeKey || activeKey === "page-title";
  const back = opener && free && !requested ? opener : null;
  if (back) pendingReturn = null;
  const target =
    (requested && app.querySelector(`[data-k="${CSS.escape(requested)}"]`)) ||
    back ||
    ((navigated || enteredBlock) && booted && app.querySelector("[data-title]")) ||
    (activeKey && app.querySelector(`[data-k="${CSS.escape(activeKey)}"]`));
  // A row that Back returns to scrolls into view.
  if (target && !dialogOpen()) {
    target.focus({ preventScroll: !requested && target !== back });
    // Only with the focus it explains: a page that moved on is not scrolled.
    if (request?.reveal && target.dataset.k === requested) {
      app.querySelector(`[data-k="${CSS.escape(request.reveal)}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }
  if (booted) {
    reportSurfaces();
    reconcileSubmit();
    reconcileRetry();
  }
  if (blocked) closePalette({ restore: false });
  else refreshPalette();
}

async function boot() {
  apply();
  setRenderer(render);
  holdPresses();
  // Nothing of one profile is shown for another.
  onProfileChange(() => {
    syncProfile();
    forgetDecisions();
    forgetControls();
    forgetContent();
    forgetActivity();
    forgetPanel();
    closePalette({ restore: false });
    releaseRun();
  });
  // Home and the Inbox drop their labels too, then read their pages again. The grants are read
  // again, so the composer learns which of its notes are gone.
  onRevocation(() => {
    if (hideLabels()) queueMicrotask(() => readSummaries(changed));
    queueMicrotask(() => {
      if (attached()) load({ quiet: true });
    });
  });
  onChange(render);
  onPrefChange(render);
  render();

  window.addEventListener("hashchange", render);
  let compact = isCompact();
  window.addEventListener("resize", () => {
    // A stored choice holds across widths, except where the compact layout overrides it.
    const crossed = isCompact() !== compact;
    compact = isCompact();
    if (crossed || pref("sidebarCollapsed") === null) render();
  });
  document.addEventListener("visibilitychange", reportSurfaces);
  // Grants and the attempt may have changed while the window was away.
  window.addEventListener("focus", () => {
    refreshSources();
    refreshRun();
    refreshContent();
    if (parse().name === "activity") queueRefresh();
    if (attached()) load({ quiet: true });
    if (attached()) readWorkspace();
    if (attached() && wantsReport()) refreshProfiles();
  });
  // A link records itself in the entry it leaves, so Back can return focus to it (section 6).
  document.addEventListener(
    "click",
    (event) => {
      const link = event.target.closest?.('a[href^="#/"][data-k]');
      if (!link || event.defaultPrevented || event.button !== 0 || event.ctrlKey || event.shiftKey || event.metaKey || event.altKey) return;
      history.replaceState({ ...(history.state ?? {}), opener: link.dataset.k }, "", location.href);
    },
    true,
  );
  document.querySelector(".skip").addEventListener("click", (event) => {
    event.preventDefault();
    document.getElementById("main")?.focus();
  });
  document.addEventListener("keydown", (event) => {
    if (event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey && event.key.toLowerCase() === "k" && !event.isComposing) {
      event.preventDefault();
      if (paletteOpen()) closePalette();
      else openPalette();
      return;
    }
    if (paletteOpen() || dialogOpen()) return;
    if (event.key === "Escape" && !event.isComposing && parse().name === "chat" && panelEscape(event)) {
      event.preventDefault();
      return;
    }
    const framed = !document.querySelector(".app.bare");
    if (event.ctrlKey && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "b" && framed) {
      event.preventDefault();
      actions.toggleSidebar();
      return;
    }
    if (!framed || event.isComposing) return;
    if (event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey && event.key.toLowerCase() === "n" && !typing(event.target)) {
      event.preventDefault();
      // The composer keeps its draft: another route renders around the same textarea.
      focusAfterRender("goal");
      if (location.hash === "#/chat") render();
      else location.hash = "#/chat";
      return;
    }
    // Alt+1…9 reach the visible destinations in sidebar order, never a hidden one.
    if (event.altKey && !event.ctrlKey && !event.shiftKey && !event.metaKey && /^[1-9]$/.test(event.key)) {
      const entry = destinations()[Number(event.key) - 1];
      if (!entry) return;
      event.preventDefault();
      if (entry.id === "chat" && attached()) openLatestChat();
      else location.hash = entry.href;
    }
  });

  await listen(ATTACH_EVENT, async (view) => {
    const wasAttached = attached();
    setAttach(view);
    syncProfile();
    if (!wasAttached && attached()) {
      // A new attach reads Home again.
      reported = "";
      await load();
    }
    if (attached()) readWorkspace();
    changed();
  }).catch(() => {});
  await listen(SUMMARIES_EVENT, async (event) => {
    if (!(await takeSummaries(event, changed))) return;
    // The waiting attempts changed: an answer elsewhere, an expiry or a revocation.
    if (event.query === "inbox") {
      refreshSources();
      refreshRun();
    }
  }).catch(() => {});
  await listen(WATCH_EVENT, applyWatch).catch(() => {});
  try {
    setAttach(await bridge.attachGet());
  } catch {
    // Without an attach view the Welcome runner step offers Reconnect.
  }
  syncProfile();
  if (attached()) await load();
  else store.projects = store.projects ?? [];
  if (attached()) await readWorkspace();
  booted = true;
  render();
}

/** Whether keys go to a field that takes text. */
function typing(target) {
  return target instanceof Element && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName));
}

boot().catch((error) => {
  document.getElementById("app").replaceChildren(h("div", { class: "page narrow", "data-state": "error" }, h("h1", { class: "title" }, "Apollo"), h("p", { class: "sub" }, String(error))));
});
