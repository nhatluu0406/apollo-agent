// The Files and Knowledge graphs. The list is the primary, accessible form: every node with its
// links, in reading order. The map draws the same nodes on a fixed layout, each node a link that
// Tab reaches. Focus by hops, the area filter and the Evidence lens apply to both forms. Nodes are
// `{id, label, group, href, evidence}` and edges `{from, to}`.

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { rerender } from "../render.js";
import { emptyState, svg } from "./kit.js";

const view = {}; // per graph key: {mode, groups, focus, evidence}
const state = (key) => (view[key] ??= { mode: "list", hidden: new Set(), focus: null, hops: 1, evidence: false });

const SIZE = 560;

/** Nodes within `hops` of `start`, over links in either direction. */
function near(edges, start, hops) {
  const seen = new Set([start]);
  let edge = [start];
  for (let step = 0; step < hops; step += 1) {
    const next = [];
    for (const link of edges) {
      if (edge.includes(link.from) && !seen.has(link.to)) (seen.add(link.to), next.push(link.to));
      if (edge.includes(link.to) && !seen.has(link.from)) (seen.add(link.from), next.push(link.from));
    }
    edge = next;
  }
  return seen;
}

/** Fixed positions: one ring per area, in the order the model lists them. Bounded to the canvas. */
function layout(nodes) {
  const groups = [...new Set(nodes.map((node) => node.group))];
  const place = new Map();
  const centre = SIZE / 2;
  groups.forEach((group, index) => {
    const members = nodes.filter((node) => node.group === group);
    const angle = (index / groups.length) * Math.PI * 2 - Math.PI / 2;
    const cx = centre + Math.cos(angle) * (SIZE * 0.3);
    const cy = centre + Math.sin(angle) * (SIZE * 0.3);
    const radius = Math.min(SIZE * 0.17, 28 + members.length * 8);
    members.forEach((node, i) => {
      const a = (i / members.length) * Math.PI * 2;
      place.set(node.id, { x: Math.round(cx + Math.cos(a) * radius), y: Math.round(cy + Math.sin(a) * radius) });
    });
  });
  return { groups, place };
}

export function graphPanel(graph, key) {
  const ui = state(key);
  const { nodes, edges } = graph;
  if (!nodes.length) return emptyState("empty", "graph", t("sf.graph.empty.title"), t("sf.graph.empty.body"));
  const { groups, place } = layout(nodes);
  const focusSet = ui.focus ? near(edges, ui.focus, ui.hops) : null;
  const shown = (node) => !ui.hidden.has(node.group) && (!focusSet || focusSet.has(node.id)) && (!ui.evidence || node.evidence);
  const visible = nodes.filter(shown);
  const ids = new Set(visible.map((node) => node.id));
  const links = edges.filter((edge) => ids.has(edge.from) && ids.has(edge.to));
  const label = (id) => nodes.find((node) => node.id === id)?.label ?? id;

  const controls = h(
    "div",
    { class: "row wrap" },
    h("div", { class: "seg", role: "group", "aria-label": t("sf.graph.view") }, ["list", "map"].map((mode) => h("button", { type: "button", "aria-pressed": String(ui.mode === mode), "data-k": `${key}-mode-${mode}`, onclick: () => ((ui.mode = mode), rerender()) }, icon(mode === "list" ? "list" : "graph", "xs"), t(`sf.graph.${mode}`)))),
    h("div", { class: "seg wrap", role: "group", "aria-label": t("sf.graph.areas") }, groups.map((group) => h("button", { type: "button", "aria-pressed": String(!ui.hidden.has(group)), "data-k": `${key}-area-${group}`, onclick: () => ((ui.hidden.has(group) ? ui.hidden.delete(group) : ui.hidden.add(group)), rerender()) }, group))),
    h("button", { class: "btn sm", type: "button", "aria-pressed": String(ui.evidence), "data-k": `${key}-evidence`, onclick: () => ((ui.evidence = !ui.evidence), rerender()) }, icon("shield", "xs"), t("sf.graph.evidence")),
    ui.focus
      ? h("span", { class: "row" }, h("span", { class: "tag" }, t("sf.graph.focused", { name: label(ui.focus), hops: ui.hops })), h("button", { class: "btn sm", type: "button", "data-k": `${key}-hops`, onclick: () => ((ui.hops = ui.hops === 1 ? 2 : 1), rerender()) }, t("sf.graph.hops", { n: ui.hops === 1 ? 2 : 1 })), h("button", { class: "btn sm ghost", type: "button", "data-k": `${key}-clear`, onclick: () => ((ui.focus = null), rerender()) }, t("sf.graph.clear")))
      : null,
  );

  const list = h(
    "ul",
    { class: "clean list card", "aria-label": t("sf.graph.list_label"), "data-graph": "list", "data-nodes": String(visible.length) },
    visible.map((node) => {
      const out = links.filter((edge) => edge.from === node.id).map((edge) => edge.to);
      const inn = links.filter((edge) => edge.to === node.id).map((edge) => edge.from);
      return h(
        "li",
        { class: "li", "data-node": node.id },
        icon("file", "s"),
        h("span", { class: "stack grow" }, h("a", { class: "t ell", href: node.href, "data-k": `${key}-n-${node.id}` }, node.label), h("span", { class: "xs faint" }, `${node.group} · ${t("sf.graph.links", { out: out.length, in: inn.length })}`), out.length ? h("span", { class: "xs faint" }, `${t("sf.graph.to")}: ${out.map(label).join(", ")}`) : null, inn.length ? h("span", { class: "xs faint" }, `${t("sf.graph.from")}: ${inn.map(label).join(", ")}`) : null),
        node.evidence ? h("span", { class: "tag ok" }, t("sf.graph.cited")) : null,
        h("button", { class: "btn sm", type: "button", "data-k": `${key}-focus-${node.id}`, "aria-pressed": String(ui.focus === node.id), onclick: () => ((ui.focus = ui.focus === node.id ? null : node.id), rerender()) }, t("sf.graph.focus")),
      );
    }),
  );

  const map = h(
    "div",
    { class: "card pad", "data-graph": "map" },
    svg(
      "svg",
      { viewBox: `0 0 ${SIZE} ${SIZE}`, role: "group", "aria-label": t("sf.graph.map_label"), class: "gmap" },
      links.map((edge) => svg("line", { x1: place.get(edge.from).x, y1: place.get(edge.from).y, x2: place.get(edge.to).x, y2: place.get(edge.to).y, class: "gedge" })),
      visible.map((node) => {
        const at = place.get(node.id);
        return svg("a", { href: node.href, class: `gnode${node.evidence ? " ev" : ""}${ui.focus === node.id ? " sel" : ""}`, "data-k": `${key}-m-${node.id}`, "aria-label": `${node.label}, ${node.group}` }, svg("circle", { cx: at.x, cy: at.y, r: 9 }), svg("text", { x: at.x, y: at.y + 22, "text-anchor": "middle" }, node.label.length > 16 ? `${node.label.slice(0, 15)}…` : node.label));
      }),
    ),
    h("p", { class: "hint" }, t("sf.graph.map_hint")),
  );

  return h("div", { class: "stack gap-16", "data-graph-panel": key }, controls, visible.length ? (ui.mode === "list" ? list : map) : emptyState("empty", "graph", t("sf.graph.none.title"), t("sf.graph.none.body")));
}
