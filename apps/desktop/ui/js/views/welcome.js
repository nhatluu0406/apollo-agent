// Welcome and first-project setup (screen contract 4.1, journey J0).
//
// Every grant follows a native picker gesture by the owner. The renderer names picks by `pick_id`
// only; Rust supplies the path. Registration is never retried silently: an uncertain result
// stays visible with Send again and Discard until the owner decides.

import { bridge } from "../bridge.js";
import { confirmDialog } from "../dialog.js";
import { announce, h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import { runnerUi, startable, startRunner, stopUnresolved } from "../runner.js";
import { attached, load, opaqueIdFrom, register, send, discard, sourcesOf, store, unusedId } from "../state.js";
import { errorNotice, title, versionText } from "./common.js";

/** Presentation state of this Welcome visit. A status is `[catalog key, vars]`, translated when shown. */
const ui = {
  /** The project registered or resumed in this visit. */
  projectId: null,
  folder: { busy: false, status: null, error: null, retry: null },
  notes: { busy: false, status: null, error: null, retry: null },
};

/** The project Welcome works on: this visit's, else the first without notes, else the first. */
export function welcomeProject() {
  const projects = store.projects ?? [];
  return (
    projects.find((project) => project.project_id === ui.projectId) ??
    projects.find((project) => sourcesOf(project.project_id).length === 0) ??
    projects[0] ??
    null
  );
}

function folderName(project) {
  const parts = project.scope_root.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? project.scope_root;
}

function fileName(source) {
  const parts = source.path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? source.path;
}

function set(slot, value) {
  ui[slot] = { busy: false, status: null, error: null, retry: null, ...value };
  rerender();
}

// ---------- Actions ----------

async function chooseFolder() {
  set("folder", { busy: true, status: ["welcome.folder.waiting"] });
  let pick;
  try {
    pick = await bridge.pickFolder();
  } catch (error) {
    announce(error.message || error.code);
    focusAfterRender("folder-choose");
    set("folder", { error });
    return;
  }
  if (!pick) {
    announce(t("welcome.folder.cancelled"));
    focusAfterRender("folder-choose");
    set("folder", { status: ["welcome.folder.cancelled"] });
    return;
  }
  const taken = new Set((store.projects ?? []).map((project) => project.project_id));
  await registerFolder(pick, unusedId(opaqueIdFrom(pick.display_name, "project"), taken));
}

async function registerFolder(pick, projectId) {
  set("folder", { busy: true, status: ["welcome.folder.registering", { name: pick.display_name }] });
  const result = await register("register_project", { project_id: projectId, pick_id: pick.pick_id, grant_read: true });
  if (result.data) {
    ui.projectId = projectId;
    await load();
    const status = ["welcome.folder.done", { name: pick.display_name }];
    announce(t(...status));
    focusAfterRender("notes-choose");
    set("folder", { status });
  } else if (result.error) {
    const retry = result.error.code === "already_exists" ? { pick, id: unusedId(`${projectId}`, new Set([projectId, ...(store.projects ?? []).map((p) => p.project_id)])) } : null;
    announce(t("error.code", { code: result.error.code }));
    focusAfterRender(retry ? "folder-retry" : "folder-choose");
    set("folder", { error: result.error, retry: retry && { ...retry, failedId: projectId } });
  } else {
    ui.projectId = projectId;
    announce(t("intent.unknown"));
    focusAfterRender("intent-send-0");
    set("folder", {});
  }
}

async function chooseNotes(project) {
  set("notes", { busy: true, status: ["welcome.notes.waiting"] });
  let picks;
  try {
    picks = await bridge.pickSources(project.project_id);
  } catch (error) {
    announce(error.message || error.code);
    focusAfterRender("notes-choose");
    set("notes", { error });
    return;
  }
  if (picks.length === 0) {
    announce(t("welcome.notes.cancelled"));
    focusAfterRender("notes-choose");
    set("notes", { status: ["welcome.notes.cancelled"] });
    return;
  }
  await registerNotes(project, picks.map((pick) => ({ pick, id: null })));
}

/** Register picks in order and stop at the first failure. Nothing is retried on its own. */
async function registerNotes(project, items) {
  const taken = new Set(sourcesOf(project.project_id).map((source) => source.source_id));
  for (const [index, item] of items.entries()) {
    const id = item.id ?? unusedId(opaqueIdFrom(item.pick.display_name, "note"), taken);
    taken.add(id);
    set("notes", { busy: true, status: ["welcome.notes.registering", { name: item.pick.display_name }] });
    const payload = { project_id: project.project_id, source_id: id, pick_id: item.pick.pick_id, grant_read: true };
    const result = await register("register_source", payload);
    if (!result.data) {
      await load();
      if (result.error) {
        const rest = items.slice(index + 1);
        const retry = result.error.code === "already_exists" ? { items: [{ pick: item.pick, id: unusedId(id, taken) }, ...rest], failedId: id } : null;
        announce(t("error.code", { code: result.error.code }));
        focusAfterRender(retry ? "notes-retry" : "notes-choose");
        set("notes", { error: result.error, retry });
      } else {
        announce(t("intent.unknown"));
        focusAfterRender("intent-send-0");
        set("notes", {});
      }
      return;
    }
  }
  await load();
  const count = sourcesOf(project.project_id).length;
  const status = count === 1 ? ["welcome.notes.one"] : ["welcome.notes.done", { count }];
  announce(t(...status));
  focusAfterRender(count >= 2 ? "done-continue" : "notes-choose");
  set("notes", { status });
}

async function sendAgain(intent) {
  const slot = intent.kind === "register_project" ? "folder" : "notes";
  set(slot, { busy: true });
  const result = await send(intent.intent_id);
  await load();
  if (result.data) {
    if (intent.kind === "register_project") ui.projectId = intent.summary.project_id;
    focusAfterRender(intent.kind === "register_project" ? "notes-choose" : "done-continue");
    set(slot, {});
  } else if (result.error) {
    announce(t("error.code", { code: result.error.code }));
    focusAfterRender(slot === "folder" ? "folder-choose" : "notes-choose");
    set(slot, { error: result.error });
  } else {
    announce(t("intent.unknown"));
    focusAfterRender("intent-send-0");
    set(slot, {});
  }
}

async function discardIntent(intent, index) {
  const name = intent.summary.display_name;
  const choice = await confirmDialog({
    title: t("intent.discard.title"),
    body: t("intent.discard.body", { name }),
    actions: [
      { id: "discard", label: t("intent.discard"), kind: "danger" },
      { id: "keep", label: t("intent.keep"), kind: "primary", autofocus: true },
    ],
    restore: () => document.querySelector(`[data-k="intent-discard-${index}"]`),
  });
  if (choice !== "discard") return;
  await discard(intent.intent_id);
  await load();
  focusAfterRender(intent.kind === "register_project" ? "folder-choose" : "notes-choose");
  rerender();
}

// ---------- View ----------

function stepState(done, locked, busy) {
  if (done) return "done";
  if (locked) return "locked";
  return busy ? "working" : "todo";
}

function step(n, key, state, heading, ...body) {
  const chip = { done: ["ok", "check"], todo: ["off", null], locked: ["off", null], working: ["run", null] }[state];
  return h(
    "li",
    { class: "step", "data-step": key, "data-step-state": state },
    h("span", { class: "step-n", "aria-hidden": "true" }, state === "done" ? icon("check", "xs") : String(n)),
    h(
      "div",
      { class: "step-body" },
      h(
        "div",
        { class: "step-head" },
        h("h2", { class: "h2", id: `step-${key}`, tabindex: "-1", "data-k": `step-${key}` }, heading),
        h("span", { class: `st ${chip[0]}` }, chip[1] ? icon(chip[1]) : state === "working" ? h("span", { class: "spin", "aria-hidden": "true" }) : null, t(`welcome.state.${state}`)),
      ),
      body,
    ),
  );
}

function statusLine(slot) {
  const { busy, status } = ui[slot];
  if (!status) return null;
  return h("p", { class: "status-line", "data-status": slot }, busy ? h("span", { class: "spin", "aria-hidden": "true" }) : null, t(...status));
}

function intentNotices(kind) {
  return store.intents
    .map((intent, index) => ({ intent, index }))
    .filter(({ intent }) => intent.kind === kind)
    .map(({ intent, index }) => {
      const name = intent.summary.display_name;
      const unknown = intent.state === "unknown";
      return h(
        "div",
        { class: "notice warn", "data-intent": intent.state },
        icon("alert", "s"),
        h(
          "div",
          { class: "grow" },
          h("b", {}, unknown ? t("intent.unknown") : t("intent.ready", { name })),
          unknown ? h("span", {}, t("intent.unknown.body", { name })) : null,
          h(
            "div",
            { class: "actions" },
            h("button", { class: "btn sm primary", type: "button", "data-k": `intent-send-${index}`, disabled: !attached(), onclick: () => sendAgain(intent) }, unknown ? t("intent.send_again") : t("intent.send")),
            h("button", { class: "btn sm", type: "button", "data-k": `intent-discard-${index}`, onclick: () => discardIntent(intent, index) }, t("intent.discard")),
          ),
        ),
      );
    });
}

function runnerStep() {
  const attach = store.attach;
  const ok = attached();
  const busy = runnerUi.busy !== null;
  return step(
    1,
    "runner",
    stepState(ok, false, busy),
    t("welcome.runner.title"),
    ok
      ? h(
          "div",
          { class: "stack" },
          h("span", {}, t("welcome.runner.ok")),
          h("span", { class: "small faint" }, t("welcome.runner.versions", { service: attach.service_version, negotiated: versionText(attach.negotiated) })),
          h("span", { class: "small faint wrap-any" }, `${t("welcome.runner.profile")}: `, h("span", { class: "mono" }, attach.profile_root_display)),
          h("span", { class: "xs faint wrap-any", "data-attach-ids": "" }, t("welcome.runner.ids", { profile: attach.profile_id, instance: attach.instance_id })),
        )
      : h(
          "div",
          { class: "stack" },
          h("span", {}, t(startable() ? "welcome.runner.stopped" : "welcome.runner.down")),
          stopUnresolved() ? h("span", { class: "small faint", "data-warning": "shutdown_unconfirmed" }, t("runner.unresolved")) : null,
          runnerUi.error ? errorNotice(runnerUi.error, { k: "runner-error" }) : null,
          h(
            "div",
            { class: "actions mt-8" },
            startable() ? h("button", { class: "btn primary", type: "button", "data-k": "runner-start", disabled: busy, onclick: () => startRunner("step-runner") }, icon("play", "s"), t("action.start_runner")) : null,
            h("button", { class: "btn", type: "button", "data-k": "runner-reconnect", disabled: busy, onclick: () => reconnect() }, icon("refresh", "s"), t("action.reconnect")),
          ),
        ),
  );
}

let reconnect = () => {};

function folderStep(project) {
  const state = ui.folder;
  const canAct = attached() && !state.busy && !ui.notes.busy;
  return step(
    2,
    "folder",
    stepState(Boolean(project), false, state.busy),
    t("welcome.folder.title"),
    project
      ? h(
          "ul",
          { class: "clean pick-list", "data-project": project.project_id },
          h(
            "li",
            {},
            icon("folder", "s"),
            h("span", { class: "stack grow" }, h("span", { class: "t ell" }, folderName(project)), h("span", { class: "xs faint wrap-any" }, project.scope_root), h("span", { class: "xs faint" }, t("welcome.id", { id: project.project_id }))),
            h("span", { class: "tag ok" }, icon("lock", "xs"), t("welcome.read_only")),
          ),
        )
      : [
          h("div", { class: "notice info" }, icon("shield", "s"), h("div", { class: "grow" }, h("span", {}, t("welcome.folder.grant")))),
          h("div", { class: "actions" }, h("button", { class: "btn primary", type: "button", "data-k": "folder-choose", disabled: !canAct, onclick: chooseFolder }, icon("folder", "s"), t("welcome.folder.action"))),
        ],
    statusLine("folder"),
    state.error
      ? errorNotice(state.error, {
          k: "folder-error",
          vars: { id: state.retry?.failedId },
          actions: state.retry
            ? [h("button", { class: "btn sm", type: "button", "data-k": "folder-retry", disabled: !attached(), onclick: () => registerFolder(state.retry.pick, state.retry.id) }, t("error.use_id", { id: state.retry.id }))]
            : [],
        })
      : null,
    intentNotices("register_project"),
  );
}

function notesStep(project) {
  const state = ui.notes;
  const sources = project ? sourcesOf(project.project_id) : [];
  const canAct = attached() && !state.busy && !ui.folder.busy;
  if (!project) {
    return step(3, "notes", "locked", t("welcome.notes.title"), h("p", { class: "faint" }, t("welcome.notes.locked")));
  }
  return step(
    3,
    "notes",
    stepState(sources.length >= 2, false, state.busy),
    t("welcome.notes.title"),
    h("p", { class: "muted" }, t("welcome.notes.desc", { name: folderName(project) })),
    sources.length
      ? h(
          "ul",
          { class: "clean pick-list", "data-sources": String(sources.length) },
          sources.map((source) =>
            h(
              "li",
              { "data-source": source.source_id },
              icon("file", "s"),
              h("span", { class: "stack grow" }, h("span", { class: "t ell" }, fileName(source)), h("span", { class: "xs faint" }, t("welcome.id", { id: source.source_id }))),
              h("span", { class: "tag ok" }, icon("lock", "xs"), t("welcome.read_only")),
            ),
          ),
        )
      : null,
    h(
      "div",
      { class: "actions" },
      h(
        "button",
        { class: sources.length >= 2 ? "btn" : "btn primary", type: "button", "data-k": "notes-choose", disabled: !canAct, onclick: () => chooseNotes(project) },
        icon(sources.length ? "plus" : "file", "s"),
        sources.length ? t("welcome.notes.more") : t("welcome.notes.action"),
      ),
    ),
    statusLine("notes"),
    state.error
      ? errorNotice(state.error, {
          k: "notes-error",
          vars: { id: state.retry?.failedId },
          actions: state.retry
            ? [h("button", { class: "btn sm", type: "button", "data-k": "notes-retry", disabled: !attached(), onclick: () => registerNotes(project, state.retry.items) }, t("error.use_id", { id: state.retry.items[0].id }))]
            : [],
        })
      : null,
    intentNotices("register_source"),
  );
}

function doneStep(project, onContinue) {
  const sources = project ? sourcesOf(project.project_id) : [];
  if (!sources.length) {
    return step(4, "done", "locked", t("welcome.done.title"), h("p", { class: "faint" }, t("welcome.done.locked")));
  }
  return step(
    4,
    "done",
    "done",
    t("welcome.done.title"),
    h(
      "dl",
      { class: "kv", "data-summary": "grants" },
      h("dt", {}, t("welcome.done.folder")),
      h("dd", {}, h("span", { class: "t" }, folderName(project)), h("br"), h("span", { class: "xs faint" }, project.scope_root)),
      h("dt", {}, t("welcome.done.notes")),
      h("dd", {}, sources.map(fileName).join(", ")),
      h("dt", {}, t("welcome.done.access")),
      h("dd", { class: "row" }, icon("lock", "xs"), t("welcome.done.read_only")),
      h("dt", {}, t("welcome.done.reports")),
      h("dd", {}, t("welcome.done.destination")),
    ),
    h("div", { class: "actions" }, h("a", { class: "btn primary", href: "#/home", "data-k": "done-continue", onclick: onContinue }, t("welcome.done.continue"), icon("chev-r", "s"))),
  );
}

export function welcomeView(actions) {
  reconnect = actions.reconnect;
  const project = welcomeProject();
  const state = !attached() ? "disconnected" : project ? "ready" : "empty";
  return h(
    "div",
    { class: "page narrow", "data-state": state },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t("welcome.title")), h("p", { class: "sub" }, t("welcome.sub")))),
    store.loadError
      ? errorNotice(store.loadError, {
          k: "load-error",
          actions: [h("button", { class: "btn sm", type: "button", "data-k": "load-retry", onclick: () => load() }, t("action.retry"))],
        })
      : null,
    h("ol", { class: "clean card steps mt-16" }, runnerStep(), folderStep(project), notesStep(project), doneStep(project, actions.leaveWelcome)),
  );
}
