// The goal composer and the scoped source picker (screen contract 4.2).

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import { attached, setupComplete, sourcesOf, store } from "../state.js";
import {
  availableSources,
  canSend,
  chooseProject,
  currentDraft,
  discardSubmit,
  keepSelection,
  maxSources,
  noteShown,
  openSubmit,
  refusalSpot,
  selectedProject,
  selectedSources,
  selectionLost,
  sendAgain,
  setGoal,
  submit,
  submitUi,
  swapSources,
  toggleSource,
  wantsReport,
} from "../submit.js";
import { defaultReportPath, reportAvailable } from "../report-request.js";
import { grantProject, grantSteps } from "./grant.js";
import { projectItems, projectPicker } from "./project-picker.js";
import { REFUSAL_ID, refusalNotice, reportFields, reportIntentLine, workflowChoice } from "./report-request.js";

export function lastPart(path) {
  const parts = (path ?? "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path ?? "";
}

/**
 * The folder of a note as seen from its granted folder, such as `Policies\\2026`, or `null` when
 * the two do not tell. The runner names a note by its path below that folder; an absolute path
 * counts only when it is below it.
 */
export function folderLabel(root, path) {
  const parts = (value) => (value ?? "").split(/[\\/]/).filter(Boolean);
  const base = parts(root);
  let file = parts(path);
  if (!base.length || !file.length) return null;
  if (/^([A-Za-z]:|[\\/])/.test(path)) {
    if (file.length <= base.length || !base.every((part, i) => part.toLowerCase() === file[i].toLowerCase())) return null;
    file = file.slice(base.length);
  }
  return [base.at(-1), ...file.slice(0, -1)].join("\\");
}

/** Each note's name and folder. The ID stands in without a folder, and tells apart equal labels. */
function sourceLabels(project, sources) {
  const labels = sources.map((source) => ({ source, name: lastPart(source.path) || source.source_id, folder: folderLabel(project.scope_root, source.path) }));
  const count = (label) => labels.filter((other) => other.name === label.name && other.folder === label.folder).length;
  return labels.map((label) => {
    const id = t("welcome.id", { id: label.source.source_id });
    if (!label.folder) return { ...label, where: id };
    return { ...label, where: count(label) > 1 ? `${label.folder} · ${id}` : label.folder };
  });
}

// The textarea outlives renders, so an IME composition, the caret and undo history survive.
let goal = null;
let composing = false;
let held = false;

/** Whether a render must wait, because moving the textarea would break a Telex or VNI composition. */
export function holdRender() {
  held = composing && Boolean(goal?.isConnected);
  return held;
}

/** Whether the first grant has been asked for. It stays open while a registration is unsettled. */
let grantAsked = false;

/** A goal without a readable note: Send asks for the folder and notes instead of submitting. */
function askGrant() {
  if (!attached() || !currentDraft().goal) return;
  grantAsked = true;
  focusAfterRender(grantProject() ? "notes-choose" : "folder-choose");
  rerender();
}

function updateSend() {
  const button = document.querySelector('[data-k="send"]');
  if (button) button.disabled = setupComplete() ? !canSend() : !attached() || !currentDraft().goal;
  // The report name follows the request until the owner types one.
  const path = document.querySelector('[data-k="report-path"]');
  if (path) path.placeholder = defaultReportPath(currentDraft().goal);
}

function endComposition() {
  composing = false;
  setGoal(goal.value);
  updateSend();
  if (held) setTimeout(rerender);
}

/**
 * Whether a refusal stands under the goal. The full composer shows every goal refusal there. The
 * grant composer shows only a revoked grant, the refusal that brought it back, so the owner sees
 * why the notes are gone and not an older reason.
 */
function goalRefused() {
  if (refusalSpot() !== "goal") return false;
  return setupComplete() || submitUi.error?.code === "grant_revoked";
}

function goalField() {
  if (!goal) {
    goal = h("textarea", { class: "goal", id: "goal", "data-k": "goal", rows: "3" });
    goal.addEventListener("input", () => {
      setGoal(goal.value);
      updateSend();
    });
    goal.addEventListener("compositionstart", () => {
      composing = true;
    });
    goal.addEventListener("compositionend", endComposition);
    // Leaving the field ends a composition, also when no `compositionend` arrives.
    goal.addEventListener("blur", () => {
      if (composing) endComposition();
    });
    goal.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return;
      // Enter that commits a composition belongs to the input method.
      if (event.isComposing || composing || event.keyCode === 229) return;
      event.preventDefault();
      if (event.repeat) return;
      if (setupComplete()) submit();
      else askGrant();
    });
  }
  const value = currentDraft().goal;
  if (!composing && goal.value !== value) goal.value = value;
  goal.placeholder = t("composer.placeholder");
  // A refusal shown under the goal describes it, like the other fields a refusal belongs to.
  if (goalRefused()) goal.setAttribute("aria-describedby", REFUSAL_ID);
  else goal.removeAttribute("aria-describedby");
  return goal;
}

