// The reviewed report choice of the composer (workflows contract 2, WF1.2). A plain request is a
// reviewed report; comparison is an explicit choice (WF1.2b). The runner lists the profiles, and admission checks every one of them again on send:
// what the composer marks eligible only spares the owner a request that would be refused.

import { bridge, BridgeError } from "./bridge.js";
import { rerender } from "./render.js";
import { attached, onProfileChange, store } from "./state.js";

/** Most notes one reviewed report reads (workflows contract 2). */
export const REPORT_MAX_SOURCES = 8;
/** The report name, a `RelPath` in the project's `reports` collection that ends in `.md`. */
const PATH_MAX = 240;

/** `profiles` is the last list read for the attached profile, `error` the last failed read. */
export const reportUi = { profiles: null, error: null, loading: false, of: null };

export function reportAvailable() {
  return attached() && store.attach?.features?.reviewed_report === true;
}

/** The attached profile and runner generation that a list belongs to. */
function listKey() {
  return attached() ? `${store.attach.profile_id}:${store.attach.g}` : null;
}

/** The list read for the runner attached now, or `null`: another runner's list is never shown. */
export function shownProfiles() {
  return reportUi.of !== null && reportUi.of === listKey() ? reportUi.profiles : null;
}

/** Whether the list on screen belongs to another runner generation or was never read. */
export function profilesStale() {
  return listKey() !== null && reportUi.of !== listKey() && !reportUi.loading;
}

let pending = null;

/**
 * Read the profile list once per attached runner generation, or again when `force` is set. A forced
 * read that meets one in flight waits for it and then reads again, so Send sees the list as it is.
 * Resolves true only when the list on screen was read from this runner generation without error,
 * so Send refuses rather than trust a cached list after a failed recheck.
 */
export async function loadProfiles(force = false) {
  if (pending) {
    await pending;
    if (!force) return fresh(listKey());
  }
  const of = listKey();
  if (!of) return false;
  if (pending) {
    await pending;
    return fresh(of);
  }
  if (!force && reportUi.of === of && reportUi.profiles) return fresh(of);
  reportUi.loading = true;
  pending = (async () => {
    try {
      const items = (await bridge.profilesList()).data.items;
      reportUi.profiles = Array.isArray(items) ? items : [];
      reportUi.error = null;
    } catch (error) {
      reportUi.error = error instanceof BridgeError ? error : new BridgeError(null);
      if (reportUi.of !== of) reportUi.profiles = null;
    } finally {
      reportUi.of = of;
      reportUi.loading = false;
    }
  })();
  try {
    await pending;
  } finally {
    pending = null;
  }
  return fresh(of);
}

function fresh(of) {
  return of !== null && reportUi.of === of && !reportUi.error && Array.isArray(reportUi.profiles);
}

/**
 * When the window gains focus, read a list that is on screen again: a profile checked or turned on
 * from the CLI meanwhile becomes choosable without leaving the composer.
 */
export async function refreshProfiles() {
  if (!reportUi.profiles) return;
  await loadProfiles(true);
  rerender();
}

export function profileById(id) {
  return shownProfiles()?.find((item) => item.profile.profile_id === id) ?? null;
}

/**
 * Why a profile cannot take a step, or `null`. A token-metered cloud profile needs a cost limit,
 * which this composer does not set, so it stays with the CLI. A profile without a fresh readiness
 * check, or whose fresh check shows a blocker (`blocked`, execution 1.3a), would be refused at
 * admission.
 */
export function ineligible(item, other) {
  const { profile } = item;
  if (!profile.enabled) return "disabled";
  if (profile.tool_policy !== "disabled") return "tools";
  if (profile.adapter_kind.startsWith("cloud:")) return "metered";
  if (item.readiness_state !== "fresh") return "readiness";
  if (item.blocked) return "blocked";
  if (other && other === profile.profile_id) return "same";
  return null;
}

/** The agent setup action in flight, its last refusal and the last check of each profile. */
export const agentsUi = { busy: false, error: null, checked: {} };
onProfileChange(() => {
  Object.assign(agentsUi, { busy: false, error: null, checked: {} });
});

/** Enabled CLI profiles whose stored check is stale or shows a blocker. */
function unusableAgents() {
  return (shownProfiles() ?? []).filter((item) => item.profile.enabled && item.profile.adapter_kind.startsWith("cli:") && (item.readiness_state !== "fresh" || item.blocked));
}

