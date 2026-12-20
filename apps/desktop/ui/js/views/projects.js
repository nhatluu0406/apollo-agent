// Settings, Projects (screen contract 4.7 and J6): the granted folders and notes, and the revocation
// of one note through `source_revoke`. The runner lists active grants only, so a revoked note leaves
// the list. Revoke carries no key and is idempotent: nothing here repeats it. After an uncertain
// result the grants are read again, and only the owner's next Revoke sends another.

import { bridge, BridgeError } from "../bridge.js";
import { confirmDialog } from "../dialog.js";
import { announce, h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { focusAfterRender, rerender } from "../render.js";
import { attached, dropSource, load, onProfileChange, sourcesOf, store } from "../state.js";
import { holdSelection } from "../submit.js";
import { errorNotice } from "./common.js";
import { folderLabel, lastPart } from "./composer.js";

/**
 * `busy` is the note whose revocation is in flight. `result` is the last revocation: `revoked`,
 * `unknown` or `rejected`. `reads` counts the grant reads before the one that followed the send.
 */
const revocation = { busy: null, result: null };
/** Bumped when the profile changes, so nothing of the old one goes on. */
let epoch = 0;

onProfileChange(() => {
  epoch += 1;
  revocation.busy = null;
  revocation.result = null;
});

/** Entering the section forgets the last result and reads the grants again. */
export function enterProjects() {
  if (!revocation.busy) revocation.result = null;
  if (attached()) queueMicrotask(() => load());
}

const keyOf = (projectId, sourceId) => `${projectId}/${sourceId}`;

const listed = (projectId, sourceId) => sourcesOf(projectId).some((source) => source.source_id === sourceId && source.grant_active);

function revoked() {
  revocation.result = { kind: "revoked" };
  announce(t("projects.revoked"));
  focusAfterRender("revoke-status");
}

async function revoke(projectId, source) {
  if (revocation.busy || !attached()) return;
  const sourceId = source.source_id;
  const key = keyOf(projectId, sourceId);
  const name = lastPart(source.path);
  const of = epoch;
  const choice = await confirmDialog({
    title: t("projects.revoke.title", { name }),
    body: [t("projects.revoke.note", { name, id: sourceId, project: projectId }), t("projects.revoke.effect")],
    actions: [
      { id: "revoke", label: t("projects.revoke"), kind: "danger" },
      { id: "keep", label: t("action.cancel"), kind: "primary", autofocus: true },
    ],
    restore: () => document.querySelector(`[data-k="${CSS.escape(`revoke:${key}`)}"]`),
  });
  // The dialog waited: the profile, the runner or the grant may have changed.
  if (choice !== "revoke" || of !== epoch || revocation.busy || !attached()) return;
  if (!listed(projectId, sourceId)) {
    revoked();
    rerender();
    return;
  }
  revocation.busy = key;
  revocation.result = null;
  // Before the answer: however the loss is learned of, the composer then shows what it lost.
  holdSelection(projectId, sourceId);
  rerender();
  let error = null;
  try {
    await bridge.sourceRevoke(projectId, sourceId);
  } catch (caught) {
    error = caught instanceof BridgeError ? caught : new BridgeError(null);
  }
  if (of !== epoch) return;
  const reads = store.reads;
  if (!error) dropSource(projectId, sourceId);
  await load();
  if (of !== epoch) return;
  revocation.busy = null;
  if (!error) revoked();
  else if (store.reads !== reads && !listed(projectId, sourceId)) revoked();
  else {
    revocation.result = { kind: error.disposition === "unknown" ? "unknown" : "rejected", key, projectId, sourceId, error, reads };
    announce(t(revocation.result.kind === "unknown" ? "projects.unknown" : "error.code", { code: error.code }));
    focusAfterRender("revoke-status");
  }
  rerender();
}

/** What the last revocation came to, judged against the grants as they were read last. */
function outcome() {
  const result = revocation.result;
  if (!result) return null;
  // A later read that no longer lists the note answers an uncertain send.
  const checked = result.reads !== undefined && store.reads !== result.reads;
  if (result.kind === "unknown" && checked && !listed(result.projectId, result.sourceId)) return { kind: "revoked" };
  return { ...result, checked };
}

function statusNotice(result) {
  if (!result) return null;
  const notice = (kind, mark, ...body) =>
    h("div", { class: `notice ${kind} mt-12`, tabindex: "-1", "data-k": "revoke-status", "data-revoke": result.kind }, icon(mark, "s"), h("div", { class: "grow" }, body));
  if (result.kind === "revoked") return notice("ok", "check", h("span", {}, t("projects.revoked")));
  if (result.kind === "rejected") return h("div", { class: "mt-12", tabindex: "-1", "data-k": "revoke-status", "data-revoke": "rejected" }, errorNotice(result.error));
  return notice(
    "warn",
    "alert",
    h("span", {}, t("projects.unknown")),
    h("span", {}, t(result.checked ? "projects.unknown.listed" : "projects.unknown.unchecked")),
    h("span", { class: "xs faint" }, t("error.code", { code: result.error.code })),
  );
}

function noteRow(project, source, result) {
  const key = keyOf(project.project_id, source.source_id);
  const name = lastPart(source.path);
  // The place is shown only when it says more than the folder of this card and the name.
  const folder = folderLabel(project.scope_root, source.path);
  const where = folder === null ? (source.path === name ? null : source.path) : folder === lastPart(project.scope_root) ? null : folder;
  // An uncertain send is not repeated against grants that were not read since.
  const unchecked = result?.kind === "unknown" && result.key === key && !result.checked;
  return h(
    "li",
    { class: "li set-row", "data-note": key },
    icon("file", "s"),
    h(
      "span",
      { class: "stack grow" },
      h("span", { class: "t wrap-any" }, name),
      where ? h("span", { class: "xs faint wrap-any", "data-where": "" }, where) : null,
      h("span", { class: "xs faint" }, t("welcome.id", { id: source.source_id })),
    ),
    h("span", { class: "tag ok" }, t("projects.granted")),
    h(
      "button",
      {
        class: "btn sm danger",
        type: "button",
        "data-k": `revoke:${key}`,
        "aria-label": t("projects.revoke.label", { name }),
        disabled: !attached() || Boolean(revocation.busy) || Boolean(store.loadError) || unchecked,
        onclick: () => revoke(project.project_id, source),
      },
      revocation.busy === key ? h("span", { class: "spin", "aria-hidden": "true" }) : icon("lock", "s"),
      t("projects.revoke"),
    ),
  );
}

function projectCard(project, result) {
  const notes = sourcesOf(project.project_id).filter((source) => source.grant_active);
  return h(
    "section",
    { class: "card list mt-12", "data-project": project.project_id },
    h(
      "div",
      { class: "li set-row" },
      h(
        "span",
        { class: "stack grow" },
        h("h2", { class: "h2 wrap-any" }, lastPart(project.scope_root) || project.project_id),
        h("span", { class: "xs faint wrap-any" }, project.scope_root),
        h("span", { class: "xs faint" }, t("welcome.id", { id: project.project_id })),
      ),
      h("span", { class: "tag" }, t("projects.read_only")),
    ),
    notes.length ? h("ul", { class: "clean list" }, notes.map((source) => noteRow(project, source, result))) : h("p", { class: "li hint", "data-empty": "notes" }, t("projects.no_notes")),
  );
}

export function projectsSection() {
  const result = outcome();
  const projects = store.projects;
  return [
    h("p", { class: "muted" }, t("projects.intro")),
    statusNotice(result),
    store.loadError ? h("div", { class: "mt-12" }, errorNotice(store.loadError, { k: "projects-error" })) : null,
    projects === null
      ? h("p", { class: "faint small mt-12" }, t("loading.generic"))
      : projects.length
        ? projects.map((project) => projectCard(project, result))
        : h("p", { class: "hint mt-12", "data-empty": "projects" }, t("projects.none")),
    h("div", { class: "actions mt-12" }, h("button", { class: "btn", type: "button", "data-k": "projects-refresh", disabled: !attached() || Boolean(revocation.busy), onclick: () => load() }, icon("refresh", "s"), t("projects.refresh"))),
  ];
}