/** The selection named a note that lost its grant: refused until the owner reviews it. */
function staleSelection(project) {
  if (!selectionLost()) return null;
  return h(
    "div",
    { class: "notice warn", "data-stale-selection": "grant_revoked" },
    icon("lock", "s"),
    h(
      "div",
      { class: "grow" },
      h("span", {}, t("error.grant_revoked")),
      h("span", {}, t("composer.stale")),
      h("span", { class: "xs faint" }, t("error.code", { code: "grant_revoked" })),
      h(
        "div",
        { class: "actions" },
        h(
          "button",
          {
            class: "btn sm",
            type: "button",
            "data-k": "selection-keep",
            onclick: () => {
              keepSelection(project.project_id);
              focusAfterRender("goal");
              rerender();
            },
          },
          t("composer.stale.keep"),
        ),
      ),
    ),
  );
}

function picker(project) {
  const sources = availableSources(project.project_id);
  const chosen = selectedSources(project.project_id);
  if (!sources.length) {
    return h("div", { class: "notice off", "data-picker": "empty" }, icon("off", "s"), h("div", { class: "grow" }, h("span", {}, t("composer.no_notes"))));
  }
  return h(
    "fieldset",
    { class: "picker" },
    h("legend", { class: "small muted" }, t("composer.notes")),
    h(
      "ul",
      { class: "clean pick-list" },
      sourceLabels(project, sources).map(({ source, name, where }) => {
        const position = chosen.indexOf(source.source_id);
        const full = position < 0 && chosen.length >= maxSources();
        return h(
          "li",
          { "data-source": source.source_id, "data-position": position < 0 ? false : String(position + 1) },
          h(
            "label",
            { class: "pick" },
            h("input", {
              type: "checkbox",
              "data-k": `source-${source.source_id}`,
              checked: position >= 0,
              disabled: full || submitUi.busy,
              onchange: (event) => {
                toggleSource(project.project_id, source.source_id, event.target.checked);
                rerender();
              },
            }),
            icon("file", "s"),
            h("span", { class: "stack grow" }, h("span", { class: "t ell" }, name), h("span", { class: "xs faint wrap-any", "data-where": "" }, where)),
            position < 0 ? null : h("span", { class: "tag" }, t("composer.position", { n: position + 1 })),
          ),
        );
      }),
    ),
    chosen.length === 1 && !wantsReport() ? h("p", { class: "hint", "data-hint": "one" }, t("composer.one")) : null,
    chosen.length === 0 ? h("p", { class: "hint", "data-hint": "none" }, t("composer.none")) : null,
    comparisonDirection(project, sources, chosen),
  );
}

/**
 * A comparison reads the first note as Before and the second as After. Both are named, and Swap
 * turns the direction around, so an older revision is never reported as the newer one by accident.
 */
function comparisonDirection(project, sources, chosen) {
  if (wantsReport()) return null;
  const only = reportAvailable() ? null : h("p", { class: "hint", "data-hint": "compare-only" }, t("composer.compare_only"));
  if (chosen.length !== 2) return only;
  const labels = sourceLabels(project, sources);
  const name = (id) => labels.find((label) => label.source.source_id === id)?.name ?? id;
  return h(
    "div",
    { class: "stack" },
    only,
    h(
      "div",
      { class: "row wrap", "data-direction": "" },
      h("span", { class: "small", "data-before": chosen[0] }, t("composer.before", { name: name(chosen[0]) })),
      h("span", { class: "small faint", "aria-hidden": "true" }, "→"),
      h("span", { class: "small", "data-after": chosen[1] }, t("composer.after", { name: name(chosen[1]) })),
      h(
        "button",
        {
          class: "btn sm",
          type: "button",
          "data-k": "compare-swap",
          disabled: submitUi.busy,
          onclick: () => {
            swapSources(project.project_id);
            focusAfterRender("compare-swap");
            rerender();
          },
        },
        t("composer.swap"),
      ),
    ),
  );
}

