// Owner-facing copy for wire codes (screen contract G6). The catalog covers the codes that the
// deterministic workflow emits. The wire vocabulary is open, so any other code gets a neutral
// sentence with the code beside it.

import { REPORT_REASONS } from "./copy/report.js";
import { t } from "./i18n.js";

export const REASONS = [
  "check_failed",
  "decision_denied",
  "decision_expired",
  "grant_revoked",
  "input_unavailable",
  "internal_error",
  "reconciliation_required",
  "scope_escape",
  "service_restarted",
  "source_replaced",
  "stop_requested",
  ...REPORT_REASONS,
];

export const CHECKS = ["pinned_revisions_valid", "citation_resolves", "report_structure_valid", "comparison_claims_valid", "staged_digest_matches"];

export function reasonText(code) {
  return t(REASONS.includes(code) ? `reason.${code}` : "reason.unknown");
}

export function checkText(code) {
  return t(CHECKS.includes(code) ? `check.${code}` : "check.unknown");
}

/** One durable event as a short sentence. */
export function eventText(event) {
  switch (event.type) {
    case "admitted":
    case "cancel_requested":
    case "decision_requested":
    case "decision_resolved":
      return t(`event.${event.type}`);
    case "state_changed":
      if (event.state === "running" || event.state === "verifying") return t(`event.${event.state}`);
      return t("event.unknown", { code: `${event.type} ${event.state}` });
    case "settled":
      return t("event.settled");
    default:
      return t("event.unknown", { code: event.type });
  }
}
