// Files (screen contract 4.9): the Overview landing page, the Explorer of one collection with a
// windowed list, Trash, and the exact document and revision pages. The renderer reads documents
// from the runner and never builds a path. Folders of a project source are read-only: a read grant
// never implies write, so the write actions there are answered locally with one alert.

import { dateTime, t } from "../i18n.js";
import { h, icon } from "../dom.js";
import { focusAfterRender, rerender } from "../render.js";
import { surfaceOn } from "../surfaces.js";
import { files, filesSupported, loadCollections, loadDocuments, collectionById } from "../files.js";
import { store } from "../state.js";
import { workspace } from "../workspace.js";
import { errorNotice, loadingView, notFoundView, title } from "./common.js";
import { lastPart } from "./composer.js";
import { workspaceGate } from "./workspace.js";
import { documentPreview } from "./document.js";

const ROW = 44;
const OVERSCAN = 6;

/** Name of a document: the last path segment, else the slug. */
export function docName(document) {
  return document.path ? document.path.split("/").pop() : (document.slug ?? "—");
}

function projectName(projectId) {
  const project = (store.projects ?? []).find((item) => item.project_id === projectId);
  const label = project ? lastPart(project.scope_root) : projectId;
  return label || projectId;
}

/** The label of a collection: Wiki, Digest, or the reports or documents of a project. */
export function collectionName(collection) {
  if (collection.role === "wiki") return t("files.col.wiki");
  if (collection.role === "digest") return t("files.col.digest");
  const project = collection.scope?.project_id ? projectName(collection.scope.project_id) : "";
  return t(collection.role === "reports" ? "files.col.reports" : "files.col.documents", { project });
}

export const documentHref = (document, revision = null, sha = null) =>
  revision ? `#/files/doc/${document.document_id}/${revision}${sha ? `?sha=${sha}` : ""}` : `#/files/doc/${document.document_id}`;

const collectionHref = (collection, extra = {}) => {
  const query = new URLSearchParams(Object.entries(extra).filter(([, v]) => v !== null && v !== undefined && v !== ""));
  return `#/files/c/${collection.collection_id}${query.toString() ? `?${query}` : ""}`;
};

/** Collections the Files entry lists. Knowledge has its own screens. */
function fileCollections() {
  return (files.collections ?? []).filter((collection) => collection.kind !== "knowledge");
}

/** Wrap a Files page: the unsupported, loading and workspace states come first. */
function guarded(build) {
  if (!filesSupported()) return notFoundView();
  const gate = workspaceGate();
  if (gate && workspace.status?.state === "unselected") {
    return h("div", { class: "page narrow", "data-state": "workspace_gate" }, title(t("files.title")), h("div", { class: "mt-16" }, gate));
  }
  if (files.collections === null) {
    if (files.collectionsError) return h("div", { class: "page narrow", "data-state": "error" }, title(t("files.title")), errorNotice(files.collectionsError, { k: "files-error" }));
    queueMicrotask(loadCollections);
    return loadingView(t("loading.generic"));
  }
  return build(gate);
}

function unavailableCue() {
  const status = workspace.status;
  if (status?.state !== "unavailable") return null;
  return h(
    "div",
    { class: "notice warn", "data-files": "unavailable", "data-reason": status.reason },
    icon("alert", "s"),
    h("div", { class: "grow" }, h("b", {}, t("files.unavailable.title")), h("span", {}, t("files.unavailable.body")), h("div", { class: "actions" }, h("a", { class: "btn sm", href: "#/settings/storage", "data-k": "files-open-storage" }, t("workspace.action.open_storage")))),
  );
}

function docRow(document, withPath) {
  return h(
    "li",
    {},
    h(
      "a",
      { class: "li run-row", href: documentHref(document), "data-k": `doc-${document.document_id}`, "data-document": document.document_id },
      icon("file", "s"),
      h("span", { class: "stack grow" }, h("span", { class: "t ell" }, document.redacted ? t("files.redacted") : docName(document)), withPath ? h("span", { class: "xs faint ell" }, withPath) : null),
      h("span", { class: "xs faint" }, dateTime(document.updated_at)),
      icon("chev-r", "xs"),
    ),
  );
}

