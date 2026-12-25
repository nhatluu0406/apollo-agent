// Home after setup: the goal composer first, then Needs you, Running and Recent results
// (screen contract 4.2). Rows link to the exact attempt.

import { REASONS, reasonText } from "../codes.js";
import { stopButton, stopNotice } from "../controls.js";
import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { attached, setupComplete, store } from "../state.js";
import { summaries } from "../summaries.js";
import { errorNotice, loadingView, title } from "./common.js";
import { composer } from "./composer.js";
import { stateChip } from "./runs.js";
import { homeNotice } from "./workspace.js";
import { profileById } from "../report-request.js";

function detail(run) {
  const parts = [t("run.attempt", { n: run.attempt_number })];
  if (run.pending_decision) parts.push(t("run.expires", { time: dateTime(run.pending_decision.expires_at) }));
  else parts.push(dateTime(run.settled_at ?? run.admitted_at));
  if (run.outcome_reason) {
    // An unknown code stays visible beside the neutral sentence.
    const code = REASONS.includes(run.outcome_reason) ? "" : ` ${t("error.code", { code: run.outcome_reason })}`;
    parts.push(reasonText(run.outcome_reason) + code);
  }
  return parts.join(" · ");
}

const STEP_STATES = ["pending", "running", "succeeded", "failed", "skipped", "cancelled"];

/**
 * Which agent works on a reviewed report, from the summary's durable step record (api-cli "Run
 * progress"). A settled run shows it only when it did not succeed, to say where it stopped.
 */
function progressLine(run, live) {
  const p = run.progress;
  if (!p || typeof p.profile_id !== "string") return null;
  if (!live && run.state === "succeeded") return null;
  const role = t(p.step === "review" ? "report.step.review" : "report.step.write");
  const agent = profileById(p.profile_id)?.profile.display_name ?? p.profile_id;
  const state = t(STEP_STATES.includes(p.state) ? `report.step.${p.state}` : "report.step.unknown");
  const parts = [];
  if (p.step === "review" && live) parts.push(t("home.progress.drafted"));
  parts.push(t("home.progress", { role, agent, state }));
  return h("span", { class: "xs faint", "data-progress": p.step, "data-progress-state": p.state }, parts.join(" · "));
}

/** `stops` rows offer Stop beside the link to the attempt. */
function row(run, stops) {
  return h(
    "li",
    { class: stops ? "stoppable" : false },
    h(
      "a",
      { class: "li run-row", href: `#/chat/${run.run_id}`, "data-k": `run-${run.run_id}`, "data-run": run.run_id },
      h("span", { class: "stack grow" }, h("span", { class: "t ell" }, run.goal ?? t("run.goal_hidden")), progressLine(run, stops), h("span", { class: "xs faint" }, detail(run))),
      stateChip(run),
      icon("chev-r", "xs"),
    ),
    stops ? stopButton(run, { key: `stop-${run.run_id}`, done: `run-${run.run_id}`, small: true }) : null,
    stops ? stopNotice(run) : null,
  );
}

function section(query, key, empty) {
  const slot = summaries[query];
  const items = slot?.page?.items;
  const count = items?.length ? `${items.length}${slot.page.next_cursor ? "+" : ""}` : null;
  let body;
  if (items?.length) body = h("ul", { class: "clean list card" }, items.map((run) => row(run, query === "running")));
  else if (items) body = h("p", { class: "faint small", "data-empty": query }, t(empty));
  else if (slot?.error) body = errorNotice(slot.error, { k: `summaries-error-${query}` });
  else body = h("p", { class: "faint small", "data-pending": query }, t(attached() ? "loading.generic" : "home.unavailable"));
  return h(
    "section",
    { "aria-labelledby": `home-${query}`, "data-section": query },
    h("h2", { class: "h2", id: `home-${query}` }, t(key), count ? h("span", { class: "tag ml-8" }, count) : null),
    h("div", { class: "mt-8" }, body),
  );
}

/** Waiting attempts that lost a grant: a route to Stop in Chat, never a decision to answer. */
function heldSection() {
  if (!store.held.length) return null;
  return h(
    "section",
    { "aria-labelledby": "home-held", "data-section": "held" },
    h("h2", { class: "h2", id: "home-held" }, t("home.held"), h("span", { class: "tag ml-8" }, String(store.held.length))),
    h("p", { class: "hint" }, t("home.held.body")),
    h(
      "ul",
      { class: "clean list card mt-8" },
      store.held.map((run) =>
        h(
          "li",
          {},
          h(
            "a",
            { class: "li run-row", href: `#/chat/${run.run_id}`, "data-k": `held-${run.run_id}`, "data-run": run.run_id },
            h(
              "span",
              { class: "stack grow" },
              h("span", { class: "t ell" }, t("run.goal_hidden")),
              h("span", { class: "xs faint" }, `${t("run.attempt", { n: run.attempt_number })} · ${dateTime(run.admitted_at)}`),
            ),
            icon("lock", "s"),
            icon("chev-r", "xs"),
          ),
        ),
      ),
    ),
  );
}

/**
 * One line under the title: how many attempts wait for the owner and how many run. Shown once both
 * reads have answered, so it never states a count it has not read.
 */
function summaryLine() {
  const needs = summaries.inbox?.page?.items;
  const running = summaries.running?.page?.items;
  if (!needs || !running) return null;
  // A page cut at its limit is not the whole count, as in the section and sidebar badges.
  const count = (slot) => `${slot.page.items.length}${slot.page.next_cursor ? "+" : ""}`;
  return h("p", { class: "sub", "data-home-summary": "" }, t("home.summary", { needs: count(summaries.inbox), running: count(summaries.running) }));
}

export function homeView(actions) {
  if (store.projects === null) return loadingView(t("loading.generic"));
  return h(
    "div",
    // `empty` while no note is readable yet: the composer then asks for the first grant.
    { class: "page narrow", "data-state": setupComplete() ? "ready" : "empty" },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t("home.title")), summaryLine())),
    store.loadError
      ? errorNotice(store.loadError, { k: "load-error", actions: [h("button", { class: "btn sm", type: "button", "data-k": "load-retry", onclick: actions.reload }, t("action.retry"))] })
      : null,
    homeNotice(),
    composer(),
    h(
      "div",
      { class: "mt-24" },
      section("inbox", "home.needs_you", "home.needs_you.empty"),
      heldSection(),
      section("running", "home.running", "home.running.empty"),
      section("recent", "home.recent", "home.recent.empty"),
    ),
  );
}

/** `#/chat`: the composer alone, for the next goal. */
export function newGoalView() {
  if (store.projects === null) return loadingView(t("loading.generic"));
  return h(
    "div",
    { class: "page narrow", "data-state": setupComplete() ? "ready" : "empty" },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t("chat.new")))),
    composer(),
  );
}
