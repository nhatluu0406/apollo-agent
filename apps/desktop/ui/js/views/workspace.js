// Workspace views (documents contract sections 3 and 4, screen contract 4.8): the first-use
// confirmation, the Home action, the recovery and Storage section, and the gate for Files.
//
// Every state comes from the typed `WorkspaceStatus` and `WorkspaceCandidate`. The renderer shows a
// folder only as the service names it, and the portable default as "Apollo folder › data › workspace".

import { countText, sizeText } from "../format.js";
import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import {
  acknowledgeOperation,
  beginFlow,
  cancelOperation,
  chooseDefault,
  chooseFolder,
  confirm,
  confirmation,
  discardUnknown,
  dismissHomeAction,
  endFlow,
  needsDeferredSetup,
  needsFirstUse,
  readWorkspace,
  restoreTarget,
  reviewBackup,
  sendAgain,
  workspace,
  workspaceSupported,
} from "../workspace.js";
import { errorNotice, title } from "./common.js";
import { profileBackupCard } from "./profile-backup.js";
import { profileBackup } from "../profile-backup.js";

const LAYOUT = ["wiki", "digest", "projects", "knowledge"];
const CHIP = { ready: "ok", unselected: "off", unavailable: "err", busy: "warn" };
/** Reasons for which Locate can repair the binding (contract 4.4). */
const LOCATABLE = new Set(["missing", "marker_missing", "marker_mismatch"]);

/** The folder as the owner recognizes it. The profile root is never shown. */
function placeText(target, candidate) {
  if (target?.kind === "portable_default") return t("workspace.portable.path");
  return candidate?.root ?? target?.pick?.display_path ?? target?.pick?.display_name ?? "—";
}

function copyFor(prefix, key, fallback) {
  const text = t(`${prefix}.${key}`);
  return text === `${prefix}.${key}` ? t(fallback) : text;
}

function errorFor(error) {
  if (error.code === "workspace_mismatch") {
    const found = error.details?.found;
    return h(
      "div",
      { class: "notice err", "data-error": error.code, "data-found": found ?? false, role: "alert" },
      icon("alert", "s"),
      h("div", { class: "grow" }, h("span", {}, t("workspace.error.workspace_mismatch")), found ? h("span", {}, copyFor("workspace.found", found, "workspace.reason.unknown")) : null, h("span", { class: "xs faint" }, t("error.code", { code: error.code }))),
    );
  }
  const known = t(`workspace.error.${error.code}`);
  if (known !== `workspace.error.${error.code}`) {
    return h(
      "div",
      { class: "notice err", "data-error": error.code, role: "alert" },
      icon("alert", "s"),
      h("div", { class: "grow" }, h("span", {}, known), h("span", { class: "xs faint" }, t("error.code", { code: error.code }))),
    );
  }
  return errorNotice(error);
}

function statusLine(text) {
  return h("p", { class: "status-line", role: "status", "data-status": "workspace" }, h("span", { class: "spin", "aria-hidden": "true" }), text);
}

function placeBlock(target, candidate, label) {
  const portable = target?.kind === "portable_default";
  return h(
    "div",
    { class: "ws-place", "data-target": portable ? "portable_default" : "external" },
    icon("folder"),
    h(
      "div",
      { class: "stack grow" },
      h("span", { class: "xs faint" }, label ?? t(portable ? "workspace.portable.name" : "workspace.external.name")),
      h("span", { class: "t mono wrap-any", "data-field": "root" }, placeText(target, candidate)),
      portable ? h("span", { class: "small faint" }, t("workspace.portable.note")) : null,
    ),
  );
}

function layoutList(reuse) {
  return h(
    "div",
    { class: "ws-layout", "data-layout": reuse ? "existing" : "new" },
    h("span", { class: "xs faint" }, t("workspace.layout.title")),
    reuse
      ? h("p", { class: "small" }, t("workspace.layout.reuse"))
      : h("ul", { class: "clean small ws-layout-list" }, LAYOUT.map((id) => h("li", {}, icon("folder", "xs"), h("span", {}, t(`workspace.layout.${id}`))))),
  );
}

