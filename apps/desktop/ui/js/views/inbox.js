// `#/inbox` and `#/inbox/:runId/:decisionId`: the attempts that wait for the owner, and the same
// decision card that Chat shows (screen contract 4.4).

import { stopButton, stopNotice } from "../controls.js";
import { decisionCard, decisionNotice } from "../decision.js";
import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { rerender } from "../render.js";
import { useRun } from "../run.js";
import { attached, store } from "../state.js";
import { pendingDecisions, settledDecision, summaries } from "../summaries.js";
import { errorNotice, loadingView, notFoundView } from "./common.js";
import { lastPart } from "./composer.js";
import { stateChip } from "./runs.js";

/** Whether the history entry below the open decision is the Inbox list. */
let fromList = false;

export function noteNavigation(previous, current) {
  if (!current.startsWith("#/inbox/")) fromList = false;
  else if (previous === "#/inbox") fromList = true;
  else if (!previous?.startsWith("#/inbox/")) fromList = false;
}

const link = (run) => `#/inbox/${run.run_id}/${run.pending_decision.decision_id}`;

function projectName(projectId) {
  const project = (store.projects ?? []).find((item) => item.project_id === projectId);
  return project ? lastPart(project.scope_root) : (projectId ?? "");
}

/**
 * Move on from an answered decision: to the next one, else back to the list. The answered entry is
 * replaced or left behind, so Back does not return to it.
 */
function leave(decision) {
  settledDecision(decision.decision_id);
  // An owner who has left this decision while the answer was in flight stays where they are.
  if (!location.hash.endsWith(`/${decision.decision_id}`)) return rerender();
  const next = pendingDecisions()[0];
  if (next) location.replace(link(next));
  else if (fromList) history.back();
  else location.replace("#/inbox");
}

function row(run, current) {
  const id = run.pending_decision.decision_id;
  return h(
    "li",
    {},
    h(
      "a",
      {
        class: "li run-row",
        href: link(run),
        "data-k": `inbox-${id}`,
        "data-decision-row": id,
        "data-run": run.run_id,
        "aria-current": id === current ? "page" : false,
        // Picking another decision beside an open one changes the panel, not the history.
        onclick: (event) => {
          if (!current) return;
          event.preventDefault();
          location.replace(link(run));
        },
      },
      h(
        "span",
        { class: "stack grow" },
        h("span", { class: "t ell" }, run.goal ?? t("run.goal_hidden")),
        h("span", { class: "xs faint" }, `${t("run.attempt", { n: run.attempt_number })} · ${projectName(run.project_id)}`),
        h("span", { class: "xs faint" }, t("run.expires", { time: dateTime(run.pending_decision.expires_at) })),
      ),
      icon("chev-r", "xs"),
    ),
  );
}

function list(current) {
  const slot = summaries.inbox;
  const items = pendingDecisions();
  let body;
  if (items.length) body = h("ul", { class: "clean list" }, items.map((run) => row(run, current)));
  else if (slot?.page) {
    body = h("div", { class: "empty", "data-empty": "decisions" }, icon("check"), h("p", {}, t("home.needs_you.empty")), h("a", { class: "btn", href: "#/home", "data-k": "inbox-home" }, t("notfound.home")));
  } else if (slot?.error) body = errorNotice(slot.error, { k: "inbox-error" });
  else body = h("p", { class: "faint small pad-x", "data-pending": "inbox" }, t(attached() ? "loading.generic" : "home.unavailable"));
  const partial = slot?.page?.next_cursor ? "+" : "";
  return h(
    "div",
    { class: "listpane" },
    h(
      "div",
      { class: "lp-h" },
      h("h1", { tabindex: "-1", "data-title": !current, "data-k": current ? "inbox-title" : "page-title" }, t("nav.inbox")),
      items.length ? h("span", { class: "tag" }, `${items.length}${partial}`) : null,
    ),
    h("div", { class: "lp-b" }, body),
  );
}

function detail(runId, decisionId) {
  const { run, error } = useRun(runId);
  if (!run && error) {
    if (error.code === "not_found" || error.code === "invalid_request") return notFoundView();
    return h("div", { class: "page narrow" }, errorNotice(error, { k: "inbox-detail-error" }));
  }
  if (!run) return loadingView(t("nav.inbox"));
  const open = run.pending_decision?.decision_id === decisionId;
  const chat = h("a", { class: "btn sm", href: `#/chat/${run.run_id}`, "data-k": "inbox-run" }, t("decision.open_run"));
  return h(
    "div",
    { class: "page narrow" },
    h("a", { class: "btn sm ghost backlink", href: "#/inbox", "data-k": "inbox-back" }, icon("back", "xs"), t("nav.inbox")),
    h("p", { class: "sub quote wrap-any", "data-goal": "" }, run.goal ?? t("run.goal_hidden")),
    h("div", { class: "row wrap mt-8" }, stateChip(run, { focus: true }), h("span", { class: "small muted" }, `${t("run.attempt", { n: run.attempt_number })} · ${projectName(run.project_id)}`), chat, stopButton(run, { small: true })),
    h(
      "div",
      { class: "stack-cards mt-12" },
      decisionNotice(run),
      stopNotice(run),
      open
        ? decisionCard(run, { heading: "h2", isTitle: true, onResolved: leave })
        : h(
            "div",
            { class: "card pad", "data-closed": decisionId },
            h("h2", { class: "h2", tabindex: "-1", "data-title": "", "data-k": "page-title" }, t("decision.closed.title")),
            h("p", {}, run.goal === undefined || run.goal === null ? t("error.grant_revoked") : t("decision.closed.body")),
          ),
    ),
  );
}

export function inboxView(_actions, route) {
  const [, runId, decisionId] = route.parts;
  const open = Boolean(runId && decisionId);
  return h(
    "div",
    { class: "split", "data-state": "ready", "data-detail": String(open) },
    list(open ? decisionId : null),
    h("div", { class: "detail" }, open ? detail(runId, decisionId) : h("div", { class: "empty" }, icon("info"), h("p", {}, t("decision.pick")))),
  );
}
