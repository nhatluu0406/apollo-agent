// Settings › Storage: profile backup (profile-backup contract section 8).
//
// The card shows what the service measured before the owner confirms: the destination as the pick
// names it, the size, the workspace part and what is never copied. Progress, a busy refusal with Try
// again, success with the backup folder name and errors by code follow. Restore is offline in the
// CLI, so the card explains the command instead of offering an action.

import { sizeText, countText } from "../format.js";
import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import {
  backupRequest,
  beginBackup,
  chooseDestination,
  discardBackupIntent,
  endBackup,
  includeWorkspace,
  profileBackup,
  profileBackupSupported,
  retryBackup,
  reviewSize,
  sendBackupAgain,
  startBackup,
} from "../profile-backup.js";

const EXCLUDED = ["credentials", "logs", "runtime", "webview", "staging"];

function known(key, fallback) {
  const text = t(key);
  return text === key ? t(fallback) : text;
}

function errorNotice(error) {
  const code = error.code ?? "internal_error";
  const reason = error.details?.reason;
  const text = code === "backup_busy" && reason ? known(`pbackup.busy.${reason}`, "pbackup.error.backup_busy") : known(`pbackup.error.${code}`, "pbackup.error.generic");
  const retry = ["backup_busy", "backup_plan_stale", "not_found"].includes(code);
  return h(
    "div",
    { class: code === "backup_busy" ? "notice warn" : "notice err", role: "alert", "data-error": code, "data-reason": reason ?? false },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("span", {}, text),
      h("span", { class: "xs faint" }, t("error.code", { code })),
      retry ? h("div", { class: "actions" }, h("button", { class: "btn sm", type: "button", "data-k": "pb-retry", onclick: () => retryBackup().then(() => focusAfterRender("pb-confirm")) }, icon("refresh", "xs"), t("pbackup.action.try_again"))) : null,
    ),
  );
}

function workspaceLine(plan) {
  const ws = plan.workspace;
  if (ws.state === "unselected") return t("pbackup.ws.unselected");
  if (ws.kind === "portable_default") return t("pbackup.ws.portable", { size: sizeText(ws.bytes) });
  return ws.state === "included" ? t("pbackup.ws.external_included", { size: sizeText(ws.bytes) }) : t("pbackup.ws.external_not_included");
}

function review(flow) {
  const plan = flow.plan;
  if (!plan) return null;
  const external = plan.workspace.kind === "external";
  return h(
    "div",
    { class: "stack", "data-pb-plan": plan.workspace.state, "data-pb-kind": plan.workspace.kind ?? false },
    h(
      "dl",
      { class: "kv" },
      h("dt", {}, t("pbackup.destination")),
      h("dd", { class: "mono wrap-any", "data-field": "pb-destination" }, flow.pick?.display_path ?? flow.pick?.display_name ?? plan.destination_root),
      h("dt", {}, t("pbackup.size")),
      h("dd", { "data-field": "pb-size" }, t("pbackup.size.value", { size: sizeText(plan.bytes), files: countText(plan.profile_files + plan.workspace.objects + plan.workspace.files) })),
      h("dt", {}, t("pbackup.workspace")),
      h("dd", { "data-field": "pb-workspace" }, workspaceLine(plan)),
    ),
    external
      ? h(
          "label",
          { class: "check" },
          h("input", { type: "checkbox", "data-k": "pb-include", checked: flow.include, disabled: flow.busy, onchange: (event) => includeWorkspace(event.target.checked).then(() => focusAfterRender("pb-include")) }),
          h("span", {}, t("pbackup.include")),
        )
      : null,
    h(
      "div",
      { class: "stack", "data-field": "pb-excluded" },
      h("span", { class: "small" }, t("pbackup.excluded.title")),
      h("ul", { class: "clean small faint" }, EXCLUDED.filter((c) => plan.excluded.includes(c)).map((c) => h("li", { "data-excluded": c }, t(`pbackup.excluded.${c}`)))),
    ),
    plan.requires_review
      ? h(
          "label",
          { class: "check" },
          h("input", { type: "checkbox", "data-k": "pb-reviewed", checked: flow.reviewed, onchange: (event) => reviewSize(event.target.checked) }),
          h("span", {}, t("pbackup.review", { size: sizeText(plan.bytes) })),
        )
      : null,
  );
}

