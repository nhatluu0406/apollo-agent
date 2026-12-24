// Renderer state. The runner is authoritative for grants and IDs; this module only mirrors its
// answers and holds presentation state. Registration goes through bridge intents (contract 4.4):
// the bridge owns the idempotency key and never resends on its own.

import { bridge, BridgeError } from "./bridge.js";

const REGISTER_KINDS = new Set(["register_project", "register_source"]);

export const store = {
  /** Latest `AttachView`. */
  attach: null,
  /** When the runner last answered as attached. */
  lastSeen: null,
  /** `ProjectRecord[]` with active grants, or `null` before the first read. */
  projects: null,
  /** `project_id` to `SourceRecord[]`. */
  sources: {},
  /** Registration intents that are not settled: `ready` or `unknown`. */
  intents: [],
  /** Submit intents held by the bridge, or `null` before they were read. */
  submitIntents: null,
  /** Retry intents, likewise. */
  retryIntents: null,
  /** The last read failure, shown in place of data that could not load. */
  loadError: null,
  /** How many reads of the grants succeeded. */
  reads: 0,
  /** Waiting attempts that lost a grant: no decision can be answered, only Stop remains. */
  held: [],
};

const listeners = new Set();

export function onChange(listener) {
  listeners.add(listener);
}

export function changed() {
  listeners.forEach((listener) => listener());
}

export function attached() {
  return store.attach?.state === "attached";
}

const revocationListeners = new Set();
/** How many times a revocation was observed. A read that spans a change may carry old labels. */
let revocations = 0;
/** Attempts that were already seen without a goal. */
const hiddenRuns = new Set();

/** Run `listener` when a lost grant is observed, so cached labels of it go. */
export function onRevocation(listener) {
  revocationListeners.add(listener);
}

export function revocationCount() {
  return revocations;
}

export function revocationObserved() {
  revocations += 1;
  revocationListeners.forEach((listener) => listener());
}

/**
 * Every run summary that was read. The runner withholds the goal once a grant of the attempt is
 * gone, so the first sight of such an attempt is an observation of a revocation.
 */
export function seeSummaries(runs) {
  let fresh = false;
  for (const run of runs) {
    if ((run.goal === undefined || run.goal === null) && !hiddenRuns.has(run.run_id)) {
      hiddenRuns.add(run.run_id);
      fresh = true;
    }
  }
  if (fresh) revocationObserved();
}

/** `run` without the labels that need current read authority. */
export function withoutLabels(run) {
  const { goal, project_id, submitted_source_ids, ...kept } = run;
  return kept;
}

/** The granted projects and notes, as one key each. */
function grants(projects, sources) {
  return (projects ?? []).flatMap((project) => [
    project.project_id,
    ...(sources[project.project_id] ?? []).filter((source) => source.grant_active).map((source) => `${project.project_id}/${source.source_id}`),
  ]);
}

const profileListeners = new Set();

/** Run `listener` when the attached profile changes, so nothing of the old one stays. */
export function onProfileChange(listener) {
  profileListeners.add(listener);
}

/** The last profile that was attached. A view without a runner names none. */
let profile = null;

export function setAttach(view) {
  if (!view) return;
  const before = profile;
  profile = view.profile_id ?? profile;
  store.attach = view;
  if (view.state === "attached") store.lastSeen = new Date();
  // A different profile clears everything that belonged to the old one (contract 4.4, item 5).
  if (before && profile !== before) {
    store.projects = null;
    store.sources = {};
    store.intents = [];
    store.submitIntents = null;
    store.retryIntents = null;
    store.held = [];
    hiddenRuns.clear();
    profileListeners.forEach((listener) => listener());
  }
}

/** Only the newest read of the waiting attempts is applied. */
let heldSerial = 0;

/**
 * The service lists an attempt that lost a grant among neither the pending decisions nor the running
 * ones, so it is looked up by state. Returns whether the list changed.
 */
export async function readHeld() {
  if (!attached()) return false;
  const of = profile;
  const mine = (heldSerial += 1);
  let items;
  try {
    items = (await bridge.runSummariesQuery({ state: ["waiting_for_input"], limit: 100 })).data.items;
  } catch {
    // The last list stays. The banner already reports a lost runner.
    return false;
  }
  if (of !== profile || mine !== heldSerial) return false;
  const held = items.filter((run) => run.goal === undefined || run.goal === null).map(withoutLabels);
  const differs = JSON.stringify(held) !== JSON.stringify(store.held);
  store.held = held;
  seeSummaries(held);
  return differs;
}

/** The newest read of the grants. An older one in flight may predate a change, so it is dropped. */
let serial = 0;
let newest = null;

/**
 * Read projects, their sources and open registration intents. A `quiet` read renders only when the
 * answer differs, for a read that nothing on screen asked for.
 */