/**
 * Why the listed agents cannot take a step yet, from the runner's own blocker codes: `not_installed`
 * (the last check found no CLI), `unqualified` (this CLI version or its controls are not
 * qualified, so Apollo sends it nothing) or `sign_in`. Null when nothing is blocked.
 */
export function agentsReason() {
  const items = unusableAgents();
  if (!items.length) return null;
  if (items.some((item) => agentsUi.checked[item.profile.profile_id]?.capability_state === "not_installed")) return "not_installed";
  if (items.some((item) => item.blocked === "control_unverified" || item.blocked === "capability_unavailable")) return "unqualified";
  return "sign_in";
}

async function runAgents(action) {
  if (agentsUi.busy) return;
  agentsUi.busy = true;
  agentsUi.error = null;
  rerender();
  try {
    const result = await action();
    for (const item of result?.data?.profiles ?? []) agentsUi.checked[item.profile_id] = item;
  } catch (error) {
    agentsUi.error = error instanceof BridgeError ? error : new BridgeError(null);
  } finally {
    agentsUi.busy = false;
    await loadProfiles(true);
    rerender();
  }
}

/** WF1.2c: create the missing Codex Writer and Reviewer for `projectId` and check both. */
export function setupAgents(projectId) {
  return runAgents(() => bridge.agentsSetup(projectId));
}

/** Check every listed profile that is not fresh again. */
export function checkAgents() {
  const ids = unusableAgents().map((item) => item.profile.profile_id).slice(0, 8);
  if (!ids.length) return loadProfiles(true).then(rerender);
  return runAgents(() => bridge.profilesCheck(ids));
}

/** A report name the runner accepts: a relative path with `/` separators that ends in `.md`. */
export function reportPathError(path) {
  if (!path) return "empty";
  if (path.length > PATH_MAX || !/\.md$/i.test(path) || /^[/\\]|\\|\/\/|(^|\/)\.\.?(\/|$)|[<>:"|?*\u0000-\u001f]/.test(path)) return "invalid";
  return null;
}

/**
 * A report name made from the request: lowercase words joined by `-`, without accents, at most 48
 * characters, so the owner need not name the file. An edited name wins.
 */
export function defaultReportPath(goal) {
  const slug = (goal ?? "")
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d")
    .replace(/Đ/g, "D")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48)
    .replace(/-+$/g, "");
  return `${slug || "report"}.md`;
}

export function effectiveReportPath(draft) {
  return draft.reportPath || defaultReportPath(draft.goal);
}

/**
 * The Writer and Reviewer to preselect, or `null` when the choice is not obvious: a profile labelled
 * Writer and one labelled Reviewer, or exactly two eligible profiles in list order. Chosen ones stay.
 */
export function defaultRoles(items, writer, reviewer) {
  const eligible = items.filter((item) => !ineligible(item, null)).map((item) => item.profile);
  if (eligible.length < 2) return null;
  const labelled = (pattern) => {
    const found = eligible.filter((p) => pattern.test(p.role_label ?? "") || pattern.test(p.profile_id));
    return found.length === 1 ? found[0].profile_id : null;
  };
  const w = writer ?? labelled(/writ/i);
  const r = reviewer ?? labelled(/review/i);
  if (w && r && w !== r) return { writer: w, reviewer: r };
  if (eligible.length === 2) {
    const [a, b] = eligible.map((p) => p.profile_id);
    const first = w ?? (r === a ? b : a);
    return { writer: first, reviewer: r ?? (first === a ? b : a) };
  }
  return null;
}

/** The Writer and Reviewer selections with their current revisions, or a reason to refuse. */
export function reportSelection(draft) {
  const writer = draft.writer ? profileById(draft.writer) : null;
  const reviewer = draft.reviewer ? profileById(draft.reviewer) : null;
  if (!writer || !reviewer) return { error: "profiles" };
  if (ineligible(writer, null) || ineligible(reviewer, draft.writer)) return { error: "profiles" };
  const path = effectiveReportPath(draft);
  if (reportPathError(path)) return { error: "path" };
  return {
    workflow: {
      writer: { profile_id: writer.profile.profile_id, profile_revision: writer.profile.profile_revision },
      reviewer: { profile_id: reviewer.profile.profile_id, profile_revision: reviewer.profile.profile_revision },
      report: { path },
      spend: { max_cost_micros_usd: null, max_total_tokens: null, max_requests: 2 },
    },
  };
}
