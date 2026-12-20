/* Apollo v0.0.1 — shared helpers, routing, shell, composer, viewers, overlays and render loop. */
"use strict";
const QP = new URLSearchParams(location.search);
const mem = () => { const m = {}; return { getItem: (k) => (k in m ? m[k] : null), setItem: (k, v) => { m[k] = String(v); }, removeItem: (k) => { delete m[k]; } }; };
const store = (kind) => { try { const s = window[kind]; s.setItem("__a0", "1"); s.removeItem("__a0"); return s; } catch (e) { return mem(); } };
const A = Apollo0.create(QP.get("fresh") === "1" ? mem() : store("localStorage"));
const D = window.APOLLO0;
const $app = () => document.getElementById("app");

const esc = (s) => String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const ic = (n, c) => `<svg class="i ${c || ""}" aria-hidden="true"><use href="#i-${n}"/></svg>`;
const mark = (s) => `<svg width="${s}" height="${s}" viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="9" fill="var(--brand)"/><path d="M6.5 22h19" stroke="#fff" stroke-width="2.2" stroke-linecap="round"/><path d="M9.5 22a6.5 6.5 0 0 1 13 0z" fill="#fff"/><path d="M16 10.2v2.3M9.6 13l1.5 1.5M22.4 13l-1.5 1.5" stroke="#fff" stroke-width="2" stroke-linecap="round"/></svg>`;
const W = () => window.innerWidth;

/* ---------- Preferences and GUI state ---------- */
const PREF = "apollo-v001-prefs", GUIK = "apollo-v001-gui";
const pstore = store("localStorage"), sstore = store("sessionStorage");
const readJ = (s, k, d) => { try { return Object.assign(d, JSON.parse(s.getItem(k) || "{}")); } catch (e) { return d; } };
const prefs = readJ(pstore, PREF, { theme: "system", lang: "en", density: "compact", text: "default", motion: "system", mini: false, simple: "off" });
if (QP.get("theme")) prefs.theme = QP.get("theme");
if (QP.get("lang")) prefs.lang = QP.get("lang");
const savePrefs = () => { try { pstore.setItem(PREF, JSON.stringify(prefs)); } catch (e) {} };
const G = readJ(sstore, GUIK, { drafts: {}, atts: {}, project: "lame", agent: "auto", panel: true, ptab: {}, sel: {}, tabs: {}, n: 0 });
const saveG = () => { try { sstore.setItem(GUIK, JSON.stringify(G)); } catch (e) {} };
const ui = { menu: null, overlay: null, pop: null, rec: null, restore: null, opener: null, back: {}, isBack: false, fwd: false, drawer: null, filter: {}, edit: {}, loading: null };

