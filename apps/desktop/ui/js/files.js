// Files state (documents contract sections 6 and 8): collections, the documents of one collection,
// one document with its history, and the bytes of one exact revision. Reads only. A write is an
// intent that carries the text and the parent the owner saw (screen contract 4.9).

import { bridge, BridgeError } from "./bridge.js";
import { rerender } from "./render.js";
import { attached, onProfileChange, store } from "./state.js";
import { workspaceSupported } from "./workspace.js";

export const files = {
  /** `Collection[]` or `null` before the first read. */
  collections: null,
  collectionsError: null,
  /** `collection_id` to `{items, complete, error}`. */
  docs: {},
  /** `document_id` to `{document, revisions, complete, error}`. */
  docsById: {},
  /** `${document_id}@${revision}` to `{state, text, error}`. */
  content: {},
};

const MAX_DOCS = 5000;

/** Files is shown read-only with `document_reads` (WF1.2d) and editable with `documents` (F1.3). */
export function filesSupported() {
  const features = store.attach?.features;
  return attached() && (features?.documents === true || features?.document_reads === true) && workspaceSupported();
}

/** Whether Files may offer edit and restore: only a runner that advertises `documents`. */
export function filesWritable() {
  return attached() && store.attach?.features?.documents === true;
}

onProfileChange(() => {
  files.collections = null;
  files.collectionsError = null;
  files.docs = {};
  files.docsById = {};
  files.content = {};
});

const asError = (error) => (error instanceof BridgeError ? error : new BridgeError(null));

export async function loadCollections() {
  if (!filesSupported()) return;
  try {
    files.collections = (await bridge.collectionsList()).data.items;
    files.collectionsError = null;
  } catch (error) {
    files.collectionsError = asError(error);
  }
  rerender();
}

/** Every document of a collection, page after page, so scoped search and sorting see all of them. */
export async function loadDocuments(collectionId, { force = false } = {}) {
  const slot = (files.docs[collectionId] ??= { items: [], complete: false, error: null, loading: false });
  if (slot.loading || (slot.complete && !force)) return;
  slot.loading = true;
  slot.error = null;
  if (force) Object.assign(slot, { items: [], complete: false });
  let cursor;
  try {
    for (;;) {
      const page = (await bridge.documentsList(collectionId, cursor)).data;
      slot.items.push(...page.items);
      if (!page.has_more || slot.items.length >= MAX_DOCS) {
        slot.complete = !page.has_more;
        slot.truncated = page.has_more;
        break;
      }
      cursor = page.next_cursor;
      // The first page shows at once.
      if (slot.items.length === page.items.length) rerender();
    }
  } catch (error) {
    slot.error = asError(error);
  }
  slot.loading = false;
  rerender();
}

export async function loadDocument(documentId, { force = false } = {}) {
  const slot = (files.docsById[documentId] ??= { document: null, revisions: [], error: null, loading: false, revisionsError: null });
  if (slot.loading || (slot.document && !force)) return;
  slot.loading = true;
  slot.error = null;
  try {
    slot.document = (await bridge.documentGet(documentId)).data;
  } catch (error) {
    slot.error = asError(error);
  }
  // A failed history read leaves the document readable and is reported on its own.
  if (slot.document) await readHistory(slot);
  slot.loading = false;
  rerender();
}

async function readHistory(slot) {
  slot.revisionsError = null;
  try {
    const history = (await bridge.revisionsList(slot.document.document_id)).data;
    slot.revisions = history.items;
    slot.moreRevisions = history.has_more ? history.next_cursor : null;
  } catch (error) {
    slot.revisions = [];
    slot.moreRevisions = null;
    slot.revisionsError = asError(error);
  }
}

/** Read the history again from its first page after a failure. */
export async function retryHistory(documentId) {
  const slot = files.docsById[documentId];
  if (!slot?.document || slot.loading) return;
  slot.loading = true;
  await readHistory(slot);
  slot.loading = false;
  rerender();
}

export async function moreRevisions(documentId) {
  const slot = files.docsById[documentId];
  if (!slot?.moreRevisions) return;
  try {
    const page = (await bridge.revisionsList(documentId, slot.moreRevisions)).data;
    slot.revisions.push(...page.items);
    slot.moreRevisions = page.has_more ? page.next_cursor : null;
  } catch (error) {
    slot.revisionsError = asError(error);
  }
  rerender();
}

/** Page through the history until `revision` is in it, or the history ends. An exact link needs its record first. */
export async function ensureRevision(documentId, revision) {
  const slot = files.docsById[documentId];
  if (!slot || slot.resolving) return;
  slot.resolving = true;
  slot.revisionsError = null;
  while (!slot.revisions.some((entry) => entry.revision === revision) && slot.moreRevisions && !slot.revisionsError) await moreRevisions(documentId);
  slot.resolving = false;
  rerender();
}

const keyOf = (documentId, revision) => `${documentId}@${revision}`;

export function contentOf(documentId, revision) {
  return files.content[keyOf(documentId, revision)] ?? null;
}

function decode(base64) {
  const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
}

/** Read one exact revision, with its digest, and keep the text only for the page that asked. */
export async function loadContent(documentId, revision, sha256) {
  const key = keyOf(documentId, revision);
  if (files.content[key]?.state === "loading") return;
  files.content[key] = { state: "loading" };
  try {
    const data = (await bridge.revisionContent(documentId, revision, sha256)).data;
    // The service answers for the digest that was asked for. Anything else is not shown.
    if (sha256 && data.sha256 !== sha256) throw new BridgeError({ code: "revision_mismatch" });
    files.content[key] = { state: "ready", text: decode(data.bytes), sha256: data.sha256 };
  } catch (error) {
    files.content[key] = { state: "error", error: asError(error) };
  }
  rerender();
}

/** Bytes are not kept after the page that showed them goes. */
export function forgetFileContent() {
  files.content = {};
}

export function collectionById(id) {
  return files.collections?.find((collection) => collection.collection_id === id) ?? null;
}

/** The name of a collection as the owner sees it. */
export function collectionLabelKey(collection) {
  if (collection.role === "reports") return "files.col.reports";
  if (collection.role === "documents") return "files.col.documents";
  return `files.col.${collection.role}`;
}

/**
 * Create an intent and send it once (bridge contract 4.4). Returns `{data}`, `{error}` for a
 * definite refusal, or `{unknown, intent}` when the result is uncertain. Nothing is sent again by
 * itself: `sendIntent` is the owner's explicit repeat.
 */
export async function runIntent(kind, payload) {
  let intent;
  try {
    intent = await bridge.intentCreate(kind, payload);
  } catch (error) {
    return { error: asError(error) };
  }
  return sendIntent(intent.intent_id);
}

export async function sendIntent(intentId) {
  let result;
  try {
    result = await bridge.intentSend(intentId);
  } catch (error) {
    return { error: asError(error) };
  }
  if (result.state === "settled") {
    await bridge.intentDiscard(intentId).catch(() => {});
    return { data: result.data };
  }
  if (result.state === "rejected") return { error: new BridgeError(result.error) };
  return { unknown: new BridgeError(result.error), intent: intentId };
}

export function discardIntent(intentId) {
  return bridge.intentDiscard(intentId).catch(() => {});
}