/** `#/files`: a short landing page. It lists reports and recent changes and shows no tree. */
export function filesOverview() {
  return guarded(() => {
    const collections = fileCollections();
    for (const collection of collections) queueMicrotask(() => loadDocuments(collection.collection_id));
    const docs = (collection) => files.docs[collection.collection_id]?.items ?? [];
    const reports = collections.filter((c) => c.role === "reports");
    const all = collections.flatMap((c) => docs(c).map((d) => ({ d, c }))).filter(({ d }) => d.state === "active");
    const recent = all.sort((a, b) => b.d.updated_at.localeCompare(a.d.updated_at)).slice(0, 8);
    const pending = collections.some((c) => !files.docs[c.collection_id]?.complete && !files.docs[c.collection_id]?.error);
    return h(
      "div",
      { class: "page", "data-state": collections.length ? "ready" : "empty", "data-files": "overview" },
      h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t("files.title")))),
      unavailableCue(),
      collections.length
        ? h(
            "div",
            { class: "stack-cards" },
            h(
              "section",
              { "aria-labelledby": "files-places" },
              h("h2", { class: "h2", id: "files-places" }, t("files.places")),
              h(
                "ul",
                { class: "clean list card mt-8" },
                collections.map((collection) =>
                  h(
                    "li",
                    {},
                    h(
                      "a",
                      { class: "li", href: collectionHref(collection), "data-k": `col-${collection.collection_id}`, "data-collection": collection.role },
                      icon("folder", "s"),
                      h("span", { class: "t grow ell" }, collectionName(collection)),
                      h("span", { class: "tag" }, String(docs(collection).filter((d) => d.state === "active").length) + (files.docs[collection.collection_id]?.complete ? "" : "+")),
                      icon("chev-r", "xs"),
                    ),
                  ),
                ),
              ),
            ),
            h(
              "section",
              { "aria-labelledby": "files-reports", "data-section": "reports" },
              h("h2", { class: "h2", id: "files-reports" }, t("files.reports")),
              reports.some((c) => docs(c).length)
                ? h("ul", { class: "clean list card mt-8" }, reports.flatMap((c) => docs(c).filter((d) => d.state === "active").slice(0, 4).map((d) => docRow(d, collectionName(c)))))
                : h("p", { class: "faint small mt-8", "data-empty": "reports" }, t(pending ? "loading.generic" : "files.reports.empty")),
            ),
            h(
              "section",
              { "aria-labelledby": "files-recent", "data-section": "recent" },
              h("h2", { class: "h2", id: "files-recent" }, t("files.recent")),
              recent.length ? h("ul", { class: "clean list card mt-8" }, recent.map(({ d, c }) => docRow(d, collectionName(c)))) : h("p", { class: "faint small mt-8", "data-empty": "recent" }, t(pending ? "loading.generic" : "files.recent.empty")),
            ),
            surfaceOn("filesGraph") ? h("a", { class: "btn sm", href: "#/files/graph", "data-k": "files-graph" }, icon("graph", "xs"), t("sf.files_graph")) : null,
            h("a", { class: "btn sm", href: "#/files/trash", "data-k": "files-trash" }, icon("x", "xs"), t("files.trash")),
          )
        : h("div", { class: "empty", "data-empty": "collections" }, icon("folder"), h("span", { class: "t" }, t("files.empty.title")), h("p", {}, t("files.empty.body"))),
    );
  });
}

/** Folder paths of the documents, as `a`, `a/b`. */
function folderSet(items) {
  const dirs = new Set();
  for (const item of items) {
    const parts = (item.path ?? "").split("/");
    for (let i = 1; i < parts.length; i += 1) dirs.add(parts.slice(0, i).join("/"));
  }
  return [...dirs].sort((a, b) => a.localeCompare(b));
}

const inDir = (path, dir) => (dir ? path.startsWith(`${dir}/`) : true);

