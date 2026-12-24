// The workflow choice and the reviewed report fields of the composer (WF1.2). Comparison stays the
// default. Each picker is a labelled native select, so the keyboard and screen readers work as for
// any form field, and an ineligible profile stays listed with the reason it cannot be chosen.

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import { agentsReason, agentsUi, checkAgents, defaultReportPath, ineligible, loadProfiles, profilesStale, reportAvailable, reportPathError, reportUi, setupAgents, shownProfiles } from "../report-request.js";
import { selectedProject } from "../submit.js";
import { currentDraft, fillRoles, refusalAction, refusalSpot, refusalText, setReportPath, setRole, setWorkflow, submitUi, wantsReport } from "../submit.js";
import { errorNotice } from "./common.js";

const WORKFLOWS = ["comparison", "reviewed_report"];
/** Product names of the adapters. Another kind shows as the runner names it. */
const ADAPTERS = { "cli:codex": "Codex CLI", "cli:claude": "Claude Code", "cli:agy": "Antigravity CLI", "cloud:openai": "OpenAI API" };
/** The one refusal on screen, for the control that it describes. */
export const REFUSAL_ID = "submit-error";

function useComparison() {
  setWorkflow("comparison");
  focusAfterRender("workflow-comparison");
  rerender();
}

/** The refused Send, when it belongs to one of `spots`: the whole reason, its code and any action. */
export function refusalNotice(...spots) {
  if (!spots.includes(refusalSpot())) return null;
  const action = spots.includes("send") ? refusalAction() : null;
  const actions = [];
  if (action === "storage") actions.push(h("a", { class: "btn sm", href: "#/settings/storage", "data-k": "submit-storage" }, t("workspace.action.open_storage")));
  if (action === "comparison") actions.push(h("button", { class: "btn sm", type: "button", "data-k": "submit-comparison", onclick: useComparison }, t("report.unavailable.use_comparison")));
  // The sentence on screen is the one that was announced, for every code.
  const notice = errorNotice({ code: submitUi.error.code, disposition: "rejected" }, { k: "submit-error", actions, text: refusalText() });
  notice.id = REFUSAL_ID;
  // It takes focus itself only when no control can.
  notice.tabIndex = -1;
  return notice;
}

/** The two workflows as a pressed-button group, like the other segmented choices. */
export function workflowChoice() {
  const current = wantsReport() ? "reviewed_report" : "comparison";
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
  const text = t("report.option", { name: profile.display_name, adapter: ADAPTERS[profile.adapter_kind] ?? profile.adapter_kind, state });
  return reason ? `${text} (${t(`report.why.${reason}`)})` : text;
}