function applyPrefs() {
  const r = document.documentElement;
  const dark = prefs.theme === "dark" || (prefs.theme === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  r.dataset.theme = dark ? "dark" : "light"; r.dataset.simple = prefs.simple || "off"; r.dataset.density = prefs.density; r.dataset.text = prefs.text; r.lang = prefs.lang;
  if (prefs.motion === "reduce") r.dataset.motion = "reduce"; else delete r.dataset.motion;
}

/* ---------- Routing ---------- */
function route(h) {
  const raw = (h != null ? h : location.hash).replace(/^#\/?/, ""); const [p, q] = raw.split("?");
  const seg = p.split("/").filter(Boolean).map(decodeURIComponent);
  return { name: seg[0] || "home", a: seg[1] || null, b: seg[2] || null, c: seg[3] || null, q: new URLSearchParams(q || ""), hash: "#/" + raw };
}
const go = (h) => { ui.fwd = true; if (location.hash === h) render(true); else location.hash = h; };
const here = () => location.hash || "#/home";
const enc = encodeURIComponent;

/* ---------- Small components ---------- */
const STATUS = {
  planning: ["run", null, "Planning"], running: ["run", null, "Running"], waiting: ["warn", "pause", "Needs you"], succeeded: ["ok", "check", "Done"], failed: ["err", "x", "Failed"], cancelled: ["off", "stop", "Stopped"],
  todo: ["off", "clock", "Queued"], done: ["ok", "check", "Done"], skipped: ["off", "skip", "Skipped"], stopped: ["off", "stop", "Stopped"],
  ready: ["ok", "check", "Ready"], busy: ["run", null, "Busy"], signin: ["warn", "key", "Not signed in"], quota: ["warn", "gauge", "Out of quota"], budget: ["warn", "wallet", "Budget reached"], offline: ["off", "off", "Offline"],
  idle: ["off", "pause", "Idle"], off: ["off", "off", "Off"], active: ["ok", "check", "Active"], paused: ["off", "pause", "Paused"], pending: ["warn", "pause", "Pending"], resolved: ["ok", "check", "Resolved"], withdrawn: ["off", "x", "Withdrawn"],
  pass: ["ok", "check", "Passed"], fail: ["err", "x", "Failed"], starting: ["run", null, "Starting"], ok: ["ok", "check", "OK"]
};
function st(s, label) { const [c, i, d] = STATUS[s] || ["off", "clock", s]; return `<span class="st ${c}">${i ? ic(i) : '<span class="spin" aria-hidden="true"></span>'}${esc(T(label || d))}</span>`; }
const dot = (s) => `<span class="dot ${(STATUS[s] || ["off"])[0]}" aria-hidden="true"></span>`;
const av = (a, size) => a ? `<span class="avatar ${size || ""} av-${a.cls}" aria-hidden="true">${esc(a.av)}</span>` : "";
const achip = (id) => { const a = A.agent(id); return a ? `<a class="agent-chip" href="#/agents/${a.id}">${av(a)}${esc(a.name)}</a>` : ""; };
const adapterName = (id) => (A.adapter(id) || { name: id }).name;
const pname = (id) => (id === "wiki" ? T("Wiki") : id === "digest" ? T("Digest") : (A.project(id) || { name: T("Personal") }).name);
const ftype = (p) => { const e = p.split(".").pop().toLowerCase(); return { md: "md", docx: "docx", xlsx: "xlsx", pptx: "pptx", pdf: "pdf", html: "html", ts: "code", js: "code", json: "log", txt: "log", diff: "code", png: "img" }[e] || "code"; };
const fi = (type) => `<span class="fi ${type}" aria-hidden="true">${{ md: "MD", docx: "DOC", xlsx: "XLS", pptx: "PPT", pdf: "PDF", html: "WEB", code: "</>", log: "LOG", img: "IMG" }[type] || "FILE"}</span>`;
const money = (n) => "$" + (n < 0.01 && n > 0 ? n.toFixed(3) : n.toFixed(2));
const meter = (label, pct, extra) => `<div class="meter"><span class="lbl">${esc(label)}</span><div class="bar thin ${pct >= 100 ? "err" : pct >= 80 ? "warn" : "ok"}" role="progressbar" aria-label="${esc(label)}" aria-valuenow="${Math.round(pct)}" aria-valuemin="0" aria-valuemax="100"><i style="width:${Math.min(100, pct)}%"></i></div><span class="val">${esc(extra || Math.round(pct) + "%")}</span></div>`;
const resetIn = (min) => (min >= 1440 ? Math.round(min / 1440) + " d" : min >= 60 ? Math.floor(min / 60) + " h " + (min % 60) + " min" : min + " min");
const titleH1 = (txt, extra) => `<h1 class="title" data-title tabindex="-1" ${extra || ""}>${esc(txt)}</h1>`;
const empty = (icon, title, body, act) => `<div class="empty">${ic(icon)}<p class="t">${esc(title)}</p><p class="small">${body}</p>${act || ""}</div>`;
const notFound = (what) => `<div class="page-scroll"><div class="page">${titleH1(T("Not found"))}<p class="sub">${esc(what)}</p><p class="mt-16"><a class="btn" href="#/home">${T("Go home")}</a></p></div></div>`;

/* ---------- Markdown ---------- */
/* Citations carry an exact revision: { c: collection, p: path, id: document ID, rev, span }. The ID keeps the link on its document after a rename, a move or path reuse. Older Knowledge cites use { p: project, f: path }. */
const citeOf = (x) => (x.c ? x : { c: x.p, p: x.f, id: x.id, rev: x.rev, span: x.span });
const citeHref = (x, from) => { const c = citeOf(x); const q = [c.id && c.rev ? "doc=" + c.id : "", c.rev ? "rev=" + c.rev : "", c.span ? "hl=" + enc(c.span) : "", from ? "from=" + from : ""].filter(Boolean).join("&"); return `#/files/${c.c}/${enc(c.p)}${q ? "?" + q : ""}`; };
function inline(s, cites, ctx) {
  let h = esc(s).replace(/`([^`]+)`/g, "<code>$1</code>").replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  h = h.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (m, txt, to) => {
    if (/^https?:/.test(to)) return `<button class="extlink" data-act="ext" data-url="${to}" data-k="ext-${(ctx && ctx.key) || "md"}-${A.fold(txt).replace(/[^a-z0-9]+/g, "-")}" title="${T("Opens in your browser. Apollo does not fetch it.")}">${txt}${ic("external", "xs")}<span class="sr"> (${T("opens in your browser")})</span></button>`;
    const f = to.replace(/^files:/, ""); const [c, ...rest] = f.split("/"); return `<a class="doclink" href="#/files/${c}/${enc(rest.join("/"))}">${txt}</a>`; });
  h = h.replace(/\[(\d+)\]/g, (m, n) => { const x = cites && cites[n - 1]; if (!x) return `<span class="cite">${n}</span>`; const c = citeOf(x); const name = c.p.split("/").pop() + (c.rev ? " r" + c.rev : "");
    if (ctx && ctx.task) return `<button class="cite" data-act="open-cite" data-id="${ctx.task}" data-n="${n - 1}" data-k="cite-${ctx.key}-${n}" title="${esc(name)}" aria-label="${T("Source")} ${n}: ${esc(name)}">${n}</button>`;
    return `<a class="cite" href="${citeHref(c)}" title="${esc(name)}" aria-label="${T("Source")} ${n}: ${esc(name)}">${n}</a>`; });
  return h;
}
function md(src, cites, ctx) {
  const out = []; let list = null, para = [], table = null;
  const fp = () => { if (para.length) { out.push("<p>" + para.map((x) => inline(x, cites, ctx)).join(" ") + "</p>"); para = []; } };
  const fl = () => { if (list) { out.push(`<${list.t}>` + list.items.map((i) => `<li>${i}</li>`).join("") + `</${list.t}>`); list = null; } };
  const ft = () => { if (table) { out.push("<table>" + table.map((r, i) => "<tr>" + r.map((c) => (i ? "<td>" : "<th>") + inline(c, cites, ctx) + (i ? "</td>" : "</th>")).join("") + "</tr>").join("") + "</table>"); table = null; } };
  let code = null;
  for (const raw of String(src).split("\n")) {
    if (raw.startsWith("```")) { if (code) { out.push(`<pre class="code">${code.map((l) => `<span>${esc(l) || " "}</span>`).join("")}</pre>`); code = null; } else { fp(); fl(); ft(); code = []; } continue; }
    if (code) { code.push(raw); continue; }
    const l = raw.trimEnd(); let m;
    if (!l.trim()) { fp(); fl(); ft(); continue; }
    if (l.startsWith("|")) { fp(); fl(); if (/^\|[\s-:|]+\|$/.test(l)) continue; (table = table || []).push(l.slice(1, -1).split("|").map((c) => c.trim())); continue; }
    ft();
    if ((m = l.match(/^(#{1,3}) (.*)/))) { fp(); fl(); out.push(`<h${m[1].length}>${inline(m[2], cites, ctx)}</h${m[1].length}>`); continue; }
    if (l.startsWith("> ")) { fp(); fl(); out.push(`<blockquote>${inline(l.slice(2), cites, ctx)}</blockquote>`); continue; }
    if ((m = l.match(/^[-*] (.*)/))) { fp(); if (!list || list.t !== "ul") { fl(); list = { t: "ul", items: [] }; } list.items.push(inline(m[1], cites, ctx)); continue; }
    if ((m = l.match(/^\d+\. (.*)/))) { fp(); if (!list || list.t !== "ol") { fl(); list = { t: "ol", items: [] }; } list.items.push(inline(m[1], cites, ctx)); continue; }
    fl(); para.push(l);
  }
  fp(); fl(); ft(); return out.join("");
}

/* ---------- Artifact content (fixtures for generated outputs) ---------- */
function artifactContent(art) {
  const n = art.name; if (art.path && D.reports && D.reports[art.path]) return { type: "md", content: D.reports[art.path] };
  if (n === "menu-facts.md") return { type: "md", content: "# Menu facts (extracted)\n\n- 5 món, 2 món mới: **Cold brew cam sả**, **Cacao nóng quế** [1]\n- Giá size M: 39k–45k; size L: 45k–52k [1]\n- Giọng văn: thân thiện, xưng “quán” [2]\n\n| Món | M | L |\n|---|---|---|\n| Cà phê muối | 39k | 45k |\n| Bạc xỉu lá dứa | 42k | 49k |\n| Cold brew cam sả ★ | 45k | 52k |" };
  if (n === "tom-tat-landing.md") return { type: "md", content: "# Tóm tắt: landing page mùa đông\n\nQuán đã có landing page một trang cho menu mùa đông, đặt ở `site/index.html`.\n\n- **Lighthouse:** performance 96, accessibility 100, SEO 100.\n- **Nội dung:** 5 món, đánh dấu ★ cho 2 món mới, giá đúng theo file menu.\n- **Review:** Writer kiểm tra giọng văn và giá (Claude Code chưa đăng nhập).\n\nViệc tiếp theo gợi ý: thêm ảnh món và nút đặt hàng." };
  if (n === "index.html") return { type: "html", content: "site" };
  if (n === "PR #48 (draft)") return { type: "html", content: "pr" };
  if (n === "lighthouse.json") return { type: "log", content: '{\n  "performance": 96,\n  "accessibility": 100,\n  "best-practices": 100,\n  "seo": 100,\n  "lcp_ms": 820\n}' };
  if (n === "test-report.txt") return { type: "log", content: "$ pnpm test -- --run\n ✓ src/lib/price.test.ts (4)\n ✓ src/lib/slug.test.ts (8)\n\n Test Files  2 passed (2)\n      Tests  12 passed (12)\n   Duration  1.42s" };
  if (n === "price.ts.diff") return { type: "diff", content: [["", "export function formatPrice(vnd: number): string {"], ["-", "  if (vnd >= 1000) return Math.round(vnd / 1000) + \"k\";"], ["+", "  if (vnd >= 1000) {"], ["+", "    const k = vnd / 1000;"], ["+", "    return (Number.isInteger(k) ? String(k) : k.toFixed(1).replace(\".\", \",\")) + \"k\";"], ["+", "  }"], ["", "  return String(vnd);"], ["", "}"]] };
  return { type: art.type, content: "" };
}
function viewer(type, content, opts) {
  opts = opts || {}; const html = viewer0(type, content, opts); if (!opts.hl) return html;
  const needle = esc(opts.hl); const i = html.indexOf(needle); if (i < 0) return html;
  return html.slice(0, i) + `<mark class="cite-hl" id="${opts.hlId || "cite-hl"}" tabindex="-1">${needle}</mark>` + html.slice(i + needle.length);
}
function viewer0(type, content, opts) {
  if (type === "md") return `<div class="md-prev md" lang="vi">${md(content, opts.cites, opts.ctx)}</div>`;
  if (type === "code") return `<pre class="code">${String(content).split("\n").map((l) => `<span>${esc(l) || " "}</span>`).join("")}</pre>`;
  if (type === "diff") return `<pre class="code" aria-label="${T("Diff")}">${content.map(([k, l]) => `<span class="${k === "+" ? "add" : k === "-" ? "del" : ""}">${k ? `<span class="sr">${k === "+" ? T("Added") : T("Removed")}: </span>` : ""}${esc(l)}</span>`).join("")}</pre>`;
  if (type === "log") return `<pre class="term">${esc(content).replace(/✓[^\n]*/g, (m) => `<span class="g">${m}</span>`).replace(/(passed[^\n]*)/g, '<span class="g">$1</span>')}</pre>`;
  if (type === "docx") return `<article class="docpage" lang="vi" aria-label="${T("Document preview")}">${content.blocks.map(([k, v]) => k === "table" ? `<table>${v.map((r, i) => `<tr>${r.map((c) => (i ? `<td>${esc(c)}</td>` : `<th>${esc(c)}</th>`)).join("")}</tr>`).join("")}</table>` : `<${k}>${esc(v)}</${k}>`).join("")}</article>`;
  if (type === "xlsx") return `<div class="sheet" role="region" aria-label="${T("Spreadsheet preview")}" tabindex="0"><table><tr><th></th>${content[0].map((_, i) => `<th>${String.fromCharCode(65 + i)}</th>`).join("")}</tr>${content.map((r, i) => `<tr><th>${i + 1}</th>${r.map((c) => `<td class="${/^[\d.,*]+$/.test(c) ? "n" : ""}">${esc(c)}</td>`).join("")}</tr>`).join("")}</table></div>`;
  if (type === "pptx") return `<div class="slides">${content.map((s, i) => `<div class="slide ${s.dark ? "" : "light"}" role="img" aria-label="${T("Slide")} ${i + 1}: ${esc(s.h)}"><h2>${esc(s.h)}</h2><p>${esc(s.p)}</p></div>`).join("")}</div>`;
  if (type === "pdf") return `<article class="docpage" lang="vi"><h1>${esc(content[0])}</h1>${content.slice(1).map((l) => `<p>${esc(l)}</p>`).join("")}</article>`;
  if (type === "html" && content === "pr") return `<div class="browser"><div class="bh">${ic("lock", "xs")}<span class="url">github.com/linhtran/apollo-site/pull/48</span></div><div style="padding:18px"><h3 class="h3">fix(price): keep one decimal for non-round thousands <span class="st off">${T("Draft")}</span></h3><p class="small muted mt-8">fix/price-decimal → main · 1 file · +3 −1 · ${T("checks passed")} (12/12)</p></div></div>`;
  if (type === "html") return `<div class="browser"><div class="bh"><span class="dot err"></span><span class="dot warn"></span><span class="dot ok"></span><span class="url">http://localhost:49213 · lab_lame</span></div><div class="site" lang="vi"><p style="font-family:var(--font);font-size:12px;letter-spacing:.1em;text-transform:uppercase;color:#4F8A3C">Cà phê Lá Me · Mùa đông 2026</p><h2>Ấm áp mùa đông, đậm vị Lá Me</h2><p>Ghé quán thử 2 món mới nhé bạn.</p><div class="menu"><div><b>Cà phê muối</b><br>39k · 45k</div><div><b>Bạc xỉu lá dứa</b><br>42k · 49k</div><div><b>Cold brew cam sả ★</b><br>45k · 52k</div><div><b>Trà ổi hồng</b><br>39k · 45k</div><div><b>Cacao nóng quế ★</b><br>45k · 52k</div></div></div></div>`;
  return empty("file", T("No preview"), T("This file type has no preview yet."));
}

/* ---------- Composer ---------- */
const HINTS = [["!", "agents"], ["@", "files"], ["/", "skills"], ["#", "workflows"]];
function composer(key, opts) {
  opts = opts || {};
  const draft = G.drafts[key] || ""; const atts = G.atts[key] || [];
  const rec = ui.rec && ui.rec.key === key;
  const offline = A.S.runner !== "up";
  const live = opts.live;
  const ag = opts.agentFixed ? null : (G.agent === "auto" ? null : A.agent(G.agent));
  return `<div class="composer" data-composer="${esc(key)}">
    ${offline ? `<div class="notice warn" style="margin:10px 10px 0" id="cmp-note-${esc(key)}">${ic("off", "s")}<span class="grow">${T("Runner is offline. Your draft is kept and sends when it reconnects.")}</span><button class="btn xs" data-act="reconnect" data-k="cmp-reconnect-${esc(key)}">${T("Reconnect")}</button></div>` : ""}
    <div class="atts">${atts.map((a, i) => `<span class="chip file">${fi(ftype(a))}<span class="ell" style="max-width:220px">${esc(a.split("/").pop())}</span><button class="ibtn sm" data-act="att-remove" data-key="${esc(key)}" data-i="${i}" aria-label="${T("Remove")} ${esc(a)}" data-k="attx-${esc(key)}-${i}">${ic("x", "xs")}</button></span>`).join("")}</div>
    ${rec ? `<div class="rec" role="status">${ic("mic", "s")}<span class="tm" id="rec-time">0:00</span><span class="wave" aria-hidden="true">${Array.from({ length: 28 }, (_, i) => `<i style="height:${8 + ((i * 7) % 18)}px;animation-delay:${(i % 7) * 0.08}s"></i>`).join("")}</span><button class="btn sm ghost" data-act="rec-cancel" data-k="rec-cancel">${T("Cancel")}</button><button class="btn sm primary" data-act="rec-stop" data-k="rec-stop">${ic("check", "xs")}${T("Done")}</button></div>`
      : `<label class="sr" for="in-${esc(key)}">${T("Message")}</label><textarea id="in-${esc(key)}" data-input="${esc(key)}" data-k="in-${esc(key)}" rows="2" placeholder="${esc(opts.placeholder || T("Ask, assign or attach — ! agent · @ file · / skill · # workflow"))}" aria-autocomplete="list" aria-controls="pop-${esc(key)}" ${offline ? `aria-describedby="cmp-note-${esc(key)}"` : ""}>${esc(draft)}</textarea>`}
    ${ui.pop && ui.pop.key === key ? popover(key) : ""}
    <div class="cbar">
      <button class="ibtn" data-act="attach-menu" data-key="${esc(key)}" aria-label="${T("Attach files")}" aria-haspopup="menu" data-k="attach-${esc(key)}" title="${T("Attach files")}">${ic("clip")}</button>
      <button class="ibtn" data-act="rec-start" data-key="${esc(key)}" aria-label="${T("Voice input")}" data-k="mic-${esc(key)}" title="${T("Voice input (local STT, planned)")}" ${rec ? 'aria-pressed="true"' : ""}>${ic("mic")}</button>
      ${opts.agentFixed ? "" : `<button class="pick" data-act="agent-menu" data-key="${esc(key)}" aria-haspopup="menu" data-k="agentpick-${esc(key)}">${ag ? av(ag, "sm") : `<span class="avatar sm av-manager" aria-hidden="true">M</span>`}<span>${ag ? esc(ag.name) : T("Auto · Manager")}</span>${ic("down", "xs")}</button>`}
      ${opts.projectFixed ? "" : `<button class="pick" data-act="project-menu" data-key="${esc(key)}" aria-haspopup="menu" data-k="projpick-${esc(key)}">${ic("folder", "xs")}<span class="ell" style="max-width:150px">${esc(pname(G.project))}</span>${ic("down", "xs")}</button>`}
      <span class="grow"></span>
      ${live ? `<button class="send stop" data-act="stop" data-id="${live}" aria-label="${T("Stop")}" data-k="send-stop-${esc(key)}" title="${T("Stop")}">${ic("stop")}</button>` : `<button class="send" data-act="send" data-key="${esc(key)}" aria-label="${T("Send")}" data-k="send-${esc(key)}" ${!draft.trim() || offline || rec ? "disabled" : ""}>${ic("up")}</button>`}
    </div>
    ${opts.hints === false ? "" : `<div class="hints" aria-hidden="true">${HINTS.map(([s, l]) => `<span><b>${s}</b> ${T(l)}</span>`).join("")}<span><b>Enter</b> ${T("send")}</span><span><b>Shift+Enter</b> ${T("new line")}</span></div>`}
  </div>`;
}
function popItems(sym, q) {
  const f = A.fold(q);
  if (sym === "!") return A.S.agents.filter((a) => A.fold(a.name).includes(f)).map((a) => ({ v: "!" + a.name + " ", t: a.name, d: `${a.role} · ${adapterName(a.adapter)}`, av: a }));
  if (sym === "@") return Object.entries(A.S.files).flatMap(([p, fs]) => fs.map((x) => ({ v: "@" + x.path, att: x.path, t: x.path.split("/").pop(), d: pname(p) + " · " + x.path, type: x.type }))).filter((x) => A.fold(x.d).includes(f)).slice(0, 8);
  if (sym === "/") return A.S.skills.filter((s) => s.source === "registry" && A.fold(s.name).includes(f)).map((s) => ({ v: "/" + s.name + " ", t: s.name, d: s.desc, tier: s.tier }));
  if (sym === "#") return [["weekly-audit", "Run the Wiki audit now"], ["release-notes", "Draft release notes from merged PRs"], ["daily-digest", "Morning F&B digest"]].filter((x) => x[0].includes(f)).map(([v, d]) => ({ v: "#" + v + " ", t: v, d }));
  return [];
}
function popover(key) {
  const items = popItems(ui.pop.sym, ui.pop.q); const label = { "!": T("Agents"), "@": T("Files"), "/": T("Skills"), "#": T("Workflows") }[ui.pop.sym];
  return `<div class="pop" id="pop-${esc(key)}" role="listbox" aria-label="${label}"><div class="ph">${label}</div>${items.map((x, i) => `<div role="option" id="opt-${i}" aria-selected="${i === ui.pop.i}" data-act="pop-pick" data-i="${i}">${x.av ? av(x.av, "sm") : x.type ? fi(x.type) : x.tier ? `<span class="tag ${x.tier.toLowerCase()}">${x.tier}</span>` : ic("bolt", "s")}<span class="stack"><span>${esc(x.t)}</span><span class="xs faint ell">${esc(x.d)}</span></span></div>`).join("") || `<div class="small faint" style="padding:8px">${T("No matches")}</div>`}</div>`;
}

/* ---------- Shell ---------- */
const NAV = [["home", "Home", "home"], ["chat", "Chat", "chat"], ["inbox", "Inbox", "inbox"], ["agents", "Agents", "users"], ["files", "Files", "folder"], ["knowledge", "Knowledge", "book"], ["labs", "Labs", "box"], ["schedules", "Schedules", "cal"], ["activity", "Activity", "pulse"]];
const NAV2 = [["skills", "Skills", "bolt"], ["mcp", "MCP servers", "plug"], ["usage", "Usage & quotas", "gauge"]];
const NAVG = [["Work", ["home", "chat", "inbox", "schedules", "activity"]], ["Content", ["files", "knowledge"]], ["Team", ["agents", "labs"]]];
const NAVTIP = { files: "Files · Wiki, digests and project reports", knowledge: "Knowledge · shared with eligible agents" };
function side(r) {
  const cur = { tasks: "chat" }[r.name] || r.name;
  const pend = Object.values(A.S.decisions).filter((d) => d.status === "pending").length;
  const live = A.tasks().filter((t) => ["planning", "running", "waiting"].includes(t.status)).length;
  const recent = A.tasks().slice(0, 6);
  const item = ([id, label, icon], badge) => `<a href="#/${id}" data-k="nav-${id}" ${cur === id ? 'aria-current="page"' : ""} title="${T(NAVTIP[id] || label)}">${ic(icon)}<span class="label">${T(label)}</span>${badge ? `<span class="badge" aria-label="${badge} ${id === "inbox" ? T("pending") : T("running")}">${badge}</span>` : ""}</a>`;
  return `<aside class="side" aria-label="Apollo">
    <div class="side-top"><a class="brand" href="#/home" data-k="brand" aria-label="Apollo — ${T("Home")}">${mark(26)}<span class="name">Apollo</span><span class="fx" title="${T("Design prototype with deterministic fixtures")}">${T("Preview")}</span></a><span class="grow"></span><button class="ibtn sm label" data-act="mini" aria-label="${T("Collapse sidebar")}" data-k="mini" title="${T("Collapse sidebar")} · Ctrl+B">${ic("sidebar", "s")}</button></div>
    <div class="side-scroll">
      <a class="btn primary newbtn" href="#/chat" data-k="nav-new" title="${T("New task")} · Ctrl+N">${ic("plus", "s")}<span class="label">${T("New task")}</span></a>
      ${NAVG.map(([g, ids], gi) => `<div class="nav-h${gi ? "" : " first"}">${T(g)}</div><nav class="nav" aria-label="${T(g)}">${ids.map((id) => NAV.find((n) => n[0] === id)).map((n) => item(n, n[0] === "inbox" ? pend : n[0] === "chat" ? live : 0)).join("")}</nav>`).join("")}
      ${recent.length ? `<div class="nav-h">${T("Recent")}</div><nav class="nav recent" aria-label="${T("Recent tasks")}">${recent.map((t) => `<a href="#/chat/${t.id}" data-k="recent-${t.id}" ${r.name === "chat" && r.a === t.id ? 'aria-current="page"' : ""}>${dot(t.status === "succeeded" ? "done" : t.status)}<span class="ell">${esc(t.title)}</span></a>`).join("")}</nav>` : ""}
      <div class="nav-h">${T("Configure")}</div><nav class="nav" aria-label="${T("Configure")}">${NAV2.map((n) => item(n)).join("")}</nav>
    </div>
    <div class="side-foot">
      <nav class="nav" aria-label="${T("Settings")}">${item(["settings", "Settings", "gear"])}</nav>
      <div class="me"><span class="avatar me-av" aria-hidden="true">NL</span><span class="stack label"><span class="small" style="font-weight:600">Nhat Luu Dinh</span><span class="xs faint">${T("Local profile")}</span></span></div>
    </div>
  </aside>`;
}
function crumbs(r) {
  const map = { home: "Home", chat: "Chat", tasks: "Task", inbox: "Inbox", agents: "Agents", files: "Files", knowledge: "Knowledge", labs: "Labs", schedules: "Schedules", activity: "Activity", skills: "Skills", mcp: "MCP servers", usage: "Usage & quotas", settings: "Settings", welcome: "Welcome", states: "Design states" };
  const nm = map[r.name] ? (r.name === "tasks" ? "chat" : r.name) : "home"; const parts = [`<a href="#/${nm}">${T(map[r.name] || "Home")}</a>`];
  const t = (r.name === "chat" || r.name === "tasks") && r.a && A.task(r.a);
  if (t) { if (t.project) parts.unshift(`<span>${esc(pname(t.project))}</span>`); parts.push(`<span class="cur ell">${esc(t.title)}</span>`); }
  else if (r.name === "agents" && r.a && A.agent(r.a)) parts.push(`<span class="cur">${esc(A.agent(r.a).name)}</span>`);
  else if (r.name === "labs" && r.a && A.lab(r.a)) parts.push(`<span class="cur ell">${esc(A.lab(r.a).name)}</span>`);
  else if (r.name === "files" && r.a) { parts.push(r.b ? `<a href="#/files/${r.a}">${esc(pname(r.a))}</a>` : `<span class="cur">${esc(pname(r.a))}</span>`); if (r.b) parts.push(`<span class="cur ell">${esc(r.b.split("/").pop())}</span>`); }
  else if (r.name === "knowledge" && r.a && A.project(r.a)) parts.push(`<span class="cur ell">${esc(pname(r.a))}</span>`);
  return `<nav class="crumbs" aria-label="${T("Breadcrumb")}">${parts.join('<span class="sep" aria-hidden="true">/</span>')}</nav>`;
}
function topbar(r) {
  const codex = A.adapter("cli:codex").windows[0]; const ds = A.adapter("api:deepseek");
  const unread = A.S.notes.filter((n) => !n.read).length; const up = A.S.runner === "up";
  const runningLab = A.S.labs.find((l) => l.status === "running");
  return `<header class="topbar">
    ${crumbs(r)}
    <button class="searchbtn" data-act="palette" aria-label="${T("Search and commands")}" data-k="search">${ic("search", "s")}<span class="label small">${T("Search or run a command")}</span><kbd>Ctrl K</kbd></button>
    ${runningLab ? `<a class="status-pill hide-1024" href="#/labs/${runningLab.id}" data-k="top-lab" title="${T("Lab running")}">${ic("box", "xs")}<span>${T("Lab")}</span><span class="faint">${runningLab.ram.toFixed(1)}/${runningLab.ramMax} GB</span></a>` : ""}
    <a class="status-pill hide-800" href="#/usage" data-k="top-usage" title="${T("Usage & quotas")}"><span class="dot ${codex.used >= 100 ? "err" : codex.used >= 80 ? "warn" : "ok"}"></span>Codex ${codex.used}%<span class="faint">·</span>DeepSeek ${money(ds.balance)}</a>
    <a class="status-pill" href="#/settings/runner" data-k="top-runner" title="${T("Runner")}"><span class="dot ${up ? "ok" : "err"}"></span><span class="hide-1024">${up ? T("Runner") : T("Offline")}</span></a>
    <button class="ibtn" data-act="lang" aria-label="${T("Language")}: ${prefs.lang === "vi" ? "Tiếng Việt" : "English"}" data-k="top-lang" title="${T("Language")}"><span style="font-size:11px;font-weight:700">${prefs.lang.toUpperCase()}</span></button>
    <button class="ibtn" data-act="theme" aria-label="${T("Theme")}: ${T(prefs.theme)}" data-k="top-theme" title="${T("Theme")}">${ic({ light: "sun", dark: "moon", system: "monitor" }[prefs.theme])}</button>
    <button class="ibtn" data-act="notes" aria-label="${T("Notifications")}${unread ? `, ${unread} ${T("unread")}` : ""}" aria-expanded="${ui.drawer === "notes"}" data-k="top-notes" title="${T("Notifications")} · F8">${ic("bell")}${unread ? `<span class="badge">${unread}</span>` : ""}</button>
  </header>`;
}
function banners() {
  const out = [];
  if (A.S.runner !== "up") out.push(`<div class="banner err" role="status">${ic("off", "s")}<span><b>${T("Runner offline.")}</b> ${T("Showing the last snapshot. Running work continues in the runner; reconnecting replays what you missed.")}</span><button class="btn sm" data-act="reconnect" data-k="banner-reconnect">${ic("refresh", "xs")}${T("Reconnect")}</button></div>`);
  if (ui.notice) out.push(`<div class="banner ${ui.notice.kind || "ok"}" role="status">${ic("check", "s")}<span>${esc(ui.notice.text)}</span><button class="ibtn sm" data-act="notice-x" aria-label="${T("Dismiss")}" data-k="notice-x">${ic("x", "s")}</button></div>`);
  return out.join("");
}

/* ---------- Overlays: palette, menus, notifications, dialogs ---------- */
function paletteItems(q) {
  const f = A.fold(q); const items = [];
  items.push(...[["New task", "#/chat", "plus"], ["Go to Home", "#/home", "home"], ["Open Inbox", "#/inbox", "inbox"], ["Agents", "#/agents", "users"], ["Usage & quotas", "#/usage", "gauge"], ["Files", "#/files", "folder"], ["Knowledge", "#/knowledge", "book"], ["Labs", "#/labs", "box"], ["Skills", "#/skills", "bolt"], ["MCP servers", "#/mcp", "plug"], ["Settings", "#/settings", "gear"], ["Design states", "#/states", "map"], ["Keyboard shortcuts", "shortcuts", "keyboard"]].map(([t, h, i]) => ({ t: T(t), h, i, g: T("Go to") })));
  A.tasks().forEach((t) => items.push({ t: t.title, h: "#/chat/" + t.id, i: "chat", g: T("Tasks") }));
  A.S.agents.forEach((a) => items.push({ t: a.name + " · " + a.role, h: "#/agents/" + a.id, i: "users", g: T("Agents") }));
  items.push(...[["Add to Wiki…", "ingest", "plus"], ["Files graph", "#/files?tab=graph", "graph"], ["Knowledge graph", "#/knowledge/lame?tab=graph", "graph"]].map(([t, h, i]) => ({ t: T(t), h, i, g: T("Go to") })));
  Object.entries(A.S.files).forEach(([p, fs]) => fs.forEach((x) => { const rep = /^reports\//.test(x.path) && p !== "wiki" && p !== "digest";
    items.push({ t: (p === "wiki" || p === "digest" ? x.path : x.path.split("/").pop()), h: `#/files/${p}/${enc(x.path)}`, i: p === "wiki" ? "note" : "file", g: p === "wiki" ? T("Files › Wiki") : p === "digest" ? T("Files › Digest") : rep ? T("Project reports") + " · " + pname(p) : T("Files") + " · " + pname(p) }); }));
  Object.entries(A.S.wiki).forEach(([p, ts]) => ts.forEach((x) => items.push({ t: x.title, h: `#/knowledge/${p}/${x.id}`, i: "book", g: T("Knowledge (shared)") + " · " + pname(p) })));
  return items.filter((x) => !f || A.fold(x.t + " " + x.g).includes(f)).slice(0, 14);
}
function renderLayer() {
  const L = document.getElementById("layer"); let h = "";
  if (ui.overlay === "palette") { const items = paletteItems(ui.pq || ""); ui.pi = Math.min(ui.pi || 0, Math.max(0, items.length - 1));
    h += `<div class="overlay" data-act="overlay-x"><div class="palette" role="dialog" aria-modal="true" aria-label="${T("Search and commands")}"><div class="pi">${ic("search", "s")}<input id="pal" data-k="pal" role="combobox" aria-expanded="true" aria-controls="pal-list" aria-activedescendant="pal-${ui.pi}" placeholder="${T("Search tasks, files, agents, commands…")}" value="${esc(ui.pq || "")}"></div><ul class="clean" id="pal-list" role="listbox">${items.map((x, i) => `<li role="option" id="pal-${i}" aria-selected="${i === ui.pi}" data-act="pal-go" data-h="${esc(x.h)}">${ic(x.i, "s")}<span class="grow ell">${esc(x.t)}</span><span class="xs faint">${esc(x.g)}</span></li>`).join("") || `<li class="small faint" style="padding:10px">${T("No matches")}</li>`}</ul></div></div>`; }
  if (ui.overlay === "shortcuts") h += `<div class="overlay" data-act="overlay-x"><div class="dialog" role="dialog" aria-modal="true" aria-labelledby="sc-h"><h2 id="sc-h">${T("Keyboard shortcuts")}</h2><div class="db"><dl class="kv">${[["Ctrl K", "Search and commands"], ["Ctrl N", "New task"], ["Ctrl B", "Collapse sidebar"], ["Ctrl .", "Toggle side panel"], ["F8", "Notifications"], ["Alt 1…9", "Sidebar destinations"], ["/", "Focus the message box"], ["Enter / Shift Enter", "Send / new line"], ["! @ / #", "Agent, file, skill, workflow"], ["Esc", "Close and return focus"], ["?", "This list"]].map(([k, v]) => `<dt><kbd>${k}</kbd></dt><dd>${T(v)}</dd>`).join("")}</dl></div><div class="df"><button class="btn" data-act="overlay-close" data-k="sc-close">${T("Close")}</button></div></div></div>`;
  if (ui.overlay === "newagent") h += `<div class="overlay" data-act="overlay-x"><form class="dialog" role="dialog" aria-modal="true" aria-labelledby="na-h" onsubmit="return false"><h2 id="na-h">${T("New agent")}</h2><div class="db">
      <label class="field"><span>${T("Name")}</span><input class="input" id="na-name" data-k="na-name" value="Tester"></label>
      <label class="field"><span>${T("Role")}</span><input class="input" id="na-role" data-k="na-role" value="Writes and runs end-to-end tests in labs"></label>
      <label class="field"><span>${T("Runs on")}</span><select class="input" id="na-adapter" data-k="na-adapter">${A.S.adapters.map((a) => `<option value="${a.id}">${esc(a.name)} · ${esc(a.plan)}</option>`).join("")}</select></label>
      <p class="hint">${T("Native tools and skills of the CLI are reused. You can add skills and MCP servers after creating it.")}</p></div>
      <div class="df"><button class="btn" data-act="overlay-close" data-k="na-cancel">${T("Cancel")}</button><button class="btn primary" data-act="agent-create" data-k="na-create">${T("Create agent")}</button></div></form></div>`;
  if (ui.drawer === "notes") h += `<div class="overlay" style="background:transparent;padding:0" data-act="overlay-x"></div><aside class="drawer" role="dialog" aria-modal="true" aria-labelledby="nt-h"><div class="dh"><h2 id="nt-h">${T("Notifications")}</h2><button class="btn xs" data-act="notes-read" data-k="nt-read">${T("Mark all read")}</button><button class="ibtn sm" data-act="overlay-close" aria-label="${T("Close")}" data-k="nt-close">${ic("x", "s")}</button></div><div class="dbody">${A.S.notes.length ? `<div class="list">${A.S.notes.map((n) => `<a class="li" href="${n.href || "#/home"}" data-act="overlay-close-nav">${ic(n.kind === "warn" ? "alert" : n.kind === "ok" ? "check" : "info", "s")}<span class="stack"><span class="${n.read ? "muted" : ""}" style="font-weight:${n.read ? 400 : 600}">${esc(n.text)}</span><span class="xs faint">${esc(n.at)}</span></span></a>`).join("")}</div>` : empty("bell", T("You're all caught up"), T("Results, decisions and quota alerts appear here."))}</div></aside>`;
  if (ui.menu) { const m = ui.menu; h += `<div class="menu" role="menu" style="left:${m.x}px;top:${m.y}px" aria-label="${esc(m.label)}">${m.items.map((it, i) => it.sep ? `<div style="height:1px;background:var(--line);margin:4px 0"></div>` : `<button role="${it.check != null ? "menuitemradio" : "menuitem"}" ${it.check != null ? `aria-checked="${!!it.check}"` : ""} data-act="menu-pick" data-i="${i}" data-k="menu-${i}">${it.icon ? ic(it.icon, "s") : ""}${it.html || esc(it.t)}</button>`).join("")}</div>`; }
  if (typeof layerExtra === "function") h += layerExtra();
  if (typeof layerContent === "function") h += layerContent();
  if (typeof layerExplorer === "function") h += layerExplorer();
  if (typeof layerPicker === "function") h += layerPicker();
  L.innerHTML = h;
}
function openMenu(el, label, items) { const r = el.getBoundingClientRect(); const x = Math.min(r.left, innerWidth - 240); const below = r.bottom + 4; const y = below + 40 * items.length > innerHeight ? Math.max(8, r.top - 8 - 34 * items.length) : below; ui.menu = { x, y, label, items }; ui.opener = el.dataset.k; renderLayer(); const f = document.querySelector('#layer .menu [aria-checked="true"]') || document.querySelector("#layer .menu [role^=menuitem]"); if (f) f.focus(); }
function closeLayer(restore) { const op = ui.opener; ui.menu = null; ui.overlay = null; ui.drawer = null; ui.xdlg = null; renderLayer(); if (restore !== false && op) { const t = document.querySelector(`[data-k="${CSS.escape(op)}"]`); if (t) t.focus(); } }
function toast(msg, link, href) { const box = document.getElementById("toasts"); const el = document.createElement("div"); el.className = "toast"; el.innerHTML = `<span>${esc(msg)}</span>${link ? `<a href="${href}">${esc(link)}</a>` : ""}`; box.appendChild(el); setTimeout(() => el.remove(), 5000); }

/* ---------- Render loop ---------- */
let VIEWS = {}; const AFTER = [];
function render(nav) {
  const r = route(); const a = document.activeElement; const key = a && a.dataset ? a.dataset.k : null;
  const sel = a && typeof a.selectionStart === "number" ? [a.selectionStart, a.selectionEnd] : null;
  const scrolls = {}; document.querySelectorAll("[data-scroll]").forEach((el) => { scrolls[el.dataset.scroll] = { top: el.scrollTop, bottom: el.scrollHeight - el.scrollTop - el.clientHeight < 40 }; });
  const open = nav ? [] : [...document.querySelectorAll("details[open] > summary[data-k]")].map((s) => s.dataset.k);
  const bare = r.name === "welcome";
  const mini = prefs.mini || W() < 1180;
  const app = $app(); app.className = "app" + (bare ? " bare" : mini ? " mini" : "");
  let body; try { body = ui.loading === r.hash ? `<div class="page-scroll"><div class="page">${titleH1(T("Loading"))}<div class="skel mt-16" aria-busy="true"><i style="width:60%"></i><i style="width:90%"></i><i style="width:75%"></i><i style="width:40%"></i></div></div></div>` : (VIEWS[r.name] || (() => notFound(T("This page doesn't exist."))))(r); }
  catch (e) { console.error(e); body = `<div class="page"><h1 class="title" data-title tabindex="-1">${T("Something went wrong")}</h1><p class="sub">${esc(e.message)}</p></div>`; }
  document.body.dataset.route = r.hash;
  app.innerHTML = (bare ? "" : side(r)) + `<main class="main" id="main" tabindex="-1">${bare ? "" : topbar(r) + banners()}<div class="view">${body}</div></main>`;
  document.querySelectorAll("[data-scroll]").forEach((el) => { const s = scrolls[el.dataset.scroll]; if (el.dataset.scroll.startsWith("tl-")) { el.scrollTop = nav || !s || s.bottom ? el.scrollHeight : s.top; } else if (s && !nav) el.scrollTop = s.top; });
  open.forEach((k) => { const s = document.querySelector(`summary[data-k="${CSS.escape(k)}"]`); if (s) s.parentElement.open = true; });
  document.querySelectorAll("textarea[data-input]").forEach(grow);
  renderLayer();
  AFTER.forEach((f) => { try { f(r); } catch (e) { console.error(e); } });
  if (ui.restore) { const t = document.querySelector(`[data-k="${CSS.escape(ui.restore)}"]`); ui.restore = null; if (t) { t.focus(); return; } }
  if (nav) { const k2 = ui.isBack && ui.back[r.hash]; const t = k2 && document.querySelector(`[data-k="${CSS.escape(k2)}"]`); if (t) { t.focus(); return; } const h = document.querySelector(".view [data-title]"); if (h) h.focus({ preventScroll: true }); return; }
  if (key) { const t = document.querySelector(`[data-k="${CSS.escape(key)}"]`); if (t) { t.focus({ preventScroll: true }); if (sel && typeof t.selectionStart === "number") try { t.setSelectionRange(sel[0], sel[1]); } catch (e) {} } }
}
function grow(t) { t.style.height = "auto"; t.style.height = Math.min(t.scrollHeight, 220) + "px"; }
