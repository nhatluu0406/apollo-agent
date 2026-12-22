// Test-only stand-in for the document reads and writes (documents contract 8.1). FD1.2 and F1.3
// serve the real ones. It replaces the matching methods of the renderer's `bridge` module in the
// test page, like `workspace_bridge.js`, and answers with `Collection`, `DocumentPage`, `Document`,
// `RevisionPage`, `RevisionContent` and `RevisionReceipt` shapes. Nothing here ships.
import("./js/bridge.js").then((module) => {
  if (window.__fz) return "installed";
  const { bridge, BridgeError } = module;
  const fz = (window.__fz = { calls: [], cfg: { big: 1444, pageSize: 200, contentError: {}, conflictOnce: false, restoreOutcome: null }, docs: new Map(), order: [], collections: [], ours: new Map(), next: 1000 });
  const clone = (value) => (value === undefined || value === null ? value : JSON.parse(JSON.stringify(value)));
  const log = (command, args) => fz.calls.push({ command, args: clone(args) });
  const reading = (data) => Promise.resolve({ g: 1, data: clone(data) });
  const fail = (error) => Promise.reject(new BridgeError({ code: error.code, message: error.message ?? error.code, details: error.details ?? {}, disposition: error.disposition ?? "rejected" }));
  const pad = (n) => String(n).padStart(12, "0");
  const docId = (n) => `d0000000-0000-4000-8000-${pad(n)}`;
  const sha = (n, r = 0) => (n.toString(16).padStart(8, "0") + r.toString(16).padStart(8, "0")).repeat(4).slice(0, 64);
  const stamp = (n) => `2026-01-${String(1 + (n % 27)).padStart(2, "0")}T0${n % 10}:00:00Z`;
  const b64 = (text) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));
  const WS = "7b1c0e52-3f0a-4d6e-9a41-1c2d3e4f5a61";

  const col = (n, kind, role, scope, path) => ({ collection_id: `c0000000-0000-4000-8000-${pad(n)}`, workspace_id: WS, kind, role, scope, path, created_at: stamp(n) });
  fz.collections = [
    col(1, "personal_files", "wiki", { kind: "personal" }, "files/wiki"),
    col(2, "personal_files", "digest", { kind: "personal" }, "files/digest"),
    col(3, "project_files", "reports", { kind: "project", project_id: "fixture-notes" }, "files/projects/fixture-notes/reports"),
    col(4, "project_files", "documents", { kind: "project", project_id: "fixture-notes" }, "files/projects/fixture-notes/documents"),
    col(5, "knowledge", "knowledge", { kind: "project", project_id: "fixture-notes" }, "knowledge/fixture-notes"),
  ];
  const cid = (n) => fz.collections[n - 1].collection_id;

  const addDoc = (n, collection, path, revisions, extra = {}) => {
    const id = docId(n);
    const list = revisions.map((rev, i) => ({
      document_id: id, collection_id: cid(collection), revision: i + 1, parent_revision: i === 0 ? null : i, restored_from: rev.restored_from ?? null, sha256: sha(n, i + 1),
      byte_length: rev.text.length, media_type: "text/markdown", creator: rev.creator ?? { kind: "user" }, redacted: false, sections: rev.sections ?? null, evidence: [], template: null, created_at: stamp(n + i),
    }));
    const head = list[list.length - 1];
    const document = { document_id: id, collection_id: cid(collection), slug: path ? path.split("/").pop().replace(/\.md$/, "").toLowerCase().replace(/[^a-z0-9]+/g, "-") : "hidden", path, aliases: [], state: extra.state ?? "active", head: { revision: head.revision, sha256: head.sha256 }, redacted: extra.redacted ?? false, created_at: stamp(n), updated_at: stamp(n + revisions.length) };
    fz.docs.set(id, { document, revisions: list, texts: Object.fromEntries(revisions.map((rev, i) => [i + 1, rev.text])), collection });
    fz.order.push(id);
    return id;
  };

  const run = "e0000000-0000-4000-8000-000000000001";
  fz.runId = run;
  addDoc(1, 1, "Retention.md", [
    { text: "# Retention\n\nBackups are kept for 30 days.\n", sections: [{ anchor: "", author: "user", sha256: sha(1, 90) }] },
    { text: "# Retention\n\nBackups are kept for 30 days.\n\n## Review\n\nAn agent added a review.\n", creator: { kind: "attempt", run_id: run }, sections: [{ anchor: "", author: "user", sha256: sha(1, 90) }, { anchor: "review", author: "agent", sha256: sha(1, 91) }] },
    { text: "# Retention\n\nBackups are kept for 30 days.\n\nEdited outside Apollo.\n", creator: { kind: "external_edit", observed_at: stamp(3) } },
    { text: "# Retention\n\nBackups are kept for 90 days.\n", sections: [{ anchor: "", author: "user", sha256: sha(1, 92) }] },
  ]);
  addDoc(2, 1, "ideas/Backups.md", [{ text: "# Backups\n\nIdeas.\n" }]);
  addDoc(3, 1, "ideas/Old plan.md", [{ text: "# Old plan\n" }, { text: "# Old plan\n\nNo longer used.\n" }], { state: "trashed" });
  addDoc(4, 2, "2026-01 digest.md", [{ text: "# January digest\n\nTwo changes.\n" }]);
  [5, 6, 7].forEach((n) => addDoc(n, 3, `Report ${n}.md`, [{ text: `# Report ${n}\n\nFiled by a run.\n`, creator: { kind: "attempt", run_id: run } }]));
  const bigStart = 100;
  const makeBig = (count) => {
    for (let i = 0; i < count; i += 1) addDoc(bigStart + i, 4, `area-${i % 12}/sub-${i % 5}/file-${String(i).padStart(4, "0")}.md`, [{ text: `# File ${i}\n\nSynthetic file ${i}.\n` }]);
    addDoc(bigStart + count, 4, null, [{ text: "# Hidden\n" }], { redacted: true });
  };
  fz.makeBig = makeBig;
  fz.addDoc = addDoc;
  // A move changes the path and keeps the document, its revisions and their digests.
  fz.move = (id, path) => { const e = fz.docs.get(id); e.document.path = path; e.document.slug = path.split("/").pop().replace(/\.md$/, "").toLowerCase().replace(/[^a-z0-9]+/g, "-"); };
  fz.remake = () => {
    [...fz.docs.keys()].filter((id) => fz.docs.get(id).collection === 4).forEach((id) => { fz.docs.delete(id); fz.order.splice(fz.order.indexOf(id), 1); });
    makeBig(fz.cfg.big);
  };
  makeBig(fz.cfg.big);

  const entry = (id) => fz.docs.get(id);
  const receipt = (e, rev, extra = {}) => ({ document_id: e.document.document_id, collection_id: e.document.collection_id, revision: rev, parent_revision: rev - 1, sha256: sha(Number(e.document.document_id.slice(-12)), rev), restored_from: null, external_edit_recorded: null, replayed: false, ...extra });
  const append = (e, text, creator, extra = {}) => {
    const n = Number(e.document.document_id.slice(-12));
    const rev = e.revisions.length + 1;
    e.revisions.push({ document_id: e.document.document_id, collection_id: e.document.collection_id, revision: rev, parent_revision: rev - 1, restored_from: extra.restored_from ?? null, sha256: sha(n, rev), byte_length: text.length, media_type: "text/markdown", creator, redacted: false, sections: null, evidence: [], template: null, created_at: "2026-02-01T00:00:00Z" });
    e.texts[rev] = text;
    e.document.head = { revision: rev, sha256: sha(n, rev) };
    e.document.updated_at = "2026-02-01T00:00:00Z";
    return rev;
  };

  bridge.collectionsList = () => {
    log("collections_list");
    return reading({ items: fz.collections });
  };
  bridge.documentsList = (collectionId, cursor) => {
    log("documents_list", { collection_id: collectionId, cursor });
    const all = fz.order.map((id) => fz.docs.get(id)).filter((e) => e.document.collection_id === collectionId).map((e) => e.document);
    const from = cursor ? Number(cursor) : 0;
    const items = all.slice(from, from + fz.cfg.pageSize);
    const more = from + fz.cfg.pageSize < all.length;
    return reading({ items, next_cursor: more ? String(from + fz.cfg.pageSize) : null, has_more: more });
  };
  bridge.documentGet = (documentId) => {
    log("document_get", { document_id: documentId });
    const e = entry(documentId);
    return e ? reading(e.document) : fail({ code: "not_found" });
  };
  bridge.revisionsList = (documentId, cursor) => {
    log("revisions_list", { document_id: documentId, cursor: cursor ?? null });
    const e = entry(documentId);
    if (!e) return fail({ code: "not_found" });
    // A history read that fails after the document was read, once or until cleared.
    if (fz.cfg.historyError) {
      const code = fz.cfg.historyError;
      if (fz.cfg.historyErrorOnce) fz.cfg.historyError = null;
      return fail({ code });
    }
    const all = [...e.revisions].reverse();
    const size = fz.cfg.revPage ?? all.length;
    const from = cursor ? Number(cursor) : 0;
    const items = all.slice(from, from + size);
    const more = from + size < all.length;
    return reading({ items, next_cursor: more ? String(from + size) : null, has_more: more });
  };
  bridge.revisionContent = (documentId, revision, sha256) => {
    log("revision_content_get", { document_id: documentId, revision, sha256 });
    const e = entry(documentId);
    if (!e || !e.texts[revision]) return fail({ code: "not_found" });
    const forced = fz.cfg.contentError[documentId] ?? fz.cfg.contentError["*"];
    if (forced) return fail({ code: forced });
    const record = e.revisions[revision - 1];
    if (sha256 && sha256 !== record.sha256) return fail({ code: "revision_mismatch" });
    return reading({ document_id: documentId, revision, sha256: record.sha256, media_type: "text/markdown", encoding: "utf-8", bytes: b64(e.texts[revision]) });
  };
  bridge.edgesList = () => reading({ items: [] });

  const realCreate = bridge.intentCreate;
  const realSend = bridge.intentSend;
  const realDiscard = bridge.intentDiscard;
  const mine = (kind) => ["document_write", "document_restore", "document_create"].includes(kind);
  bridge.intentCreate = (kind, payload) => {
    if (!mine(kind)) return realCreate(kind, payload);
    log("intent_create", { kind, payload });
    const intent_id = crypto.randomUUID();
    fz.ours.set(intent_id, { kind, payload, sends: 0 });
    return Promise.resolve({ intent_id, kind, state: "ready", summary: {} });
  };
  bridge.intentDiscard = (id) => (fz.ours.has(id) ? (fz.ours.delete(id), Promise.resolve(null)) : realDiscard(id));
  bridge.intentSend = (id) => {
    const intent = fz.ours.get(id);
    if (!intent) return realSend(id);
    log("intent_send", { intent_id: id });
    intent.sends += 1;
    const settled = (data) => Promise.resolve({ g: 1, intent_id: id, state: "settled", data: clone(data) });
    const refused = (error) => Promise.resolve({ g: 1, intent_id: id, state: "rejected", error: { message: "", details: {}, disposition: "rejected", ...error } });
    if (fz.cfg.sendOutcome) {
      const outcome = fz.cfg.sendOutcome;
      if (outcome.once) fz.cfg.sendOutcome = null;
      if (outcome.state === "unknown") return Promise.resolve({ g: 1, intent_id: id, state: "unknown", error: { code: "transport_interrupted", message: "", details: {}, disposition: "unknown" } });
      if (outcome.state === "rejected") return refused(outcome.error);
    }
    const p = intent.payload;
    if (intent.kind === "document_create") {
      const n = fz.next++;
      const id2 = addDoc(n, Number(fz.collections.findIndex((c) => c.collection_id === p.collection_id) + 1), p.path, [{ text: p.text }]);
      return settled({ ...receipt(entry(id2), 1), parent_revision: null });
    }
    const e = entry(p.document_id);
    if (!e) return refused({ code: "not_found" });
    if (fz.cfg.conflictOnce) {
      fz.cfg.conflictOnce = false;
      append(e, "# Retention\n\nSomeone else saved this first.\n", { kind: "user" });
    }
    if (p.expected_parent !== e.document.head.revision) return refused({ code: "revision_conflict", details: { head_revision: e.document.head.revision } });
    if (intent.kind === "document_write") {
      const rev = append(e, p.text, { kind: "user" });
      return settled(receipt(e, rev));
    }
    const rev = append(e, e.texts[p.revision], { kind: "user" }, { restored_from: p.revision });
    return settled(receipt(e, rev, { restored_from: p.revision }));
  };
  return "installed";
});
