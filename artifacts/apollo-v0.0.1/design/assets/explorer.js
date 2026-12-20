/* Apollo v0.0.1 — Files Explorer (F1.2, F1.3) and the workspace-panel file picker.
   The tree shows folders only; the active folder's documents appear once, in a windowed list with sorting and scoped
   search. Managed folders support new folder, rename, move, trash and restore. Source folders follow their grant:
   a read grant never shows write actions as available. Document IDs, revision links and graph links survive moves. */
"use strict";
const XROW = 40; const XOVER = 8;
const XV = { items: [], c: null, dir: null, search: false, sel: null };
const xKey = (it) => (it.kind === "dir" ? "d:" + it.dir : "f:" + it.e.id);
const xRoot = (c) => (A.project(c) ? "files/projects/" + c + "/" : "files/" + c + "/");
const xLabel = (c, dir) => (dir === "" ? pname(c) : dir === "@source" ? T("Source folder") : A.project(c) && dir === "reports" ? T("Reports") : A.project(c) && dir === "documents" ? T("Documents") : A.fs.nameOf(dir));
const xWhere = (c, dir) => (A.fs.isSrcDir(dir) ? (A.project(c) || {}).source + (dir.slice(8) ? "\\" + dir.slice(8).replace(/\//g, "\\") : "") : xRoot(c) + (dir ? dir + "/" : ""));
function xHref(c, dir, extra) { const q = new URLSearchParams(); if (dir) q.set("dir", dir); Object.entries(extra || {}).forEach(([k, v]) => { if (v != null && v !== "") q.set(k, v); }); const s = q.toString(); return `#/files/${c}${s ? "?" + s : ""}`; }
const xSize = (s) => { const m = String(s || "").match(/([\d.]+)\s*(KB|MB|GB)/); return m ? Number(m[1]) * { KB: 1, MB: 1024, GB: 1048576 }[m[2]] : 0; };
const xCmp = (a, b) => a.localeCompare(b, "vi", { numeric: true, sensitivity: "base" });
const xRel = (c, e, base) => { let d = A.fs.dirOf(e.c, e.path); if (base != null && e.c === c) { if (d === base) return ""; if (base && d.startsWith(base + "/")) d = d.slice(base.length + 1); } return (e.c !== c ? pname(e.c) + " › " : "") + (d === "@source" ? T("Source folder") : d.replace(/^@source\//, T("Source folder") + " › ").replace(/\//g, " › ")); };
const xTag = (s) => String(s).replace(/[^a-z0-9_-]/gi, (ch) => "_" + ch.charCodeAt(0).toString(36));

/* ---------- Folder tree (folders only) ---------- */
function xTree(c, dir, kp) {
  kp = kp || "";
  const open = G.xopen || (G.xopen = {});
  const here = c + "|" + dir; if (c && ui.xopened !== here) { ui.xopened = here; let d = dir; open[c + "|"] = true; while (d) { d = A.fs.parentDir(d); open[c + "|" + d] = true; } }
  const node = (cc, dd, depth, icon) => {
    const f = A.fs.folderAt(cc, dd); const kids = f ? f.subs.slice().sort((a, b) => (a === "@source") - (b === "@source") || xCmp(A.fs.nameOf(a), A.fs.nameOf(b))) : [];
    const k = cc + "|" + dd; const isOpen = !!open[k] && kids.length > 0; const cur = cc === c && dd === dir; const ro = A.fs.isSrcDir(dd); const gid = kp + "tg-" + xTag(k); const label = xLabel(cc, dd);
    return `<li><div class="tn${cur ? " on" : ""}" style="--d:${depth}">${kids.length ? `<button class="tt" data-act="xtoggle" data-key="${esc(k)}" aria-expanded="${isOpen}" aria-controls="${gid}" aria-label="${T(isOpen ? "Collapse" : "Expand")} ${esc(label)}" data-k="${kp}tt-${esc(k)}">${ic("chev-r", "xs")}</button>` : `<span class="tt-sp"></span>`}<a href="${xHref(cc, dd)}" data-k="${kp}tn-${esc(k)}" ${cur ? 'aria-current="page"' : ""} ${ro ? `title="${T("Read-only source folder")}"` : ""}>${ic(icon, "s")}<span class="ell grow">${esc(label)}</span>${ro && dd === "@source" ? ic("lock", "xs") : ""}</a></div>${isOpen ? `<ul class="clean" id="${gid}" role="group">${kids.map((d) => node(cc, d, depth + 1, d === "@source" ? "external" : "folder")).join("")}</ul>` : ""}</li>`;
  };
  const nTrash = A.fs.trash().length;
  return `<nav class="xtree" aria-label="${T("Folders")}"><a class="tn-top" href="#/files" data-k="${kp}fc-home" ${!c && !XV.trash ? 'aria-current="page"' : ""}>${ic("layout", "s")}<span class="grow">${T("Overview")}</span></a>
    <div class="dir">${T("Personal")}</div><ul class="clean">${node("wiki", "", 0, "note")}${node("digest", "", 0, "list")}</ul>
    <div class="dir">${T("Projects")}</div><ul class="clean">${A.projects.map((p) => node(p.id, "", 0, "folder")).join("")}</ul>
    <a class="tn-top" href="#/files/trash" data-k="${kp}fc-trash" ${XV.trash ? 'aria-current="page"' : ""}>${ic("trash", "s")}<span class="grow">${T("Trash")}</span>${nTrash ? `<span class="xs faint">${nTrash}</span>` : ""}</a></nav>`;
}
function filesPane(c, f, dir) {
  const d = dir != null ? dir : f ? A.fs.dirOf(f.c || c, f.path) : c ? "" : null;
  return `<aside class="listpane files-pane" ${G.xtree === false ? 'data-collapsed="true"' : ""}><div class="lp-h"><h2 class="lp-title">${T("Files")}</h2><button class="btn sm" data-act="ingest-open" data-k="ingest-open" title="${T("Save an approved URL or a local document to your Wiki")}">${ic("plus", "xs")}${T("Add to Wiki")}</button></div>
    <div class="lp-b">${xTree(f ? f.c || c : c, d)}</div>
    <div class="lp-f xs faint"><span class="ell" title="${esc(A.S.workspace.root)}">${ic("folder", "xs")} ${esc(A.S.workspace.root)}</span><a href="#/files?tab=graph" data-k="files-graph">${ic("graph", "xs")}${T("Files graph")}</a></div></aside>`;
}

/* ---------- Explorer ---------- */
function xItems(c, dir, q, scope, sort, desc) {
  let items;
  if (q) items = A.fs.search(c, dir, q, scope).map((e) => ({ kind: "file", e }));
  else { const l = A.fs.list(c, dir); items = l.subs.map((s) => ({ kind: "dir", c, dir: s.dir, name: xLabel(c, s.dir), count: s.count })).concat(l.files.map((e) => ({ kind: "file", e }))); }
  const name = (it) => (it.kind === "dir" ? it.name : A.fs.nameOf(it.e.path));
  const key = { name: (a, b) => xCmp(name(a), name(b)), date: (a, b) => (a.kind === "file" ? a.e.day : 0) - (b.kind === "file" ? b.e.day : 0) || xCmp(name(a), name(b)), size: (a, b) => (a.kind === "file" ? xSize(a.e.size) : 0) - (b.kind === "file" ? xSize(b.e.size) : 0) || xCmp(name(a), name(b)) }[sort] || ((a, b) => xCmp(name(a), name(b)));
  const dirs = items.filter((x) => x.kind === "dir").sort((a, b) => (a.dir === "@source") - (b.dir === "@source") || xCmp(a.name, b.name)); const files = items.filter((x) => x.kind === "file").sort(key); if (desc) files.reverse();
  return dirs.concat(files);
}
function xRow(it, i, n) {
  const k = xKey(it); const on = k === XV.sel; const first = !XV.sel && i === 0;
  const name = it.kind === "dir" ? it.name : A.fs.nameOf(it.e.path);
  return `<div class="xr${on ? " on" : ""}" role="option" id="xo-${i}" aria-selected="${on}" aria-posinset="${i + 1}" aria-setsize="${n}" tabindex="${on || first ? 0 : -1}" data-act="xsel" data-i="${i}" data-k="xr-${esc(k)}" style="top:${i * XROW}px">
    <span class="xn">${it.kind === "dir" ? `<span class="xfi${it.dir === "@source" ? " ro" : ""}">${ic(it.dir === "@source" ? "external" : "folder", "s")}</span>` : fi(it.e.type)}<span class="stack"><span class="ell">${esc(name)}</span>${XV.search && it.kind === "file" && xRel(XV.c, it.e, XV.scope === "all" ? null : XV.dir) ? `<span class="xs faint ell">${esc(xRel(XV.c, it.e, XV.scope === "all" ? null : XV.dir))}</span>` : ""}</span></span>
    <span class="xd small faint ell">${it.kind === "dir" ? it.count + " " + T(it.count === 1 ? "item" : "items") : esc(it.e.at)}</span><span class="xz small faint">${it.kind === "dir" ? "—" : esc(it.e.size)}</span></div>`;
}
function xSlice(from, to) { const n = XV.items.length; const a = Math.max(0, from), b = Math.min(n, to); let h = ""; for (let i = a; i < b; i++) h += xRow(XV.items[i], i, n); return { h, a, b }; }
/* Renders only the rows in view plus a small overscan; the selected row is kept so focus is never lost. */
function xWindow(el) {
  el = el || document.querySelector(".xl"); if (!el) return; const inner = el.firstElementChild; if (!inner) return;
  const top = el.scrollTop, h = el.clientHeight || 600; const from = Math.floor(top / XROW) - XOVER, to = Math.ceil((top + h) / XROW) + XOVER;
  const a = document.activeElement; const fk = a && a.closest && a.closest(".xl") === el ? a.dataset.k : null;
  let { h: html, a: s, b: e } = xSlice(from, to); const si = XV.items.findIndex((x) => xKey(x) === XV.sel);
  if (si >= 0 && (si < s || si >= e)) html += xRow(XV.items[si], si, XV.items.length);
  inner.innerHTML = html; el.dataset.rendered = String(inner.children.length); el.dataset.from = String(s); el.dataset.to = String(e);
  const st = document.getElementById("xp-range"); if (st) st.textContent = XV.items.length ? `${s + 1}–${e}` : "0";
  if (fk) { const t = inner.querySelector(`[data-k="${CSS.escape(fk)}"]`); if (t) t.focus({ preventScroll: true }); }
}
function xEnsureVisible(el, i) { if (!el || i < 0) return; const top = i * XROW, bot = top + XROW; if (top < el.scrollTop) el.scrollTop = top; else if (bot > el.scrollTop + el.clientHeight) el.scrollTop = bot - el.clientHeight; }

function xCollectionHead(c, dir) {
  if (dir !== "") return "";
  if (c === "wiki") return `<p class="small muted xp-desc">${scope("personal")} ${T("Your linked research and reference collection. Apollo keeps the index and source sections current; your sections are never overwritten.")}</p>`;
  if (c === "digest") return `<p class="small muted xp-desc">${scope("personal")} ${T("Dated digests from workflows you started. A recurring digest needs an explicit schedule.")}</p>`;
  const p = A.project(c); return p ? `<p class="small muted xp-desc">${T("Project")} · <span class="mono">${esc(xRoot(c))}</span> · ${T("Reports and documents are managed by Apollo. The source folder keeps its own grant.")}</p>` : "";
}
function vExplorer(r, c) {
  const dir = r.q.get("dir") || ""; const f = A.fs.folderAt(c, dir); if (!f) return `<div class="split files" data-detail="true">${filesPane(c, null, "")}<section class="detail">${notFound(T("No folder") + " " + dir)}</section></div>`;
  const q = r.q.get("q") || ""; const scopeQ = r.q.get("scope") === "all" ? "all" : "folder"; const sort = r.q.get("sort") || "name"; const desc = r.q.get("desc") === "1";
  XV.c = c; XV.dir = dir; XV.search = !!q; XV.scope = scopeQ; XV.trash = false; XV.items = xItems(c, dir, q, scopeQ, sort, desc); XV.sel = r.q.get("sel") || null;
  if (XV.sel && !XV.items.some((x) => xKey(x) === XV.sel)) XV.sel = null;
  const selIt = XV.items.find((x) => xKey(x) === XV.sel) || null; const n = XV.items.length; const ro = A.fs.isSrcDir(dir);
  const w = A.fs.canWrite(c, dir); const pinned = A.fs.pins().some(([pc, pd]) => pc === c && pd === dir);
  const crumbs = [`<li><a href="#/files" data-k="bc-files">${T("Files")}</a></li>`]; let acc = "";
  const segs = dir ? (A.fs.isSrcDir(dir) ? ["@source"].concat(dir.slice(8) ? dir.slice(8).split("/") : []) : dir.split("/")) : [];
  const chain = [""].concat(segs.map((s, i) => { if (A.fs.isSrcDir(dir)) return i === 0 ? "@source" : "@source/" + segs.slice(1, i + 1).join("/"); acc = acc ? acc + "/" + s : s; return acc; }));
  chain.forEach((d, i) => crumbs.push(i === chain.length - 1 ? `<li><span aria-current="page">${esc(xLabel(c, d))}</span></li>` : `<li><a href="${xHref(c, d)}" data-k="bc-${esc(d || "root")}">${esc(xLabel(c, d))}</a></li>`));
  const selRo = selIt && (selIt.kind === "dir" ? (A.fs.isSrcDir(selIt.dir) || selIt.dir === "@source" || (A.project(c) && ["reports", "documents"].includes(selIt.dir))) : A.fs.isSrcDir(A.fs.dirOf(selIt.e.c, selIt.e.path)));
  const dis = (cond, why) => (cond ? `aria-disabled="true" title="${esc(why)}"` : "");
  const roWhy = ro ? T("Read-only: this project grants read access to its source folder") : !w.ok ? T("Apollo keeps this level of the workspace layout fixed") : "";
  const selWhy = !selIt ? T("Select a file or folder first") : selRo ? (A.fs.isSrcDir(selIt.kind === "dir" ? selIt.dir : A.fs.dirOf(selIt.e.c, selIt.e.path)) || selIt.dir === "@source" ? T("Read-only: this project grants read access to its source folder") : T("Apollo keeps this level of the workspace layout fixed")) : "";
  const tools = `<div class="xp-tools" role="toolbar" aria-label="${T("Folder actions")}">
      <button class="btn sm xp-folders" data-act="xdrawer" data-k="xp-folders" aria-expanded="${!!ui.xdrawer}" aria-controls="xdrawer">${ic("folder", "xs")}${T("Folders")}</button>
      <button class="ibtn sm xp-collapse" data-act="xtree" data-k="xp-tree" aria-pressed="${G.xtree !== false}" aria-label="${T(G.xtree === false ? "Show folder tree" : "Hide folder tree")}" title="${T(G.xtree === false ? "Show folder tree" : "Hide folder tree")}">${ic("sidebar", "s")}</button>
      <span class="xp-search"><label class="sr" for="xq">${T("Search")}</label>${ic("search", "xs")}<input id="xq" class="input sm" type="search" data-xq="1" data-k="xq" value="${esc(q)}" placeholder="${esc(T("Search in") + " " + xLabel(c, dir))}" autocomplete="off"></span>
      <label class="sr" for="xscope">${T("Search scope")}</label><select id="xscope" class="input sm" data-act-change="xscope" data-k="xscope"><option value="folder" ${scopeQ === "folder" ? "selected" : ""}>${T("This folder")}</option><option value="all" ${scopeQ === "all" ? "selected" : ""}>${T("All Files")}</option></select>
      <span class="grow"></span>
      <button class="btn sm" data-act="xnew" data-k="x-new" aria-label="${T("New folder")}" ${dis(!w.ok, roWhy)}>${ic("plus", "xs")}<span class="hide-800">${T("New folder")}</span></button>
      <button class="btn sm" data-act="xrename" data-k="x-rename" aria-label="${T("Rename")}" ${dis(!selIt || selRo, selWhy)}>${ic("edit", "xs")}<span class="hide-1440">${T("Rename")}</span></button>
      <button class="btn sm" data-act="xmove" data-k="x-move" aria-label="${T("Move…")}" ${dis(!selIt || selRo, selWhy)}>${ic("upload", "xs")}<span class="hide-1440">${T("Move…")}</span></button>
      <button class="btn sm" data-act="xtrash" data-k="x-trash" aria-label="${T("Move to Trash")}" ${dis(!selIt || selRo, selWhy)}>${ic("trash", "xs")}<span class="hide-1440">${T("Move to Trash")}</span></button>
      ${c === "wiki" && dir === "" ? `<button class="btn sm" data-act="ingest-open" data-k="wc-add">${ic("plus", "xs")}<span class="hide-800">${T("Add to Wiki")}</span></button>` : ""}</div>`;
  const msg = ui.xmsg && ui.xmsg.at === r.hash.split("?")[0] ? `<div class="notice ${ui.xmsg.kind || "err"} xp-msg" role="alert" tabindex="-1" data-k="xp-msg">${ic(ui.xmsg.kind === "ok" ? "check" : "lock", "s")}<span class="grow">${ui.xmsg.html}</span><button class="ibtn xs" data-act="xmsg-x" aria-label="${T("Dismiss")}" data-k="xp-msg-x">${ic("x", "xs")}</button></div>` : "";
  /* The standing cue stays one short line; a denied action announces its own outcome once in the alert above it. */
  const roNote = ro ? `<div class="notice off xp-ro">${ic("lock", "s")}<span class="grow"><b>${T("Read-only source folder.")}</b> ${T("Project grant")}: “${esc((A.project(c) || {}).grant || "")}”.</span></div>` : "";
  const sortH = (k, label, cls) => `<button class="xh-b ${cls}" data-act="xsort" data-v="${k}" data-k="xs-${k}" aria-label="${T("Sort by")} ${label}${sort === k ? ", " + T(desc ? "descending" : "ascending") : ""}">${label}${sort === k ? ic(desc ? "down" : "up", "xs") : ""}</button>`;
  const si = XV.items.findIndex((x) => xKey(x) === XV.sel); const winFrom = Math.max(0, (si >= 0 ? si : 0) - 10); const first = xSlice(winFrom, winFrom + 30);
  const emptyList = n ? "" : q ? `<div class="xp-empty">${empty("search", T("No matches"), esc(T("Nothing in") + " " + xLabel(c, dir) + " " + T("matches") + " “" + q + "”."), scopeQ === "folder" ? `<button class="btn sm" data-act="xscope-all" data-k="xq-all">${T("Search all Files")}</button>` : "")}</div>`
    : c === "wiki" && dir === "" ? `<div class="xp-empty">${empty("note", T("Your Wiki is empty"), T("Add an approved URL or a local document. Apollo saves it as Markdown with its source pinned, and you can edit any section."), `<div class="row" style="justify-content:center"><button class="btn primary" data-act="ingest-open" data-k="we-add">${ic("plus", "xs")}${T("Add to Wiki")}</button></div>`)}</div>`
    : `<div class="xp-empty">${empty("folder", T("This folder is empty"), ro ? T("Nothing to show from the source folder.") : T("Create a folder or move documents here."))}</div>`;
  const sheet = W() < 1180 && selIt && ui.xpv === xKey(selIt);
  const body = `<div class="xp-b${sheet ? " sheet-open" : ""}">
    <div class="xp-list" ${n ? "" : 'data-empty="true"'}><div class="xh" role="group" aria-label="${T("Sort")}">${sortH("name", T("Name"), "xn")}${sortH("date", T("Modified"), "xd")}${sortH("size", T("Size"), "xz")}</div>
      ${n ? `<div class="xl" role="listbox" aria-label="${esc((q ? T("Results in") + " " : "") + xLabel(c, dir))}" aria-describedby="xp-status" data-scroll="xl-${esc(c + "|" + dir + "|" + q)}" data-total="${n}" data-workspace-total="${A.fs.total()}" data-rendered="${first.b - first.a}" data-k="xl"><div class="xl-in" style="height:${n * XROW}px">${first.h}</div></div>` : emptyList}
      <div class="xp-status xs faint" id="xp-status" aria-live="polite">${q ? `${n} ${T(n === 1 ? "result" : "results")} ${scopeQ === "all" ? T("in all Files") : T("in") + " " + esc(xLabel(c, dir)) + " " + T("and its subfolders")}` : `${n} ${T(n === 1 ? "item" : "items")}`} · ${T("showing")} <span id="xp-range">${n ? first.a + 1 + "–" + first.b : 0}</span> · ${A.fs.total()} ${T("files in the workspace")}<span class="sr">. ${T("Arrow keys move, Enter opens, F2 renames, Delete moves to Trash.")}</span></div></div>
    ${xPreview(c, dir, selIt, sheet)}</div>`;
  const drawer = ui.xdrawer ? `<div class="xdrawer-scrim" data-act="xdrawer"></div><div class="xdrawer" id="xdrawer" role="dialog" aria-modal="true" aria-label="${T("Folders")}"><div class="row" style="padding:10px 12px;border-bottom:1px solid var(--line)"><b class="grow">${T("Folders")}</b><button class="ibtn sm" data-act="xdrawer" aria-label="${T("Close")}" data-k="xd-close">${ic("x", "s")}</button></div>${xTree(c, dir, "d-")}</div>` : "";
  return `<div class="split files explorer" data-detail="true">${filesPane(c, null, dir)}<section class="detail xp" data-c="${esc(c)}" data-dir="${esc(dir)}">
    <header class="xp-h"><nav aria-label="${T("Breadcrumb")}"><ol class="crumbs clean">${crumbs.join("")}</ol></nav>
      <div class="row xp-title"><h1 class="h2 ell" data-title tabindex="-1">${esc(xLabel(c, dir))}</h1>${ro ? `<span class="scope ro">${ic("lock", "xs")}${T("Read-only")}</span>` : ""}<span class="xs faint mono ell xp-loc">${esc(xWhere(c, dir))}</span><span class="grow"></span>
        <button class="btn xs ghost" data-act="xpin" data-k="x-pin" aria-pressed="${pinned}" aria-label="${T("Pin to Overview")}" title="${T(pinned ? "Pinned to Files Overview" : "Pin to Overview")}">${ic("target", "xs")}<span class="hide-800">${T("Pin to Overview")}</span></button></div>
      ${xCollectionHead(c, dir)}${tools}${msg}${roNote}</header>${body}${drawer}</section></div>`;
}
function xPreview(c, dir, it, sheet) {
  const cls = `xp-prev${sheet ? " sheet" : ""}`;
  if (!it) return `<aside class="${cls}" aria-label="${T("Preview")}"><div class="xp-pe">${ic("file")}<p class="small faint">${T("Select a file to preview it. Enter opens it; double-click works too.")}</p></div></aside>`;
  const back = sheet ? `<button class="btn xs" data-act="xpv-close" data-k="xpv-close">${ic("back", "xs")}${T("Back to list")}</button>` : "";
  if (it.kind === "dir") { const l = A.fs.list(c, it.dir); const ro = A.fs.isSrcDir(it.dir); const files = l.files.length;
    return `<aside class="${cls}" aria-label="${T("Preview")}" ${sheet ? 'role="dialog" aria-modal="false"' : ""}>${back}<div class="xp-ph"><span class="xfi big${ro ? " ro" : ""}">${ic(ro ? "external" : "folder")}</span><h2 class="h3 ell" tabindex="-1" data-k="xpv-h">${esc(it.name)}</h2></div>
      <dl class="kv small"><dt>${T("Location")}</dt><dd class="mono ell">${esc(xWhere(c, it.dir))}</dd><dt>${T("Contains")}</dt><dd>${l.subs.length} ${T(l.subs.length === 1 ? "folder" : "folders")} · ${files} ${T(files === 1 ? "file" : "files")}</dd><dt>${T("Access")}</dt><dd>${ro ? `${ic("lock", "xs")} ${T("Read-only · project read grant")}` : A.project(c) && ["reports", "documents"].includes(it.dir) ? T("Managed by Apollo · layout folder") : T("Managed by Apollo · you can edit")}</dd></dl>
      <div class="row wrap mt-12"><a class="btn sm primary" href="${xHref(c, it.dir)}" data-k="xpv-open">${T("Open folder")}</a></div></aside>`; }
  const e = it.e; const loc = A.fs.dirOf(e.c, e.path); const ro = A.fs.isSrcDir(loc); const href = fileHref(e.c, e.path);
  const prev = typeof e.content === "string" ? `<div class="md xp-md">${md(e.content.split("\n").slice(0, 14).join("\n"))}</div>` : `<div class="xp-viewer">${viewer(e.type, e.content)}</div>`;
  return `<aside class="${cls}" aria-label="${T("Preview")}" ${sheet ? 'role="dialog" aria-modal="false"' : ""}>${back}<div class="xp-ph">${fi(e.type)}<h2 class="h3 ell" tabindex="-1" data-k="xpv-h" title="${esc(A.fs.nameOf(e.path))}">${esc(A.fs.nameOf(e.path))}</h2></div>
    <dl class="kv small"><dt>${T("Location")}</dt><dd class="mono ell" title="${esc(xWhere(e.c, loc))}">${esc(xWhere(e.c, loc))}</dd><dt>${T("Revision")}</dt><dd>r${e.rev} · ${esc(e.by)} · ${esc(e.at)}</dd><dt>${T("Document ID")}</dt><dd><span class="mono">${esc(e.id)}</span> <span class="xs faint">${T("stays the same after rename or move")}</span></dd>${ro ? `<dt>${T("Access")}</dt><dd>${ic("lock", "xs")} ${T("Read-only · project read grant")}</dd>` : ""}</dl>
    <div class="row wrap mt-8"><a class="btn sm primary" href="${href}" data-k="xpv-open">${T("Open")}</a><a class="btn sm" href="${fileHref(e.c, e.path, "doc=" + e.id + "&rev=" + e.rev)}" data-k="xpv-rev" title="${T("Link to this exact revision")}">r${e.rev} ${T("link")}</a>${e.c === "wiki" || e.c === "digest" || /^reports\//.test(e.path) ? `<a class="btn sm ghost" href="#/files?tab=graph" data-k="xpv-graph">${ic("graph", "xs")}${T("Files graph")}</a>` : ""}</div>
    <div class="xp-pb">${prev}</div></aside>`;
}

/* ---------- Trash ---------- */
function vTrash() {
  XV.trash = true; XV.c = null; const items = A.fs.trash();
  return `<div class="split files" data-detail="true">${filesPane(null, null, null)}<section class="detail"><div class="page-scroll"><div class="page">
    <nav aria-label="${T("Breadcrumb")}"><ol class="crumbs clean"><li><a href="#/files" data-k="bc-files">${T("Files")}</a></li><li><span aria-current="page">${T("Trash")}</span></li></ol></nav>
    ${titleH1(T("Trash"))}<p class="sub small">${T("Items stay here for 30 days. Restoring puts them back with the same document IDs, history and links.")}</p>
    ${ui.xmsg && ui.xmsg.at === "#/files/trash" ? `<div class="notice ${ui.xmsg.kind || "err"}" role="alert" tabindex="-1" data-k="xp-msg">${ic(ui.xmsg.kind === "ok" ? "check" : "alert", "s")}<span class="grow">${ui.xmsg.html}</span></div>` : ""}
    ${items.length ? `<div class="card list mt-16">${items.map((t) => `<div class="li"><span class="xfi">${ic(t.kind === "folder" ? "folder" : "file", "s")}</span><span class="stack grow"><span class="t ell">${esc(t.name)}</span><span class="xs faint ell">${T("From")} ${esc(xWhere(t.c, t.dir))} · ${esc(t.at)}${t.kind === "folder" ? " · " + t.files.length + " " + T(t.files.length === 1 ? "file" : "files") : ""}</span></span><button class="btn sm" data-act="xrestore" data-tid="${t.tid}" data-k="tr-${t.tid}">${T("Restore")}<span class="sr"> ${esc(t.name)}</span></button></div>`).join("")}</div>`
      : empty("trash", T("Trash is empty"), T("Deleted files and folders from managed collections appear here. Source folders are never deleted from Apollo."))}</div></div></section></div>`;
}

/* ---------- Dialogs: new folder, rename, move, restore conflict; and the Chat file picker ---------- */
function xFolderOptions(cur) {
  const out = []; const walk = (c, dir, depth) => { const f = A.fs.folderAt(c, dir); if (!f) return; const w = A.fs.canWrite(c, dir); out.push({ c, dir, depth, w, label: dir ? xLabel(c, dir) : pname(c) });
    f.subs.slice().sort((a, b) => (a === "@source") - (b === "@source") || xCmp(A.fs.nameOf(a), A.fs.nameOf(b))).forEach((d) => { if (A.fs.isSrcDir(d) && d !== "@source") return; if (cur && cur.c === c && cur.dir && (d === cur.dir || d.startsWith(cur.dir + "/"))) return; if (/^(archive\/\d{4}\/\d{2})$/.test(d)) return; walk(c, d, depth + 1); }); };
  ["wiki", "digest"].concat(A.projects.map((p) => p.id)).forEach((c) => walk(c, "", 0)); return out;
}
function layerExplorer() {
  const d = ui.xdlg; if (!d) return "";
  if (d.type === "name") {
    const err = d.err ? `<p class="field-err" id="xn-err" role="alert">${d.err}${d.suggestion ? ` <button class="btn xs" data-act="xn-suggest" data-k="xn-suggest">${T("Use")} “${esc(d.suggestion)}”</button>` : ""}</p>` : "";
    return `<div class="overlay" data-act="overlay-x"><form class="dialog sm" role="dialog" aria-modal="true" aria-labelledby="xn-h" onsubmit="return false"><h2 id="xn-h">${T(d.mode === "new" ? "New folder" : "Rename")}</h2><div class="db">
      <p class="small faint">${T("In")} <span class="mono">${esc(xWhere(d.c, d.dir))}</span></p>
      <label class="field"><span>${T("Name")}</span><input class="input" id="xn-name" data-k="xn-name" value="${esc(d.value)}" ${d.err ? 'aria-invalid="true" aria-describedby="xn-err"' : ""} autocomplete="off"></label>${err}
      ${d.mode === "rename" && d.id ? `<p class="hint">${T("The document ID")} <span class="mono">${esc(d.id)}</span> ${T("and its revision links stay the same.")}</p>` : d.mode === "rename" ? `<p class="hint">${T("Documents inside keep their IDs and revision links.")}</p>` : ""}</div>
      <div class="df"><button class="btn" data-act="overlay-close" data-k="xn-cancel">${T("Cancel")}</button><button class="btn primary" data-act="xn-save" data-k="xn-save">${T(d.mode === "new" ? "Create" : "Rename")}</button></div></form></div>`;
  }
  if (d.type === "move") {
    const opts = xFolderOptions(d.items.find((x) => !x.id) ? d.items.find((x) => !x.id) : null);
    const rows = opts.map((o, i) => { const sel = d.to && d.to.c === o.c && d.to.dir === o.dir; const why = o.w.ok ? "" : o.w.reason === "read_grant" ? T("Read-only: project read grant") : T("Layout folder"); return `<li><button class="xm-o${sel ? " on" : ""}" role="option" aria-selected="${!!sel}" ${o.w.ok ? "" : 'aria-disabled="true"'} data-act="xm-pick" data-i="${i}" data-k="xm-${i}" style="--d:${o.depth}">${ic(o.dir === "@source" ? "external" : o.dir ? "folder" : o.c === "wiki" ? "note" : o.c === "digest" ? "list" : "folder", "s")}<span class="ell grow">${esc(o.label)}</span>${why ? `<span class="xs faint">${o.w.reason === "read_grant" ? ic("lock", "xs") : ""}${esc(why)}</span>` : ""}</button></li>`; }).join("");
    ui.xmOpts = opts;
    return `<div class="overlay" data-act="overlay-x"><div class="dialog" role="dialog" aria-modal="true" aria-labelledby="xm-h"><h2 id="xm-h">${T("Move")} “${esc(d.label)}”</h2><div class="db">
      <p class="small faint">${T("Choose a managed folder. Source folders stay read-only under a read grant.")}</p>
      <ul class="clean xm-list" role="listbox" aria-label="${T("Destination folder")}">${rows}</ul>
      ${d.err ? `<div class="notice ${d.conflict ? "warn" : "err"}" role="alert">${ic("alert", "s")}<span class="grow">${d.err}</span>${d.conflict ? `<button class="btn xs" data-act="xm-keep" data-k="xm-keep">${T("Keep both")}</button>` : ""}</div>` : ""}
      <p class="hint">${T("Moving keeps document IDs, history, citations and graph links.")}</p></div>
      <div class="df"><button class="btn" data-act="overlay-close" data-k="xm-cancel">${T("Cancel")}</button><button class="btn primary" data-act="xm-go" data-k="xm-go" ${d.to ? "" : 'aria-disabled="true"'}>${T("Move here")}</button></div></div></div>`;
  }
  if (d.type === "restore") return `<div class="overlay" data-act="overlay-x"><div class="dialog sm" role="dialog" aria-modal="true" aria-labelledby="xr-h"><h2 id="xr-h">${T("Name already in use")}</h2><div class="db">
      <p class="small">${T("A file or folder named")} <b>${esc(d.name)}</b> ${T("already exists in")} <span class="mono">${esc(xWhere(d.c, d.dir))}</span>. ${T("Nothing was overwritten.")}</p></div>
      <div class="df"><button class="btn" data-act="overlay-close" data-k="xr-cancel">${T("Cancel")}</button><button class="btn primary" data-act="xr-as" data-k="xr-as">${T("Restore as")} “${esc(d.suggestion)}”</button></div></div></div>`;
  return "";
}
function layerPicker() {
  if (ui.overlay !== "picker") return ""; const pk = ui.pk || (ui.pk = { q: "", i: 0 }); const t = ptask(pk.task); const proj = t ? t.project : G.project;
  const v = pk.q.trim(); let list, label, more = 0;
  if (v) { const all = A.fs.search(null, "", v, "all"); more = Math.max(0, all.length - 50); list = all.slice(0, 50); label = `${all.length} ${T(all.length === 1 ? "result" : "results")}`; }
  else { const ix = A.fs.index().all; list = ix.filter((e) => !e.bulk).sort((a, b) => b.day - a.day).slice(0, 8); label = T("Recent"); }
  pk.n = list.length; pk.i = Math.min(pk.i, Math.max(0, list.length - 1)); ui.pkList = list;
  return `<div class="overlay" data-act="overlay-x"><div class="palette picker" role="dialog" aria-modal="true" aria-labelledby="pk-h"><h2 class="sr" id="pk-h">${T("Open a file beside Chat")}</h2>
    <div class="pi">${ic("search", "s")}<input id="pk-q" data-k="pk-q" role="combobox" aria-expanded="true" aria-controls="pk-list" aria-activedescendant="pk-${pk.i}" aria-autocomplete="list" placeholder="${T("Find a file in Files…")}" value="${esc(pk.q)}" autocomplete="off"></div>
    <div class="pk-g xs faint">${esc(label)} · ${T("opens at its current revision in a new tab")}</div>
    <ul class="clean" id="pk-list" role="listbox" aria-label="${esc(label)}">${list.map((e, i) => `<li role="option" id="pk-${i}" aria-selected="${i === pk.i}" data-act="pk-go" data-i="${i}">${fi(e.type)}<span class="grow ell">${esc(A.fs.nameOf(e.path))}</span><span class="xs faint ell" style="max-width:45%">${esc(pname(e.c))} › ${esc(xRel(e.c, e).replace(pname(e.c) + " › ", "") || T("top level"))} · r${e.rev}</span></li>`).join("") || `<li class="empty small">${T("No files match.")}</li>`}</ul>
    ${more ? `<div class="pk-g xs faint">${more} ${T("more · refine the search")}</div>` : ""}
    <div class="pk-f xs"><a href="#/files/${esc(proj || "wiki")}" data-act="overlay-close-nav" data-k="pk-browse">${ic("folder", "xs")}${T("Browse in Files")}</a><span class="faint">↑↓ ${T("to move")} · Enter ${T("to open")} · Esc ${T("to close")}</span></div></div></div>`;
}

/* ---------- Workspace panel without a task: tab strip, empty state and picker ---------- */
const NEWT = { id: "new", project: null, artifacts: [], plan: [], feed: [{}], isNew: true };
const ptask = (id) => (id === "new" || id == null ? Object.assign(NEWT, { project: G.project }) : A.task(id));
function newPanel() {
  const t = ptask("new"); const tabs = docTabs(t); let tab = G.ptab.new; if (!/^d\d+$/.test(tab || "") || !tabs[Number(tab.slice(1))]) tab = tabs.length ? "d0" : null;
  const body = tab ? docBody(t, tabs[Number(tab.slice(1))], Number(tab.slice(1))) : `<div class="wp-empty">${empty("sidebar-r", T("Nothing open yet"), T("Open files, reports and citations here, beside the conversation. Each tab keeps its exact revision."), `<button class="btn sm primary" data-act="pk-open" data-id="new" data-k="wp-empty-open">${ic("plus", "xs")}${T("Open a file")}</button>`)}</div>`;
  return panelStrip(t, [], tab) + `<div class="wp-b" data-scroll="wp-new">${body}</div>`;
}
function panelStrip(t, fixed, tab) {
  const tabs = docTabs(t);
  const tabBtn = (id, label, extra) => `<button class="tab" role="tab" aria-selected="${tab === id}" tabindex="${tab === id ? 0 : -1}" data-act="ptab" data-id="${t.id}" data-tab="${id}" data-k="ptab-${id}" ${extra || ""}>${label}</button>`;
  return `<div class="wp-h" role="tablist" aria-label="${T("Workspace tabs")}"><button class="btn xs wp-back" data-act="panel-back" data-k="panel-back" aria-label="${T("Back to Chat")}" title="${T("Back to Chat")}">${ic("back", "xs")}<span class="wp-back-l">${T("Back to Chat")}</span></button>
    <div class="wp-tabs">${fixed.map(([id, l]) => tabBtn(id, esc(l))).join("")}${fixed.length && tabs.length ? `<span class="wp-sep" aria-hidden="true"></span>` : ""}
    ${tabs.map((d, i) => { const name = tabName(t, d); return `<span class="doctab ${tab === "d" + i ? "on" : ""}">${tabBtn("d" + i, `${fi(d.art != null ? (t.artifacts[d.art] || {}).type : ftype(name))}<span class="ell">${esc(name)}</span>${tabRev(d)}`, `title="${esc(tabLabel(t, d))}" aria-label="${esc(tabLabel(t, d))}" aria-keyshortcuts="Delete"`)}<button class="ibtn xs" data-act="tab-close" data-id="${t.id}" data-i="${i}" aria-label="${T("Close tab")} ${esc(tabLabel(t, d))}" data-k="tabx-${i}" tabindex="-1">${ic("x", "xs")}</button></span>`; }).join("")}</div>
    <button class="ibtn sm wp-add" data-act="pk-open" data-id="${t.id}" aria-label="${T("Open a file in a new tab")}" title="${T("Open a file in a new tab")}" data-k="wp-add" aria-haspopup="dialog">${ic("plus", "s")}</button>${tabs.length ? "" : `<span class="xs faint wp-hint hide-1180">${T("No files open")}</span>`}
    <button class="ibtn sm" data-act="panel" aria-label="${T("Close panel")}" data-k="panel-close">${ic("x", "s")}</button></div>`;
}
function tabName(t, d) { if (d.art != null) { const a = t.artifacts[d.art]; return a ? a.name : "?"; } const f = tabDoc(d); return (f ? f.path : d.p).split("/").pop(); }

/* ---------- Actions ---------- */
function xNavSel(key, opts) { const r = route(); const q = new URLSearchParams(r.q); if (key) q.set("sel", key); else q.delete("sel"); const h = `#/files/${r.a}?${q}`.replace(/\?$/, ""); try { history.replaceState(null, "", h); } catch (e) {} ui.restore = opts && opts.restore ? opts.restore : key ? "xr-" + key : null; render(); }
function xSetQuery(patch) { const r = route(); const q = new URLSearchParams(r.q); Object.entries(patch).forEach(([k, v]) => { if (v == null || v === "") q.delete(k); else q.set(k, v); }); q.delete("sel"); const h = `#/files/${r.a}${q.toString() ? "?" + q : ""}`; try { history.replaceState(null, "", h); } catch (e) {} render(); }
function xOpenItem(it) { if (!it) return; if (it.kind === "dir") go(xHref(XV.c, it.dir)); else go(fileHref(it.e.c, it.e.path)); }
function xSelItem() { return XV.items.find((x) => xKey(x) === XV.sel) || null; }
function xItemRef(it) { return it.kind === "dir" ? { c: XV.c, dir: it.dir } : { id: it.e.id }; }
/* A denial says once what was refused and why; the standing cue already names the grant, so the alert does not repeat it. */
function xDenied(res, action) {
  const what = { "create folders": T("New folder not created."), rename: T("Rename denied."), move: T("Move denied."), delete: T("Move to Trash denied.") }[action] || T("Not allowed here.");
  const why = res.reason === "read_grant" ? `<b>${what}</b> ${T("The project grants read access only, so Apollo can't change this source folder.")}`
    : res.reason === "layout" ? `<b>${what}</b> ${T("Apollo keeps this level of the workspace layout fixed. Use Reports or Documents inside the project.")}` : esc(res.code || "");
  ui.xmsg = { at: route().hash.split("?")[0], kind: "err", html: why }; ui.restore = "xp-msg"; render();
}
const XACTIONS = {
  xsel: (el, e) => { const it = XV.items[Number(el.dataset.i)]; if (!it) return; const k = xKey(it); if (e && e.detail >= 2) { xOpenItem(it); return; } ui.xmsg = null; if (W() < 1180) { ui.xpv = k; xNavSel(k, { restore: "xpv-h" }); } else xNavSel(k); },
  xtoggle: (el) => { const open = G.xopen || (G.xopen = {}); open[el.dataset.key] = !open[el.dataset.key]; saveG(); ui.restore = el.dataset.k; render(); },
  xtree: () => { G.xtree = G.xtree === false; saveG(); ui.restore = "xp-tree"; render(); },
  xdrawer: () => { ui.xdrawer = !ui.xdrawer; ui.restore = ui.xdrawer ? "d-tn-" + XV.c + "|" + XV.dir : "xp-folders"; render(); },
  xsort: (el) => { const r = route(); const cur = r.q.get("sort") || "name"; const v = el.dataset.v; xSetQuery({ sort: v === "name" ? null : v, desc: cur === v && r.q.get("desc") !== "1" ? "1" : null }); ui.restore = el.dataset.k; render(); },
  "xscope-all": () => { xSetQuery({ scope: "all" }); ui.restore = "xq"; render(); },
  xpin: () => { const res = A.ops.fsPin(XV.c, XV.dir); ui.restore = "x-pin"; toast(T(res.pinned ? "Pinned to Files Overview" : "Removed from Files Overview")); },
  "xmsg-x": () => { ui.xmsg = null; ui.restore = "xq"; render(); },
  "xpv-close": () => { const k = ui.xpv; ui.xpv = null; ui.restore = k ? "xr-" + k : "xq"; render(); },
  xnew: (el) => { const w = A.fs.canWrite(XV.c, XV.dir); if (!w.ok) return xDenied(w, "create folders"); ui.xdlg = { type: "name", mode: "new", c: XV.c, dir: XV.dir, value: T("New folder") }; ui.overlay = "xdlg"; ui.opener = el.dataset.k; renderLayer(); const i = document.getElementById("xn-name"); i.focus(); i.select(); },
  xrename: (el) => { const it = xSelItem(); if (!it) return; const ref = xItemRef(it); const name = it.kind === "dir" ? A.fs.nameOf(it.dir) : A.fs.nameOf(it.e.path);
    const probe = it.kind === "dir" ? (A.fs.isSrcDir(it.dir) || it.dir === "@source" || (A.project(XV.c) && ["reports", "documents"].includes(it.dir)) ? { ok: false, reason: it.dir === "@source" || A.fs.isSrcDir(it.dir) ? "read_grant" : "layout" } : { ok: true }) : A.fs.canWrite(it.e.c, A.fs.dirOf(it.e.c, it.e.path));
    if (!probe.ok) return xDenied(probe, "rename");
    ui.xdlg = { type: "name", mode: "rename", ref, id: ref.id, c: XV.c, dir: it.kind === "dir" ? A.fs.parentDir(it.dir) : A.fs.dirOf(it.e.c, it.e.path), value: name }; ui.overlay = "xdlg"; ui.opener = (el && el.dataset.k) || "x-rename"; renderLayer();
    const i = document.getElementById("xn-name"); i.focus(); const dot = it.kind === "file" ? name.lastIndexOf(".") : -1; i.setSelectionRange(0, dot > 0 ? dot : name.length); },
  "xn-suggest": () => { ui.xdlg.value = ui.xdlg.suggestion; ui.xdlg.err = null; ui.xdlg.suggestion = null; renderLayer(); document.getElementById("xn-name").focus(); },
  "xn-save": () => { const d = ui.xdlg; const v = document.getElementById("xn-name").value; d.value = v; const res = d.mode === "new" ? A.ops.fsNewFolder(d.c, d.dir, v) : A.ops.fsRename(d.ref, v);
    if (!res.ok) { if (res.code === "denied") { closeLayer(false); ui.xdlg = null; return xDenied(res, d.mode === "new" ? "create folders" : "rename"); }
      d.err = res.code === "name_conflict" ? `${T("A file or folder named")} “${esc(res.name)}” ${T("already exists here.")}` : res.why === "empty" ? T("Enter a name.") : res.why === "long" ? T("Use 120 characters or fewer.") : `${T("Names can't contain these characters:")} <span class="mono">${esc('\\ / : * ? " < > |')}</span> ${T("They also can't end with a dot or a space.")}`;
      d.suggestion = res.suggestion || null; renderLayer(); const i = document.getElementById("xn-name"); i.focus(); return; }
    ui.xdlg = null; ui.overlay = null; renderLayer();
    if (d.mode === "new") { ui.xmsg = null; go(xHref(res.c, d.dir, { sel: "d:" + res.dir })); ui.restore = "xr-d:" + res.dir; toast(T("Folder created")); return; }
    if (res.same) { closeLayer(); return; }
    const key = res.id ? "f:" + res.id : "d:" + res.dir; ui.xmsg = { at: route().hash.split("?")[0], kind: "ok", html: res.id ? `${T("Renamed.")} ${T("Links, citations and the Files graph still point to")} <span class="mono">${esc(res.id)}</span>.` : `${T("Folder renamed.")} ${T("Documents inside keep their IDs and revision links.")}` };
    xNavSel(key); },
  xmove: (el) => { const it = xSelItem(); if (!it) return; const ref = xItemRef(it); const src = it.kind === "dir" ? it.dir : A.fs.dirOf(it.e.c, it.e.path);
    if (A.fs.isSrcDir(src) || (it.kind === "dir" && (it.dir === "@source" || (A.project(XV.c) && ["reports", "documents"].includes(it.dir))))) return xDenied({ reason: A.fs.isSrcDir(src) ? "read_grant" : "layout" }, "move");
    ui.xdlg = { type: "move", items: [ref], label: it.kind === "dir" ? it.name : A.fs.nameOf(it.e.path), to: null }; ui.overlay = "xdlg"; ui.opener = (el && el.dataset.k) || "x-move"; renderLayer(); const f = document.querySelector("#layer .xm-o:not([aria-disabled])"); if (f) f.focus(); },
  "xm-pick": (el) => { const o = ui.xmOpts[Number(el.dataset.i)]; if (!o) return; ui.xdlg.to = { c: o.c, dir: o.dir }; ui.xdlg.err = null; ui.xdlg.conflict = false; renderLayer(); const b = document.querySelector(`#layer [data-k="xm-${el.dataset.i}"]`); if (b) b.focus(); },
  "xm-go": (el, e, keep) => { const d = ui.xdlg; if (!d.to) return; const res = A.ops.fsMove(d.items, d.to.c, d.to.dir, { keepBoth: !!keep });
    if (!res.ok) { d.conflict = res.code === "name_conflict"; d.err = res.code === "name_conflict" ? `${T("A file or folder named")} “${esc(res.names[0])}” ${T("already exists in")} ${esc(xLabel(d.to.c, d.to.dir))}. ${T("Keep both saves yours as")} “${esc(res.suggestion)}”.` : res.code === "into_itself" ? T("A folder can't move into itself.") : res.reason === "read_grant" ? T("That folder is read-only under the project's read grant.") : T("That level of the workspace layout is fixed.");
      renderLayer(); const b = document.querySelector(d.conflict ? '#layer [data-k="xm-keep"]' : '#layer [data-k="xm-go"]'); if (b) b.focus(); return; }
    ui.xdlg = null; ui.overlay = null; renderLayer(); const ref = d.items[0]; const at = "#/files/" + d.to.c;
    const sel = ref.id ? "f:" + ref.id : "d:" + (d.to.dir ? d.to.dir + "/" : "") + d.label;
    ui.xmsg = { at, kind: "ok", html: `${T("Moved to")} ${esc(xLabel(d.to.c, d.to.dir))}. ${T("Document IDs, history, citations and graph links are unchanged.")}` };
    go(xHref(d.to.c, d.to.dir, { sel })); ui.restore = "xr-" + sel; },
  "xm-keep": (el, e) => XACTIONS["xm-go"](el, e, true),
  xtrash: () => { const it = xSelItem(); if (!it) return; const ref = xItemRef(it); const res = A.ops.fsTrash([ref]); if (!res.ok) return xDenied(res, "delete");
    const i = XV.items.indexOf(it); const name = it.kind === "dir" ? it.name : A.fs.nameOf(it.e.path); ui.xundo = res.tids[0];
    ui.xmsg = { at: route().hash.split("?")[0], kind: "ok", html: `“${esc(name)}” ${T("moved to Trash.")} <button class="btn xs" data-act="xundo" data-k="x-undo">${T("Undo")}</button> <a href="#/files/trash" data-k="x-totrash">${T("Open Trash")}</a>` };
    const nx = XV.items.filter((x) => x !== it)[Math.min(i, XV.items.length - 2)]; xNavSel(nx ? xKey(nx) : null, { restore: "x-undo" }); },
  xundo: () => { const res = A.ops.fsRestore(ui.xundo); ui.xmsg = null; if (res.ok) { toast(T("Restored")); xNavSel(res.id ? "f:" + res.id : "d:" + res.dir); } },
  xrestore: (el) => { const res = A.ops.fsRestore(el.dataset.tid); if (res.ok) { ui.xmsg = { at: "#/files/trash", kind: "ok", html: `${T("Restored to")} <a href="${res.path ? fileHref(res.c, res.path) : xHref(res.c, res.dir)}" data-k="tr-go">${esc(res.path ? xWhere(res.c, A.fs.dirOf(res.c, res.path)) + A.fs.nameOf(res.path) : xWhere(res.c, res.dir))}</a>.` }; ui.restore = "tr-go"; render(); return; }
    if (res.code === "name_conflict") { const rec = A.fs.trash().find((x) => x.tid === el.dataset.tid); ui.xdlg = { type: "restore", tid: rec.tid, name: res.name, suggestion: res.suggestion, c: rec.c, dir: rec.dir }; ui.overlay = "xdlg"; ui.opener = el.dataset.k; renderLayer(); document.querySelector('#layer [data-k="xr-as"]').focus(); } },
  "xr-as": () => { const d = ui.xdlg; const res = A.ops.fsRestore(d.tid, { as: d.suggestion }); ui.xdlg = null; ui.overlay = null; renderLayer(); if (res.ok) { ui.xmsg = { at: "#/files/trash", kind: "ok", html: `${T("Restored as")} <a href="${res.path ? fileHref(res.c, res.path) : xHref(res.c, res.dir)}" data-k="tr-go">${esc(d.suggestion)}</a>. ${T("Document IDs and history are unchanged.")}` }; ui.restore = "tr-go"; render(); } },
  "pk-open": (el) => { ui.pk = { q: "", i: 0, task: el.dataset.id }; ui.overlay = "picker"; ui.opener = el.dataset.k; renderLayer(); document.getElementById("pk-q").focus(); },
  "pk-go": (el) => { const e = ui.pkList[Number(el.dataset.i)]; if (!e) return; const t = ptask(ui.pk.task); ui.overlay = null; renderLayer(); const i = openDoc(t, { c: e.c, p: e.path, id: e.id, rev: e.rev }, t.isNew); if (t.isNew) G.panelNew = true; else G.panel = true; saveG(); ui.tabOpener = "wp-add"; ui.restore = "ptab-d" + i; render(); }
};

/* ---------- Keyboard: list, tabs and picker ---------- */
document.addEventListener("keydown", (e) => {
  const el = e.target; if (!el || !el.closest) return;
  if (ui.overlay === "picker" && el.id === "pk-q") { const n = ui.pk.n || 0;
    if (e.key === "ArrowDown" && n) { e.preventDefault(); ui.pk.i = (ui.pk.i + 1) % n; renderLayer(); document.getElementById("pk-q").focus(); }
    else if (e.key === "ArrowUp" && n) { e.preventDefault(); ui.pk.i = (ui.pk.i - 1 + n) % n; renderLayer(); document.getElementById("pk-q").focus(); }
    else if (e.key === "Enter" && n) { e.preventDefault(); XACTIONS["pk-go"]({ dataset: { i: String(ui.pk.i) } }); }
    return; }
  if (ui.xdlg && ui.xdlg.type === "name" && el.id === "xn-name" && e.key === "Enter") { e.preventDefault(); XACTIONS["xn-save"](); return; }
  if (el.matches && el.matches(".xr[role=option]")) { const i = Number(el.dataset.i), n = XV.items.length; const page = Math.max(1, Math.floor((el.closest(".xl").clientHeight || 400) / XROW) - 1);
    const to = { ArrowDown: Math.min(n - 1, i + 1), ArrowUp: Math.max(0, i - 1), Home: 0, End: n - 1, PageDown: Math.min(n - 1, i + page), PageUp: Math.max(0, i - page) }[e.key];
    if (to != null) { e.preventDefault(); const k = xKey(XV.items[to]); xEnsureVisible(el.closest(".xl"), to); xNavSel(k); return; }
    if (e.key === "Enter") { e.preventDefault(); xOpenItem(XV.items[i]); return; }
    if (e.key === " ") { e.preventDefault(); ui.xpv = xKey(XV.items[i]); xNavSel(ui.xpv, W() < 1180 ? { restore: "xpv-h" } : null); return; }
    if (e.key === "F2") { e.preventDefault(); XV.sel = xKey(XV.items[i]); XACTIONS.xrename(); return; }
    if (e.key === "Delete") { e.preventDefault(); XV.sel = xKey(XV.items[i]); XACTIONS.xtrash(); return; }
    if (e.key === "Backspace" || (e.altKey && e.key === "ArrowUp")) { e.preventDefault(); if (XV.dir) go(xHref(XV.c, A.fs.parentDir(XV.dir))); return; } }
  if (el.matches && el.matches('.wp-h [role=tab]')) { const tabs = [...document.querySelectorAll(".wp-h [role=tab]")]; const i = tabs.indexOf(el);
    const to = { ArrowRight: (i + 1) % tabs.length, ArrowLeft: (i - 1 + tabs.length) % tabs.length, Home: 0, End: tabs.length - 1 }[e.key];
    if (to != null) { e.preventDefault(); tabs[to].click(); return; }
    if (e.key === "Delete" && /^d\d+$/.test(el.dataset.tab)) { e.preventDefault(); const x = el.parentElement.querySelector('[data-act="tab-close"]'); if (x) x.click(); return; } }
  if (e.key === "Escape" && ui.xdrawer) { e.preventDefault(); e.stopImmediatePropagation(); ui.xdrawer = false; ui.restore = "xp-folders"; render(); return; }
  if (e.key === "Escape" && ui.xpv && !ui.overlay) { e.preventDefault(); e.stopImmediatePropagation(); XACTIONS["xpv-close"](); }
}, true);
document.addEventListener("input", (e) => {
  const el = e.target;
  if (el.id === "pk-q") { ui.pk.q = el.value; ui.pk.i = 0; renderLayer(); const p = document.getElementById("pk-q"); p.focus(); p.setSelectionRange(p.value.length, p.value.length); return; }
  if (el.dataset && el.dataset.xq) { const r = route(); const q = new URLSearchParams(r.q); if (el.value) q.set("q", el.value); else q.delete("q"); q.delete("sel"); try { history.replaceState(null, "", `#/files/${r.a}?${q}`.replace(/\?$/, "")); } catch (e2) {} render(); }
});
document.addEventListener("change", (e) => { if (e.target.dataset && e.target.dataset.actChange === "xscope") { xSetQuery({ scope: e.target.value === "all" ? "all" : null }); ui.restore = "xscope"; render(); } });
if (typeof AFTER !== "undefined") AFTER.push((r) => {
  const el = document.querySelector(".xl"); if (!el) return;
  const si = XV.items.findIndex((x) => xKey(x) === XV.sel); if (si >= 0) xEnsureVisible(el, si);
  xWindow(el); let raf = 0; el.addEventListener("scroll", () => { if (!raf) raf = requestAnimationFrame(() => { raf = 0; xWindow(el); }); }, { passive: true });
});
/* Keep the active workspace tab in view with part of its neighbour visible, so a clipped close button never stands alone. */
AFTER.push(() => { const s = document.querySelector(".wpanel .wp-tabs"); if (!s || s.scrollWidth <= s.clientWidth) return; const on = s.querySelector('[role="tab"][aria-selected="true"]'); if (!on) return;
  const box = on.closest(".doctab") || on; const pad = 72; const b = box.getBoundingClientRect(), sb = s.getBoundingClientRect(); const l = b.left - sb.left + s.scrollLeft, r = l + b.width;
  if (l - pad < s.scrollLeft) s.scrollLeft = Math.max(0, l - pad); else if (r + pad > s.scrollLeft + s.clientWidth) s.scrollLeft = r + pad - s.clientWidth; });
