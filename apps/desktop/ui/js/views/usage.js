// Usage (`#/usage`) and Notifications (`#/notifications`). Usage separates actual, estimated and unknown
// figures: an unknown figure has no bar and never reads as zero. Notifications list what needs the owner
// and link to the exact record. Gate: X1.5 (usage), N1.1 and N1.3 (notifications).

import { h, icon } from "../dom.js";
import { dateTime, t } from "../i18n.js";
import { surfaceModel } from "../surfaces.js";
import { canAct, emptyState, frame, listPage, meter, perform, unavailableView } from "./kit.js";

export function usageView() {
  const model = surfaceModel("usage");
  if (!model) return unavailableView("nav.usage");
  const agents = model.agents ?? [];
  return listPage(t("nav.usage"), t("sf.usage.sub"), frame(model, { isEmpty: () => !agents.length, empty: emptyState("empty", "gauge", t("sf.usage.empty.title"), t("sf.usage.empty.body")), ready: () => h("div", { class: "stack gap-16" }, agents.map((agent) => h("section", { class: "card pad stack", "data-usage-agent": agent.id }, h("h2", { class: "h3" }, agent.name), (agent.rows ?? []).map((row) => usageRow(agent, row))))) }));
}

function usageRow(agent, row) {
  const key = `us-${agent.id}-${row.id}`;
  if (row.kind === "unknown") return h("div", { class: "row small", "data-usage": "unknown", "data-k": key }, h("span", { class: "grow" }, row.label), h("span", { class: "tag" }, t("sf.usage.unknown")), h("span", { class: "xs faint" }, t("sf.usage.unknown_why")));
  const percent = row.limit ? (row.used / row.limit) * 100 : 0;
  return h("div", { class: "stack", "data-usage": row.kind }, meter(row.label, percent, `${row.used} / ${row.limit} ${row.unit}`, key), h("span", { class: "xs faint" }, `${t(`sf.usage.${row.kind}`)}${row.resets ? ` · ${t("sf.usage.resets", { at: dateTime(row.resets) })}` : ""}`));
}

export function notificationsView() {
  const model = surfaceModel("notifications");
  if (!model) return unavailableView("nav.notifications");
  const items = model.items ?? [];
  return listPage(t("nav.notifications"), null, frame(model, { isEmpty: () => !items.length, empty: emptyState("empty", "bell", t("sf.notes.empty.title"), t("sf.notes.empty.body")), ready: () => h("ul", { class: "clean list card", "aria-label": t("nav.notifications") }, items.map((item) => h("li", { class: "li", "data-note": item.id, "data-unread": String(Boolean(item.unread)) }, icon(item.kind === "decision" ? "inbox" : item.kind === "quota" ? "gauge" : "bell", "s"), h("span", { class: "stack grow" }, h("a", { class: "t", href: item.href, "data-k": `nt-${item.id}`, onclick: () => (canAct(model, "read") ? perform(model, "read", { id: item.id }) : null) }, item.text), h("span", { class: "xs faint" }, `${t(`sf.notes.${item.kind}`)} · ${dateTime(item.at)}`)), item.unread ? h("span", { class: "tag ok" }, t("sf.notes.new")) : null))) }));
}

/** Unread count for the bell, or `null` when no source exists. */
export function unreadCount() {
  const model = surfaceModel("notifications");
  if (!model) return null;
  return (model.items ?? []).filter((item) => item.unread).length;
}