/** Open state of the folder tree, kept for the life of the window. */
const open = new Set();
const view = { sel: null, scroll: {} };

function parseQuery(route) {
  const query = new URLSearchParams(route.hash.split("?")[1] ?? "");
  return { dir: query.get("dir") ?? "", q: query.get("q") ?? "", scope: query.get("scope") === "all" ? "all" : "folder", sort: ["name", "modified"].includes(query.get("sort")) ? query.get("sort") : "name", desc: query.get("desc") === "1", sel: query.get("sel") };
}

function setQuery(collection, state, patch, keepFocus) {
  const next = { ...state, ...patch };
  const href = collectionHref(collection, { dir: next.dir, q: next.q, scope: next.scope === "all" ? "all" : "", sort: next.sort === "name" ? "" : next.sort, desc: next.desc ? "1" : "", sel: next.sel });
  history.replaceState(history.state, "", href);
  if (keepFocus) focusAfterRender(keepFocus);
  rerender();
}

/** Items of the active folder: subfolders first, then the documents directly in it. */
function listing(all, state) {
  const needle = state.q.trim().toLowerCase();
  let rows;
  if (needle) {
    const scoped = state.scope === "all" ? all : all.filter((d) => inDir(d.path ?? "", state.dir));
    rows = scoped.filter((d) => !d.redacted && (d.path ?? "").toLowerCase().includes(needle)).map((d) => ({ kind: "file", d, name: docName(d), path: d.path }));
  } else {
    const prefix = state.dir ? `${state.dir}/` : "";
    const dirs = new Map();
    rows = [];
    for (const d of all) {
      const path = d.path ?? "";
      if (!path.startsWith(prefix)) continue;
      const rest = path.slice(prefix.length);
      const slash = rest.indexOf("/");
      if (slash >= 0) {
        const name = rest.slice(0, slash);
        const entry = dirs.get(name) ?? { kind: "dir", name, dir: `${prefix}${name}`, count: 0, updated: "" };
        entry.count += 1;
        if (d.updated_at > entry.updated) entry.updated = d.updated_at;
        dirs.set(name, entry);
      } else rows.push({ kind: "file", d, name: rest, path });
    }
    rows = [...dirs.values(), ...rows];
  }
  const factor = state.desc ? -1 : 1;
  const stamp = (row) => (row.kind === "dir" ? row.updated : row.d.updated_at);
  rows.sort((a, b) => {
    if (a.kind !== b.kind) return a.kind === "dir" ? -1 : 1;
    const order = state.sort === "modified" ? stamp(a).localeCompare(stamp(b)) : a.name.localeCompare(b.name, undefined, { numeric: true });
    return order * factor;
  });
  return rows;
}

function crumbs(collection, state) {
  const parts = state.dir ? state.dir.split("/") : [];
  return h(
    "nav",
    { class: "crumbs-row", "aria-label": t("files.breadcrumbs") },
    h("a", { href: collectionHref(collection), "data-k": "crumb-root" }, collectionName(collection)),
    parts.map((part, index) => [
      h("span", { class: "faint", "aria-hidden": "true" }, "›"),
      h("a", { href: collectionHref(collection, { dir: parts.slice(0, index + 1).join("/") }), "data-k": `crumb-${index}`, "aria-current": index === parts.length - 1 ? "page" : false }, part),
    ]),
  );
}

