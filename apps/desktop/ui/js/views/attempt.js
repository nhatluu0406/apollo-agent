// `#/chat/:runId`: the accepted attempt, read by its exact run ID. Progress events, decisions and
// outcomes belong to the full Chat view; this one shows the recorded state on entry and on Refresh.

import { bridge, BridgeError } from "../bridge.js";
import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { rerender } from "../render.js";
import { attached, store } from "../state.js";
import { submitUi } from "../submit.js";
import { errorNotice, loadingView, notFoundView, title } from "./common.js";
import { stateChip } from "./runs.js";

const EMPTY = { key: null, runId: null, run: null, error: null, busy: false };
/** The one attempt on screen. */
let shown = { ...EMPTY };

async function read(target) {
  target.busy = true;
  rerender();
  try {
    target.run = (await bridge.runSummaryGet(target.runId)).data;
    target.error = null;
  } catch (error) {
    target.error = error instanceof BridgeError ? error : new BridgeError(null);
  }
  target.busy = false;
  if (shown === target) rerender();
}

/** Read again the next time the attempt route renders. */
export function forgetAttempt() {
  shown = { ...EMPTY };
}

export function attemptView(_actions, route) {
  const runId = route.parts[1];
  const same = shown.runId === runId;
  // A new runner generation reads again. A lost runner keeps what was last seen.
  const key = attached() ? `${runId}:${store.attach.g}` : same ? shown.key : null;
  if (!same || shown.key !== key) {
    const target = { ...EMPTY, key, runId, run: same ? shown.run : null };
    shown = target;
    if (attached()) queueMicrotask(() => read(target));
  }
  const { run, error, busy } = shown;
  if (!run && error) {
    if (error.code === "not_found" || error.code === "invalid_request") return notFoundView();
    return h("div", { class: "page narrow", "data-state": "error" }, title(t("attempt.title")), errorNotice(error, { k: "attempt-error", actions: [refresh(busy)] }));
  }
  if (!run) return loadingView(t("attempt.title"));
  return h(
    "div",
    { class: "page narrow", "data-state": "ready", "data-attempt": run.run_id },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t("attempt.title")), h("p", { class: "sub quote wrap-any", "data-goal": "" }, run.goal ?? t("run.goal_hidden")))),
    submitUi.replayed === run.run_id ? h("div", { class: "notice info", "data-replayed": "" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("attempt.replayed")))) : null,
    error ? errorNotice(error, { k: "attempt-error" }) : null,
    h(
      "div",
      { class: "card pad mt-12 runner-card" },
      h("div", { class: "row wrap" }, stateChip(run), h("span", { class: "small muted" }, t("run.attempt", { n: run.attempt_number })), h("span", { class: "grow" }), refresh(busy)),
      h(
        "dl",
        { class: "kv" },
        h("dt", {}, t("attempt.admitted")),
        h("dd", {}, dateTime(run.admitted_at)),
        run.submitted_source_ids
          ? [h("dt", {}, t("composer.notes")), h("dd", {}, h("ol", { class: "clean" }, run.submitted_source_ids.map((id) => h("li", { "data-attempt-source": id }, t("welcome.id", { id })))))]
          : null,
        run.outcome_reason ? [h("dt", {}, t("attempt.reason")), h("dd", { class: "mono" }, run.outcome_reason)] : null,
        h("dt", {}, t("attempt.run_id")),
        h("dd", { class: "mono", "data-run-id": "" }, run.run_id),
        h("dt", {}, t("attempt.task_id")),
        h("dd", { class: "mono", "data-task-id": "" }, run.task_id),
      ),
    ),
    h("div", { class: "actions mt-16" }, h("a", { class: "btn", href: "#/home", "data-k": "attempt-home" }, icon("back", "s"), t("notfound.home"))),
  );
}

function refresh(busy) {
  return h("button", { class: "btn sm", type: "button", "data-k": "attempt-refresh", disabled: busy || !attached(), onclick: () => read(shown) }, icon("refresh", "xs"), t("attempt.refresh"));
}