function verdictBlock(flow) {
  const candidate = flow.candidate;
  if (!candidate) return null;
  const free = candidate.free_bytes != null ? h("span", { class: "small faint", "data-field": "free" }, t("workspace.free", { size: sizeText(candidate.free_bytes) })) : null;
  if (candidate.verdict === "rejected") {
    return h(
      "div",
      { class: "notice err", "data-verdict": "rejected", "data-reason": candidate.reason, role: "alert" },
      icon("alert", "s"),
      h(
        "div",
        { class: "grow" },
        h("b", {}, t("workspace.verdict.rejected")),
        h("span", {}, copyFor("workspace.reason", candidate.reason, "workspace.reason.unknown")),
        h("span", { class: "xs faint" }, t("error.code", { code: candidate.reason })),
      ),
    );
  }
  const reuse = candidate.verdict === "reuse";
  const summary = candidate.summary;
  return h(
    "div",
    { class: "stack", "data-verdict": candidate.verdict },
    h(
      "div",
      { class: "notice ok" },
      icon("check", "s"),
      h(
        "div",
        { class: "grow" },
        h("span", {}, reuse ? t("workspace.verdict.reuse", { documents: countText(summary.documents), revisions: countText(summary.revisions), collections: countText(summary.collections) }) : t("workspace.verdict.create")),
        free,
      ),
    ),
    flow.kind === "select" || flow.kind === "restore" ? layoutList(reuse) : null,
  );
}

/** What each step asks of the owner, in one row of buttons. */
function flowActions(flow, { first, mode }) {
  const buttons = [];
  const request = confirmation(flow);
  const busy = flow.busy;
  const confirmLabel = {
    select: flow.candidate?.verdict === "reuse" ? "workspace.action.reuse" : "workspace.action.use",
    locate: "workspace.action.confirm_locate",
    relocate: "workspace.action.confirm_move",
    restore: "workspace.action.use_here",
    backup: "workspace.action.create_backup",
  }[flow.kind];
  // A rejected folder never offers to use it.
  const rejected = flow.candidate?.verdict === "rejected";
  if (!rejected && (request || (flow.step === "review" && flow.kind !== "restore"))) {
    buttons.push(h("button", { class: "btn primary", type: "button", "data-k": "ws-confirm", disabled: !request || busy, onclick: () => confirm() }, icon("check", "s"), t(confirmLabel)));
  }
  const pick = (key, purpose) => async () => {
    const chosen = await chooseFolder(purpose);
    focusAfterRender(chosen ? "ws-confirm" : key);
    rerender();
  };
  const choose = (key, label, purpose = "workspace") => h("button", { class: "btn", type: "button", "data-k": key, disabled: busy, onclick: pick(key, purpose) }, icon("folder", "s"), t(label));
  if (flow.kind === "restore" && flow.step === "choose") buttons.push(choose("ws-choose", "workspace.restore.pick_source", "backup_source"));
  else if (flow.kind === "backup") buttons.push(choose("ws-choose", flow.plan ? "workspace.action.choose" : "workspace.action.choose_first", "backup_destination"));
  else if (flow.kind === "locate") buttons.push(choose("ws-choose", flow.target ? "workspace.action.choose" : "workspace.action.choose_first"));
  else if (flow.kind !== "restore") {
    if (flow.target?.kind !== "portable_default") {
      buttons.push(h("button", { class: "btn", type: "button", "data-k": "ws-default", disabled: busy, onclick: () => chooseDefault().then(() => focusAfterRender("ws-confirm")) }, icon("home", "s"), t("workspace.action.use_default")));
    }
    buttons.push(choose("ws-choose", flow.target ? "workspace.action.choose" : "workspace.action.choose_first"));
  }
  if (flow.candidate?.reason === "unknown_workspace") {
    buttons.push(h("button", { class: "btn", type: "button", "data-k": "ws-restore", onclick: () => beginFlow("restore", "ws-restore") }, icon("refresh", "s"), t("workspace.action.restore")));
  }
  if (!first) {
    buttons.push(
      h("button", { class: "btn ghost", type: "button", "data-k": "ws-cancel", onclick: () => closeFlow() }, t(mode === "done" ? "workspace.action.close" : "workspace.action.cancel")),
    );
  }
  return h("div", { class: "actions", "data-actions": "workspace" }, buttons);
}

function closeFlow() {
  const opener = endFlow();
  if (opener) focusAfterRender(opener);
  rerender();
}

/** The unknown outcome of a send: the same key and payload may be sent again, never a new one. */
function unknownNotice(flow) {
  if (!flow.unknown) return null;
  return h(
    "div",
    { class: "notice warn", "data-unknown": flow.unknown.code, role: "alert" },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("span", {}, t("workspace.unknown")),
      h("span", { class: "xs faint" }, t("error.code", { code: flow.unknown.code })),
      h(
        "div",
        { class: "actions" },
        h("button", { class: "btn sm", type: "button", "data-k": "ws-send-again", onclick: () => sendAgain() }, t("workspace.action.send_again")),
        h("button", { class: "btn sm", type: "button", "data-k": "ws-discard", onclick: () => discardUnknown() }, t("workspace.action.discard")),
      ),
    ),
  );
}

