# Workspace and document service notes (FD1.2a)

These notes record how the service implements [the documents contract](../contracts/v1/documents.md) where the contract leaves a choice. A later contract revision may adopt or replace them.

## Exposure

The runner serves every section 8.1 route. Since FD1.2b it advertises `features.workspace`, and Desktop serves the workspace bridge commands of [bridge contract 4.8](desktop-bridge-contract.md#48-workspace-commands-fd11-d24b-implemented-by-fd12). `features.documents` stays off until F1.3 adds the document bridge commands (4.8a), so Files stays out of the navigation.

The CLI `workspace` and `doc` commands check their feature first and fail with `capability_unavailable` (exit 5) when the runner does not advertise it. So `doc` commands stay closed until `features.documents` is on. Service tests cover the document routes directly.

A fresh profile now opens Desktop on the first-use confirmation. Native scenes that test something else start from a profile whose portable default is already chosen (`common::choose_default_workspace`).

## Store

Migration v8 adds the tables below. WF1.1 migration v9 adds the reviewed report tables ([reviewed report notes](reviewed-report-service-notes.md)), so backups now record `schema_version` 9.

Migration v8 adds:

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
- Rule 8 counts only the `staging` target of an `abandoned` operation as empty. The target of a `cancelled` operation keeps its staging bytes and checks as `not_empty`, so a retry needs another folder. This follows the contract text. Whether a cancelled target should be reusable like an abandoned one is an open contract question.
- Rule 7 (ACL) accepts write access only for the current user, SYSTEM, Administrators and CREATOR OWNER. The owner must be the current user. A folder that inherits write grants for other principals is refused.

## Documents

- A document is a `.md` file of valid UTF-8, at most 16 MiB. Document create and write requests accept JSON bodies up to 24 MiB, which covers 16 MiB in base64. Every other workspace route keeps the general request limit.
- Every workspace route authenticates and checks the protocol version before it parses parameters or the body.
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
- A committed relocate or restore finishes its post-commit steps before any status, operation or document read reports state, so a reader never sees `committed` beside a `staging` target. The restore's working-file rewrites are recorded in the switch transaction and are completed by digest after a crash.
- A backup checks its destination again when it starts, because the folder may have changed since the plan.
