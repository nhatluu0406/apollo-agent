//! FD1.2 store migration (schema v8). Document metadata lives in the profile store (policy P1);
//! the workspace holds bytes and the marker.

pub const V8_SQL: &str = "
CREATE TABLE IF NOT EXISTS workspace_binding (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    binding_rev INTEGER NOT NULL CHECK (binding_rev >= 0),
    workspace_id TEXT,
    copy_id TEXT,
    kind TEXT CHECK (kind IN ('portable_default', 'external')),
    root TEXT,
    updated_at TEXT NOT NULL,
    CHECK ((workspace_id IS NULL) = (copy_id IS NULL)),
    CHECK ((workspace_id IS NULL) = (root IS NULL)),
    CHECK ((workspace_id IS NULL) = (kind IS NULL))
);
INSERT OR IGNORE INTO workspace_binding (singleton, binding_rev, updated_at)
    VALUES (1, 0, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'));

CREATE TABLE IF NOT EXISTS workspace_previous (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    copy_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('portable_default', 'external')),
    root TEXT NOT NULL,
    ended_at TEXT NOT NULL,
    ended_by TEXT NOT NULL CHECK (ended_by IN ('start_new', 'reuse', 'locate', 'relocate', 'restore'))
);

CREATE TABLE IF NOT EXISTS workspace_operations (
    operation_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('relocate', 'restore', 'backup')),
    state TEXT NOT NULL CHECK (state IN ('running', 'committed', 'failed', 'cancelled', 'abandoned')),
    phase TEXT NOT NULL CHECK (phase IN ('copying', 'verifying', 'switching', 'done')),
    workspace_id TEXT NOT NULL,
    source_root TEXT,
    target_root TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('portable_default', 'external')),
    new_copy_id TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    bytes_done INTEGER NOT NULL DEFAULT 0,
    bytes_total INTEGER NOT NULL DEFAULT 0,
    objects_done INTEGER NOT NULL DEFAULT 0,
    objects_total INTEGER NOT NULL DEFAULT 0,
    error_code TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK (cancel_requested IN (0, 1)),
    markers_pending INTEGER NOT NULL DEFAULT 0 CHECK (markers_pending IN (0, 1)),
    -- Working files a committed restore still writes: JSON [[rel, sha256], ...].
    rewrites_json TEXT,
    old_copy_id TEXT,
    old_root TEXT,
    seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
    detail_json TEXT NOT NULL DEFAULT '{}'
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_workspace_one_running_move
    ON workspace_operations(state) WHERE state = 'running' AND kind IN ('relocate', 'restore');

CREATE TABLE IF NOT EXISTS workspace_receipts (
    command TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    semantic_payload_json TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (command, idempotency_key)
);

CREATE TABLE IF NOT EXISTS workspace_backup_plans (
    plan_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('portable_default', 'external')),
    destination_root TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    documents INTEGER NOT NULL,
    revisions INTEGER NOT NULL,
    objects INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS doc_collections (
    collection_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('personal_files', 'project_files', 'knowledge')),
    role TEXT NOT NULL CHECK (role IN ('wiki', 'digest', 'reports', 'documents', 'knowledge')),
    project_id TEXT,
    path TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (workspace_id, path),
    CHECK ((kind = 'personal_files') = (project_id IS NULL))
);

CREATE TABLE IF NOT EXISTS doc_documents (
    document_id TEXT PRIMARY KEY,
    collection_id TEXT NOT NULL REFERENCES doc_collections(collection_id),
    slug TEXT NOT NULL,
    path TEXT NOT NULL,
    aliases_json TEXT NOT NULL DEFAULT '[]',
    state TEXT NOT NULL CHECK (state IN ('active', 'trashed')),
    head_revision INTEGER NOT NULL CHECK (head_revision >= 1),
    head_sha256 TEXT NOT NULL,
    pending_replace INTEGER CHECK (pending_replace IS NULL OR pending_replace >= 1),
    pending_parent_sha256 TEXT,
    opened INTEGER NOT NULL DEFAULT 0 CHECK (opened IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_doc_active_path
    ON doc_documents(collection_id, path COLLATE NOCASE) WHERE state = 'active';

CREATE TABLE IF NOT EXISTS doc_revisions (
    document_id TEXT NOT NULL REFERENCES doc_documents(document_id),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    parent_revision INTEGER,
    restored_from INTEGER,
    sha256 TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    media_type TEXT NOT NULL,
    creator_json TEXT NOT NULL,
    sections_json TEXT NOT NULL,
    evidence_json TEXT NOT NULL DEFAULT '[]',
    template_json TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (document_id, revision),
    CHECK ((revision = 1 AND parent_revision IS NULL) OR parent_revision = revision - 1),
    CHECK (restored_from IS NULL OR restored_from < revision)
);

CREATE TABLE IF NOT EXISTS doc_edges (
    document_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    target_json TEXT NOT NULL,
    target_document_id TEXT,
    edge TEXT NOT NULL CHECK (edge IN ('link', 'citation', 'derived_from', 'contradicts', 'promoted_from')),
    anchor TEXT,
    PRIMARY KEY (document_id, revision, seq),
    FOREIGN KEY (document_id, revision) REFERENCES doc_revisions(document_id, revision)
);
CREATE INDEX IF NOT EXISTS idx_doc_edges_target ON doc_edges(target_document_id);

INSERT INTO meta (key, value) VALUES ('db_schema_version', '8')
    ON CONFLICT(key) DO UPDATE SET value = excluded.value;
";