function tree(collection, state, dirs) {
  const shown = dirs.filter((dir) => {
    const parts = dir.split("/");
    return parts.slice(0, -1).every((_, i) => open.has(parts.slice(0, i + 1).join("/")));
  });
  return h(
    "nav",
    { class: "ftree", "aria-label": t("files.folders") },
    h("ul", { class: "clean", role: "tree" },
      h("li", { role: "treeitem", "aria-selected": String(!state.dir) }, h("a", { class: "fnode", href: collectionHref(collection), "data-k": "tree-root" }, icon("folder", "xs"), h("span", { class: "ell" }, t("files.all")))),
      shown.map((dir) => {
        const depth = dir.split("/").length;
        const hasChildren = dirs.some((other) => other.startsWith(`${dir}/`));
        return h(
          "li",
          { role: "treeitem", "aria-selected": String(state.dir === dir), "aria-expanded": hasChildren ? String(open.has(dir)) : false, style: { "padding-left": `${depth * 12}px` } },
          h(
            "span",
            { class: "fnode-row" },
            hasChildren
              ? h("button", { class: "ibtn sm", type: "button", "data-k": `tree-toggle-${dir}`, "aria-label": t(open.has(dir) ? "files.collapse" : "files.expand", { name: lastPart(dir) }), onclick: () => { if (open.has(dir)) open.delete(dir); else open.add(dir); focusAfterRender(`tree-toggle-${dir}`); rerender(); } }, icon("chev-r", "xs"))
              : h("span", { class: "fspace" }),
            h("a", { class: "fnode", href: collectionHref(collection, { dir }), "data-k": `tree-${dir}` }, icon("folder", "xs"), h("span", { class: "ell" }, lastPart(dir))),
          ),
        );
      }),
    ),
  );
}

/** A windowed list: only the rows near the viewport are in the page. */
function windowed(rows, state, collection, selected) {
  const key = `${collection.collection_id}|${state.dir}|${state.q}|${state.scope}|${state.sort}${state.desc}`;
  const box = h("div", { class: "wlist", role: "listbox", tabindex: "0", "aria-label": t("files.list"), "aria-rowcount": String(rows.length), "data-rows": String(rows.length), "data-k": "wlist" });
  const spacer = h("div", { class: "wspace", style: { height: `${rows.length * ROW}px` } });
  box.append(spacer);
  const paint = () => {
    const top = box.scrollTop;
    const first = Math.max(0, Math.floor(top / ROW) - OVERSCAN);
    const last = Math.min(rows.length, Math.ceil((top + (box.clientHeight || 400)) / ROW) + OVERSCAN);
    spacer.replaceChildren(
      ...rows.slice(first, last).map((row, offset) => {
        const index = first + offset;
        const id = row.kind === "dir" ? `d:${row.dir}` : `f:${row.d.document_id}`;
        const href = row.kind === "dir" ? collectionHref(collection, { dir: row.dir }) : documentHref(row.d);
        return h(
          "div",
          { class: `wrow${id === selected ? " sel" : ""}`, role: "option", "aria-selected": String(id === selected), "aria-posinset": String(index + 1), "aria-setsize": String(rows.length), id: `wr-${index}`, "data-row": id, style: { top: `${index * ROW}px`, height: `${ROW}px` }, onclick: () => (row.kind === "dir" ? (location.hash = href) : setQuery(collection, state, { sel: row.d.document_id })), ondblclick: () => (location.hash = href) },
          icon(row.kind === "dir" ? "folder" : "file", "s"),
          h("span", { class: "stack grow" }, h("span", { class: "t ell" }, row.kind === "dir" ? row.name : row.d.redacted ? t("files.redacted") : row.name), state.q && row.path ? h("span", { class: "xs faint ell" }, row.path) : null),
          h("span", { class: "xs faint wdate" }, row.kind === "dir" ? t("files.items", { n: row.count }) : dateTime(row.d.updated_at)),
        );
      }),
    );
  };
  box.addEventListener("scroll", () => {
    view.scroll[key] = box.scrollTop;
    paint();
  });
  const index = () => rows.findIndex((row) => (row.kind === "dir" ? `d:${row.dir}` : `f:${row.d.document_id}`) === selected);
  const move = (to) => {
    const next = Math.max(0, Math.min(rows.length - 1, to));
    const row = rows[next];
    if (!row) return;
    // The row follows the keyboard. The list is rebuilt by the render, so the new position is kept in `view`.
    let top = box.scrollTop;
    if (next * ROW < top) top = next * ROW;
    else if ((next + 1) * ROW > top + box.clientHeight) top = (next + 1) * ROW - box.clientHeight;
    view.scroll[key] = top;
    box.scrollTop = top;
    const id = row.kind === "dir" ? `d:${row.dir}` : `f:${row.d.document_id}`;
    view.sel = id;
    if (row.kind === "file") setQuery(collection, state, { sel: row.d.document_id }, "wlist");
    else rerender();
  };
  box.addEventListener("keydown", (event) => {
    const at = index();
    const keys = { ArrowDown: at + 1, ArrowUp: Math.max(0, at - 1), Home: 0, End: rows.length - 1, PageDown: at + 8, PageUp: at - 8 };
    if (event.key in keys) {
      event.preventDefault();
      move(keys[event.key]);
    } else if (event.key === "Enter" && at >= 0) {
      const row = rows[at];
      location.hash = row.kind === "dir" ? collectionHref(collection, { dir: row.dir }) : documentHref(row.d);
    }
  });
  box.setAttribute("aria-activedescendant", index() >= 0 ? `wr-${index()}` : "");
  queueMicrotask(() => {
    box.scrollTop = view.scroll[key] ?? 0;
    paint();
  });
  return box;
}