function rolePicker(role, other) {
  const id = `report-${role}`;
  const chosen = currentDraft()[role];
  const items = shownProfiles() ?? [];
  const selected = items.find((item) => item.profile.profile_id === chosen);
  const refused = refusalSpot() === id;
  const described = [refused ? REFUSAL_ID : null, selected ? `${id}-chosen` : null].filter(Boolean).join(" ");
  const field = h(
    "div",
    { class: "field small muted report-role", "data-field": role },
    h("label", { for: id }, t(`report.${role}`)),
    h(
      "select",
      {
        class: "input sel grow",
        id,
        "data-k": id,
        "aria-invalid": refused ? "true" : false,
        "aria-describedby": described || false,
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
  // The closed select cuts a long name off, so the whole choice is written out below it.
  return h(
    "div",
    { class: "stack" },
    field,
    selected ? h("p", { class: "hint xs wrap-any", id: `${id}-chosen`, "data-chosen": role }, optionText(selected, ineligible(selected, other))) : null,
  );
}

function pathField(onInput) {
  const value = currentDraft().reportPath;
  const refusal = refusalNotice("report-path");
  // The refusal already names a problem with the same name.
  const problem = value && !refusal ? reportPathError(value) : null;
  const input = h("input", {
    class: "input",
    id: "report-path",
    "data-k": "report-path",
    value,
    placeholder: defaultReportPath(currentDraft().goal),
    spellcheck: "false",
    autocomplete: "off",
    "aria-invalid": problem || refusal ? "true" : "false",
    "aria-describedby": refusal ? `${REFUSAL_ID} report-path-hint` : "report-path-hint",
    disabled: submitUi.busy,
    oninput: (event) => {
      setReportPath(event.currentTarget.value);
      // The refusal was about the old name. The field stays in place, so the caret does too.
      if (refusal?.isConnected) {
        refusal.remove();
        input.setAttribute("aria-invalid", "false");
        input.setAttribute("aria-describedby", "report-path-hint");
      }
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
    refusal,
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
            onclick: useComparison,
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
  if (eligible.length >= 2) return null;
  return agentSetup(profiles, eligible.length === 0 ? "empty" : "few");
}

/** After setup or a check: the Writer picker when two agents can take a step, else Check again. */
function focusAgents() {
  const ready = (shownProfiles() ?? []).filter((item) => !ineligible(item, null)).length >= 2;
  focusAfterRender(ready ? "report-writer" : "agents-check");
  rerender();
}

/** The reason from the last check, or the sign-in hint before one. */
function notReadyHint() {
  const reason = agentsReason() ?? "sign_in";
  const key = { not_installed: "agents.not_installed", unqualified: "agents.unqualified", sign_in: "agents.not_ready" }[reason];
  return h("span", { "data-agents-hint": reason }, t(key));
}

/**
 * WF1.2c: fewer than two agents can take a step. Without the two Codex profiles, one action sets
 * them up; with profiles that are not ready, one action checks them again. Either keeps the request.
 */
function agentSetup(profiles, state) {
  const project = selectedProject();
  const missing = !["writer", "reviewer"].every((id) => profiles.some((item) => item.profile.profile_id === id));
  const notReady = profiles.some((item) => item.profile.enabled && (item.readiness_state !== "fresh" || item.blocked));
  const busy = agentsUi.busy;
  const actions = [];
  if (missing && project) {
    actions.push(h("button", { class: "btn sm primary", type: "button", "data-k": "agents-setup", disabled: busy, onclick: async () => { await setupAgents(project.project_id); focusAgents(); } }, t("agents.setup.action")));
  }
  if (profiles.length) {
    actions.push(h("button", { class: "btn sm", type: "button", "data-k": "agents-check", disabled: busy, onclick: async () => { await checkAgents(); focusAgents(); } }, t("agents.check.action")));
  }
  return h(
    "div",
    { class: "notice off", "data-report": state, "data-agents": missing ? "missing" : "not-ready" },
    icon("off", "s"),
    h(
      "div",
      { class: "grow stack" },
      h("b", {}, t(state === "empty" ? "report.profiles.empty" : "report.profiles.few")),
      missing ? h("span", {}, t("agents.setup.body")) : null,
      !missing && notReady ? notReadyHint() : null,
      busy ? h("span", { class: "status-line", "data-agents-busy": "" }, h("span", { class: "spin", "aria-hidden": "true" }), t("agents.setup.busy")) : null,
      agentsUi.error ? errorNotice(agentsUi.error, { k: "agents-error" }) : null,
      actions.length ? h("div", { class: "actions" }, actions) : null,
    ),
  );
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
  fillRoles();
  const problem = profilesProblem();
  const draft = currentDraft();
  return h(
    "fieldset",
    { class: "report-fields stack", "data-report": "fields" },
    h("legend", { class: "sr-only" }, t("report.workflow.reviewed_report")),
    h("p", { class: "hint" }, t("report.workflow.hint")),
    problem,
    shownProfiles()?.length ? h("div", { class: "report-roles" }, rolePicker("writer", null), rolePicker("reviewer", draft.writer)) : null,
    refusalNotice("report-writer", "report-reviewer"),
    shownProfiles()?.length ? h("p", { class: "hint xs" }, t("report.roles.hint")) : null,
    pathField(onInput),
  );
}

/** The Writer, Reviewer and report name of a report intent, for the unsent notice. */
export function reportIntentLine(summary) {
  if (!summary?.report_path) return null;
  return h("span", { class: "xs muted wrap-any", "data-intent-report": "" }, t("report.intent", { writer: summary.writer, reviewer: summary.reviewer, path: summary.report_path }));
}
