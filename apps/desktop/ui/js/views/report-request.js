// The workflow choice and the reviewed report fields of the composer (WF1.2). Comparison stays the
// default. Each picker is a labelled native select, so the keyboard and screen readers work as for
// any form field, and an ineligible profile stays listed with the reason it cannot be chosen.

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import { ineligible, loadProfiles, profilesStale, reportAvailable, reportPathError, reportUi, shownProfiles } from "../report-request.js";
import { currentDraft, setReportPath, setRole, setWorkflow, submitUi, wantsReport } from "../submit.js";
import { errorNotice } from "./common.js";

const WORKFLOWS = ["comparison", "reviewed_report"];

/** The two workflows as a pressed-button group, like the other segmented choices. */
export function workflowChoice() {
  const current = currentDraft().workflow;
  return h(
    "div",
    { class: "field small muted", "data-field": "workflow" },
    h("span", { id: "composer-workflow-label" }, t("report.workflow")),
    h(
      "div",
      { class: "seg wrap", role: "group", "aria-labelledby": "composer-workflow-label" },
      WORKFLOWS.map((workflow) =>
        h(
          "button",
          {
            type: "button",
            "data-k": `workflow-${workflow}`,
            "aria-pressed": String(current === workflow),
            disabled: submitUi.busy,
            onclick: () => {
              setWorkflow(workflow);
              focusAfterRender(`workflow-${workflow}`);
              rerender();
            },
          },
          t(`report.workflow.${workflow}`),
        ),
      ),
    ),
  );
}

function optionText(item, reason) {
  const { profile } = item;
  const state = t(`report.state.${["fresh", "stale", "unknown"].includes(item.readiness_state) ? item.readiness_state : "unknown"}`);
  const text = t("report.option", { name: profile.display_name, adapter: profile.adapter_kind, state });
  return reason ? `${text} (${t(`report.why.${reason}`)})` : text;
}

function rolePicker(role, other) {
  const id = `report-${role}`;
  const chosen = currentDraft()[role];
  const items = shownProfiles() ?? [];
  return h(
    "div",
    { class: "field small muted report-role", "data-field": role },
    h("label", { for: id }, t(`report.${role}`)),
    h(
      "select",
      {
        class: "input sel grow",
        id,
        "data-k": id,
        disabled: submitUi.busy,
        onchange: (event) => {
          setRole(role, event.currentTarget.value);
          focusAfterRender(id);
          rerender();
        },
      },
      h("option", { value: "", selected: !chosen }, t("report.choose")),
      items.map((item) => {
        const reason = ineligible(item, other);
        return h("option", { value: item.profile.profile_id, selected: chosen === item.profile.profile_id, disabled: Boolean(reason), "data-reason": reason ?? false }, optionText(item, reason));
      }),
    ),
  );
}

function pathField(onInput) {
  const value = currentDraft().reportPath;
  const problem = value ? reportPathError(value) : null;
  const input = h("input", {
    class: "input",
    id: "report-path",
    "data-k": "report-path",
    value,
    placeholder: t("report.path.placeholder"),
    spellcheck: "false",
    autocomplete: "off",
    "aria-invalid": problem ? "true" : "false",
    "aria-describedby": "report-path-hint",
    disabled: submitUi.busy,
    oninput: (event) => {
      setReportPath(event.currentTarget.value);
      onInput();
    },
    onchange: () => {
      focusAfterRender("report-path");
      rerender();
    },
  });
  return h(
    "div",
    { class: "stack report-path", "data-field": "report-path" },
    h("label", { class: "small muted", for: "report-path" }, t("report.path")),
    input,
    h("p", { class: problem ? "hint path-problem" : "hint", id: "report-path-hint", "data-path-problem": problem ?? false }, problem ? t("report.path.invalid") : t("report.path.hint")),
  );
}

/** The runner does not advertise the workflow: say so, and offer the default instead. */
function unavailable() {
  return h(
    "div",
    { class: "notice off", "data-report": "unavailable" },
    icon("off", "s"),
    h(
      "div",
      { class: "grow" },
      h("b", {}, t("report.unavailable.title")),
      h("span", {}, t("report.unavailable.body")),
      h(
        "div",
        { class: "actions" },
        h(
          "button",
          {
            class: "btn sm",
            type: "button",
            "data-k": "report-use-comparison",
            onclick: () => {
              setWorkflow("comparison");
              focusAfterRender("workflow-comparison");
              rerender();
            },
          },
          t("report.unavailable.use_comparison"),
        ),
      ),
    ),
  );
}

function profilesProblem() {
  const profiles = shownProfiles();
  if (reportUi.error && !profiles) {
    const retry = h(
      "button",
      {
        class: "btn sm",
        type: "button",
        "data-k": "report-profiles-retry",
        onclick: async () => {
          await loadProfiles(true);
          focusAfterRender("report-writer");
          rerender();
        },
      },
      t("report.profiles.retry"),
    );
    return errorNotice({ code: reportUi.error.code, message: t("report.profiles.error"), disposition: "rejected" }, { k: "report-profiles-error", actions: [retry] });
  }
  if (!profiles) return h("p", { class: "status-line", "data-report": "loading" }, h("span", { class: "spin", "aria-hidden": "true" }), t("report.profiles.loading"));
  const eligible = profiles.filter((item) => !ineligible(item, null));
  if (!eligible.length) return h("div", { class: "notice off", "data-report": "empty" }, icon("off", "s"), h("div", { class: "grow" }, h("span", {}, t("report.profiles.empty"))));
  if (eligible.length === 1) return h("p", { class: "hint", "data-report": "few" }, t("report.profiles.few"));
  return null;
}

/** The reviewed report fields, or nothing while Compare notes is chosen. `onInput` rechecks Send. */
export function reportFields(onInput) {
  if (!wantsReport()) return null;
  if (!reportAvailable()) return unavailable();
  if (profilesStale()) {
    queueMicrotask(async () => {
      await loadProfiles();
      rerender();
    });
  }
  const problem = profilesProblem();
  const draft = currentDraft();
  return h(
    "fieldset",
    { class: "report-fields stack", "data-report": "fields" },
    h("legend", { class: "sr-only" }, t("report.workflow.reviewed_report")),
    h("p", { class: "hint" }, t("report.workflow.hint")),
    problem,
    shownProfiles()?.length ? h("div", { class: "report-roles" }, rolePicker("writer", null), rolePicker("reviewer", draft.writer)) : null,
    shownProfiles()?.length ? h("p", { class: "hint xs" }, t("report.roles.hint")) : null,
    pathField(onInput),
  );
}

/** The Writer, Reviewer and report name of a report intent, for the unsent notice. */
export function reportIntentLine(summary) {
  if (!summary?.report_path) return null;
  return h("span", { class: "xs muted wrap-any", "data-intent-report": "" }, t("report.intent", { writer: summary.writer, reviewer: summary.reviewer, path: summary.report_path }));
}