function backupReview(flow) {
  const plan = flow.plan;
  if (!plan) return null;
  return h(
    "div",
    { class: "stack", "data-plan": plan.kind },
    placeBlock({ kind: "external" }, { root: plan.destination_root }, t("workspace.backup.destination")),
    h("p", { class: "small", "data-field": "plan" }, t("workspace.backup.plan", { documents: countText(plan.documents), revisions: countText(plan.revisions), size: sizeText(plan.bytes) })),
    plan.requires_review
      ? h(
          "label",
          { class: "check" },
          h("input", { type: "checkbox", "data-k": "ws-reviewed", checked: flow.reviewed === true, onchange: (event) => reviewBackup(event.target.checked) }),
          h("span", {}, t("workspace.backup.review", { size: sizeText(plan.bytes) })),
        )
      : null,
  );
}

function restoreSteps(flow) {
  const targets = [];
  if (flow.step === "target" || flow.step === "review" || flow.step === "checking") {
    targets.push(
      h(
        "div",
        { class: "ws-choices" },
        h("button", { class: "btn", type: "button", "data-k": "ws-restore-default", disabled: flow.busy, onclick: () => restoreTarget({ kind: "portable_default" }).then(() => focusAfterRender("ws-confirm")) }, icon("home", "s"), t("workspace.action.use_default")),
        h(
          "button",
          {
            class: "btn",
            type: "button",
            "data-k": "ws-restore-folder",
            disabled: flow.busy,
            onclick: async () => {
              const chosen = await chooseFolder("workspace");
              if (chosen) {
                flow.step = "review";
                focusAfterRender("ws-confirm");
              } else focusAfterRender("ws-restore-folder");
              rerender();
            },
          },
          icon("folder", "s"),
          t("workspace.restore.pick_target"),
        ),
      ),
    );
  }
  return [
    flow.backup ? placeBlock({ kind: "external", pick: flow.backup }, null, t("workspace.restore.source")) : null,
    ...targets,
    flow.target ? placeBlock(flow.target, flow.candidate, t("workspace.restore.target")) : null,
  ];
}

const FLOW_TEXT = {
  select: ["workspace.first.title", "workspace.first.body"],
  relocate: ["workspace.relocate.title", "workspace.relocate.body"],
  locate: ["workspace.locate.title", "workspace.locate.body"],
  restore: ["workspace.restore.title", "workspace.restore.body"],
  backup: ["workspace.backup.title", "workspace.backup.body"],
};

/** The flow on screen: the confirmation with its check result, errors and actions. */
export function flowCard({ first = false, heading = true } = {}) {
  const flow = workspace.flow;
  if (!flow) return null;
  const [titleKey, bodyKey] = FLOW_TEXT[flow.kind];
  const target = flow.target;
  const parts = [];
  if (flow.kind === "select" && !flow.target && flow.step === "choose") {
    // Nothing is checked yet: the default is the first offer.
    parts.push(h("div", { class: "ws-offer" }, placeBlock({ kind: "portable_default" }, null), h("span", { class: "tag ok" }, t("workspace.portable.recommended"))));
  }
  if (flow.kind === "restore") parts.push(...restoreSteps(flow));
  else if (flow.kind === "backup") parts.push(backupReview(flow));
  else if (target) parts.push(placeBlock(target, flow.candidate));
  if (flow.step === "checking") parts.push(statusLine(t("workspace.checking")));
  else if (flow.step === "planning") parts.push(statusLine(t("workspace.working")));
  else if (flow.busy && flow.step !== "operation") parts.push(statusLine(t("workspace.working")));
  if (["relocate", "select", "restore"].includes(flow.kind)) parts.push(verdictBlock(flow));
  if (flow.error) parts.push(errorFor(flow.error));
  parts.push(unknownNotice(flow));
  if (flow.step === "operation") parts.push(operationCard(workspace.operation, { inFlow: true }));
  if (flow.step === "done") parts.push(h("div", { class: "notice ok", role: "status", "data-done": flow.kind }, icon("check", "s"), h("span", { class: "grow" }, t("workspace.done.announce"))));
  const done = flow.step === "done" || flow.step === "operation";
  return h(
    "section",
    { class: "card pad ws-flow", "data-flow": flow.kind, "data-step": flow.step, "aria-labelledby": "ws-flow-title" },
    heading ? h("h2", { class: "h2", id: "ws-flow-title" }, t(titleKey)) : null,
    heading ? h("p", { class: "muted" }, t(bodyKey)) : null,
    ...parts,
    done ? (first ? null : h("div", { class: "actions" }, h("button", { class: "btn", type: "button", "data-k": "ws-cancel", onclick: () => closeFlow() }, t("workspace.action.close")))) : flowActions(flow, { first, mode: flow.step }),
  );
}

