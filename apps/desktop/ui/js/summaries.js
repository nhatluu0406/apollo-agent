// Run summaries for Home and the Inbox (bridge contract 4.5). The bridge polls the first pages of
// the visible surfaces and emits a page only when it changed, so entering a surface also reads once.

import { bridge, BridgeError } from "./bridge.js";
import { attached, store } from "./state.js";

/** The Home queries, matching the bridge's polled queries. */
const QUERIES = {
  inbox: { pending_decisions: true, limit: 20 },
  running: { state: ["queued", "running", "verifying"], limit: 20 },
  recent: { terminal_only: true, limit: 5 },
};
export const HOME_SURFACES = ["home_needs_you", "home_running", "home_recent"];

/** Per query: the last known page and the last read failure. */
export const summaries = {};
let profile = null;

function slot(query) {
  summaries[query] ??= { page: null, error: null, version: 0 };
  return summaries[query];
}

/** Pages never cross profiles. */
export function syncProfile() {
  const current = store.attach?.profile_id ?? null;
  if (current && profile && current !== profile) for (const query of Object.keys(summaries)) delete summaries[query];
  profile = current ?? profile;
}

/** A page from the bridge. Returns whether it belongs on screen. */
export function applySummaries(event) {
  if (!(event.query in QUERIES) || event.g < (store.attach?.g ?? 0)) return false;
  const target = slot(event.query);
  Object.assign(target, { page: event.data, error: null, version: target.version + 1 });
  return true;
}

export async function readSummaries(changed) {
  if (!attached()) return;
  await Promise.all(
    Object.entries(QUERIES).map(async ([query, args]) => {
      const target = slot(query);
      const before = target.version;
      let next;
      try {
        next = { page: (await bridge.runSummariesQuery(args)).data, error: null };
      } catch (error) {
        next = { error: error instanceof BridgeError ? error : new BridgeError(null) };
      }
      // A page that the bridge emitted during this read is newer.
      if (target.version === before) Object.assign(target, next);
    }),
  );
  changed();
}

/** Attempts of the Inbox page that wait for an answer. */
export function pendingDecisions() {
  return (summaries.inbox?.page?.items ?? []).filter((run) => run.pending_decision);
}

/** Drop a decision that the runner confirmed as answered, ahead of the next poll. */
export function settledDecision(decisionId) {
  const slot = summaries.inbox;
  if (!slot?.page) return;
  const items = slot.page.items.filter((run) => run.pending_decision?.decision_id !== decisionId);
  Object.assign(slot, { page: { ...slot.page, items }, version: slot.version + 1 });
}
