# Integrated profile backup and restore (R1.0a proposal)

Status: proposal. R1.0a reads "Agree and qualify". This page records what exists, the proposed design and the decisions the owner needs to make before implementation. Nothing here is implemented beyond the workspace backup of [documents 8.1](../contracts/v1/documents.md).

## What exists at `b4ddb11`

- **Workspace backup** (FD1.2) copies document metadata, exact revision objects and working files into a folder with a manifest (`format_version` 1, `schema_version`, `profile_id`, `workspace_id`). Every backup plan of an external workspace needs `reviewed_bytes` equal to the planned bytes (external size confirmation); a portable default plan never does. Restore refuses `newer_schema`, `unknown_format` and `diverged` with `backup_incompatible`, refuses a backup of another profile with `workspace_foreign`, and restores metadata and bytes as a pair. Tests: `crates/service/tests/workspace_documents.rs`, plus the reviewed report r1 case in `crates/service/tests/reviewed_report.rs`.
- **Profile data outside the workspace** has no backup: `state.sqlite` (runs, receipts, grants, execution profiles, destination approvals, usage ledger, workflow steps), `evidence/`, `artifacts/`, `credentials/` (one DPAPI blob per connection, bound to the current Windows user), `diagnostics.pref`, `logs/`, runtime discovery and WebView2 user data. The documented manual path is a folder copy while the runner is stopped ([portable data](windows-portable-data.md)).
- **Schedules** do not exist yet (S1 arrives in R5). There is nothing to pause.

## Proposed design

1. **Unit.** One backup is a folder holding a profile part and, when the workspace is selected, the existing workspace backup part. Both carry the same `backup_id`. The profile manifest records `schema_version`, `service_version`, `profile_id`, the workspace binding, and the SHA-256 and length of every file.
2. **Consistency.** The runner takes the copy itself. It refuses new admissions and waits for running attempts and workspace operations to settle, or refuses with `backup_busy`. It copies SQLite with the online backup API, then the immutable `evidence/` and `artifacts/` blobs named by the copied database. A digest mismatch fails the backup.
3. **Included:** SQLite, `evidence/`, `artifacts/`, `diagnostics.pref`, and the workspace part. **Excluded:** `logs/`, runtime discovery, WebView2 user data and temporary staging. The verifier asserts the exclusions by listing the backup.
4. **Restore** goes into a fresh, empty profile root while no runner owns it. It refuses a `schema_version` newer than the binary (`newer_schema`), then verifies every digest before it writes. An older schema migrates on the first start, as an upgrade does. The restored profile keeps its `profile_id`. Schedules restore paused once S1 exists: restore sets a profile flag that S1 reads.
5. **External workspace.** The workspace part copies the bytes. The plan reports their size, and the owner confirms it as `reviewed_bytes`, as every external workspace backup does today. On restore, the owner picks the target root, as workspace restore does today.

## Decisions for the owner

1. **Credentials.** DPAPI blobs decrypt only for the same Windows user, so they cannot move to another account or machine. Options:
   - **(a, recommended)** Exclude the blobs. Restore marks every connection `credential_required`, and the owner enters each secret again.
   - **(b)** Include the blobs. They work only when the same Windows user restores the backup on the same machine; anywhere else restore reports `credential_unavailable`.
2. **Trigger and surface.** The proposal adds API routes, CLI `profile backup` / `profile restore`, and a Settings action. Restore runs offline, from the CLI, while no runner owns the target. Alternative: CLI only for R1, with Desktop in R1.1b.
3. **Running work.** Refuse with `backup_busy` while attempts run (proposed), or stop them first.
4. **Schedules.** Accept that "paused schedules" becomes a restore flag now and is verified when S1 lands.

After these decisions the work is a contract section (`contracts/v1/profile-backup.md`), its implementation and a disposable-profile verifier. R1.1b reuses that verifier across schema versions.
