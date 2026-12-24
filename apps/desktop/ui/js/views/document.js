// One document: the exact revision page and the preview beside the Explorer (screen contract 4.9).
// A revision link carries the document ID, the revision and its digest, so it keeps its document
// when another document later takes the path. Editing is optimistic: a write names the parent
// revision it was based on, and a conflict keeps both versions until the owner chooses.

import { confirmDialog } from "../dialog.js";
import { announce, h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { sizeText } from "../format.js";
import { contentOf, collectionById, discardIntent, ensureRevision, files, filesSupported, filesWritable, forgetFileContent, loadCollections, loadContent, loadDocument, moreRevisions, retryHistory, runIntent, sendIntent } from "../files.js";
import { renderMarkdown } from "../markdown.js";
import { focusAfterRender, rerender } from "../render.js";
import { workspace } from "../workspace.js";
import { errorNotice, loadingView, notFoundView, title } from "./common.js";
import { copyButton } from "./report.js";
import { collectionName, docName, documentHref } from "./files.js";

/** The edit in progress: one at a time, for one document. */
const edit = { id: null, text: "", saving: false, error: null, conflict: null, unknown: null, copied: null, restoring: false, restoreError: null, restoreUnknown: null };

function resetEdit(id = null) {
  Object.assign(edit, { id, text: "", saving: false, error: null, conflict: null, unknown: null, copied: null, restoring: false, restoreError: null, restoreUnknown: null });
}

const known = (code) => {
  const text = t(`files.error.${code}`);
  return text === `files.error.${code}` ? null : text;
};

/** A typed refusal in words, with its code beside it. */
function refusal(error, k = "files-op-error") {
  const text = known(error.code);
  if (!text) return errorNotice(error, { k });
  return h("div", { class: "notice err", role: "alert", "data-error": error.code, "data-k": k }, icon("alert", "s"), h("div", { class: "grow" }, h("span", {}, text), h("span", { class: "xs faint" }, t("error.code", { code: error.code }))));
}

function creatorText(creator) {
  switch (creator?.kind) {
    case "user":
      return t("files.by.user");
    case "attempt":
      return t("files.by.attempt");
    case "external_edit":
      return t("files.by.external");
    case "backup_restore":
      return t("files.by.backup");
    default:
      return "—";
  }
}

/** The text of one exact revision, or the reason it cannot be shown. */
function contentBlock(documentId, revision, sha256) {
  const content = contentOf(documentId, revision);
  if (!content) {
    queueMicrotask(() => loadContent(documentId, revision, sha256));
    return h("div", { class: "skel mt-16", "aria-busy": "true" }, h("i"), h("i"), h("i"));
  }
  if (content.state === "loading") return h("div", { class: "skel mt-16", "aria-busy": "true" }, h("i"), h("i"), h("i"));
  if (content.state === "error") {
    const retry = h("button", { class: "btn sm", type: "button", "data-k": "content-retry", onclick: () => { delete files.content[`${documentId}@${revision}`]; rerender(); } }, t("action.retry"));
    const error = content.error;
    if (error.code === "workspace_unavailable") {
      return h("div", { class: "notice warn", "data-content": "workspace_unavailable" }, icon("alert", "s"), h("div", { class: "grow" }, h("span", {}, t("files.content.workspace_unavailable")), h("div", { class: "actions" }, h("a", { class: "btn sm", href: "#/settings/storage", "data-k": "files-open-storage" }, t("workspace.action.open_storage")), retry)));
    }
    return h("div", { "data-content": error.code }, refusal(error, "content-error"), h("div", { class: "actions mt-8" }, retry));
  }
  const body = renderMarkdown(content.text, { runId: null, reportRef: null, evidenceRefs: new Set(), copy: (url, k) => copyButton(url, k, t("copy.url")) });
  return h("div", { class: "md", "data-content": "ready", tabindex: "0", "aria-label": t("files.content") }, body);
}

/** The preview beside the Explorer list. It opens the head, by its exact digest. */
export function documentPreview(document) {
  if (document.redacted) return h("div", { class: "notice off", "data-redacted": "" }, icon("lock", "s"), h("span", { class: "grow" }, t("files.redacted.body")));
  return h(
    "div",
    { class: "stack gap-16" },
    h("div", { class: "row wrap" }, h("span", { class: "t grow wrap-any" }, docName(document)), h("a", { class: "btn sm", href: documentHref(document, document.head.revision, document.head.sha256), "data-k": "preview-open" }, t("files.open"))),
    h("span", { class: "xs faint" }, t("files.rev_line", { n: document.head.revision, time: dateTime(document.updated_at) })),
    contentBlock(document.document_id, document.head.revision, document.head.sha256),
  );
}

function sectionsBlock(revision) {
  const sections = revision?.sections;
  if (!sections?.length) return null;
  const mine = sections.filter((s) => s.author === "user").length;
  return h(
    "section",
    { class: "card pad", "aria-labelledby": "doc-authors", "data-section": "authorship" },
    h("h2", { class: "h2", id: "doc-authors" }, t("files.authorship")),
    h("p", { class: "hint" }, t("files.authorship.summary", { user: mine, agent: sections.length - mine })),
    h("ul", { class: "clean small" }, sections.map((section) => h("li", { class: "row", "data-author": section.author }, h("span", { class: `tag${section.author === "user" ? " ok" : ""}` }, t(`files.author.${section.author}`)), h("span", { class: "mono ell" }, section.anchor || t("files.preamble"))))),
  );
}

async function restore(document, revision, head) {
  if (edit.restoring) return;
  const choice = await confirmDialog({
    title: t("files.restore.title", { n: revision.revision }),
    body: [t("files.restore.body", { n: revision.revision, head: head.revision }), t("files.restore.effect")],
    actions: [
      { id: "cancel", label: t("workspace.action.cancel") },
      { id: "restore", label: t("files.restore.action"), kind: "primary" },
    ],
    restore: () => document.__opener?.() ?? null,
  });
  if (choice !== "restore") return;
  edit.restoring = true;
  edit.restoreError = null;
  edit.restoreUnknown = null;
  rerender();
  const result = await runIntent("document_restore", { document_id: document.document_id, revision: revision.revision, expected_parent: head.revision });
  edit.restoring = false;
  if (result.error) {
    edit.restoreError = result.error;
    if (result.error.code === "revision_conflict") loadDocument(document.document_id, { force: true });
  } else if (result.unknown) {
    edit.restoreUnknown = result;
  } else {
    forgetFileContent();
    await loadDocument(document.document_id, { force: true });
    announce(t("files.restored", { n: result.data.revision }));
    location.hash = documentHref(document, result.data.revision, result.data.sha256);
  }
  rerender();
}

function historyBlock(slot, document, shownRevision) {
  const head = document.head;
  return h(
    "section",
    { class: "card", "aria-labelledby": "doc-history", "data-section": "history" },
    h("h2", { class: "h2 pad-x", id: "doc-history" }, t("files.history"), h("span", { class: "tag ml-8" }, String(slot.revisions.length) + (slot.moreRevisions ? "+" : ""))),
    h(
      "ul",
      { class: "clean list" },
      slot.revisions.map((revision) => {
        const current = revision.revision === head.revision;
        return h(
          "li",
          { class: "li rev-row", "data-revision": String(revision.revision), "aria-current": revision.revision === shownRevision ? "true" : false },
          h(
            "span",
            { class: "stack grow" },
            h("span", { class: "t" }, t("files.revision", { n: revision.revision }), current ? h("span", { class: "tag ok ml-8" }, t("files.current")) : null, revision.restored_from ? h("span", { class: "tag ml-8" }, t("files.restored_from", { n: revision.restored_from })) : null),
            h("span", { class: "xs faint" }, `${creatorText(revision.creator)} · ${dateTime(revision.created_at)} · ${sizeText(revision.byte_length)}`),
          ),
          revision.redacted
            ? h("span", { class: "tag" }, icon("lock", "xs"), t("files.redacted"))
            : [
                revision.creator?.kind === "attempt" ? h("a", { class: "btn sm ghost", href: `#/chat/${revision.creator.run_id}`, "data-k": `rev-task-${revision.revision}` }, t("files.from_task")) : null,
                h("a", { class: "btn sm", href: documentHref(document, revision.revision, revision.sha256), "data-k": `rev-open-${revision.revision}` }, t("files.open")),
                current || !filesWritable()
                  ? null
                  : h("button", { class: "btn sm", type: "button", "data-k": `rev-restore-${revision.revision}`, disabled: edit.restoring || !canWrite(document), onclick: (event) => { document.__opener = () => event.currentTarget?.isConnected ? event.currentTarget : window.document.querySelector(`[data-k="rev-restore-${revision.revision}"]`); restore(document, revision, head); } }, icon("refresh", "xs"), t("files.restore.action")),
              ],
        );
      }),
    ),
    slot.revisionsError ? h("div", { class: "pad-x" }, h("div", { "data-history": "error" }, refusal({ code: "history_unavailable" }, "history-error")), h("div", { class: "actions mt-8" }, h("button", { class: "btn sm", type: "button", "data-k": "history-retry", onclick: () => (slot.moreRevisions ? (slot.revisionsError = null, moreRevisions(document.document_id)) : retryHistory(document.document_id)) }, t("action.retry")))) : null,
    slot.moreRevisions && !slot.revisionsError ? h("div", { class: "pad-x" }, h("button", { class: "btn sm", type: "button", "data-k": "rev-more", onclick: () => moreRevisions(document.document_id) }, t("files.more_revisions"))) : null,
  );
}

/** Writes need a ready folder and a collection that is not a read-only source. */
function canWrite(document) {
  const collection = collectionById(document.collection_id);
  return filesWritable() && Boolean(collection) && collection.kind !== "knowledge" && document.state === "active" && !document.redacted && workspace.status?.state === "ready";
}

async function save(document, head, text = edit.text) {
  if (edit.saving) return;
  edit.saving = true;
  edit.error = null;
  edit.unknown = null;
  rerender();
  const result = await runIntent("document_write", { document_id: document.document_id, expected_parent: head.revision, text });
  edit.saving = false;
  if (result.error) {
    edit.error = result.error;
    if (result.error.code === "revision_conflict") {
      // Both versions stay: the text of the owner and the head that won.
      await loadDocument(document.document_id, { force: true });
      const fresh = files.docsById[document.document_id]?.document;
      edit.conflict = { head: fresh?.head ?? null };
      if (fresh) await loadContent(document.document_id, fresh.head.revision, fresh.head.sha256);
      focusAfterRender("conflict-title");
    }
  } else if (result.unknown) {
    edit.unknown = result;
  } else {
    await finished(document, result.data);
    return;
  }
  rerender();
}

async function finished(document, receipt) {
  forgetFileContent();
  await loadDocument(document.document_id, { force: true });
  resetEdit();
  announce(t("files.saved", { n: receipt.revision }));
  location.hash = documentHref(document, receipt.revision, receipt.sha256);
  rerender();
}

/** Keep both: one new write on the head that won, holding the current text and then the owner's text under a marker. */
async function keepBoth(document) {
  const head = edit.conflict?.head;
  const theirs = head ? contentOf(document.document_id, head.revision) : null;
  if (!head || theirs?.state !== "ready") return;
  const combined = `${theirs.text.trimEnd()}\n\n${t("files.mine_marker")}\n\n${edit.text}`;
  edit.conflict = null;
  const fresh = files.docsById[document.document_id].document;
  await save(fresh, head, combined);
  if (!edit.error && !edit.unknown) announce(t("files.kept_both"));
}

async function useMine(document) {
  const head = edit.conflict?.head;
  if (!head) return;
  edit.conflict = null;
  edit.error = null;
  const fresh = files.docsById[document.document_id].document;
  await save(fresh, fresh.head);
}

function keepCurrent(document) {
  resetEdit();
  announce(t("files.kept_current"));
  focusAfterRender("doc-edit");
  location.hash = documentHref(document);
  rerender();
}

function conflictPanel(document) {
  const head = edit.conflict.head;
  const theirs = head ? contentOf(document.document_id, head.revision) : null;
  return h(
    "section",
    { class: "card pad conflict", role: "alertdialog", "aria-labelledby": "conflict-title", "data-conflict": "revision_conflict" },
    h("h2", { class: "h2", id: "conflict-title", tabindex: "-1", "data-k": "conflict-title" }, t("files.conflict.title")),
    h("p", {}, t("files.conflict.body", { n: head?.revision ?? "?" })),
    h(
      "div",
      { class: "two" },
      h("div", {}, h("h3", { class: "h3" }, t("files.conflict.mine")), h("pre", { class: "quote wrap-any", "data-version": "mine", tabindex: "0" }, edit.text)),
      h("div", {}, h("h3", { class: "h3" }, t("files.conflict.current")), h("pre", { class: "quote wrap-any", "data-version": "current", tabindex: "0" }, theirs?.state === "ready" ? theirs.text : t("loading.generic"))),
    ),
    h(
      "div",
      { class: "actions" },
      // Equal weight and nothing chosen for the owner.
      h("button", { class: "btn", type: "button", "data-k": "conflict-both", disabled: edit.saving || theirs?.state !== "ready", onclick: () => keepBoth(document) }, t("files.conflict.both")),
      h("button", { class: "btn", type: "button", "data-k": "conflict-mine", disabled: edit.saving, onclick: () => useMine(document) }, t("files.conflict.use_mine")),
      h("button", { class: "btn", type: "button", "data-k": "conflict-current", disabled: edit.saving, onclick: () => keepCurrent(document) }, t("files.conflict.keep_current")),
    ),
    h("p", { class: "hint" }, t("files.conflict.hint")),
  );
}

function editor(document, head, content) {
  if (edit.id !== document.document_id) {
    Object.assign(edit, { id: document.document_id, text: content.text, error: null, conflict: null, unknown: null });
  }
  return h(
    "div",
    { class: "stack gap-16", "data-editing": "" },
    edit.conflict ? conflictPanel(document) : null,
    h("textarea", { class: "goal editor", "data-k": "doc-text", "aria-label": t("files.edit.label"), value: edit.text, oninput: (event) => { edit.text = event.target.value; } }, edit.text),
    edit.error && !edit.conflict ? refusal(edit.error) : null,
    edit.unknown
      ? h("div", { class: "notice warn", "data-unknown": edit.unknown.unknown.code, role: "alert" }, icon("alert", "s"), h("div", { class: "grow" }, h("span", {}, t("workspace.unknown")), h("div", { class: "actions" }, h("button", { class: "btn sm", type: "button", "data-k": "doc-send-again", onclick: async () => { const again = edit.unknown; edit.unknown = null; const result = await sendIntent(again.intent); if (result.data) await finished(document, result.data); else if (result.error) { edit.error = result.error; rerender(); } else { edit.unknown = result; rerender(); } } }, t("workspace.action.send_again")), h("button", { class: "btn sm", type: "button", "data-k": "doc-discard", onclick: async () => { await discardIntent(edit.unknown.intent); edit.unknown = null; rerender(); } }, t("workspace.action.discard")))))
      : null,
    h(
      "div",
      { class: "actions" },
      h("button", { class: "btn primary", type: "button", "data-k": "doc-save", disabled: edit.saving || Boolean(edit.conflict), onclick: () => save(document, head) }, icon("check", "s"), t("files.save")),
      h("button", { class: "btn", type: "button", "data-k": "doc-cancel", disabled: edit.saving, onclick: () => { resetEdit(); focusAfterRender("doc-edit"); rerender(); } }, t("workspace.action.cancel")),
      edit.saving ? h("span", { class: "status-line" }, h("span", { class: "spin", "aria-hidden": "true" }), t("workspace.working")) : null,
    ),
  );
}

/** `#/files/doc/:documentId` and `#/files/doc/:documentId/:revision?sha=`. */
export function documentView(route) {
  if (!filesSupported()) return notFoundView();
  const id = route.parts[2];
  const revisionParam = route.parts[3] ?? null;
  if (!id || route.parts.length > 4 || (revisionParam !== null && !/^[1-9][0-9]{0,8}$/.test(revisionParam))) return notFoundView();
  const sha = new URLSearchParams(route.hash.split("?")[1] ?? "").get("sha");
  const slot = files.docsById[id];
  if (!files.collections && !files.collectionsError) queueMicrotask(loadCollections);
  if (!slot?.document && !slot?.error) {
    queueMicrotask(() => loadDocument(id));
    return loadingView(t("loading.generic"));
  }
  if (slot.error) {
    return h("div", { class: "page narrow", "data-state": "error", "data-error": slot.error.code }, h("a", { class: "btn sm ghost backlink", href: "#/files", "data-k": "files-back", "aria-label": t("files.back") }, icon("back", "xs")), title(t("files.title")), refusal(slot.error, "doc-error"));
  }
  const document = slot.document;
  const head = document.head;
  const number = revisionParam ? Number(revisionParam) : head.revision;
  const record = slot.revisions.find((revision) => revision.revision === number) ?? null;
  // An exact link needs its recorded digest before any content is asked for, wherever it sits in the history.
  if (revisionParam && !record) {
    if (slot.moreRevisions && !slot.resolving && !slot.revisionsError) queueMicrotask(() => ensureRevision(id, number));
    if (slot.moreRevisions && !slot.revisionsError) return loadingView(t("loading.generic"));
    const back = h("a", { class: "btn sm ghost backlink", href: documentHref(document), "data-k": "files-back", "aria-label": t("files.back") }, icon("back", "xs"));
    // The history could not be read, so nothing is known about this revision. That is not the same as a history that ends before it.
    if (slot.revisionsError) {
      const again = h("button", { class: "btn sm", type: "button", "data-k": "history-retry", onclick: () => (slot.moreRevisions ? (slot.revisionsError = null, ensureRevision(id, number)) : retryHistory(id)) }, t("action.retry"));
      return h("div", { class: "page narrow", "data-state": "error", "data-error": "history_unavailable" }, back, title(docName(document)), refusal({ code: "history_unavailable" }, "doc-error"), h("div", { class: "actions mt-8" }, again));
    }
    return h("div", { class: "page narrow", "data-state": "error", "data-error": "revision_missing" }, back, title(docName(document)), refusal({ code: "revision_missing" }, "doc-error"), h("div", { class: "actions mt-8" }, h("a", { class: "btn sm", href: documentHref(document), "data-k": "open-current" }, t("files.open_current"))));
  }
  const expected = sha ?? (number === head.revision ? head.sha256 : record?.sha256);
  const older = number !== head.revision;
  const collection = collectionById(document.collection_id);
  const content = contentOf(id, number);
  const writable = canWrite(document) && !older;
  const editing = edit.id === id && (edit.text !== "" || edit.conflict || edit.saving) && !older;
  const exactLink = `${location.origin}${location.pathname}${documentHref(document, number, expected)}`;
  // A digest in the link that differs from the recorded one is shown, never opened.
  const mismatch = record && sha && record.sha256 !== sha;
  return h(
    "div",
    { class: "page", "data-state": "ready", "data-files": "document", "data-document": id, "data-revision": String(number), "data-exact": String(Boolean(revisionParam)) },
    h("a", { class: "btn sm ghost backlink", href: collection ? `#/files/c/${collection.collection_id}` : "#/files", "data-k": "files-back", "aria-label": t("files.back") }, icon("back", "xs")),
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(document.redacted ? t("files.redacted") : docName(document)), collection ? h("p", { class: "sub" }, `${collectionName(collection)}${document.path ? ` · ${document.path}` : ""}`) : null)),
    document.state === "trashed" ? h("div", { class: "notice off", "data-trashed": "" }, icon("info", "s"), h("span", { class: "grow" }, t("files.trashed"))) : null,
    older ? h("div", { class: "notice info", "data-older": "" }, icon("info", "s"), h("div", { class: "grow" }, h("span", {}, t("files.older", { n: number, head: head.revision })), h("div", { class: "actions" }, h("a", { class: "btn sm", href: documentHref(document), "data-k": "open-current" }, t("files.open_current"))))) : null,
    document.redacted ? h("div", { class: "notice off", "data-redacted": "" }, icon("lock", "s"), h("span", { class: "grow" }, t("files.redacted.body"))) : null,
    mismatch ? h("div", { class: "notice err", "data-error": "revision_mismatch", role: "alert" }, icon("alert", "s"), h("div", { class: "grow" }, h("span", {}, known("revision_mismatch")), h("span", { class: "xs faint" }, t("error.code", { code: "revision_mismatch" })))) : null,
    h(
      "div",
      { class: "row wrap" },
      h("span", { class: "tag" }, t("files.revision", { n: number })),
      record ? h("span", { class: "xs faint" }, `${creatorText(record.creator)} · ${dateTime(record.created_at)}`) : null,
      h("span", { class: "grow" }),
      copyButton(exactLink, "doc-copy-link", t("copy.link")),
      writable && content?.state === "ready" && !editing
        ? h("button", { class: "btn", type: "button", "data-k": "doc-edit", onclick: () => { edit.id = null; Object.assign(edit, { id: id, text: content.text || " ", error: null }); rerender(); focusAfterRender("doc-text"); } }, icon("file", "s"), t("files.edit"))
        : null,
    ),
    document.redacted || mismatch ? null : editing ? editor(document, head, content ?? { text: "" }) : contentBlock(id, number, expected),
    edit.restoreError ? refusal(edit.restoreError, "restore-error") : null,
    edit.restoreUnknown ? h("div", { class: "notice warn", "data-unknown": "restore" }, icon("alert", "s"), h("div", { class: "grow" }, h("span", {}, t("workspace.unknown")), h("div", { class: "actions" }, h("button", { class: "btn sm", type: "button", "data-k": "restore-send-again", onclick: async () => { const again = edit.restoreUnknown; edit.restoreUnknown = null; const result = await sendIntent(again.intent); if (result.data) { forgetFileContent(); await loadDocument(id, { force: true }); location.hash = documentHref(document, result.data.revision, result.data.sha256); } else if (result.error) edit.restoreError = result.error; else edit.restoreUnknown = result; rerender(); } }, t("workspace.action.send_again")), h("button", { class: "btn sm", type: "button", "data-k": "restore-discard", onclick: async () => { await discardIntent(edit.restoreUnknown.intent); edit.restoreUnknown = null; rerender(); } }, t("workspace.action.discard"))))) : null,
    h("div", { class: "card-grid mt-24" }, document.redacted ? null : sectionsBlock(record ?? slot.revisions.find((r) => r.revision === head.revision)), historyBlock(slot, document, number)),
  );
}