/** Progress of a relocate, restore or backup, with Cancel while the service still accepts it. */
export function operationCard(operation, { inFlow = false } = {}) {
  if (!operation) return null;
  const { progress } = operation;
  const running = operation.state === "running";
  const failed = operation.state === "failed";
  const chip = running ? "warn" : operation.state === "committed" ? "ok" : failed ? "err" : "off";
  const stateText = t(`workspace.op.state.${operation.state}`);
  const bytesTotal = progress?.bytes_total ?? 0;
  const percent = bytesTotal ? Math.max(0, Math.min(100, Math.round((progress.bytes_done / bytesTotal) * 100))) : 0;
  return h(
    "div",
    { class: inFlow ? "ws-op" : "card pad ws-op", "data-operation": operation.kind, "data-op-state": operation.state, "data-phase": operation.phase },
    h(
      "div",
      { class: "row wrap" },
      h("span", { class: "t grow" }, t(`workspace.op.${operation.kind}`)),
      h("span", { class: `st ${chip}`, "data-k": "ws-op-state" }, h("span", { class: `dot ${chip}`, "aria-hidden": "true" }), running ? t(`workspace.phase.${operation.phase}`) : t(`workspace.op.chip.${operation.state}`)),
    ),
    running
      ? h(
          "div",
          { class: "stack" },
          h("div", { class: "bar", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(percent), "aria-label": t(`workspace.op.${operation.kind}`) }, h("i", { style: { width: `${percent}%` } })),
          h("span", { class: "small faint", "data-field": "progress" }, `${t("workspace.progress", { done: sizeText(progress.bytes_done), total: sizeText(bytesTotal) })} · ${t("workspace.progress", { done: countText(progress.objects_done), total: countText(progress.objects_total) })}`),
        )
      : h("p", { class: "small", "data-field": "op-result" }, failed ? t(`workspace.op.error.${operation.error?.code}`) : stateText),
    operation.target_root && !running ? h("span", { class: "small faint mono wrap-any" }, t("workspace.op.target", { root: operation.target_root })) : null,
    h(
      "div",
      { class: "actions" },
      running && operation.cancellable ? h("button", { class: "btn sm", type: "button", "data-k": "ws-op-cancel", onclick: () => cancelOperation() }, icon("x", "xs"), t("workspace.op.cancel")) : null,
      !running && !inFlow ? h("button", { class: "btn sm", type: "button", "data-k": "ws-op-dismiss", onclick: () => acknowledgeOperation() }, t("workspace.op.dismiss")) : null,
    ),
  );
}

/** First use: the one confirmation before Home. Nothing here can skip the choice. */
export function firstUseView() {
  // The flow starts after this render: it may not render again from inside it.
  if (!workspace.flow) {
    queueMicrotask(() => {
      if (!workspace.flow) {
        beginFlow("select");
        chooseDefault();
      }
    });
  }
  const [titleKey, bodyKey] = FLOW_TEXT.select;
  return h(
    "div",
    { class: "page narrow", "data-state": "workspace_first_use" },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t(titleKey)))),
    h("p", { class: "muted" }, t(bodyKey)),
    h("div", { class: "mt-16" }, flowCard({ first: true, heading: false }) ?? statusLine(t("workspace.checking"))),
  );
}

