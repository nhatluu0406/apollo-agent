// `#/runs/:runId`, `.../report/:refId` and `.../evidence/:refId?line=N` (screen contract 4.6): the
// exact record of one attempt and its immutable bytes. The attempt summary names the refs and their
// digests; the bytes are shown only after they match it (content.js).

import { reasonText } from "../codes.js";
import { forgetContent, refreshContent, useContent } from "../content.js";
import { announce, h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { renderMarkdown } from "../markdown.js";
import { focusAfterRender } from "../render.js";
import { refreshRun, useRun } from "../run.js";
import { attached } from "../state.js";
import { checkList, eventLog } from "./attempt.js";
import { disclosure, errorNotice, loadingView, notFoundView, title } from "./common.js";
import { stateChip } from "./runs.js";

const short = (sha) => sha.slice(0, 12);
const runHref = (runId) => `#/runs/${runId}`;

async function copy(text, button) {
  try {
    await navigator.clipboard.writeText(text);
    button.dataset.copied = "ok";
    announce(t("copy.done"));
  } catch {
    button.dataset.copied = "failed";
    announce(t("copy.failed"));
  }
}

/** A button that copies `text`. Links and digests are copied, never content. */
export function copyButton(text, k, label = t("copy.action")) {
  return h("button", { class: "btn sm ghost", type: "button", "data-k": k, "data-copy": text, onclick: (event) => copy(text, event.currentTarget) }, label);
}

function digest(sha, k) {
  return h("span", { class: "row wrap" }, h("span", { class: "mono", "data-digest": sha, title: sha }, short(sha)), copyButton(sha, k, t("copy.digest")));
}

function refresh(k) {
  return h(
    "button",
    {
      class: "btn sm",
      type: "button",
      "data-k": k,
      disabled: !attached(),
      onclick: () => {
        refreshRun(true);
        refreshContent();
      },
    },
    icon("refresh", "xs"),
    t("attempt.refresh"),
  );
}

/** What the runner said about a lost connection, next to what was last seen. */
function lastSeen(shown) {
  if (attached() || !shown) return null;
  return h("div", { class: "notice off", "data-connection": "disconnected" }, icon("off", "s"), h("div", { class: "grow" }, h("span", {}, t("content.last_seen"))));
}

/** The summary of the route's attempt, or the view to show instead. */
function attempt(runId, heading) {
  const state = useRun(runId);
  if (state.run) return { state };
  const { error, busy } = state;
  if (!error) return { view: loadingView(heading) };
  if (error.code === "not_found" || error.code === "invalid_request") return { view: notFoundView() };
  if (error.code === "grant_revoked") {
    // The runner refuses the attempt itself: nothing read under it stays.
    forgetContent();
    return { view: deniedView(heading, runId, null, null) };
  }
  return { view: h("div", { class: "page narrow", "data-state": "error" }, title(heading), errorNotice(error, { k: "content-error", actions: [busy ? null : refresh("content-refresh")].filter(Boolean) })) };
}

/** `denied`: the metadata that is still authorized, and nothing of the content. */
function deniedView(heading, runId, run, ref) {
  return h(
    "div",
    { class: "page narrow", "data-state": "denied", "data-content-state": "denied" },
    h("div", { class: "page-head" }, title(heading)),
    h(
      "div",
      { class: "card pad stack-cards" },
      h("div", { class: "notice off" }, icon("lock", "s"), h("div", { class: "grow" }, h("span", {}, t("error.grant_revoked")), h("span", { class: "xs faint" }, t("error.code", { code: "grant_revoked" })))),
      h(
        "dl",
        { class: "kv" },
        h("dt", {}, t("attempt.run_id")),
        h("dd", { class: "mono", "data-run-id": "" }, runId),
        run ? [h("dt", {}, t("content.state")), h("dd", {}, stateChip(run))] : null,
        ref ? [h("dt", {}, t("content.digest")), h("dd", {}, digest(ref.sha256, "copy-digest"))] : null,
      ),
    ),
    h("div", { class: "actions mt-16" }, h("a", { class: "btn", href: runHref(runId), "data-k": "content-run" }, icon("back", "s"), t("content.attempt_link"))),
  );
}

function refNotFound(heading, runId) {
  return h(
    "div",
    { class: "page narrow", "data-state": "not_found", "data-content-state": "not_found" },
    h("div", { class: "empty" }, icon("info"), title(heading), h("p", {}, t("content.not_found")), h("a", { class: "btn", href: runHref(runId), "data-k": "content-run" }, t("content.attempt_link"))),
  );
}

/** `#/runs/:runId`: IDs, the attempt chain, checks and the refs with their digests. */
export function runDetailsView(_actions, route) {
  const runId = route.parts[1];
  const heading = t("details.title");
  const { state, view } = attempt(runId, heading);
  if (view) return view;
  const { run, error, busy, events } = state;
  const hidden = run.goal === undefined || run.goal === null;
  return h(
    "div",
    { class: "page narrow", "data-state": "ready", "data-run-details": run.run_id },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(heading), h("p", { class: "sub quote wrap-any", "data-goal": "" }, hidden ? t("run.goal_hidden") : run.goal)), refresh("content-refresh")),
    lastSeen(run),
    error ? errorNotice(error, { k: "content-error" }) : null,
    h(
      "div",
      { class: "stack-cards" },
      h(
        "section",
        { class: "card pad", "aria-labelledby": "details-ids" },
        h("div", { class: "row wrap" }, h("h2", { class: "h2", id: "details-ids" }, t("run.attempt", { n: run.attempt_number })), stateChip(run)),
        h(
          "dl",
          { class: "kv mt-12" },
          h("dt", {}, t("attempt.run_id")),
          h("dd", { class: "mono", "data-run-id": "" }, run.run_id),
          h("dt", {}, t("attempt.task_id")),
          h("dd", { class: "mono", "data-task-id": "" }, run.task_id),
          run.parent_run_id
            ? [h("dt", {}, t("details.parent")), h("dd", {}, h("a", { class: "mono", href: runHref(run.parent_run_id), "data-k": "details-parent", "data-parent-run": run.parent_run_id }, run.parent_run_id))]
            : null,
          h("dt", {}, t("attempt.admitted")),
          h("dd", {}, dateTime(run.admitted_at)),
          run.settled_at ? [h("dt", {}, t("details.settled")), h("dd", {}, dateTime(run.settled_at))] : null,
          run.outcome_reason ? [h("dt", {}, t("details.reason")), h("dd", { "data-reason": run.outcome_reason }, reasonText(run.outcome_reason), " ", h("span", { class: "xs faint mono" }, run.outcome_reason))] : null,
        ),
      ),
      run.checks.length ? h("section", { class: "card pad", "aria-labelledby": "details-checks" }, h("h2", { class: "h2", id: "details-checks" }, t("outcome.checks")), checkList(run)) : null,
      refsSection(run),
      h("section", { class: "card pad", "aria-labelledby": "details-events", "data-section": "events" }, h("h2", { class: "h2", id: "details-events" }, t("details.events")), eventLog(run, events)),
    ),
    h(
      "div",
      { class: "actions mt-16" },
      h("a", { class: "btn", href: `#/chat/${run.run_id}`, "data-k": "details-chat" }, icon("chat", "s"), t("details.open_chat")),
      h("a", { class: "btn", href: "#/home", "data-k": "details-home" }, icon("back", "s"), t("notfound.home")),
      busy ? h("span", { class: "spin", "aria-hidden": "true" }) : null,
    ),
  );
}