function progress(operation) {
  if (!operation) return null;
  const running = operation.state === "running";
  const failed = operation.state === "failed";
  const chip = running ? "warn" : failed ? "err" : "ok";
  const total = operation.bytes_total || 0;
  const percent = total ? Math.max(0, Math.min(100, Math.round((operation.bytes_done / total) * 100))) : 0;
  return h(
    "div",
    { class: "ws-op", "data-pb-op": operation.state, "data-phase": operation.phase },
    h("div", { class: "row wrap" }, h("span", { class: "t grow" }, t("pbackup.op.title")), h("span", { class: `st ${chip}`, "data-k": "pb-op-state" }, h("span", { class: `dot ${chip}`, "aria-hidden": "true" }), t(`pbackup.op.${running ? `phase.${operation.phase}` : operation.state}`))),
    running
      ? h(
          "div",
          { class: "stack" },
          h("div", { class: "bar", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(percent), "aria-label": t("pbackup.op.title") }, h("i", { style: { width: `${percent}%` } })),
          h("span", { class: "small faint", "data-field": "pb-progress" }, t("pbackup.op.progress", { done: sizeText(operation.bytes_done), total: sizeText(total), files: countText(operation.files_done), files_total: countText(operation.files_total) })),
        )
      : failed
        ? h("p", { class: "small", "data-field": "pb-result" }, known(`pbackup.op.error.${operation.error?.code}`, "pbackup.op.error.generic"), operation.backup_name ? h("span", { class: "xs faint mono wrap-any" }, ` ${t("pbackup.op.partial", { name: operation.backup_name })}`) : null)
        : h("div", { class: "notice ok", role: "status", "data-field": "pb-result" }, icon("check", "s"), h("div", { class: "grow" }, h("span", {}, t("pbackup.done.body")), h("span", { class: "small mono wrap-any", "data-field": "pb-name" }, operation.backup_name))),
  );
}

function unknownNotice(flow) {
  if (!flow.unknown) return null;
  return h(
    "div",
    { class: "notice warn", role: "alert", "data-unknown": flow.unknown.code },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("span", {}, t("pbackup.unknown")),
      h("span", { class: "xs faint" }, t("error.code", { code: flow.unknown.code })),
      h("div", { class: "actions" }, h("button", { class: "btn sm", type: "button", "data-k": "pb-send-again", onclick: () => sendBackupAgain() }, t("workspace.action.send_again")), h("button", { class: "btn sm", type: "button", "data-k": "pb-discard", onclick: () => discardBackupIntent() }, t("workspace.action.discard"))),
    ),
  );
}

function restoreHelp() {
  return h(
    "details",
    { class: "small", "data-field": "pb-restore-help" },
    h("summary", { "data-k": "pb-restore-help" }, t("pbackup.restore.title")),
    h("p", { class: "muted" }, t("pbackup.restore.body")),
    h("pre", { class: "mono xs wrap-any", tabindex: "0" }, "apollo-runner.exe profile restore --backup <backup folder> --data-dir <new empty folder>"),
    h("p", { class: "faint xs" }, t("pbackup.restore.external")),
  );
}

function close() {
  const opener = endBackup();
  focusAfterRender(opener ?? "pb-start");
  rerender();
}

function flowCard(flow) {
  const request = backupRequest(flow);
  const operation = flow.operation;
  const finished = flow.step === "operation" && operation && operation.state !== "running";
  const buttons = [];
  if (flow.step !== "operation") {
    if (flow.plan) buttons.push(h("button", { class: "btn primary", type: "button", "data-k": "pb-confirm", disabled: !request, onclick: () => startBackup() }, icon("check", "s"), t("pbackup.action.create")));
    buttons.push(
      h(
        "button",
        {
          class: "btn",
          type: "button",
          "data-k": "pb-choose",
          disabled: flow.busy,
          onclick: async () => {
            const chosen = await chooseDestination();
            focusAfterRender(chosen ? "pb-confirm" : "pb-choose");
            rerender();
          },
        },
        icon("folder", "s"),
        t(flow.plan ? "workspace.action.choose" : "pbackup.action.choose_first"),
      ),
    );
  }
  if (flow.step !== "operation" || finished) buttons.push(h("button", { class: "btn ghost", type: "button", "data-k": "pb-cancel", onclick: () => close() }, t(finished ? "workspace.action.close" : "workspace.action.cancel")));
  return h(
    "section",
    { class: "card pad ws-flow", "data-flow": "profile_backup", "data-step": flow.step, "aria-labelledby": "pb-title" },
    h("h2", { class: "h2", id: "pb-title" }, t("pbackup.title")),
    h("p", { class: "muted" }, t("pbackup.body")),
    flow.step === "operation" ? null : review(flow),
    flow.step === "planning" || (flow.busy && flow.step !== "operation") ? h("p", { class: "small faint", role: "status" }, t("workspace.working")) : null,
    flow.error ? errorNotice(flow.error) : null,
    unknownNotice(flow),
    progress(operation),
    h("div", { class: "actions", "data-actions": "profile-backup" }, buttons),
    restoreHelp(),
  );
}

/** The profile backup card of Settings › Storage, or nothing when the runner does not offer it. */
export function profileBackupCard() {
  if (!profileBackupSupported()) return null;
  const flow = profileBackup.flow;
  if (flow) return flowCard(flow);
  return h(
    "section",
    { class: "card pad", "data-profile-backup": "idle", "aria-labelledby": "pb-title" },
    h("div", { class: "row wrap" }, h("h2", { class: "h2 grow", id: "pb-title" }, t("pbackup.title"))),
    h("p", { class: "muted" }, t("pbackup.intro")),
    h("div", { class: "actions" }, h("button", { class: "btn", type: "button", "data-k": "pb-start", onclick: () => { beginBackup("pb-start"); focusAfterRender("pb-choose"); } }, icon("file", "s"), t("pbackup.action.start"))),
    restoreHelp(),
  );
}
