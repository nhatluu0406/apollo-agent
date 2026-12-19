// The one decision card, shared by Chat and the Inbox (screen contract 4.4). Both show the same
// decision of the same attempt. Option names come from the current source list; the service stays
// authoritative when the answer arrives.

import { bridge, BridgeError } from "./bridge.js";
import { announce, h, icon } from "./dom.js";
import { dateTime, t } from "./i18n.js";
import { focusAfterRender, rerender } from "./render.js";
import { refreshRun } from "./run.js";
import { attached, load, onRevocation, revocationCount, sourcesOf, store } from "./state.js";
import { errorNotice } from "./views/common.js";
import { lastPart } from "./views/composer.js";

/** Per decision: the offered notes, the chosen option and an answer in flight. */
const cards = new Map();
/** Per run: the refusal or uncertainty of the last answer. It outlives the card. */
const notices = new Map();

function cardOf(decisionId) {
  if (!cards.has(decisionId)) cards.set(decisionId, { key: null, projectId: null, sources: null, error: null, selected: null, busy: false });
  return cards.get(decisionId);
}

async function readSources(card) {
  // The card may have lost its project since the read was queued.
  if (!card.projectId) return;
  const seen = () => JSON.stringify([card.sources, card.error?.code ?? null]);
  const before = seen();
  const observed = revocationCount();
  try {
    const answer = (await bridge.sourcesList(card.projectId)).data.sources;
    // A grant was lost during the read, so this answer may predate it: read again.
    if (observed !== revocationCount()) return readSources(card);
    card.sources = answer;
    card.error = null;
  } catch (error) {
    card.sources = null;
    card.error = error instanceof BridgeError ? error : new BridgeError(null);
  }
  if (seen() !== before) rerender();
}

/** Read the offered notes of the cards on screen again, because their grants may have changed. */
export function refreshSources() {
  // A lost runner keeps what was last seen.
  if (!attached()) return Promise.resolve();
  const reads = [...document.querySelectorAll("[data-decision]")].map((element) => cards.get(element.dataset.decision));
  return Promise.all(reads.filter((card) => card?.projectId).map(readSources));
}

// A card kept from an earlier visit drops a note whose grant is gone before it is shown again.
onRevocation(() => {
  for (const card of cards.values()) {
    const granted = sourcesOf(card.projectId);
    card.sources = card.sources?.filter((source) => granted.some((known) => known.source_id === source.source_id && known.grant_active)) ?? null;
  }
});

export function forgetDecisions() {
  cards.clear();
  notices.clear();
}

async function answer(run, decision, response, onResolved) {
  const card = cardOf(decision.decision_id);
  if (card.busy || !attached()) return;
  card.busy = true;
  notices.delete(run.run_id);
  rerender();
  let resolved = false;
  try {
    await bridge.decisionAnswer(run.run_id, decision.decision_id, response);
    resolved = true;
    announce(t("decision.recorded"));
  } catch (error) {
    const known = error instanceof BridgeError ? error : new BridgeError(null);
    notices.set(run.run_id, known);
    announce(t("error.code", { code: known.code }));
    if (known.code === "grant_revoked") {
      card.selected = null;
      await refreshSources();
      // The composer must stop offering the note too.
      await load();
    }
    focusAfterRender("decision-notice");
  }
  card.busy = false;
  if (resolved) onResolved(decision);
  await refreshRun();
  rerender();
}

/**
 * The last answer's refusal. `decision_conflict` and `decision_closed` show the recorded truth; an
 * unknown result is repeated only by the owner, and the service answers a repeat with the receipt.
 */
export function decisionNotice(run) {
  const error = notices.get(run.run_id);
  if (!error) return null;
  const key = `decision.error.${error.code}`;
  let text = null;
  if (error.disposition === "unknown") text = t("decision.unknown");
  else if (["decision_conflict", "decision_closed", "grant_revoked"].includes(error.code)) text = t(key);
  if (!text) return h("div", { tabindex: "-1", "data-k": "decision-notice" }, errorNotice(error));
  return h(
    "div",
    { class: "notice warn", tabindex: "-1", "data-k": "decision-notice", "data-decision-error": error.code },
    icon("alert", "s"),
    h("div", { class: "grow" }, h("span", {}, text), h("span", { class: "xs faint" }, t("error.code", { code: error.code }))),
  );
}

function remaining(expiresAt) {
  const seconds = Math.max(0, Math.round((new Date(expiresAt).getTime() - Date.now()) / 1000));
  if (Number.isNaN(seconds)) return "";
  if (seconds === 0) return t("decision.expired_now");
  if (seconds < 90) return t("decision.left.seconds", { n: seconds });
  if (seconds < 5400) return t("decision.left.minutes", { n: Math.round(seconds / 60) });
  return t("decision.left.hours", { n: Math.round(seconds / 3600) });
}

setInterval(() => {
  for (const element of document.querySelectorAll("[data-countdown]")) {
    element.textContent = remaining(element.dataset.countdown);
  }
}, 1000);

