/* Apollo v0.0.1 — Files and Knowledge graph views (one renderer, separately scoped data and state) (canvas prototype of the production WebGL view).
   Force layout with area clusters, hover neighbourhood, focus by hops, time slider, evidence lens, agent overlay, pan/zoom, keyboard, list alternative. */
"use strict";
const AREA_COL = { wiki: "#4FA3F7", digest: "#9B7BF7", reports: "#2FC4A0", documents: "#F2C14E", sources: "#9AA3B2", menu: "#F28C52", brand: "#E8679A", finance: "#4FA3F7", branches: "#2FC4A0", decisions: "#F2C14E", customers: "#9B7BF7", marketing: "#62C95A", ops: "#5BC0DE" };
const KG = (() => {
  let st = null, canvas = null, ctx = null, raf = 0, kind = "knowledge"; const states = {};
  const gd = () => (kind === "files" ? D.fgraph : D.graph);
  function use(k) { if (k !== kind) { states[kind] = st; kind = k; st = states[k] || null; } }
  function init() {
    if (st) return st;
    const g = gd(); const nodes = g.nodes.map((n) => Object.assign({}, n)); const idx = {}; nodes.forEach((n, i) => { idx[n.id] = i; n.deg = 0; n.nb = new Set(); });
    const edges = g.edges.filter(([a, b]) => idx[a] != null && idx[b] != null).map(([a, b, k]) => { const s = nodes[idx[a]], t = nodes[idx[b]]; s.deg++; t.deg++; s.nb.add(t.id); t.nb.add(s.id); return { s, t, k }; });
    const areaIds = g.areas.map((a) => a[0]); const centers = {}; areaIds.forEach((a, i) => { const ang = (i / areaIds.length) * Math.PI * 2 - Math.PI / 2; centers[a] = { x: Math.cos(ang) * 330, y: Math.sin(ang) * 250 }; });
    let seed = 3; const rnd = () => { seed = (seed * 16807) % 2147483647; return (seed - 1) / 2147483646; };
    nodes.forEach((n) => { const c = n.area ? centers[n.area] : { x: 0, y: 0 }; n.x = c.x + (rnd() - 0.5) * 120; n.y = c.y + (rnd() - 0.5) * 120; n.vx = 0; n.vy = 0;
      n.r = n.type === "agent" ? 12 : n.type === "source" ? 4.5 : 4 + n.imp * 2.2 + Math.min(6, Math.sqrt(n.deg) * 1.4); });
    st = { nodes, edges, idx, centers, view: { x: 0, y: 0, k: 0.85 }, hover: null, sel: null, day: g.days, lens: false, agents: false, hops: 0, hideArea: {}, types: { topic: true, source: true, agent: true }, q: "", list: false, playing: false };
    for (let i = 0; i < 420; i++) step(1 - i / 420);
    return st;
  }
  function step(alpha) {
    const { nodes, edges, centers } = st; const n = nodes.length;
    for (let i = 0; i < n; i++) { const a = nodes[i]; for (let j = i + 1; j < n; j++) { const b = nodes[j]; let dx = a.x - b.x, dy = a.y - b.y; let d2 = dx * dx + dy * dy || 0.01; if (d2 > 90000) continue; const f = (a.r + b.r + 14) * 60 / d2 * alpha; const d = Math.sqrt(d2); dx /= d; dy /= d; a.vx += dx * f; a.vy += dy * f; b.vx -= dx * f; b.vy -= dy * f; } }
    edges.forEach(({ s, t, k }) => { const dx = t.x - s.x, dy = t.y - s.y; const d = Math.sqrt(dx * dx + dy * dy) || 1; const L = k === "cites" ? 70 : k === "updated" ? 120 : 46; const f = (d - L) * 0.018 * alpha; s.vx += dx / d * f; s.vy += dy / d * f; t.vx -= dx / d * f; t.vy -= dy / d * f; });
    nodes.forEach((p) => { const c = p.area ? centers[p.area] : { x: 0, y: 0 }; const g = p.area ? 0.012 : 0.004; p.vx += (c.x - p.x) * g * alpha; p.vy += (c.y - p.y) * g * alpha; if (!p.pin) { p.x += p.vx; p.y += p.vy; } p.vx *= 0.6; p.vy *= 0.6; });
  }
  const visible = (n) => n.day <= st.day && st.types[n.type] && !(n.area && st.hideArea[n.area]) && (!st.q || A.fold(n.label).includes(A.fold(st.q)));
  function focusSet() {
    if (!st.sel || !st.hops) return null; const set = new Set([st.sel]); let frontier = [st.sel];
    for (let h = 0; h < st.hops; h++) { const next = []; frontier.forEach((id) => st.nodes[st.idx[id]].nb.forEach((m) => { if (!set.has(m)) { set.add(m); next.push(m); } })); frontier = next; }
    return set;
  }
  const colorOf = (n) => (n.type === "agent" ? getComputedStyle(document.documentElement).getPropertyValue("--a-" + (A.agent(n.agent) || { cls: "writer" }).cls).trim() : n.type === "source" ? "#9AA3B2" : AREA_COL[n.area]);
  function draw() {
    if (!canvas || !ctx) return; const dpr = window.devicePixelRatio || 1; const w = canvas.clientWidth, h = canvas.clientHeight;
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) { canvas.width = Math.round(w * dpr); canvas.height = Math.round(h * dpr); }
    const dark = document.documentElement.dataset.theme === "dark"; const { view } = st;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0); ctx.clearRect(0, 0, w, h);
    ctx.save(); ctx.translate(w / 2 + view.x, h / 2 + view.y); ctx.scale(view.k, view.k);
    const fs = focusSet(); const hov = st.hover && st.nodes[st.idx[st.hover]]; const hl = hov ? new Set([hov.id, ...hov.nb]) : fs;
    const t = performance.now() / 1000;
    // area halos
    if (!st.hops) Object.entries(st.centers).forEach(([a, c]) => { if (st.hideArea[a]) return; const g = ctx.createRadialGradient(c.x, c.y, 10, c.x, c.y, 170); g.addColorStop(0, AREA_COL[a] + (dark ? "22" : "18")); g.addColorStop(1, AREA_COL[a] + "00"); ctx.fillStyle = g; ctx.beginPath(); ctx.arc(c.x, c.y, 170, 0, Math.PI * 2); ctx.fill(); });
    // edges
    st.edges.forEach(({ s, t: e, k }) => { if (!visible(s) || !visible(e)) return; if (k === "updated" && !st.agents) return; if (fs && !(fs.has(s.id) && fs.has(e.id))) return;
      const on = hl && hl.has(s.id) && hl.has(e.id) && (hov ? s.id === hov.id || e.id === hov.id : true);
      ctx.strokeStyle = k === "contradicts" ? "rgba(255,110,100," + (on || !hl ? 0.85 : 0.2) + ")" : k === "updated" ? (dark ? "rgba(255,255,255," : "rgba(30,35,50,") + (on ? 0.5 : 0.1) + ")" : on ? colorOf(s.type === "topic" ? s : e) : dark ? "rgba(200,210,230," + (hl ? 0.05 : 0.13) + ")" : "rgba(60,70,90," + (hl ? 0.05 : 0.14) + ")";
      ctx.lineWidth = (on ? 1.6 : 0.8) / Math.sqrt(view.k); ctx.setLineDash(k === "contradicts" ? [5, 4] : k === "updated" ? [2, 4] : []);
      ctx.beginPath(); ctx.moveTo(s.x, s.y); ctx.lineTo(e.x, e.y); ctx.stroke(); });
    ctx.setLineDash([]);
    // nodes
    const order = st.nodes.slice().sort((a, b) => a.r - b.r);
    order.forEach((n) => { if (!visible(n)) return; if (n.type === "agent" && !st.agents) return; if (fs && !fs.has(n.id)) return;
      const c = colorOf(n); const dim = (hl && !hl.has(n.id)) || (st.lens && n.status === "ok" && n.type !== "agent");
      ctx.globalAlpha = dim ? 0.18 : 1;
      if (!dim && dark && n.type === "topic") { ctx.shadowColor = c; ctx.shadowBlur = n.r * 1.6; }
      ctx.fillStyle = c;
      if (n.type === "source") { ctx.beginPath(); ctx.moveTo(n.x, n.y - n.r); ctx.lineTo(n.x + n.r, n.y); ctx.lineTo(n.x, n.y + n.r); ctx.lineTo(n.x - n.r, n.y); ctx.closePath(); ctx.fill(); }
      else if (n.type === "agent") { ctx.beginPath(); ctx.arc(n.x, n.y, n.r, 0, Math.PI * 2); ctx.fill(); ctx.shadowBlur = 0; ctx.fillStyle = "#fff"; ctx.font = "700 11px 'Be Vietnam Pro', sans-serif"; ctx.textAlign = "center"; ctx.textBaseline = "middle"; ctx.fillText(n.label[0], n.x, n.y + 0.5); }
      else { ctx.beginPath(); ctx.arc(n.x, n.y, n.r, 0, Math.PI * 2); ctx.fill(); if (n.authored === "user") { ctx.shadowBlur = 0; ctx.strokeStyle = dark ? "#fff" : "#15171C"; ctx.lineWidth = 1.2; ctx.stroke(); } }
      ctx.shadowBlur = 0;
      if (st.lens && n.status !== "ok") { const pulse = prefersReduced() ? 0 : (Math.sin(t * 3) + 1) * 2; ctx.globalAlpha = 1; ctx.strokeStyle = n.status === "disputed" ? "#FF6E64" : "#F2B33D"; ctx.lineWidth = 2.2; ctx.beginPath(); ctx.arc(n.x, n.y, n.r + 4 + pulse, 0, Math.PI * 2); ctx.stroke(); }
      if (st.sel === n.id) { ctx.globalAlpha = 1; ctx.strokeStyle = dark ? "#fff" : "#15171C"; ctx.lineWidth = 2; ctx.beginPath(); ctx.arc(n.x, n.y, n.r + 5, 0, Math.PI * 2); ctx.stroke(); }
      const showLabel = n.type !== "source" && (n.imp >= 3 || view.k > 1.35 || (hl && hl.has(n.id)) || st.sel === n.id) || (n.type === "source" && (hov && hl.has(n.id)));
      if (showLabel && !dim) { ctx.globalAlpha = 1; ctx.font = `${n.imp >= 3 ? 600 : 500} ${n.imp >= 3 ? 12.5 : 11}px 'Be Vietnam Pro', sans-serif`; ctx.textAlign = "center"; ctx.textBaseline = "top";
        const y = n.y + n.r + 4; ctx.lineWidth = 3.5; ctx.strokeStyle = dark ? "rgba(11,13,20,.85)" : "rgba(251,251,253,.9)"; ctx.strokeText(n.label, n.x, y); ctx.fillStyle = dark ? "#E8EAF0" : "#1D2130"; ctx.fillText(n.label, n.x, y); }
      ctx.globalAlpha = 1; });
    ctx.restore();
    if (st.lens && !prefersReduced() && !raf) raf = requestAnimationFrame(() => { raf = 0; if (st.lens && canvas && canvas.isConnected) draw(); });
  }
  const prefersReduced = () => matchMedia("(prefers-reduced-motion: reduce)").matches || document.documentElement.dataset.motion === "reduce";
  function toWorld(ev) { const r = canvas.getBoundingClientRect(); return { x: (ev.clientX - r.left - r.width / 2 - st.view.x) / st.view.k, y: (ev.clientY - r.top - r.height / 2 - st.view.y) / st.view.k }; }
  function pick(ev) { const p = toWorld(ev); let best = null, bd = Infinity; const fs = focusSet(); st.nodes.forEach((n) => { if (!visible(n) || (n.type === "agent" && !st.agents) || (fs && !fs.has(n.id))) return; const d = Math.hypot(n.x - p.x, n.y - p.y); if (d < n.r + 6 && d < bd) { bd = d; best = n; } }); return best; }
  function bind() {
    let drag = null, moved = false;
    canvas.addEventListener("pointerdown", (ev) => { canvas.setPointerCapture(ev.pointerId); const n = pick(ev); drag = { n, x: ev.clientX, y: ev.clientY, vx: st.view.x, vy: st.view.y }; moved = false; });
    canvas.addEventListener("pointermove", (ev) => {
      if (drag) { const dx = ev.clientX - drag.x, dy = ev.clientY - drag.y; if (Math.abs(dx) + Math.abs(dy) > 3) moved = true;
        if (drag.n && moved) { const p = toWorld(ev); drag.n.x = p.x; drag.n.y = p.y; drag.n.pin = true; } else if (moved) { st.view.x = drag.vx + dx; st.view.y = drag.vy + dy; } draw(); return; }
      const n = pick(ev); const id = n ? n.id : null; if (id !== st.hover) { st.hover = id; canvas.style.cursor = n ? "pointer" : "grab"; draw(); tip(n, ev); } else if (n) tip(n, ev);
    });
    canvas.addEventListener("pointerup", () => { if (drag && !moved) { st.sel = drag.n ? drag.n.id : null; if (!st.sel) st.hops = 0; render(); } drag = null; });
    canvas.addEventListener("pointerleave", () => { st.hover = null; tip(null); draw(); });
    canvas.addEventListener("wheel", (ev) => { ev.preventDefault(); const k0 = st.view.k; const k = Math.min(3, Math.max(0.35, k0 * (ev.deltaY < 0 ? 1.12 : 0.89))); const r = canvas.getBoundingClientRect(); const mx = ev.clientX - r.left - r.width / 2, my = ev.clientY - r.top - r.height / 2; st.view.x = mx - (mx - st.view.x) * (k / k0); st.view.y = my - (my - st.view.y) * (k / k0); st.view.k = k; draw(); }, { passive: false });
    canvas.addEventListener("keydown", (ev) => { const m = { ArrowLeft: [40, 0], ArrowRight: [-40, 0], ArrowUp: [0, 40], ArrowDown: [0, -40] }[ev.key]; if (m) { ev.preventDefault(); st.view.x += m[0]; st.view.y += m[1]; draw(); } if (ev.key === "+" || ev.key === "=") { st.view.k = Math.min(3, st.view.k * 1.15); draw(); } if (ev.key === "-") { st.view.k = Math.max(0.35, st.view.k / 1.15); draw(); } });
  }
  function tip(n, ev) { const t = document.getElementById("kg-tip"); if (!t) return; if (!n) { t.hidden = true; return; } const r = canvas.getBoundingClientRect(); t.hidden = false; t.style.left = Math.min(r.width - 230, ev.clientX - r.left + 14) + "px"; t.style.top = (ev.clientY - r.top + 12) + "px";
    t.innerHTML = `<b>${esc(n.label)}</b><span>${n.type === "topic" ? esc(n.areaLabel) + " · " + n.deg + " " + T("links") : n.type === "source" ? T("Source file") : T("Agent")}${n.status !== "ok" ? " · " + T(n.status === "stale" ? "stale source" : "disputed") : ""}</span>`; }
  function mount() {
    const c = document.getElementById("kg"); if (!c || !c.getContext) { canvas = null; return; }
    init(); canvas = c; ctx = c.getContext("2d"); bind(); draw();
    if (st.playing) { const tick = () => { if (!st.playing || !canvas || !canvas.isConnected) return; st.day = Math.min(gd().days, st.day + 2); const s = document.getElementById("kg-day"); if (s) { s.value = st.day; document.getElementById("kg-day-l").textContent = dayText(st.day); } draw(); if (st.day >= gd().days) { st.playing = false; render(); } else setTimeout(tick, 60); }; setTimeout(tick, 60); }
  }
  const dayText = (d) => (d >= gd().days ? T("Today") : `${gd().days - d} ${T("days ago")}`);
  return { init, mount, draw, use, get kind() { return kind; }, data: gd, get st() { return init(); }, dayText, redraw: () => draw() };
})();

