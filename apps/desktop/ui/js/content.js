// The report or evidence bytes on screen (screen contract 4.6). The service authorizes every read,
// so nothing is kept for later: the bytes live only while their route is shown and are read again
// on each entry, on focus and on each runner generation. A read is applied only if it still belongs
// to what is shown; a revocation drops the bytes and every read that started before it.

import { bridge, BridgeError } from "./bridge.js";
import { rerender } from "./render.js";
import { attached, revocationObserved, store } from "./state.js";

const MEDIA_TYPE = "text/markdown; charset=utf-8";
/** Evidence may also be a check input such as a reviewed report verdict, shown as raw text lines. */
const EVIDENCE_TYPES = [MEDIA_TYPE, "application/json"];
/** Codes after which the bytes must not stay on screen, and the state each one shows. */
const EVICTING = { grant_revoked: "denied", evidence_unavailable: "unavailable", not_found: "not_found", invalid_request: "not_found" };

/**
 * The content on screen, one per slot. A page has one (`page`); Chat has the report preview
 * (`preview`) and the workspace panel's active tab (`panel`). Nothing is kept for a tab that is not
 * shown.
 */
const slots = new Map();

/** Forget the bytes of one slot, or of every slot, so that no read in flight can bring them back. */
export function forgetContent(slot) {
  for (const name of slot ? [slot] : [...slots.keys()]) {
    const target = slots.get(name);
    if (target) target.token += 1;
    slots.delete(name);
  }
}

/** Read the shown content again, for example when the window gains focus. */
export function refreshContent() {
  if (!attached()) return;
  for (const target of slots.values()) read(target);
}

/**
 * The content of `ref` (`{ref_id, sha256}` from the attempt summary) on the route `kind`.
 * `hidden` is true when the summary withholds the goal: authority changed, so what was shown goes.
 */
export function useContent(runId, kind, ref, hidden, slot = "page") {
  const resource = `${kind}/${runId}/${ref.ref_id}/${ref.sha256}`;
  const g = attached() ? store.attach.g : null;
  let shown = slots.get(slot);
  if (!shown || shown.resource !== resource) {
    forgetContent(slot);
    shown = { slot, resource, runId, kind, ref, token: 0, g: null, hidden, state: "loading", text: null, error: null, actual: null };
    slots.set(slot, shown);
  } else if (hidden && !shown.hidden) {
    // Revocation observed: nothing read before it may be shown. The runner answers again.
    evict(shown, "loading");
    const target = shown;
    if (attached()) queueMicrotask(() => read(target));
  }
  shown.hidden = hidden;
  // A lost runner keeps what was last seen. A new generation reads again.
  if (g !== null && shown.g !== g) {
    shown.g = g;
    const target = shown;
    queueMicrotask(() => read(target));
  }
  return shown;
}

function evict(target, state, error = null) {
  target.token += 1;
  target.text = null;
  target.actual = null;
  target.state = state;
  target.error = error;
}

async function read(target) {
  if (slots.get(target.slot) !== target) return;
  const token = (target.token += 1);
  const g = store.attach?.g;
  const current = () => slots.get(target.slot) === target && target.token === token;
  let answer;
  try {
    answer = await (target.kind === "report" ? bridge.artifactGet(target.runId, target.ref.ref_id) : bridge.evidenceGet(target.runId, target.ref.ref_id));
  } catch (error) {
    if (!current()) return;
    const known = error instanceof BridgeError ? error : new BridgeError(null);
    const state = EVICTING[known.code];
    if (state) evict(target, state, known);
    else {
      // A lost runner keeps the last bytes seen, with the error beside them.
      target.error = known;
      if (target.state === "loading") target.state = "error";
    }
    if (known.code === "grant_revoked") revocationObserved();
    rerender();
    return;
  }
  if (!current()) return;
  // An answer of an older runner generation is read again.
  if (answer.g !== g || store.attach?.g !== g) {
    if (attached()) queueMicrotask(() => read(target));
    return;
  }
  const checked = await verify(answer.data, target);
  if (!current()) return;
  const before = seen(target);
  target.error = null;
  if (checked.text === null) {
    evict(target, "integrity");
    target.actual = checked.actual;
  } else {
    target.state = "ready";
    target.text = checked.text;
    target.actual = checked.actual;
  }
  // A render replaces the controls, so a read that changes nothing on screen leaves them.
  if (seen(target) !== before) rerender();
}

/** What of the content is on screen. */
function seen(target) {
  return JSON.stringify([target.state, target.text, target.actual, target.error?.code ?? null]);
}

/**
 * The bytes only if they are what the attempt recorded: the same run, ref and digest, the media
 * type of the contract, valid base64 and UTF-8, and a SHA-256 that matches.
 */
async function verify(content, target) {
  const fail = (actual = null) => ({ text: null, actual });
  if (!content || content.run_id !== target.runId || content.ref_id !== target.ref.ref_id) return fail();
  const types = target.kind === "evidence" ? EVIDENCE_TYPES : [MEDIA_TYPE];
  if (content.sha256 !== target.ref.sha256 || !types.includes(content.media_type) || content.encoding !== "base64") return fail();
  let bytes;
  try {
    const binary = atob(content.bytes);
    bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));
  } catch {
    return fail();
  }
  let actual;
  try {
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    actual = Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
  } catch {
    return fail();
  }
  if (actual !== target.ref.sha256) return fail(actual);
  try {
    return { text: new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes), actual };
  } catch {
    return fail(actual);
  }
}
