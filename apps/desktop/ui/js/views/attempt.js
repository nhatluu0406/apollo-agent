// `#/chat/:runId`: one attempt in one reading column: goal, the decision when one is needed, the
// outcome or current step, then details (screen contract 4.3).

import { checkText, eventText, reasonText } from "../codes.js";
import { forgetContent, refreshContent, useContent } from "../content.js";
import { retrySection, stopButton, stopNotice } from "../controls.js";
import { decisionCard, decisionNotice } from "../decision.js";
import { announce, h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { renderMarkdown } from "../markdown.js";
import { focusAfterRender } from "../render.js";
import { refreshRun, terminal, useRun } from "../run.js";
import { attached } from "../state.js";
import { submitUi } from "../submit.js";
import { disclosure, errorNotice, loadingView, notFoundView, title } from "./common.js";
import { contentBody, reportScope } from "./report.js";
import { stateChip } from "./runs.js";

/** The run whose answer was given here, until focus has moved to its outcome. */
let answered = null;
let announced = null;

/** Verified only for a succeeded attempt with a report and no failed check. */
export function verified(run) {
  return run.state === "succeeded" && Boolean(run.report) && run.checks.length > 0 && run.checks.every((check) => check.status === "passed");
}

/** The durable events of an attempt as a timed list. */
export function eventLog(run, events) {
  const lines = [{ seq: 0, at: run.admitted_at, text: t("event.admitted") }];
  for (const event of [...events].sort((a, b) => a.seq - b.seq)) {
    if (event.type !== "admitted") lines.push({ seq: event.seq, at: event.occurred_at, text: eventText(event) });
  }
  if (run.settled_at && !events.some((event) => event.type === "settled")) {
    lines.push({ seq: null, at: run.settled_at, text: t("event.settled") });
  }
  return h(
    "ol",
    { class: "clean steps-log" },
    lines.map((line) => h("li", { "data-seq": line.seq ?? false }, h("span", { class: "grow" }, line.text), h("span", { class: "xs faint" }, dateTime(line.at)))),
  );
}

function progress(run, events) {
  return h(
    "section",
    { class: "card pad runner-card", "aria-labelledby": "attempt-state", "data-section": "progress" },
    h("div", { class: "row wrap" }, h("h2", { class: "h2", id: "attempt-state", tabindex: "-1", "data-k": "attempt-state" }, t("attempt.progress")), stateChip(run, { focus: true }), h("span", { class: "grow" }), stopButton(run)),
    eventLog(run, events),
  );
}

function outcome(run) {
  const good = verified(run);
  const passed = run.checks.filter((check) => check.status === "passed").length;
  const headline = good ? t("outcome.verified", { passed, total: run.checks.length }) : t(`run.${run.state}`);
  return h(
    "section",
    { class: "card pad runner-card", "aria-labelledby": "outcome-title", "data-section": "outcome", "data-verified": String(good) },
    h("h2", { class: "h2", id: "outcome-title", tabindex: "-1", "data-k": "outcome-title" }, headline),
    run.outcome_reason
      ? h("p", { "data-reason": run.outcome_reason }, reasonText(run.outcome_reason), " ", h("span", { class: "xs faint mono" }, t("error.code", { code: run.outcome_reason })))
      : null,
    // A verified headline already counts them. The codes are in Details.
    !good && run.checks.length ? checkSummary(run, passed) : null,
    h(
      "div",
      { class: "actions" },
      good ? h("a", { class: "btn primary", href: `#/runs/${run.run_id}/report/${run.report.ref_id}`, "data-k": "open-report" }, icon("file", "s"), t("details.open_report")) : null,
      h("a", { class: "btn", href: `#/runs/${run.run_id}`, "data-k": "open-details" }, t(run.evidence?.length ? "outcome.evidence_details" : "outcome.details")),
    ),
  );
}

function checkSummary(run, passed) {
  const failed = run.checks.filter((check) => check.status !== "passed");
  return h(
    "div",
    { "data-check-summary": `${passed}/${run.checks.length}` },
    h("p", {}, t("outcome.checks_passed", { passed, total: run.checks.length })),
    failed.length ? h("ul", { class: "clean checks" }, failed.map((check) => h("li", {}, icon("x", "s"), h("span", { class: "grow" }, checkText(check.code))))) : null,
  );
}

/** The longest part of the report that Chat shows: about its first screen. */
const PREVIEW_LINES = 40;
const PREVIEW_CHARS = 4000;

/** The start of `text`, cut at a line end where there is one. */
export function previewOf(text) {
  let end = 0;
  for (let line = 0; line < PREVIEW_LINES && end < text.length; line += 1) {
    const newline = text.indexOf("\n", end);
    end = newline < 0 ? text.length : newline + 1;
  }
  if (end > PREVIEW_CHARS) {
    const newline = text.lastIndexOf("\n", PREVIEW_CHARS - 1);
    end = newline > 0 ? newline + 1 : PREVIEW_CHARS;
    // Half of a surrogate pair is not a character.
    if (/[\uD800-\uDBFF]/.test(text[end - 1])) end -= 1;
  }
  return { text: text.slice(0, end), truncated: end < text.length };
}

/**
 * The first part of the exact report. The bytes are those of the report route, read and checked
 * again for this view. While authority is withheld nothing of them is shown, and `content.js`
 * drops what was read before and any read still in flight.
 */
function preview(run, hidden) {
  if (!terminal(run) || !run.report) {
    forgetContent();
    return null;
  }
  const shown = useContent(run.run_id, "report", run.report, hidden);
  if (hidden) return null;
  let truncated = false;
  const body = contentBody(shown, () => {
    const part = previewOf(shown.text);
    truncated = part.truncated;
    const scope = { ...reportScope(run, run.report), headingShift: 2 };
    return h("div", { class: "md", "data-preview-body": "" }, renderMarkdown(part.text, scope));
  });
  return h(
    "section",
    { class: "card pad", "aria-labelledby": "preview-title", "data-section": "preview", "data-preview-state": shown.state },
    h("h2", { class: "h2", id: "preview-title" }, t("preview.title")),
    body,
    truncated ? h("p", { class: "hint", "data-preview-truncated": "" }, t("preview.truncated")) : null,
  );
}

/** The checks with their codes and results. */
export function checkList(run) {
  return h(
    "ul",
    { class: "clean checks", "aria-label": t("outcome.checks") },
    run.checks.map((check) =>
      h(
        "li",
        { "data-check": check.code, "data-check-status": check.status },
        icon(check.status === "passed" ? "check" : "x", "s"),
        h("span", { class: "stack grow" }, h("span", {}, checkText(check.code)), h("span", { class: "xs faint mono" }, check.code)),
        h("span", { class: "tag" }, check.status === "passed" ? t("check.passed") : check.status === "failed" ? t("check.failed") : check.status),
      ),
    ),
  );
}

function details(run) {
  return disclosure(
    `attempt:${run.run_id}`,
    "attempt-details",
    t("attempt.details"),
    h(
      "dl",
      { class: "kv mt-12" },
      h("dt", {}, t("attempt.admitted")),
      h("dd", {}, dateTime(run.admitted_at)),
      run.submitted_source_ids
        ? [h("dt", {}, t("composer.notes")), h("dd", {}, h("ol", { class: "clean" }, run.submitted_source_ids.map((id) => h("li", { "data-attempt-source": id }, t("welcome.id", { id })))))]
        : null,
      h("dt", {}, t("attempt.run_id")),
      h("dd", { class: "mono", "data-run-id": "" }, run.run_id),
      h("dt", {}, t("attempt.task_id")),
      h("dd", { class: "mono", "data-task-id": "" }, run.task_id),
      run.pending_decision ? [h("dt", {}, t("decision.id")), h("dd", { class: "mono" }, run.pending_decision.decision_id)] : null,
      verified(run)
        ? [h("dt", {}, t("outcome.report")), h("dd", { class: "mono", "data-report-ref": run.report.ref_id, "data-report-sha256": run.report.sha256 }, run.report.sha256.slice(0, 12))]
        : null,
    ),
    run.checks.length ? checkList(run) : null,
  );
}

function refresh(busy) {
  const read = () => {
    refreshRun(true);
    refreshContent();
  };
  return h("button", { class: "btn sm", type: "button", "data-k": "attempt-refresh", disabled: busy || !attached(), onclick: read }, icon("refresh", "xs"), t("attempt.refresh"));
}

/** What a lost or returning runner means for what is on screen. */
function connection(run, events, recovering) {
  if (!attached()) {
    return h("div", { class: "notice off", "data-connection": "disconnected" }, icon("off", "s"), h("div", { class: "grow" }, h("span", {}, t(terminal(run) ? "attempt.stale.finished" : "attempt.stale.unfinished"))));
  }
  if (!recovering) return null;
  const last = [...events].sort((a, b) => a.seq - b.seq).at(-1);
  return h(
    "p",
    { class: "status-line", "data-connection": "recovering" },
    h("span", { class: "spin", "aria-hidden": "true" }),
    last ? t("attempt.catching_up.step", { step: eventText(last) }) : t("attempt.catching_up"),
  );
}

function follow(run) {
  const stamp = `${run.run_id}:${run.state}`;
  if (announced && announced.startsWith(`${run.run_id}:`) && announced !== stamp) announce(t(`run.${run.state}`));
  announced = stamp;
  if (answered === run.run_id && terminal(run)) {
    answered = null;
    // Only while the owner still waits where the answer left them.
    const at = document.activeElement?.dataset?.k;
    if ([undefined, "attempt-state", "decision-answer", "decision-deny"].includes(at)) focusAfterRender("outcome-title");
  }
}

/** Which attempt of the task this is, and when it ran. */
function attemptMeta(run) {
  return h(
    "p",
    { class: "sub row wrap", "data-attempt-meta": "" },
    h("span", {}, t("run.attempt", { n: run.attempt_number })),
    run.parent_run_id ? h("a", { href: `#/chat/${run.parent_run_id}`, "data-k": "attempt-parent" }, t("details.parent")) : null,
    h("span", {}, `${t("attempt.admitted")} ${dateTime(run.admitted_at)}`),
    run.settled_at ? h("span", {}, `${t("details.settled")} ${dateTime(run.settled_at)}`) : null,
  );
}

export function attemptView(_actions, route) {
  const runId = route.parts[1];
  const { run, error, busy, events, latest, recovering } = useRun(runId);
  if (!run && error) {
    // The attempt is refused or unreadable: nothing read under it stays.
    forgetContent();
    if (error.code === "not_found" || error.code === "invalid_request") return notFoundView();
    return h("div", { class: "page narrow", "data-state": "error" }, title(t("attempt.title")), errorNotice(error, { k: "attempt-error", actions: [refresh(busy)] }));
  }
  if (!run) return loadingView(t("attempt.title"));
  follow(run);
  const revoked = run.goal === undefined || run.goal === null;
  return h(
    "div",
    { class: "page narrow", "data-state": "ready", "data-attempt": run.run_id },
    h(
      "div",
      { class: "page-head" },
      h("div", { class: "grow" }, h("div", { class: "goal-head" }, title(revoked ? t("run.goal_hidden") : run.goal, "page-title", { "data-goal": "" })), attemptMeta(run)),
      refresh(busy),
    ),
    submitUi.replayed === run.run_id ? h("div", { class: "notice info", "data-replayed": "" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("attempt.replayed")))) : null,
    error ? errorNotice(error, { k: "attempt-error" }) : null,
    revoked ? h("div", { class: "notice off", "data-denied": "" }, icon("lock", "s"), h("div", { class: "grow" }, h("span", {}, t("error.grant_revoked")))) : null,
    h(
      "div",
      { class: "stack-cards" },
      connection(run, events, recovering),
      decisionNotice(run),
      run.pending_decision
        ? decisionCard(run, {
            onResolved: () => {
              answered = run.run_id;
              focusAfterRender("attempt-state");
            },
          })
        : null,
      stopNotice(run),
      terminal(run) ? outcome(run) : null,
      preview(run, revoked),
      retrySection(run, latest),
      progress(run, events),
      details(run),
    ),
    h(
      "div",
      { class: "actions mt-16" },
      h("a", { class: "btn", href: "#/home", "data-k": "attempt-home" }, icon("back", "s"), t("notfound.home")),
      h("a", { class: "btn", href: "#/chat", "data-k": "attempt-new" }, icon("plus", "s"), t("chat.new")),
    ),
  );
}