/** One alert for a write in a source folder: the action and the reason, with no request sent. */
let denied = null;

function sourceFolder(collection) {
  const projectId = collection.scope?.project_id;
  const sources = (store.sources[projectId] ?? []).filter((source) => source.grant_active);
  return h(
    "section",
    { class: "card pad", "data-source-folder": projectId, "aria-labelledby": "source-title" },
    h("h2", { class: "h2", id: "source-title" }, t("files.source.title")),
    h("p", { class: "hint", "data-readonly": "" }, icon("lock", "xs"), " ", t("files.source.readonly")),
    sources.length ? h("ul", { class: "clean small" }, sources.map((source) => h("li", { class: "mono ell" }, lastPart(source.path)))) : h("p", { class: "faint small" }, t("files.source.none")),
    h("div", { class: "actions" }, h("button", { class: "btn sm", type: "button", "data-k": "source-new", onclick: () => { denied = "new"; focusAfterRender("denied-alert"); rerender(); } }, icon("plus", "xs"), t("files.action.new")), h("button", { class: "btn sm", type: "button", "data-k": "source-delete", onclick: () => { denied = "delete"; focusAfterRender("denied-alert"); rerender(); } }, icon("x", "xs"), t("files.action.delete"))),
    denied ? h("div", { class: "notice err", role: "alert", tabindex: "-1", "data-k": "denied-alert", "data-denied": denied }, icon("lock", "s"), h("span", { class: "grow" }, t(`files.denied.${denied}`))) : null,
  );
}