/** A line for Home about the document folder, or nothing when all is well. */
export function homeNotice() {
  if (!workspaceSupported() || !workspace.status) return null;
  const status = workspace.status;
  const open = (extra) => h("a", { class: "btn sm", href: "#/settings/storage", "data-k": "ws-open-storage", ...extra }, t("workspace.action.open_storage"));
  if (needsDeferredSetup()) {
    if (workspace.dismissed) return null;
    return h(
      "div",
      { class: "notice info", "data-workspace": "setup" },
      icon("folder", "s"),
      h(
        "div",
        { class: "grow" },
        h("b", {}, t("workspace.home.title")),
        h("span", {}, t("workspace.home.body")),
        h(
          "div",
          { class: "actions" },
          h("a", { class: "btn sm primary", href: "#/settings/storage", "data-k": "ws-setup", onclick: () => beginDefault("ws-setup") }, t("workspace.action.set_up")),
          h("button", { class: "btn sm", type: "button", "data-k": "ws-dismiss", onclick: () => dismissHomeAction() }, t("workspace.action.not_now")),
        ),
      ),
    );
  }
  if (status.state === "unavailable" || status.state === "busy") {
    const busy = status.state === "busy";
    return h(
      "div",
      { class: busy ? "notice info" : "notice warn", "data-workspace": status.state, "data-reason": status.reason ?? false },
      icon(busy ? "refresh" : "alert", "s"),
      h(
        "div",
        { class: "grow" },
        h("b", {}, t(busy ? "workspace.busy.title" : "workspace.unavailable.title")),
        h("span", {}, busy ? t("workspace.busy.body") : t("workspace.unavailable.body")),
        h("div", { class: "actions" }, open()),
      ),
    );
  }
  const op = workspace.operation;
  if (op && (op.state === "failed" || op.state === "abandoned")) {
    return h(
      "div",
      { class: "notice warn", "data-workspace": "operation", "data-op-state": op.state },
      icon("alert", "s"),
      h("div", { class: "grow" }, h("span", {}, t(`workspace.op.${op.kind}`)), h("span", {}, op.state === "failed" ? t(`workspace.op.error.${op.error?.code}`) : t("workspace.op.state.abandoned")), h("div", { class: "actions" }, open())),
    );
  }
  return null;
}

/**
 * The gate of a page that needs the document folder. It answers `null` when the folder is ready.
 * An existing profile confirms here, at its first workspace-dependent use.
 */
export function workspaceGate() {
  if (!workspaceSupported()) return null;
  if (!workspace.status) return h("p", { class: "faint small", "data-pending": "workspace" }, t("loading.generic"));
  const status = workspace.status;
  if (status.state === "ready" || status.state === "busy") return null;
  if (status.state === "unselected") {
    if (!workspace.flow) {
      queueMicrotask(() => {
        if (!workspace.flow) {
          beginFlow("select");
          chooseDefault();
        }
      });
    }
    return h(
      "div",
      { class: "stack", "data-gate": "workspace" },
      h("p", { class: "muted" }, t("workspace.gate.body")),
      flowCard({ first: true, heading: false }),
    );
  }
  return h(
    "div",
    { class: "stack", "data-gate": "workspace", "data-reason": status.reason },
    h(
      "div",
      { class: "notice warn" },
      icon("alert", "s"),
      h("div", { class: "grow" }, h("b", {}, t("workspace.unavailable.title")), h("span", {}, copyFor("workspace.unavailable", status.reason, "workspace.unavailable.body")), h("div", { class: "actions" }, h("a", { class: "btn sm primary", href: "#/settings/storage", "data-k": "ws-open-storage" }, t("workspace.action.open_storage")))),
    ),
  );
}

