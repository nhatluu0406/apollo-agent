// `#/activity?state=&q=`: every attempt the runner holds, newest first, with links to the exact
// attempt and report (screen contract 4.5). Filter and search live in the URL.

import { REASONS, reasonText } from "../codes.js";
import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { GROUPS, loadMore, projectName, refreshActivity, search, useActivity } from "../past.js";
import { rerender } from "../render.js";
import { attached, store } from "../state.js";
import { errorNotice, title } from "./common.js";
import { stateChip } from "./runs.js";

// The field outlives renders, so an IME composition and the caret survive.
let field = null;
let composing = false;
let held = false;

/** Whether a render must wait, because moving the field would break a Telex or VNI composition. */
export function holdSearch() {
  held = composing && Boolean(field?.isConnected);
  return held;
}

function params() {
  const query = new URLSearchParams(location.hash.split("?")[1] ?? "");
  const group = query.get("state");
  return { group: Object.hasOwn(GROUPS, group) ? group : "all", q: query.get("q") ?? "" };
}

/** Change the filter or the search in place: Back leaves Activity, not the last keystroke. */
function update(change) {
  const next = { ...params(), ...change };
  const query = new URLSearchParams();
  if (next.group !== "all") query.set("state", next.group);
  if (next.q) query.set("q", next.q);
  const text = query.toString();
  history.replaceState(history.state, "", text ? `#/activity?${text}` : "#/activity");
  rerender();
}

function endComposition() {
  composing = false;
  if (held || field.value !== params().q) update({ q: field.value });
}

function searchField(value) {
  if (!field) {
    field = h("input", { type: "search", class: "search", id: "activity-search", "data-k": "activity-search", autocomplete: "off", spellcheck: "false" });
    field.addEventListener("input", () => {
      if (!composing) update({ q: field.value });
    });
    field.addEventListener("compositionstart", () => {
      composing = true;
    });
    field.addEventListener("compositionend", endComposition);
    field.addEventListener("blur", () => {
      if (composing) endComposition();
    });
  }
  if (!composing && field.value !== value) field.value = value;
  field.placeholder = t("activity.search");
  field.setAttribute("aria-label", t("activity.search"));
  return field;
}

function filters(group) {
  return h(
    "div",
    { class: "seg wrap", role: "group", "aria-label": t("activity.filter") },
    Object.keys(GROUPS).map((id) =>
      h("button", { type: "button", "data-k": `activity-filter-${id}`, "aria-pressed": String(id === group), onclick: () => update({ group: id }) }, t(`activity.group.${id}`)),
    ),
  );
}

function reason(run) {
  if (!run.outcome_reason) return null;
  const code = REASONS.includes(run.outcome_reason) ? "" : ` ${t("error.code", { code: run.outcome_reason })}`;
  return h("span", { class: "xs faint", "data-reason": run.outcome_reason }, reasonText(run.outcome_reason) + code);
}

function row(run) {
  const passed = run.checks.filter((check) => check.status === "passed").length;
  const meta = [
    run.project_id ? projectName(run) : null,
    t("run.attempt", { n: run.attempt_number }),
    run.parent_run_id ? t("activity.retry") : null,
    t("activity.admitted", { time: dateTime(run.admitted_at) }),
    run.settled_at ? t("activity.settled", { time: dateTime(run.settled_at) }) : null,
  ];
  return h(
    "li",
    { class: "activity-row", "data-activity-row": run.run_id },
    h(
      "a",
      { class: "li run-row", href: `#/runs/${run.run_id}`, "data-k": `activity-${run.run_id}`, "data-run": run.run_id },
      h(
        "span",
        { class: "stack grow" },
        h("span", { class: "t ell", "data-goal": "" }, run.goal ?? t("run.goal_hidden")),
        h("span", { class: "xs faint", "data-meta": "" }, meta.filter(Boolean).join(" · ")),
        reason(run),
        run.checks.length ? h("span", { class: "xs faint", "data-checks": `${passed}/${run.checks.length}` }, t("activity.checks", { passed, total: run.checks.length })) : null,
      ),
      stateChip(run),
      icon("chev-r", "xs"),
    ),
    run.report
      ? h(
          "a",
          { class: "btn sm", href: `#/runs/${run.run_id}/report/${run.report.ref_id}`, "data-k": `activity-report-${run.run_id}`, "data-report-ref": run.report.ref_id, "data-report-sha256": run.report.sha256 },
          icon("file", "xs"),
          t("activity.report"),
        )
      : null,
  );
}

function body(list, shown, q) {
  if (shown.length) return h("ul", { class: "clean list card" }, shown.map(row));
  if (!list.loaded) {
    if (list.error) return null;
    return h("p", { class: "faint small", "data-pending": "activity" }, t(attached() ? "loading.generic" : "home.unavailable"));
  }
  if (list.items.length) return h("div", { class: "empty", "data-empty": "search" }, icon("info"), h("p", {}, t("activity.no_match", { q })));
  // More pages may hold matches.
  if (list.hasMore) return null;
  if (list.group !== "all") return h("div", { class: "empty", "data-empty": "filter" }, icon("info"), h("p", {}, t("activity.empty_filter")));
  return h("div", { class: "empty", "data-empty": "activity" }, icon("info"), h("p", {}, t("activity.empty")), h("a", { class: "btn", href: "#/home", "data-k": "activity-home" }, t("notfound.home")));
}

export function activityView() {
  const { group, q } = params();
  const list = useActivity(group);
  const shown = search(list.items, q);
  const off = !attached();
  return h(
    "div",
    { class: "page narrow", "data-state": "ready", "data-activity": group },
    h(
      "div",
      { class: "page-head" },
      h("div", { class: "grow" }, title(t("nav.activity")), h("p", { class: "sub" }, t("activity.sub"))),
      h("button", { class: "btn sm", type: "button", "data-k": "activity-refresh", "aria-disabled": off || list.loading ? "true" : false, onclick: () => refreshActivity(true) }, icon("refresh", "xs"), t("attempt.refresh")),
    ),
    h("div", { class: "row wrap" }, searchField(q), filters(group)),
    list.hasMore ? h("p", { class: "hint mt-8", "data-search-scope": "loaded" }, t("activity.searching_loaded", { n: list.items.length })) : null,
    off && list.loaded ? h("div", { class: "notice off mt-12", "data-connection": "disconnected" }, icon("off", "s"), h("div", { class: "grow" }, h("span", {}, t("activity.last_seen")))) : null,
    list.error ? h("div", { class: "mt-12" }, errorNotice(list.error, { k: "activity-error" })) : null,
    store.loadError && !list.error ? h("div", { class: "mt-12" }, errorNotice(store.loadError, { k: "load-error" })) : null,
    h("div", { class: "mt-12" }, body(list, shown, q)),
    list.hasMore
      ? h("div", { class: "actions mt-12" }, h("button", { class: "btn", type: "button", "data-k": "activity-more", "aria-disabled": off || list.loading ? "true" : false, onclick: loadMore }, t("activity.more")))
      : null,
  );
}