export function load({ quiet = false } = {}) {
  serial += 1;
  newest = readGrants(serial, quiet);
  return newest;
}

/** A revocation the runner confirmed: the note goes at once. Call `load` right after. */
export function dropSource(projectId, sourceId) {
  store.sources[projectId] = sourcesOf(projectId).filter((source) => source.source_id !== sourceId);
  revocationObserved();
}

async function readGrants(mine, quiet) {
  const of = profile;
  const seen = () => JSON.stringify([store.projects, store.sources, store.loadError?.code ?? null, store.intents, store.submitIntents, store.retryIntents]);
  let before;
  let heldChanged = false;
  try {
    const projects = (await bridge.projectsList()).data.projects;
    const sources = {};
    for (const project of projects) {
      sources[project.project_id] = (await bridge.sourcesList(project.project_id)).data.sources;
    }
    // Read with the grants, so Home knows whether it still has something to show.
    heldChanged = await readHeld();
    // A read that began on another profile is dropped, and this one is read instead.
    if (of !== profile) return load();
    if (mine !== serial) return newest;
    before = seen();
    const granted = new Set(grants(projects, sources));
    const lost = grants(store.projects, store.sources).some((key) => !granted.has(key));
    store.projects = projects;
    store.sources = sources;
    store.loadError = null;
    store.reads += 1;
    if (lost) revocationObserved();
  } catch (error) {
    if (of !== profile) return load();
    if (mine !== serial) return newest;
    before = seen();
    store.loadError = error instanceof BridgeError ? error : new BridgeError(null);
  }
  await loadIntents();
  if (!quiet || heldChanged || seen() !== before) changed();
}

export async function loadIntents() {
  const of = profile;
  try {
    const intents = await bridge.intentList();
    if (of !== profile) return;
    const settled = intents.filter((intent) => REGISTER_KINDS.has(intent.kind) && intent.state === "settled");
    // A settled registration is already reflected by the lists read above.
    for (const intent of settled) await bridge.intentDiscard(intent.intent_id).catch(() => {});
    if (of !== profile) return;
    store.intents = intents.filter((intent) => REGISTER_KINDS.has(intent.kind) && ["ready", "unknown"].includes(intent.state));
    store.submitIntents = intents.filter((intent) => intent.kind === "submit" || intent.kind === "submit_report");
    store.retryIntents = intents.filter((intent) => intent.kind === "retry");
  } catch {
    // Keep the last known intents. The banner already reports a lost runner.
  }
}

export function sourcesOf(projectId) {
  return store.sources[projectId] ?? [];
}

/** Setup is complete once an active project has at least one active note. */
export function setupComplete() {
  return (store.projects ?? []).some((project) => sourcesOf(project.project_id).length > 0);
}

/**
 * Create an intent and send it once.
 * Returns `{data}` when settled, `{error}` when definitely rejected and `{unknown}` otherwise.
 */
export async function register(kind, payload) {
  let intent;
  try {
    intent = await bridge.intentCreate(kind, payload);
  } catch (error) {
    return { error };
  }
  return send(intent.intent_id);
}

/** Send an existing intent: the first send, or the explicit replay of an uncertain one. */
export async function send(intentId) {
  let result;
  try {
    result = await bridge.intentSend(intentId);
  } catch (error) {
    // `intent_unknown`: the bridge no longer holds it, so nothing can be resent.
    await loadIntents();
    return { error };
  }
  if (result.state === "settled") {
    await bridge.intentDiscard(intentId).catch(() => {});
    store.intents = store.intents.filter((intent) => intent.intent_id !== intentId);
    return { data: result.data };
  }
  if (result.state === "rejected") {
    store.intents = store.intents.filter((intent) => intent.intent_id !== intentId);
    return { error: new BridgeError(result.error) };
  }
  await loadIntents();
  return { unknown: new BridgeError(result.error) };
}

export async function discard(intentId) {
  try {
    await bridge.intentDiscard(intentId);
  } finally {
    await loadIntents();
  }
}

/**
 * An `OpaqueId` (`[A-Za-z0-9._:-]{1,128}`, not `.` or `..`) derived from a display name.
 * Vietnamese letters lose their marks: "Tài liệu" becomes "tai-lieu".
 */
export function opaqueIdFrom(name, fallback) {
  const base = name
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d")
    .replace(/Đ/g, "D")
    .toLowerCase()
    .replace(/\.md$/i, "")
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "")
    .slice(0, 64);
  return base && base !== "." && base !== ".." ? base : fallback;
}

/** `base`, or `base-2`, `base-3`… when `taken` already holds it. */
export function unusedId(base, taken) {
  if (!taken.has(base)) return base;
  for (let n = 2; ; n += 1) {
    const candidate = `${base}-${n}`;
    if (!taken.has(candidate)) return candidate;
  }
}