/** The granted folder's name, then any folder below it that holds the note. */
function folderOf(path, projectId) {
  const root = (store.projects ?? []).find((project) => project.project_id === projectId)?.scope_root;
  const below = path.split(/[\\/]/).slice(0, -1);
  // An absolute path already names its folder.
  if (/^([A-Za-z]:|[\\/])/.test(path)) return below.join("\\");
  return [root ? lastPart(root) : null, ...below].filter(Boolean).join("\\");
}

function option(card, id) {
  const source = card.sources.find((item) => item.source_id === id);
  const usable = Boolean(source?.grant_active);
  return h(
    "li",
    { "data-option": id, "data-available": String(usable) },
    h(
      "label",
      { class: "pick" },
      h("input", {
        type: "radio",
        name: "decision-option",
        "data-k": `option-${id}`,
        checked: usable && card.selected === id,
        disabled: !usable || card.busy,
        onchange: () => {
          card.selected = id;
          rerender();
        },
      }),
      icon("file", "s"),
      h(
        "span",
        { class: "stack grow" },
        h("span", { class: "t ell" }, source ? lastPart(source.path) : id),
        source ? h("span", { class: "xs faint wrap-any", "data-folder": "" }, folderOf(source.path, card.projectId)) : null,
        h("span", { class: "xs faint" }, t("welcome.id", { id })),
      ),
      usable ? null : h("span", { class: "tag" }, t(source ? "decision.revoked" : "decision.unavailable")),
    ),
  );
}

/**
 * The card of `run.pending_decision`. `heading` is the tag of the card's heading; `onResolved` runs
 * once the runner has confirmed the answer.
 */
export function decisionCard(run, { heading = "h2", isTitle = false, onResolved }) {
  const decision = run.pending_decision;
  const card = cardOf(decision.decision_id);
  // Without current authority the runner names no project: the note names that were read go.
  const withheld = !run.project_id;
  if (withheld) Object.assign(card, { key: null, projectId: null, sources: null, error: null, selected: null });
  // Read on each entry and runner generation.
  const key = attached() ? `${store.attach.g}:${location.hash}` : card.key;
  if (card.key !== key && run.project_id) {
    Object.assign(card, { key, projectId: run.project_id });
    queueMicrotask(() => readSources(card));
  }
  const usable = (card.sources ?? []).filter((source) => source.grant_active && decision.option_ids.includes(source.source_id));
  const selected = usable.some((source) => source.source_id === card.selected) ? card.selected : null;
  // The first read of the note names replaces the card, so a control pressed before it would be lost.
  const unread = !withheld && !card.sources && !card.error;
  let body;
  if (card.sources) {
    body = h(
      "fieldset",
      { class: "picker" },
      h("legend", { class: "small muted" }, t("decision.options")),
      h("ul", { class: "clean pick-list" }, decision.option_ids.map((id) => option(card, id))),
      usable.length ? null : h("p", { class: "hint", "data-hint": "no-option" }, t("decision.none")),
    );
  } else if (withheld) {
    body = h("p", { class: "hint", "data-hint": "withheld" }, t("error.grant_revoked"));
  } else if (card.error) {
    body = errorNotice(card.error, { k: "decision-sources-error" });
  } else {
    body = h("p", { class: "faint small", "data-pending": "options" }, t("loading.generic"));
  }
  const id = `decision-${decision.decision_id}`;
  return h(
    "section",
    { class: "card pad decision", "aria-labelledby": id, "data-decision": decision.decision_id, "data-run": run.run_id },
    h(
      heading,
      { class: heading === "h1" ? "title" : "h2", id, tabindex: "-1", "data-title": isTitle, "data-k": isTitle ? "page-title" : "decision-title" },
      t(decision.kind === "select_source" ? "decision.title" : "decision.title.unknown"),
    ),
    h("p", {}, t("decision.permission")),
    h(
      "dl",
      { class: "kv" },
      h("dt", {}, t("decision.access")),
      h("dd", {}, t("decision.access.value")),
      h("dt", {}, t("welcome.done.reports")),
      h("dd", {}, t("welcome.done.destination")),
      h("dt", {}, t("decision.expires")),
      h("dd", {}, h("span", { "data-expires": decision.expires_at }, dateTime(decision.expires_at)), " · ", h("span", { "data-countdown": decision.expires_at }, remaining(decision.expires_at))),
    ),
    body,
    h("p", { class: "hint" }, t("decision.deny.effect")),
    h(
      "div",
      { class: "actions" },
      h(
        "button",
        {
          class: "btn primary",
          type: "button",
          "data-k": "decision-answer",
          disabled: !selected || card.busy || !attached(),
          onclick: () => answer(run, decision, { action: "select", option_id: selected }, onResolved),
        },
        icon("check", "s"),
        t("decision.answer"),
      ),
      h(
        "button",
        { class: "btn danger", type: "button", "data-k": "decision-deny", disabled: unread || card.busy || !attached(), onclick: () => answer(run, decision, { action: "deny" }, onResolved) },
        t("decision.deny"),
      ),
      card.busy ? h("span", { class: "status-line" }, h("span", { class: "spin", "aria-hidden": "true" }), t("composer.sending")) : null,
    ),
  );
}
