# Workspace and document service notes (FD1.2a)

These notes record how the service implements [the documents contract](../contracts/v1/documents.md) where the contract leaves a choice. A later contract revision may adopt or replace them.

## Exposure

The runner serves every section 8.1 route but does not yet advertise `features.workspace` or `features.documents`. Desktop enters first use only when `features.workspace` is true. Both flags change together with the Desktop bridge in FD1.2b. The CLI `workspace` and `doc` commands check the flag first and fail with `capability_unavailable` (exit 5) when the runner does not advertise it.

## Store

Migration v8 (`DB_SCHEMA_VERSION = 8`) adds:

- the singleton binding (`workspace_binding`, rev 0 when unselected) and up to 16 `workspace_previous` rows;
- `workspace_operations`, with at most one running relocate or restore;
- `workspace_receipts` for idempotent mutations and `workspace_backup_plans`;
- `doc_collections`, `doc_documents`, `doc_revisions` and `doc_edges`.

## Roots and markers

- A target that contains, or sits inside, the bound workspace is `workspace_root_invalid` with reason `not_empty`. The same applies to a backup destination inside the workspace.
- Registering a project or source path that overlaps a known workspace fails with `invalid_request` and details `{"reason":"overlaps_workspace"}`.
- Locate keeps `previous` unchanged, because the copy identity does not change.
- Check and select reuse accept this profile's own `pending` marker of a known workspace.
- Reuse writes a `pending` marker with the new copy, commits the binding, then rewrites the marker as `bound`. At start-up, a pending marker that matches the binding is rewritten as `bound`.
- Rule 7 (ACL) accepts write access only for the current user, SYSTEM, Administrators and CREATOR OWNER. The owner must be the current user. A folder that inherits write grants for other principals is refused.

## Documents

- A document is a `.md` file of valid UTF-8, at most 16 MiB.
- Creating a document over an unmanaged existing file is `invalid_request`.
- Project collections are created through the service API (`Workspaces::ensure_project_collection`), not through HTTP.
- Navigation by `path` adds `extra.working_file`: `present`, `missing` or `unavailable`.
- Reading content of a document whose workspace is not bound returns `workspace_unavailable` with reason `missing`.
- Reads do not record external edits while a relocate or restore is running.
- Edges:
  - `[text](doc:<uuid>)` and `doc:<uuid>@<rev>` link to a document. They are skipped when the document or revision is unknown.
  - `[[slug]]` and `[[slug|label]]` resolve within the same collection, otherwise the edge is `unresolved`.
  - Links inside fenced code are ignored.

## Backup and restore

- Layout: `metadata.json`, `objects/<aa>/<sha256>`, `working/<collection>/<path>`, and `manifest.json`, which is written last.
- `objects_sha256` is the SHA-256 of the sorted object digests, each followed by `\n`.
- A metadata digest mismatch at restore creates an operation that ends `failed` with `digest_mismatch`.
- `diverged`, `newer_schema`, `unknown_format` and `foreign` are rejected at request time with `backup_incompatible`.
- At start-up, a running operation becomes `abandoned`. An operation that committed but did not finish its markers completes them.
