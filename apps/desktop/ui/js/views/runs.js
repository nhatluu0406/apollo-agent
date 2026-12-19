// Run state presentation shared by Home and the attempt view (screen contract section 3).

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";

const STATE_TONE = {
  queued: ["run", null],
  running: ["run", null],
  verifying: ["run", null],
  waiting_for_input: ["warn", "info"],
  succeeded: ["ok", "check"],
  failed: ["err", "x"],
  cancelled: ["off", "stop"],
  interrupted: ["warn", "alert"],
};
const TERMINAL = ["succeeded", "failed", "cancelled", "interrupted"];

/**
 * State text with an icon, never colour alone. An unknown state shows its code. `focus` makes the
 * chip the place that focus returns to after Stop.
 */
export function stateChip(run, { focus = false } = {}) {
  const stopping = run.cancel_requested && !TERMINAL.includes(run.state);
  const known = stopping || run.state in STATE_TONE;
  // A waiting attempt without its goal lost a grant: no decision can be answered, only Stop.
  const lost = !stopping && run.state === "waiting_for_input" && (run.goal === undefined || run.goal === null);
  const [tone, glyph] = stopping ? ["warn", "stop"] : lost ? ["off", "lock"] : STATE_TONE[run.state] ?? ["off", "info"];
  return h(
    "span",
    { class: `st ${tone}`, "data-run-state": stopping ? "stopping" : run.state, tabindex: focus ? "-1" : false, "data-k": focus ? "state-chip" : false },
    glyph ? icon(glyph) : h("span", { class: "spin", "aria-hidden": "true" }),
    known ? t(`run.${stopping ? "stopping" : lost ? "waiting_revoked" : run.state}`) : run.state,
  );
}