function refsSection(run) {
  const rows = [];
  if (run.report) {
    rows.push(
      h(
        "li",
        { class: "row wrap", "data-ref": run.report.ref_id, "data-ref-kind": "report" },
        h("a", { href: `#/runs/${run.run_id}/report/${run.report.ref_id}`, "data-k": "open-report" }, t("details.open_report")),
        h("span", { class: "grow" }),
        digest(run.report.sha256, "copy-report-digest"),
      ),
    );
  }
  run.evidence.forEach((ref, index) => {
    rows.push(
      h(
        "li",
        { class: "row wrap", "data-ref": ref.ref_id, "data-ref-kind": ref.kind },
        h("a", { href: `#/runs/${run.run_id}/evidence/${ref.ref_id}`, "data-k": `open-evidence-${index + 1}` }, kindText(ref.kind)),
        h("span", { class: "xs faint mono" }, ref.ref_id),
        h("span", { class: "grow" }),
        digest(ref.sha256, `copy-evidence-digest-${index + 1}`),
      ),
    );
  });
  return h(
    "section",
    { class: "card pad", "aria-labelledby": "details-refs", "data-section": "refs" },
    h("h2", { class: "h2", id: "details-refs" }, t("details.refs")),
    rows.length ? h("ul", { class: "clean refs mt-12" }, rows) : h("p", { class: "muted", "data-empty": "refs" }, t("details.no_refs")),
  );
}

