# Profile backup and restore (R1.0a)

Status: accepted for R1.0a implementation. It turns the [proposal](../../docs/profile-backup-proposal.md) into a contract with the coordinator defaults recorded in section 9. It extends [documents section 5.4](documents.md#54-profile-backup) and leaves the workspace backup routes of documents 8.1 unchanged. Schemas: [`profile-backup.schema.json`](profile-backup.schema.json). Examples: [`profile-backup.examples.json`](profile-backup.examples.json).

## 1. Scope and non-goals

- One backup copies one profile into a folder: a consistent SQLite snapshot, exact evidence and report artifacts, the diagnostics preference and, when it is selected, the workspace bytes (revision objects and working files).
- The running service takes a backup. The CLI restores it offline, into a fresh destination that no runner owns.
- Non-goals: adoption of another profile's backup into an existing profile, incremental or scheduled backup, encryption of the backup folder, credential transfer, schedule resumption (S1) and a Desktop restore action.

## 2. Content

| Included | Path in the backup | Notes |
| --- | --- | --- |
| Profile store | `state.sqlite` | One file, written by `VACUUM INTO` at the consistency point. No `-wal` or `-shm` sidecar |
| Evidence | `evidence/...` | Every regular file beneath `evidence/` at the consistency point |
| Report artifacts | `artifacts/...` | Every regular file beneath `artifacts/` at the consistency point |
| Diagnostics preference | `diagnostics.pref` | When present. Restore preserves it byte for byte |
| Workspace revision objects | `workspace/objects/<aa>/<sha256>` | Every object the profile store names for the bound workspace. The file name is its digest |
| Workspace working files | `workspace/working/<rel>` | The working file of every live document, after external-edit detection |

| Excluded category | What it covers | Restore behavior |
| --- | --- | --- |
| `credentials` | `credentials/` DPAPI blobs, keys and tokens | Every connection restores as credential required (section 6) |
| `logs` | `logs/` | A new log starts on first launch |
| `runtime` | `runtime/` discovery, owner lock and `desktop.lock` | Created by the first start |
| `webview` | `webview/` WebView2 user data | Created by the first Desktop launch |
| `staging` | `staging/`, workspace `.apollo/staging/`, probes, SQLite sidecars | Not restored |

`profile.json` is not copied either. It names the Windows owner account, which a backup never records. Restore writes a new `profile.json` with the backup's `profile_id` and the restoring account (section 6, step 7).

## 3. Service routes

The routes are additive to Core 1.0. Capabilities advertise them with `features.profile_backup`. Mutations take `Idempotency-Key`. Request bodies reject unknown and duplicate keys.

| HTTP | CLI | Request | Response data |
| --- | --- | --- | --- |
| `POST /v1/profile/backup-plans` | `apollo-runner profile backup plan --destination PATH [--include-workspace]` | ProfileBackupPlanRequest | ProfileBackupPlan |
| `POST /v1/profile/backups` | `apollo-runner profile backup create --plan ID [--reviewed-bytes N] --key KEY` | CreateProfileBackup | ProfileBackupOperation |
| `GET /v1/profile/backups/{operation_id}` | `apollo-runner profile backup status ID` | — | ProfileBackupOperation |
| — | `apollo-runner profile restore --backup PATH --data-dir PATH [--workspace-root PATH]` | — | ProfileRestoreReport |

### 3.1 Plan

The plan validates the destination with documents rules 1, 2, 4, 5 and 6, and refuses a destination inside the bound workspace. It measures the backup and expires after 10 minutes.

- No bound workspace: `workspace.state` is `unselected`.
- The portable default is always `included`.
- An external workspace is `included` only when the request sets `include_workspace`. Otherwise it is `not_included`.
- `requires_review` is true exactly when an external workspace is included. Desktop shows `bytes` before the owner confirms. External workspace backup needs this explicit selection.

### 3.2 Create

`CreateProfileBackup` needs `reviewed_bytes` equal to the plan's `bytes` when the plan requires review. Then, in this order:

1. **Busy check.** The service refuses with `backup_busy` while another profile backup runs (`backup_running`), a workspace relocate, restore or backup runs (`workspace_operation`), or any run is not terminal (`active_runs`). It does not stop, pause or cancel work.
2. **Consistency point.** The service holds the workspace lock and the store connection, so no admission, run transition or document write commits meanwhile. It runs external-edit detection on the working files, repeats the busy check, writes `VACUUM INTO` to the destination folder and lists the evidence, artifact, object and working files. Then it releases both locks. Work admitted later is not in the backup.
3. **Staleness.** A plan that has expired, or an external plan whose size at the consistency point exceeds `reviewed_bytes` by more than 10 percent, returns `backup_plan_stale` with the current size.
4. **Copy.** It copies each listed file, hashing it as it reads. Evidence, artifacts and objects are immutable. An object whose bytes do not match its name fails the backup with `digest_mismatch`. A listed file that disappeared fails it with `file_missing`. The copy never follows a reparse point: a listed file, or a folder between it and the profile or workspace root, that is a symbolic link or junction fails the backup with `reparse_point`.
5. **Commit.** It writes `profile-manifest.json` last, so a folder without a manifest is not a backup.

The backup folder is `apollo-profile-<first 8 hex of profile_id>-<UTC yyyymmddThhmmssZ>/` under the destination. The operation is held in memory. After a runner restart its ID returns `not_found`, and a folder it left has no manifest. Failure leaves the partial folder in place and names it in `backup_name`, so the owner can delete it. Nothing outside that folder is written.

### 3.3 Operation

`ProfileBackupOperation.state` is `running`, `committed` or `failed`. `phase` moves through `snapshot`, `copying`, `verifying` and `done`. `bytes_done` and `files_done` report progress against the totals fixed at the consistency point. `error.code` is one of `target_unwritable`, `digest_mismatch`, `file_missing`, `interrupted` or `reparse_point`.

## 4. Manifest

`profile-manifest.json` (`ProfileBackupManifest`) records the format, the `backup_id`, the `profile_id`, the store `schema_version`, the `service_version`, the creation time, the workspace part and the SHA-256 and length of every file in section 2. It never contains an absolute path, an account name, a SID, a credential or a log line.

The workspace part records `state`, `kind`, `workspace_id` and the `copy_id` that was bound at the consistency point. For `not_included` it records the binding without bytes.

## 5. Verification rules

Applied by `scripts/verify_core_contracts.py` and by restore.

1. `ProfileBackupPlan`: `requires_review` equals `workspace.state == included and workspace.kind == external`. `bytes` equals `profile_bytes + workspace.bytes`. An `unselected` workspace has no `kind`, no `workspace_id` and zero bytes. The portable default is never `not_included`.
2. `ProfileBackupManifest`: every path is relative, uses `/`, has no empty, `.` or `..` segment, and starts with an included name from section 2. Paths are unique case-insensitively. `state.sqlite` appears exactly once. `workspace/` paths appear only when the workspace part is `included`. An object's file name equals its `sha256`.
3. `ProfileBackupOperation`: `committed` has `phase: done`, `bytes_done == bytes_total` and no error. `failed` has an error. `running` has neither an error nor `finished_at`.

## 6. Offline restore

`apollo-runner profile restore` runs without a service. Every check before step 5 completes before anything is written.

1. **Destination.** `--data-dir` is absolute, local, not a reparse point and absent or empty. Restore creates it with the protected profile DACL and holds `runtime/owner.lock` until it finishes, so no runner can start on it meanwhile. `--workspace-root`, when given, follows documents rules 1 to 8 with an absent or empty target.
2. **Manifest.** The manifest parses strictly. The format must be `apollo.profile-backup` with `format_version` 1 (`unknown_format`), and `schema_version` must not be newer than the binary (`newer_schema`).
3. **Paths.** Each path passes rule 2 (`malformed_path`). No file or folder in the backup is a reparse point (`reparse_point`). Every manifest file exists with its length (`missing_file`). A file in the backup that the manifest does not list fails with `unexpected_file`.
4. **Bytes.** Every file matches its SHA-256 (`digest_mismatch`). The snapshot passes `PRAGMA integrity_check`, holds this `profile_id` and a schema no newer than the binary (`integrity_failed`, `newer_schema`). Its workspace binding matches the manifest's workspace part (`mismatched_pair`).
5. **Write.** Files are copied with hashing into the destination. The included workspace goes to `<data-dir>\workspace` for the portable default, or to `--workspace-root` for an external one. An included external workspace without `--workspace-root` fails at step 1 with `workspace_root_required`. Restore never writes to the original external root.
6. **Rebind and revoke.** In the restored store:
   - every connection gets `credential_configured = 0` and a new `credential_binding_id`, so it reads as credential required and no old blob can match;
   - the workspace binding gets a new `copy_id`. An included workspace gets the new root and a `bound` marker with that copy. A `not_included` external binding keeps its old root, so it opens as `unavailable` with `marker_mismatch` until the owner explicitly locates, reuses or restores it. The old root is never written;
   - `meta.restored_backup_id` records the backup, and `meta.schedules_restore_state` is `paused` (S1 reads it; section 9).
7. **Publish.** `profile.json` is written last, with the backup's `profile_id` and the current account. A destination without `profile.json` is not a usable profile: the runner refuses its `state.sqlite` with `profile_identity_missing`.
8. **Failure.** On any failure restore deletes the files and folders it created, in reverse order, and leaves preexisting files and folders alone. It never deletes the backup.

An older supported schema migrates on the first runner start, as an upgrade does.

The CLI prints `ProfileRestoreReport` with `--json`, or a summary. Restore refusals exit 5 with code `profile_restore_refused` and `details.reason`.

## 7. Errors

| Code | HTTP | CLI exit | Details |
| --- | --- | --- | --- |
| `backup_busy` | 409 | 5 | `reason`: `active_runs`, `workspace_operation` or `backup_running` |
| `backup_plan_stale` | 409 | 5 | `plan_id`, `reviewed_bytes`, `current_bytes` (documents 7) |
| `workspace_root_invalid` | 400 | 2 | `reason` from documents 2.5, for a destination |
| `workspace_unavailable` | 409 | 5 | The bound workspace cannot be read for an included part |
| `profile_restore_refused` | — | 5 | `reason`: `unknown_format`, `newer_schema`, `malformed_manifest`, `malformed_path`, `reparse_point`, `missing_file`, `unexpected_file`, `digest_mismatch`, `integrity_failed`, `mismatched_pair`, `destination_invalid`, `destination_not_empty`, `destination_locked`, `workspace_root_required`, `workspace_root_invalid`, `write_failed` |

No error detail contains file bytes, an account identifier or a path outside the request's own target.

## 8. Desktop

Settings › Storage adds **Back up profile**. The renderer calls these only when `AttachView.features.profile_backup` is true. The bridge adds:

| Command | Arguments | Service call | Result |
| --- | --- | --- | --- |
| `profile_backup_plan` | `pick_id` of a `backup_destination` pick, `include_workspace` | `POST /v1/profile/backup-plans` | ProfileBackupPlan |
| `intent_create` kind `profile_backup` | `plan_id`, `reviewed_bytes` when the plan requires review | — | `Intent` |
| `intent_send` of that intent | — | `POST /v1/profile/backups` | ProfileBackupOperation |
| `profile_backup_get` | `operation_id` | `GET /v1/profile/backups/{id}` | ProfileBackupOperation |

The renderer shows the size, the workspace part and the excluded categories before confirmation, progress while running, `backup_busy` with Try again, success with the backup folder name, and errors by code without paths. Restore is offline only: Settings shows the `apollo-runner profile restore` instructions.

## 9. Coordinator choices

| ID | Choice | Decision |
| --- | --- | --- |
| B1 | Credentials | Excluded. Every connection restores as credential required |
| B2 | Surface | Service routes, CLI and a Settings backup action. Restore is CLI only and offline |
| B3 | Running work | Refuse with `backup_busy`. Never stop work for a backup |
| B4 | Schedules | Restore records `meta.schedules_restore_state = paused`. S1.2b verifies that restored schedules stay paused and need an explicit resume |
| B5 | Not-included external workspace | Rebind with a new `copy_id` so the old root needs an explicit Locate. This narrows documents 5.4, where an untouched old root could read as `ready` |

## 10. Verifier

- Contract: `scripts/verify_core_contracts.py` (section 5).
- Service: `crates/service/tests/profile_backup.rs` on disposable profiles. It covers the busy and stale refusals, exclusions, both workspace kinds, exact restore of a WF1.1 report, an older schema, every restore refusal and an injected mid-restore failure.
- CLI: `apps/cli/tests/profile_backup_cli.rs` drives backup through a runner and restore offline.
- Later slices that add durable state extend the same tests.
