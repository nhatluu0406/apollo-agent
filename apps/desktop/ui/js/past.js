// The attempts that History has loaded (screen contract 4.5, bridge contract 4.5). Entry, focus and
// Refresh read the first page again and later pages load only on Load more. The rows stay in memory
// for the command palette, so a lost grant takes their labels at once and the loaded pages are then
// read again under the current authority.

import { bridge, BridgeError } from "./bridge.js";
import { focusAfterRender, rerender } from "./render.js";
import { attached, load, onRevocation, revocationObserved, seeSummaries, sourcesOf, store, withoutLabels } from "./state.js";

export const PAGE_SIZE = 20;
/** The state filters, in the order shown. */
export const GROUPS = {
  all: null,
  active: ["queued", "running", "verifying"],
  needs_you: ["waiting_for_input"],
  succeeded: ["succeeded"],
  not_completed: ["failed", "cancelled", "interrupted"],
};

const empty = (group) => ({ group, items: [], cursor: null, hasMore: false, loaded: false, loading: false, error: null, g: null });
let list = empty("all");
/** Bumped by each read and by anything that makes one in flight stale. */
let token = 0;
/** A lost grant was observed: the next read covers every loaded page. */
let walkAll = false;
let queued = false;

/** Nothing of one profile is kept for another. */
export function forgetHistory() {
  token += 1;
  walkAll = false;
  list = empty("all");
}

export function historyRows() {
  return list.items;
}

/** `text` without case and marks, so "lưu trữ" is found by "luu tru". */
export function fold(text) {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/[đĐ]/g, "d")
    .toLowerCase();
}

/** The folder name of the run's project, or the ID of a project that is not listed. */
export function projectName(run) {
  const project = (store.projects ?? []).find((item) => item.project_id === run.project_id);
  const parts = (project?.scope_root ?? "").split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? run.project_id ?? "";
}

/** The rows whose goal or project name holds `query`. A row without labels matches nothing. */
export function search(rows, query) {
  const needle = fold(query.trim());
  if (!needle) return rows;
  return rows.filter((run) => [run.goal, run.project_id ? projectName(run) : null].some((text) => text && fold(text).includes(needle)));
}

/** The list for `group`, read on a new filter and on each runner generation. */
export function useHistory(group) {
  if (group !== list.group) {
    token += 1;
    walkAll = false;
    list = empty(group);
  }
  if (attached() && list.g !== store.attach.g) queueRefresh();
  return list;
}

export function queueRefresh() {
  if (queued) return;
  queued = true;
  queueMicrotask(() => {
    queued = false;
    refreshHistory();
  });
}

/** Read the grants and the first page again. `asked` shows that the read is in flight. */
export async function refreshHistory(asked = false) {
  if (!attached()) return;
  const target = list;
  target.g = store.attach.g;
  // A revocation may touch only rows of later pages; the grants show it.
  await load();
  if (target !== list) return;
  if (staleLabels()) revocationObserved();
  else await read(asked);
}

/** Whether a cached label names a project or note that is no longer granted. */
function staleLabels() {
  if (store.loadError || store.projects === null) return false;
  return list.items.some((run) => {
    if (!run.project_id) return false;
    if (!store.projects.some((project) => project.project_id === run.project_id)) return true;
    const granted = new Set(sourcesOf(run.project_id).filter((source) => source.grant_active).map((source) => source.source_id));
    return (run.submitted_source_ids ?? []).some((id) => !granted.has(id));
  });
}

async function page(group, cursor) {
  const args = { limit: PAGE_SIZE };
  if (GROUPS[group]) args.state = GROUPS[group];
  if (cursor) args.cursor = cursor;
  return bridge.runSummariesQuery(args);
}

/** Whether a read that started as `mine` on `target` may still be applied. */
function current(mine, target, answer) {
  return mine === token && target === list && attached() && (!answer || answer.g === store.attach.g);
}

const snapshot = (target) => JSON.stringify([target.items, target.hasMore, target.loaded, target.error?.code ?? null]);

async function read(asked = false) {
  if (!attached()) return;
  const mine = (token += 1);
  const target = list;
  const before = snapshot(target);
  target.loading = true;
  if (asked) rerender();
  try {
    const all = walkAll;
    const wanted = all ? Math.max(target.items.length, PAGE_SIZE) : PAGE_SIZE;
    const items = [];
    let data;
    let cursor = null;
    do {
      const answer = await page(target.group, cursor);
      if (!current(mine, target, answer)) return;
      data = answer.data;
      seeSummaries(data.items);
      // The page showed a revocation that no row had shown before: start over.
      if (!current(mine, target)) return;
      items.push(...data.items);
      cursor = data.next_cursor ?? null;
    } while (all && data.has_more && items.length < wanted);
    merge(target, items, cursor, data.has_more, all);
    walkAll = false;
    target.loaded = true;
    target.error = null;
  } catch (error) {
    if (!current(mine, target)) return;
    target.error = error instanceof BridgeError ? error : new BridgeError(null);
  }
  target.loading = false;
  if (asked || snapshot(target) !== before) rerender();
}

/**
 * A first page keeps the later pages only when its last row is among them, so that no attempt can be
 * missing between the two. Rows above that one that it does not name left the filter.
 */
function merge(target, items, cursor, hasMore, replace) {
  const last = items.at(-1)?.run_id;
  const at = replace || !hasMore ? -1 : target.items.findIndex((run) => run.run_id === last);
  const named = new Set(items.map((run) => run.run_id));
  const tail = at < 0 ? [] : target.items.slice(at + 1).filter((run) => !named.has(run.run_id));
  target.items = [...items, ...tail];
  if (!tail.length) {
    target.cursor = cursor;
    target.hasMore = hasMore;
  }
}

export async function loadMore() {
  if (!attached() || list.loading || !list.hasMore) return;
  const mine = (token += 1);
  const target = list;
  target.loading = true;
  target.error = null;
  rerender();
  try {
    const answer = await page(target.group, target.cursor);
    if (!current(mine, target, answer)) return;
    seeSummaries(answer.data.items);
    if (!current(mine, target)) return;
    const known = new Set(target.items.map((run) => run.run_id));
    const added = answer.data.items.filter((run) => !known.has(run.run_id));
    target.items = [...target.items, ...added];
    target.cursor = answer.data.next_cursor ?? null;
    target.hasMore = answer.data.has_more;
    // The button goes with the last page: focus moves to the first row it added.
    if (!target.hasMore && added.length && document.activeElement?.dataset?.k === "history-more") focusAfterRender(`history-${added[0].run_id}`);
  } catch (error) {
    if (!current(mine, target)) return;
    target.error = error instanceof BridgeError ? error : new BridgeError(null);
  }
  target.loading = false;
  rerender();
}

onRevocation(() => {
  if (!list.items.length && !list.loading) return;
  token += 1;
  walkAll = true;
  list.loading = false;
  list.items = list.items.map((run) => {
    const { pending_decision, ...kept } = withoutLabels(run);
    return kept;
  });
  queueMicrotask(() => {
    rerender();
    read();
  });
});