export function kindText(kind) {
  return ["source_snapshot", "check_input"].includes(kind) ? t(`evidence.kind.${kind}`) : kind;
}

/** The state of the bytes, when they cannot be shown. */
function contentState(shown, run, heading, routeRunId) {
  switch (shown.state) {
    case "denied":
      return deniedView(heading, routeRunId, run, shown.ref);
    case "not_found":
      return refNotFound(heading, routeRunId);
    default:
      return null;
  }
}

export function contentBody(shown, ready) {
  if (shown.state === "loading" && shown.text === null) return h("div", { class: "skel mt-16", "aria-busy": "true" }, h("i"), h("i"), h("i"));
  if (shown.state === "unavailable") {
    return h("div", { class: "notice off", "data-unavailable": "" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("content.unavailable")), h("span", { class: "xs faint" }, t("error.code", { code: "evidence_unavailable" }))));
  }
  if (shown.state === "integrity") {
    return h(
      "div",
      { class: "notice err", "data-integrity": "" },
      icon("alert", "s"),
      h(
        "div",
        { class: "grow" },
        h("span", {}, t("content.integrity")),
        h("span", { class: "xs faint mono" }, t("content.expected", { sha: shown.ref.sha256 })),
        shown.actual ? h("span", { class: "xs faint mono" }, t("content.received", { sha: shown.actual })) : null,
      ),
    );
  }
  if (shown.text === null) return shown.error ? errorNotice(shown.error, { k: "content-error" }) : null;
  return ready();
}

/** What a report's Markdown may link to: this attempt's own report and evidence. */
export function reportScope(run, ref) {
  return { runId: run.run_id, reportRef: ref.ref_id, evidenceRefs: new Set(run.evidence.map((e) => e.ref_id)), copy: (url, k) => copyButton(url, k, t("copy.url")) };
}

function contentPage({ heading, kind, run, shown, link, extra, body }) {
  const hidden = run.goal === undefined || run.goal === null;
  return h(
    "div",
    { class: "page narrow", "data-state": shown.state === "ready" ? "ready" : shown.state, "data-content-state": shown.state, [`data-${kind}`]: shown.ref.ref_id },
    h(
      "div",
      { class: "page-head" },
      h(
        "div",
        { class: "grow" },
        title(heading),
        h(
          "p",
          { class: "sub row wrap" },
          h("a", { href: runHref(run.run_id), "data-k": "content-run" }, t("content.of_attempt", { n: run.attempt_number })),
          stateChip(run),
          hidden ? h("span", { class: "tag", "data-goal-hidden": "" }, icon("lock", "xs"), t("content.goal_hidden")) : null,
        ),
      ),
      refresh("content-refresh"),
    ),
    lastSeen(shown.text),
    shown.text !== null && shown.error ? errorNotice(shown.error, { k: "content-error" }) : null,
    h("div", { class: "mt-16" }, body),
    h(
      "div",
      { class: "mt-16" },
      disclosure(
        `${kind}:${shown.ref.ref_id}`,
        "content-details",
        t("attempt.details"),
        h(
          "dl",
          { class: "kv mt-12" },
          extra,
          h("dt", {}, t("content.digest")),
          h("dd", { "data-content-sha256": shown.ref.sha256 }, digest(shown.ref.sha256, "copy-digest")),
          h("dt", {}, t("content.link")),
          h("dd", { class: "row wrap" }, h("span", { class: "mono wrap-any", "data-link": link }, link), copyButton(link, "copy-link", t("copy.link"))),
        ),
      ),
    ),
  );
}