/** `#/files/c/:collectionId`: tree, breadcrumbs, the windowed list, scoped search and the preview. */
export function explorerView(route) {
  return guarded(() => {
    const collection = collectionById(route.parts[2]);
    if (!collection || route.parts.length !== 3) return notFoundView();
    queueMicrotask(() => loadDocuments(collection.collection_id));
    const slot = files.docs[collection.collection_id];
    const state = parseQuery(route);
    const active = (slot?.items ?? []).filter((d) => d.state === "active");
    const rows = listing(active, state);
    const dirs = folderSet(active);
    // The folders on the way to the active one stay open.
    if (state.dir) state.dir.split("/").forEach((_, i, all) => open.add(all.slice(0, i + 1).join("/")));
    const selected = state.sel ? `f:${state.sel}` : view.sel;
    const doc = state.sel ? active.find((d) => d.document_id === state.sel) : null;
    const projectCollection = collection.kind === "project_files";
    return h(
      "div",
      { class: "page wide", "data-state": slot?.error ? "error" : slot?.complete ? (active.length ? "ready" : "empty") : "loading", "data-files": "explorer", "data-collection": collection.role },
      h("div", { class: "page-head" }, h("div", { class: "grow" }, title(collectionName(collection)))),
      unavailableCue(),
      slot?.error ? errorNotice(slot.error, { k: "files-error", actions: [h("button", { class: "btn sm", type: "button", "data-k": "files-retry", onclick: () => loadDocuments(collection.collection_id, { force: true }) }, t("action.retry"))] }) : null,
      h(
        "div",
        { class: "explorer" },
        h("aside", { class: "xtree" }, tree(collection, state, dirs)),
        h(
          "section",
          { class: "xmain", "aria-label": t("files.list") },
          crumbs(collection, state),
          h(
            "div",
            { class: "xbar" },
            h("input", { class: "search", type: "search", "data-k": "files-q", value: state.q, placeholder: t("files.search"), "aria-label": t("files.search"), oninput: (event) => { const value = event.target.value; clearTimeout(view.timer); view.timer = setTimeout(() => setQuery(collection, state, { q: value, sel: null }, "files-q"), 200); } }),
            h("div", { class: "seg", role: "group", "aria-label": t("files.scope") }, ["folder", "all"].map((scope) => h("button", { type: "button", "data-k": `scope-${scope}`, "aria-pressed": String(state.scope === scope), onclick: () => setQuery(collection, state, { scope }, `scope-${scope}`) }, t(`files.scope.${scope}`)))),
            h("div", { class: "seg", role: "group", "aria-label": t("files.sort") }, ["name", "modified"].map((sort) => h("button", { type: "button", "data-k": `sort-${sort}`, "aria-pressed": String(state.sort === sort), "aria-label": state.sort === sort ? t(state.desc ? "files.sort.desc" : "files.sort.asc", { by: t(`files.sort.${sort}`) }) : false, onclick: () => setQuery(collection, state, { sort, desc: state.sort === sort ? !state.desc : false }, `sort-${sort}`) }, t(`files.sort.${sort}`), state.sort === sort ? h("span", { "aria-hidden": "true" }, state.desc ? " ↓" : " ↑") : null))),
          ),
          h("p", { class: "status-line", role: "status", "data-k": "files-count" }, slot?.complete ? t(state.q ? "files.matches" : "files.count", { n: rows.length, total: active.length }) : t("files.loading_n", { n: active.length })),
          slot?.truncated ? h("div", { class: "notice warn" }, icon("alert", "s"), h("span", { class: "grow" }, t("files.truncated"))) : null,
          rows.length ? windowed(rows, state, collection, selected) : slot?.complete ? h("p", { class: "faint small", "data-empty": "files" }, t(state.q ? "files.search.empty" : "files.empty.folder")) : null,
          projectCollection ? sourceFolder(collection) : null,
        ),
        doc ? h("aside", { class: "xpreview", "data-k": "xpreview", "aria-label": t("files.preview") }, documentPreview(doc, { sheet: false })) : null,
      ),
    );
  });
}

/** `#/files/trash`: trashed documents, readable and restorable once the service offers it (F1.2). */
export function trashView() {
  return guarded(() => {
    const collections = fileCollections();
    for (const collection of collections) queueMicrotask(() => loadDocuments(collection.collection_id));
    const trashed = collections.flatMap((c) => (files.docs[c.collection_id]?.items ?? []).filter((d) => d.state === "trashed").map((d) => ({ d, c })));
    return h(
      "div",
      { class: "page narrow", "data-state": trashed.length ? "ready" : "empty", "data-files": "trash" },
      h("a", { class: "btn sm ghost backlink", href: "#/files", "data-k": "files-back", "aria-label": t("files.back") }, icon("back", "xs")),
      title(t("files.trash")),
      h("p", { class: "hint" }, t("files.trash.hint")),
      trashed.length
        ? h("ul", { class: "clean list card mt-16" }, trashed.map(({ d, c }) => h("li", {}, h("a", { class: "li run-row", href: documentHref(d), "data-k": `trash-${d.document_id}` }, icon("file", "s"), h("span", { class: "stack grow" }, h("span", { class: "t ell" }, docName(d)), h("span", { class: "xs faint ell" }, collectionName(c))), h("span", { class: "xs faint" }, dateTime(d.updated_at)), icon("chev-r", "xs")))))
        : h("p", { class: "faint small mt-16", "data-empty": "trash" }, t("files.trash.empty")),
      trashed.length ? h("p", { class: "hint", "data-pending-service": "trash-restore" }, t("files.trash.restore_pending")) : null,
    );
  });
}
