// The goal composer and the scoped source picker (screen contract 4.2).

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import { attached, sourcesOf, store } from "../state.js";
import {
  availableSources,
  canSend,
  chooseProject,
  currentDraft,
  discardSubmit,
  keepSelection,
  MAX_SOURCES,
  noteShown,
  openSubmit,
  selectedProject,
  selectedSources,
  selectionLost,
  sendAgain,
  setGoal,
  submit,
  submitUi,
  toggleSource,
} from "../submit.js";
import { errorNotice } from "./common.js";

export function lastPart(path) {
  const parts = (path ?? "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path ?? "";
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

function updateSend() {
  const button = document.querySelector('[data-k="send"]');
  if (button) button.disabled = !canSend();
}

function endComposition() {
  composing = false;
  setGoal(goal.value);
  updateSend();
  if (held) setTimeout(rerender);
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
      if (!event.repeat) submit();
    });
  }
  const value = currentDraft().goal;
  if (!composing && goal.value !== value) goal.value = value;
  goal.placeholder = t("composer.placeholder");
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
      sources.map((source) => {
        const position = chosen.indexOf(source.source_id);
        const full = position < 0 && chosen.length >= MAX_SOURCES;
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
            h("span", { class: "stack grow" }, h("span", { class: "t ell" }, lastPart(source.path)), h("span", { class: "xs faint" }, t("welcome.id", { id: source.source_id }))),
            position < 0 ? null : h("span", { class: "tag" }, t("composer.position", { n: position + 1 })),
          ),
        );
      }),
    ),
    chosen.length === 1 ? h("p", { class: "hint", "data-hint": "one" }, t("composer.one")) : null,
    chosen.length === 0 ? h("p", { class: "hint", "data-hint": "none" }, t("composer.none")) : null,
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

/** A refusal with owner-facing copy for the codes a submit can meet, neutral for any other. */
function refusal(error) {
  const known = error.code === "grant_revoked" || error.code === "invalid_request" || error.disposition === "unavailable";
  const shown = known ? error : { code: error.code, message: "", disposition: "rejected" };
  return errorNotice(shown, { k: "submit-error" });
}

export function composer() {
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
    h(
      "label",
      { class: "field small muted" },
      t("composer.project"),
      h(
        "select",
        {
          "data-k": "composer-project",
          disabled: submitUi.busy,
          onchange: (event) => {
            chooseProject(event.target.value);
            rerender();
          },
        },
        (store.projects ?? []).map((item) =>
          h("option", { value: item.project_id, selected: item.project_id === project.project_id }, `${lastPart(item.scope_root)} (${item.project_id})`),
        ),
      ),
    ),
    staleSelection(project),
    picker(project),
    h("p", { class: "hint" }, t("composer.permission")),
    h(
      "div",
      { class: "actions" },
      h("span", { class: "hint grow" }, t("composer.keys")),
      sending ? h("span", { class: "status-line", "data-status": "submit" }, h("span", { class: "spin", "aria-hidden": "true" }), t("composer.sending")) : null,
      h("button", { class: "btn primary", type: "button", "data-k": "send", disabled: !canSend(), onclick: () => submit() }, icon("play", "s"), t("composer.send")),
    ),
    submitUi.error ? refusal(submitUi.error) : null,
    intent ? intentNotice(intent) : null,
  );
}