function statusCard() {
  const status = workspace.status;
  const state = status.state;
  const row = (labelKey, value, key) => [h("dt", {}, t(labelKey)), h("dd", { class: key === "root" ? "mono wrap-any" : null, "data-field": key }, value)];
  const rootText = status.kind === "portable_default" ? t("workspace.portable.path") : (status.root ?? "—");
  const reason = status.reason;
  const buttons = [];
  const start = (kind, key) => h("button", { class: "btn", type: "button", "data-k": key, onclick: () => beginFlow(kind, key) }, icon(kind === "backup" ? "file" : "folder", "s"), t(`workspace.action.${kind === "select" ? "start_new" : kind}`));
  if (state === "unselected") {
    buttons.push(h("button", { class: "btn primary", type: "button", "data-k": "ws-setup", onclick: () => beginDefault("ws-setup") }, icon("folder", "s"), t("workspace.action.set_up")));
  } else if (state === "ready") {
    buttons.push(start("relocate", "ws-relocate"), start("backup", "ws-backup"), start("restore", "ws-restore-open"));
  } else if (state === "unavailable") {
    buttons.push(h("button", { class: "btn", type: "button", "data-k": "ws-retry", onclick: () => readWorkspace() }, icon("refresh", "s"), t("workspace.action.try_again")));
    if (LOCATABLE.has(reason)) buttons.push(start("locate", "ws-locate"));
    buttons.push(start("restore", "ws-restore-open"), h("button", { class: "btn", type: "button", "data-k": "ws-start-new", onclick: () => beginDefault("ws-start-new") }, icon("plus", "s"), t("workspace.action.start_new")));
  }
  return h(
    "div",
    { class: "card pad ws-status", "data-workspace-state": state, "data-reason": reason ?? false },
    h(
      "div",
      { class: "row wrap" },
      h("span", { class: "t grow" }, t("workspace.title")),
      h("span", { class: `st ${CHIP[state] ?? "off"}`, "data-k": "ws-state" }, h("span", { class: `dot ${CHIP[state] ?? "off"}`, "aria-hidden": "true" }), t(`workspace.state.${state}`)),
    ),
    state === "unselected" ? h("p", { class: "hint" }, t("workspace.storage.none")) : null,
    state !== "unselected"
      ? h("dl", { class: "kv" }, row("workspace.storage.location", rootText, "root"), row("workspace.storage.kind", t(`workspace.${status.kind === "portable_default" ? "portable" : "external"}.name`), "kind"))
      : null,
    reason ? h("div", { class: "notice warn", "data-warning": reason }, icon("alert", "s"), h("span", { class: "grow" }, copyFor("workspace.unavailable", reason, "workspace.unavailable.body"), h("span", { class: "xs faint" }, ` ${t("error.code", { code: reason })}`))) : null,
    state === "unavailable" ? h("p", { class: "hint" }, t("workspace.unavailable.body")) : null,
    h("div", { class: "actions" }, buttons),
  );
}

/** The select flow of a recovery or a first choice checks the default straight away. */
function beginDefault(opener) {
  beginFlow("select", opener);
  chooseDefault();
}

function previousList() {
  const previous = workspace.status.previous ?? [];
  return h(
    "section",
    { class: "ws-previous", "aria-labelledby": "ws-previous-title", "data-previous": String(previous.length) },
    h("h2", { class: "h2", id: "ws-previous-title" }, t("workspace.storage.previous")),
    h("p", { class: "hint" }, t("workspace.storage.previous.hint")),
    previous.length
      ? h(
          "ul",
          { class: "clean list card mt-8" },
          previous.map((entry) =>
            h(
              "li",
              { class: "li", "data-previous-copy": entry.copy_id },
              icon("folder", "s"),
              h("span", { class: "stack grow" }, h("span", { class: "t mono wrap-any" }, entry.kind === "portable_default" ? t("workspace.portable.path") : entry.root), h("span", { class: "xs faint" }, t("workspace.storage.ended", { reason: t(`workspace.ended.${entry.ended_by}`), time: dateTime(entry.ended_at) }))),
              h("button", { class: "btn sm", type: "button", "data-k": `ws-reconnect-${entry.copy_id}`, onclick: () => beginFlow("select", `ws-reconnect-${entry.copy_id}`) }, t("workspace.action.reconnect")),
            ),
          ),
        )
      : h("p", { class: "faint small mt-8", "data-empty": "previous" }, t("workspace.storage.previous.none")),
  );
}

/** Settings, Storage: the location, its recovery, relocation, backup and restore. */
export function storageSection() {
  if (!workspaceSupported()) return h("p", { class: "hint", "data-unsupported": "workspace" }, t("workspace.storage.unsupported"));
  if (!workspace.status) {
    return workspace.readError
      ? errorNotice(workspace.readError, { k: "workspace-read-error", actions: [h("button", { class: "btn sm", type: "button", "data-k": "ws-retry", onclick: () => readWorkspace() }, t("workspace.action.try_again"))] })
      : h("p", { class: "faint small", "data-pending": "workspace" }, t("loading.generic"));
  }
  const parts = [h("p", { class: "hint" }, t("workspace.storage.intro"))];
  if (profileBackup.flow) {
    // One flow at a time: the profile backup owns the section until it closes.
    parts.push(profileBackupCard());
  } else if (workspace.flow) {
    parts.push(flowCard());
  } else {
    parts.push(statusCard());
    if (workspace.operation) parts.push(operationCard(workspace.operation));
    if (workspace.status.state !== "unselected" || (workspace.status.previous ?? []).length) parts.push(previousList());
    parts.push(profileBackupCard());
  }
  return h("div", { class: "stack gap-16", "data-storage": workspace.status.state }, parts);
}

export { needsFirstUse };