/** `#/runs/:runId/report/:refId`: the report Markdown, rendered inert. */
export function reportView(_actions, route) {
  const [, runId, , refId] = route.parts;
  const heading = t("report.title");
  const { state, view } = attempt(runId, heading);
  if (view) return view;
  const { run } = state;
  const ref = run.report && run.report.ref_id === refId ? run.report : null;
  if (!ref) return refNotFound(heading, runId);
  const shown = useContent(run.run_id, "report", ref, run.goal === undefined || run.goal === null);
  const other = contentState(shown, run, heading, runId);
  if (other) return other;
  const link = `#/runs/${run.run_id}/report/${ref.ref_id}`;
  const scope = reportScope(run, ref);
  const body = contentBody(shown, () => h("article", { class: "card pad md", "aria-labelledby": "report-body-label", "data-content-body": "" }, h("h2", { class: "sr-only", id: "report-body-label" }, t("report.body")), renderMarkdown(shown.text, scope)));
  return contentPage({ heading, kind: "report", run, shown, link, extra: null, body });
}

/** `#/runs/:runId/evidence/:refId?line=N`: raw text with line numbers and the cited line marked. */
export function evidenceView(_actions, route) {
  const [, runId, , refId] = route.parts;
  const heading = t("evidence.title");
  const { state, view } = attempt(runId, heading);
  if (view) return view;
  const { run } = state;
  const ref = run.evidence.find((e) => e.ref_id === refId) ?? null;
  if (!ref) return refNotFound(heading, runId);
  const query = new URLSearchParams(route.hash.split("?")[1] ?? "");
  const raw = query.get("line");
  const line = raw !== null && /^[1-9][0-9]{0,8}$/.test(raw) ? Number(raw) : null;
  const shown = useContent(run.run_id, "evidence", ref, run.goal === undefined || run.goal === null);
  const other = contentState(shown, run, heading, runId);
  if (other) return other;
  const link = `#/runs/${run.run_id}/evidence/${ref.ref_id}${line ? `?line=${line}` : ""}`;
  const extra = [h("dt", {}, t("evidence.kind")), h("dd", { "data-evidence-kind": ref.kind }, kindText(ref.kind))];
  const body = contentBody(shown, () => lines(shown, line, raw));
  return contentPage({ heading, kind: "evidence", run, shown, link, extra, body });
}

/** `focus` is false in the workspace panel, which keeps focus on its tab. */
export function lines(shown, line, raw, focus = true) {
  const text = shown.text.endsWith("\n") ? shown.text.slice(0, -1) : shown.text;
  const rows = text.split("\n");
  const found = line !== null && line <= rows.length;
  const key = `${shown.resource}?${line}`;
  // Once per entry, so that a later render leaves focus where the owner put it.
  if (focus && found && shown.focused !== key && !history.state?.opener) {
    const at = document.activeElement;
    if (!at || at === document.body || at.hasAttribute("data-title")) {
      shown.focused = key;
      focusAfterRender("evidence-line");
    }
  }
  return [
    raw !== null && !found ? h("div", { class: "notice warn", "data-line-missing": raw }, icon("alert", "s"), h("div", { class: "grow" }, h("span", {}, t("evidence.line_missing", { line: raw })))) : null,
    h(
      "ol",
      { class: "card lines mono", "aria-label": t("evidence.lines"), "data-content-body": "" },
      rows.map((text, index) => {
        const n = index + 1;
        const target = found && n === line;
        return h(
          "li",
          { "data-line": n, class: target ? "target" : false, "aria-current": target ? "true" : false, tabindex: target ? "-1" : false, "data-k": target ? "evidence-line" : false },
          h("span", { class: "ln", "aria-hidden": "true" }, String(n)),
          h("span", { class: "lt" }, text),
        );
      }),
    ),
  ];
}