/** A send without a definite result. It blocks a new Send, which would use a new key. */
function intentNotice(intent) {
  if (intent.state === "sending" || submitUi.busy) return null;
  const { goal: text, project_id: projectId, source_ids: ids } = intent.summary;
  const names = ids.map((id) => lastPart(sourcesOf(projectId).find((source) => source.source_id === id)?.path) || id);
  const unknown = intent.state === "unknown";
  return h(
    "div",
    { class: "notice warn", "data-intent": intent.state },
    icon("alert", "s"),
    h(
      "div",
      { class: "grow" },
      h("b", {}, unknown ? t("intent.unknown") : t("submit.ready")),
      h("span", { class: "quote wrap-any", "data-intent-goal": "" }, text),
      h("span", { class: "xs muted wrap-any" }, `${t("composer.notes")}: ${names.join(", ")}`),
      reportIntentLine(intent.summary),
      unknown ? h("span", {}, t("submit.unknown.body")) : null,
      h(
        "div",
        { class: "actions" },
        h("button", { class: "btn sm primary", type: "button", "data-k": "submit-again", disabled: !attached(), onclick: () => sendAgain(intent) }, unknown ? t("intent.send_again") : t("intent.send")),
        h("button", { class: "btn sm", type: "button", "data-k": "submit-discard", onclick: () => discardSubmit(intent) }, t("intent.discard")),
      ),
    ),
  );
}

/** No readable note yet: the goal is written first, and Send asks for the folder and notes. */
function grantComposer() {
  const open = grantAsked || store.intents.some((intent) => intent.kind === "register_project" || intent.kind === "register_source");
  return h(
    "section",
    { class: "composer card pad", "aria-labelledby": "composer-title", "data-composer": "grant" },
    h("h2", { class: "h2", id: "composer-title" }, h("label", { for: "goal" }, t("composer.title"))),
    goalField(),
    goalRefused() ? refusalNotice("goal") : null,
    h("p", { class: "hint" }, t("composer.grant.hint")),
    open ? grantSteps() : null,
    h(
      "div",
      { class: "actions" },
      h("span", { class: "hint grow" }, t("composer.keys")),
      h("button", { class: "btn primary", type: "button", "data-k": "send", disabled: !attached() || !currentDraft().goal, onclick: askGrant }, icon("play", "s"), t("composer.send")),
    ),
  );
}

export function composer() {
  if (!setupComplete()) return grantComposer();
  grantAsked = false;
  const project = selectedProject();
  if (!project) return null;
  noteShown(project.project_id);
  const intent = openSubmit();
  const sending = submitUi.busy || intent?.state === "sending";
  return h(
    "section",
    { class: "composer card pad", "aria-labelledby": "composer-title" },
    h("h2", { class: "h2", id: "composer-title" }, h("label", { for: "goal" }, t("composer.title"))),
    goalField(),
    refusalNotice("goal"),
    h(
      "div",
      { class: "field small muted", "data-field": "project" },
      h("label", { id: "composer-project-label", for: "composer-project" }, t("composer.project")),
      projectPicker({
        items: projectItems(store.projects ?? [], (item) => lastPart(item.scope_root)),
        selected: project.project_id,
        disabled: submitUi.busy,
        labelId: "composer-project-label",
        onChoose: (projectId) => chooseProject(projectId),
      }),
    ),
    workflowChoice(),
    staleSelection(project),
    picker(project),
    reportFields(updateSend),
    h("p", { class: "hint" }, t("composer.permission")),
    refusalNotice("send"),
    h(
      "div",
      { class: "actions" },
      h("span", { class: "hint grow" }, t("composer.keys")),
      sending ? h("span", { class: "status-line", "data-status": "submit" }, h("span", { class: "spin", "aria-hidden": "true" }), t("composer.sending")) : null,
      h(
        "button",
        {
          class: "btn primary",
          type: "button",
          "data-k": "send",
          "aria-describedby": refusalSpot() === "send" ? REFUSAL_ID : false,
          disabled: !canSend(),
          onclick: () => submit(),
          // Focus may come here from the goal after a refusal: an Enter still held must not send again.
          onkeydown: (event) => {
            if (event.key === "Enter" && event.repeat) event.preventDefault();
          },
        },
        icon("play", "s"),
        t("composer.send"),
      ),
    ),
    intent ? intentNotice(intent) : null,
  );
}