function vGraph(r, kind) {
  KG.use(kind || "knowledge"); const files = KG.kind === "files"; const s = KG.st; const pid = files ? null : r.a || "lame"; const g = KG.data();
  const counts = {}; g.nodes.forEach((n) => { if (n.area) counts[n.area] = (counts[n.area] || 0) + 1; });
  const sel = s.sel && s.nodes[s.idx[s.sel]];
  const vis = s.nodes.filter((n) => n.day <= s.day && s.types[n.type] && !(n.area && s.hideArea[n.area]) && (!s.q || A.fold(n.label).includes(A.fold(s.q))));
  const controls = `<aside class="kg-side" aria-label="${T("Graph controls")}">
    <a class="small" href="${files ? "#/files" : "#/knowledge/" + pid}" data-k="kg-back">${ic("back", "xs")} ${files ? T("Files") : T("Knowledge")}</a>
    <h1 class="title" data-title tabindex="-1" style="font-size:18px">${files ? T("Files graph") : T("Knowledge graph")}</h1>
    <p class="small kg-scope">${files ? scope("personal") + " " + T("Wiki, digests and project reports, linked by your links and citations.") : scope("shared") + " " + T("Topics agents maintain, linked to their cited sources.")}</p>
    <p class="xs faint">${vis.length} ${T("nodes")} · ${s.edges.length} ${T("links")} · ${files ? T("all collections in Files") : esc(pname(pid))} · <a href="${files ? "#/knowledge/lame?tab=graph" : "#/files?tab=graph"}" data-k="kg-other">${files ? T("Knowledge graph") : T("Files graph")}</a></p>
    <label class="sr" for="kg-q">${T("Find a node")}</label><input class="input" id="kg-q" data-kg="q" data-k="kg-q" placeholder="${files ? T("Find a document…") : T("Find a topic or file…")}" value="${esc(s.q)}">
    <div><div class="kg-h">${T("Areas")}</div><div class="kg-areas">${g.areas.map(([a, l]) => `<button class="kg-area" data-act="kg-area" data-a="${a}" aria-pressed="${!s.hideArea[a]}" data-k="kga-${a}"><i style="background:${AREA_COL[a]}"></i>${esc(files ? T(l) : l)}<span class="faint">${counts[a]}</span></button>`).join("")}</div></div>
    <div><div class="kg-h">${T("Show")}</div><div class="seg" role="group" aria-label="${T("Node types")}">${(files ? [["topic", "Documents"], ["source", "Source files"]] : [["topic", "Topics"], ["source", "Sources"]]).map(([t, l]) => `<button data-act="kg-type" data-t="${t}" aria-pressed="${s.types[t]}" data-k="kgt-${t}">${T(l)}</button>`).join("")}</div></div>
    <label class="row small"><input type="checkbox" class="switch" data-act="kg-toggle" data-p="lens" ${s.lens ? "checked" : ""} data-k="kg-lens"><span class="stack"><span>${T("Evidence lens")}</span><span class="xs faint">${T("Highlight stale and disputed knowledge")}</span></span></label>
    ${files ? "" : `<label class="row small"><input type="checkbox" class="switch" data-act="kg-toggle" data-p="agents" ${s.agents ? "checked" : ""} data-k="kg-agents"><span class="stack"><span>${T("Agent overlay")}</span><span class="xs faint">${T("Who updated what")}</span></span></label>`}
    <div><div class="kg-h">${T("Time")} · <span id="kg-day-l">${KG.dayText(s.day)}</span></div><div class="row"><button class="ibtn sm" data-act="kg-play" aria-label="${s.playing ? T("Pause") : T("Replay growth")}" data-k="kg-play">${ic(s.playing ? "pause" : "play", "s")}</button><input type="range" id="kg-day" data-kg="day" min="5" max="${g.days}" value="${s.day}" aria-label="${T("Knowledge as of")}" data-k="kg-day" style="flex:1"></div></div>
    <div><div class="kg-h">${T("Focus")}</div><div class="seg" role="group" aria-label="${T("Focus depth")}">${[[0, "All"], [1, "1 hop"], [2, "2 hops"]].map(([v, l]) => `<button data-act="kg-hops" data-v="${v}" aria-pressed="${s.hops === v}" ${!sel && v ? 'aria-disabled="true" title="' + T("Select a node first") + '"' : ""} data-k="kgh-${v}">${T(l)}</button>`).join("")}</div></div>
    <div class="row wrap"><button class="btn sm" data-act="kg-reset" data-k="kg-reset">${ic("target", "xs")}${T("Reset view")}</button><button class="btn sm" data-act="kg-list" aria-pressed="${s.list}" data-k="kg-list">${ic("list", "xs")}${s.list ? T("Graph") : T("List")}</button></div>
    <div class="kg-legend xs faint"><span><i class="lg-dot"></i>${T("Topic (size = importance)")}</span><span><i class="lg-dia"></i>${T("Source")}</span><span><i class="lg-ring"></i>${T("You wrote this")}</span><span><i class="lg-dash"></i>${T("Contradicts")}</span></div>
  </aside>`;
  const stage = s.list ? `<div class="kg-listview"><table class="table"><thead><tr><th>${T("Node")}</th><th>${T("Type")}</th><th>${T("Area")}</th><th>${T("Links")}</th><th>${T("Status")}</th></tr></thead><tbody>${vis.sort((a, b) => b.deg - a.deg).map((n) => `<tr class="click" data-act="kg-select" data-id="${n.id}"><td><span class="row"><i class="kg-sw" style="background:${n.type === "topic" ? AREA_COL[n.area] : "#9AA3B2"}"></i>${esc(n.label)}</span></td><td class="small">${T(n.type)}</td><td class="small">${esc(n.areaLabel || "—")}</td><td class="small">${n.deg}</td><td>${n.status === "ok" ? `<span class="small faint">OK</span>` : `<span class="tag ${n.status === "disputed" ? "t3" : "t2"}">${T(n.status)}</span>`}</td></tr>`).join("")}</tbody></table></div>`
    : `<div class="kg-stage"><canvas id="kg" tabindex="0" role="img" aria-label="${files ? T("Files graph") : T("Knowledge graph")}: ${vis.length} ${T("nodes")}. ${T("Use arrow keys to pan, plus and minus to zoom. A list view is available.")}" data-k="kg-canvas"></canvas><div class="kg-tip" id="kg-tip" hidden></div>
      <div class="kg-zoom"><button class="ibtn sm" data-act="kg-zoom" data-z="1.2" aria-label="${T("Zoom in")}" data-k="kgz-in">${ic("plus", "s")}</button><button class="ibtn sm" data-act="kg-zoom" data-z="0.83" aria-label="${T("Zoom out")}" data-k="kgz-out"><svg class="i s" aria-hidden="true"><path d="M5 12h14"/></svg></button></div></div>`;
  const detail = sel ? `<aside class="kg-detail" aria-label="${T("Selected node")}"><div class="row"><i class="kg-sw" style="background:${sel.type === "topic" ? AREA_COL[sel.area] : "#9AA3B2"}"></i><b class="grow">${esc(sel.label)}</b><button class="ibtn sm" data-act="kg-select" data-id="" aria-label="${T("Clear selection")}" data-k="kg-clear">${ic("x", "s")}</button></div>
      <p class="xs faint">${sel.type === "topic" ? esc(sel.areaLabel) + " · " + T(sel.authored === "user" ? "you wrote this" : "managed by agents") : T(sel.type)} · ${sel.deg} ${T("links")}</p>
      ${sel.status !== "ok" ? `<div class="notice ${sel.status === "disputed" ? "err" : "warn"}">${ic("alert", "s")}<span class="grow">${T(sel.status === "disputed" ? "Two sources disagree. Both are kept until you choose." : "A cited source changed. The next audit will refresh this topic.")}</span></div>` : ""}
      <div class="kg-h">${T("Connected")}</div><div class="kg-nb">${[...sel.nb].slice(0, 14).map((id) => { const m = s.nodes[s.idx[id]]; return `<button class="chip" data-act="kg-select" data-id="${m.id}" data-k="kgn-${m.id}"><i class="kg-sw" style="background:${m.type === "topic" ? AREA_COL[m.area] : m.type === "agent" ? "var(--a-" + (A.agent(m.agent) || { cls: "writer" }).cls + ")" : "#9AA3B2"}"></i>${esc(m.label)}</button>`; }).join("")}</div>
      <div class="row wrap mt-12">${files ? ((ge) => (ge ? `<a class="btn sm primary" href="#/files/${ge.c}/${enc(ge.path)}" data-k="kg-open">${T("Open document")}</a><span class="xs faint mono">${esc(ge.id)}</span>` : ""))(g.open[sel.id] && A.fs.byId(g.open[sel.id])) : sel.type === "topic" ? `<a class="btn sm primary" href="#/knowledge/${pid}/${pid === "lame" && sel.id === "t_menu_0" ? "menu" : pid === "lame" && sel.id === "t_brand_0" ? "brand" : "decisions"}" data-k="kg-open">${T("Open topic")}</a>` : ""}<button class="btn sm" data-act="kg-hops" data-v="1" data-k="kg-focus1">${ic("target", "xs")}${T("Focus")}</button></div></aside>` : "";
  return `<div class="kg-page ${files ? "files" : ""}">${controls}<section class="kg-main">${stage}${detail}</section></div>`;
}

AFTER.push(() => KG.mount());
const KG_ACTIONS = {
  "kg-area": (el) => { const s = KG.st; s.hideArea[el.dataset.a] = !s.hideArea[el.dataset.a]; ui.restore = el.dataset.k; render(); },
  "kg-type": (el) => { const s = KG.st; s.types[el.dataset.t] = !s.types[el.dataset.t]; ui.restore = el.dataset.k; render(); },
  "kg-toggle": (el) => { KG.st[el.dataset.p] = el.checked; ui.restore = el.dataset.k; render(); },
  "kg-hops": (el) => { const s = KG.st; s.hops = Number(el.dataset.v); ui.restore = el.dataset.k; render(); },
  "kg-reset": () => { const s = KG.st; Object.assign(s.view, { x: 0, y: 0, k: 0.85 }); s.sel = null; s.hops = 0; s.q = ""; s.hideArea = {}; s.day = KG.data().days; ui.restore = "kg-reset"; render(); },
  "kg-list": (el) => { KG.st.list = !KG.st.list; ui.restore = el.dataset.k; render(); },
  "kg-select": (el) => { const s = KG.st; s.sel = el.dataset.id || null; if (!s.sel) s.hops = 0; if (s.list && s.sel) s.list = false; if (s.sel) { const n = s.nodes[s.idx[s.sel]]; s.view.x = -n.x * s.view.k; s.view.y = -n.y * s.view.k; } ui.restore = s.sel ? "kg-canvas" : "kg-q"; render(); },
  "kg-zoom": (el) => { const s = KG.st; s.view.k = Math.min(3, Math.max(0.35, s.view.k * Number(el.dataset.z))); KG.redraw(); },
  "kg-play": (el) => { const s = KG.st; s.playing = !s.playing; if (s.playing && s.day >= KG.data().days) s.day = 5; ui.restore = el.dataset.k; render(); }
};
document.addEventListener("input", (e) => { const k = e.target.dataset && e.target.dataset.kg; if (!k) return; const s = KG.st;
  if (k === "q") { s.q = e.target.value; render(); } if (k === "day") { s.day = Number(e.target.value); const l = document.getElementById("kg-day-l"); if (l) l.textContent = KG.dayText(s.day); KG.redraw(); } });
