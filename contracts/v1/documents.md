# Workspace and document revision contract (FD1.1)

Status: **Accepted for FD1.1 at `5f38070`.** This contract defines the workspace that holds Apollo-managed documents and the revision model shared by Files and Knowledge. FD1.2 implements the store, service routes and CLI against it, and D2.4b builds the Desktop workspace screens on it. W1, F1 and K1 use this revision, evidence and authorship model and do not define their own.

Wire schemas live in [documents.schema.json](documents.schema.json) and the accepted and rejected examples in [documents.examples.json](documents.examples.json). `python scripts/verify_core_contracts.py` validates them with the Core v1 examples and applies the semantic rules in [section 9](#9-verification). `cargo test -p apollo-core --test documents_contract` round-trips every accepted example through the Rust types in `apollo_core::documents` and applies the same semantic rules.

The keywords **must**, **must not** and **may** are normative. The accepted policy choices are listed in [section 10](#10-policy-choices).

## 1. Scope and non-goals

In scope:

- workspace identity, the profile binding, the portable default, external roots and root validation;
- first launch, existing profiles, missing and foreign workspaces, locate, start new, relocation, backup and restore, with cancellation and recovery after an interrupted operation;
- collections, stable document IDs, revisions, exact revision references, optimistic conflicts, detection of external edits by digest, section authorship, restore-as-new, link edges, revocation and access to history;
- the evidence reference that cites an exact Files revision, including from Knowledge;
- typed errors, the operation table, and the Desktop state and commands that D2.4b needs.

Out of scope:

- The physical SQLite tables, the migration and the service implementation belong to FD1.2.
- Rename, move, Trash and folder operations belong to F1.2. This contract only fixes the invariants they must keep (section 6.4).
- Knowledge read scope, dependent-topic hiding and retention pins belong to W1.1.
- Upkeep by a maintainer profile belongs to FD1.3, and search and graph queries to FD1.4.
- Adoption of a workspace created by another profile is deferred.
- Profile backup as a whole belongs to R1.0a. This contract defines the workspace part and how it joins the profile backup.
- Remote sync and file watchers are out of scope.

## 2. Roots and ownership

### 2.1 Three kinds of location

| Location | Owner | Authority |
| --- | --- | --- |
| Profile root `<data_root>` ([bootstrap](runtime-bootstrap.md#data-root-selection)) | Service | Unchanged. It holds `profile.json`, `state.sqlite`, `artifacts/`, `evidence/`, `logs/`, `staging/`, `runtime/` and the Desktop entries |
| Workspace root | Service, after an explicit owner selection | Apollo writes managed documents and revision objects here. The owner may also edit the working files with other tools |
| Project scope root and its registered sources | Owner | Read only, under the existing [provisioning grants](api-cli.md#project-and-source-provisioning). A read grant never implies write. FD1 never writes into a project scope root |

The profile location does not change. Existing `artifacts/` and `evidence/` stay where they are, and exact run report and evidence links keep their current behavior. FD1 never moves, copies or rewrites them. F1.3 may later file a report into a project `reports` collection as a new document whose revision cites the run artifact as `derived_from` evidence.

### 2.2 Portable default

The portable default root is `<data_root>\workspace`, which for the portable bundle is `data\workspace\` beside the executables. It moves with the Apollo folder and is part of the profile backup (section 5.4). It is never created until the owner confirms it. The default `wiki/` folder in the bootstrap layout is replaced by this root. Knowledge lives at `knowledge/` inside the workspace.

### 2.3 External root

An external root is any other folder the owner selects. Desktop selects it with a native folder dialog (a `workspace` pick, section 8.2). The CLI takes an explicit absolute `--root`. The service validates the root (section 2.5). It is never chosen, changed or created without an owner request.

### 2.4 Layout

```text
<workspace>/
  .apollo-workspace                     marker (WorkspaceMarker), written by the service only
  .apollo/objects/sha256/<aa>/<digest>  immutable revision bytes, content addressed
  .apollo/staging/                      temporary bytes for writes in progress
  files/wiki/                           Personal Wiki
  files/digest/                         dated digests
  files/projects/<segment>/reports/     project reports
  files/projects/<segment>/documents/   project documents
  knowledge/<segment>/                  shared Knowledge of one project
```

- Collection paths are assigned once, when the collection is created, and stored with it. `<segment>` is the `project_id` when it is a valid Windows file name, with no `:`, no trailing dot or space and no reserved device name. Otherwise it is `p-` followed by the first 16 hex characters of the SHA-256 of the `project_id`. The service never derives a path again from a project ID.
- Working files are the readable Markdown at a document's current path. Revision bytes live only in `.apollo/objects/`. Every read of revision bytes checks their SHA-256, and a mismatch is `revision_unavailable`, never the working file.
- The service creates `.apollo/` with the hidden attribute. Layout folders are fixed. They cannot be renamed, moved or deleted through Apollo.
- Document metadata, revision records, authorship, evidence references and edges live in the profile store (`state.sqlite`). The workspace holds bytes and the marker. This choice is [P1](#10-policy-choices).

### 2.5 Root validation

Every check, select, locate, relocate and restore target goes through the same validation, applied to the opened directory handle as in the provisioning boundary:

1. The path is absolute, on a local fixed NTFS drive, and not a UNC, network, device, NT or verbatim path (`not_local`).
2. Neither the root nor any existing ancestor is a reparse point (`reparse_point`). The target is a directory when it exists (`not_directory`).
3. The root is not a drive root such as `D:\` (`drive_root`).
4. An external root is not inside `<data_root>`, and it does not contain `<data_root>` (`inside_profile`, `contains_profile`). Only the portable default may sit inside the profile root.
5. The root does not equal, contain or sit inside any registered project scope root, active or revoked (`overlaps_project`). Managed write authority and read-only source grants stay in separate folder trees. The same rule binds in reverse: project and source registration rejects any path that equals, contains or sits inside one of these roots (section 2.6):
   - the bound workspace root;
   - a root in `previous`;
   - the target of a running or `abandoned` operation.
6. The current user can create, write and delete a probe file in it (`unwritable`). The probe is `.apollo-probe-<uuid>`, opened with `CREATE_NEW` and deleted before the response. A leftover probe has no meaning and is ignored.
7. The root owner is the current user, and no ACE grants write to principals outside the current user, `SYSTEM` and `Administrators` (`acl_unsafe`). A root that Apollo creates gets a protected DACL for the current user, as the profile root does. This choice is [P2](#10-policy-choices).
8. For `create`, relocate and restore targets, the folder is absent or empty (`not_empty`). Two cases count as empty: an own `pending` marker of an unbound workspace with its layout folders, and an own `staging` marker of an `abandoned` operation with the bytes it wrote. The service verifies every reused byte again before it binds. Apollo never takes over a folder with other content. This choice is [P3](#10-policy-choices).

A failed rule is `workspace_root_invalid` with that `reason`. Rules 1 to 5 run before any directory is opened for write.

### 2.6 Provisioning against the workspace

`RegisterProject` and `RegisterSource` keep their [provisioning rules](api-cli.md#project-and-source-provisioning). They also refuse a scope root or source path that equals, contains or sits inside a workspace root named in rule 5. The refusal is `400 invalid_request` with `details.reason: "overlaps_workspace"`, and nothing is persisted. Grants that already exist are not changed when a workspace is later selected, because rule 5 refuses that workspace root. FD1 never writes beneath a project scope root, and no grant can name a managed workspace folder.

## 3. Workspace identity and binding

### 3.1 Identity

- `workspace_id` is a UUID that the service generates when it creates a workspace. It never changes, including across relocation and restore.
- `copy_id` is a UUID that identifies one physical copy of a workspace. Create, relocate and restore each write a new `copy_id`. Locate accepts only the bound copy (section 4.4).
- The marker records `workspace_id`, `profile_id`, `copy_id`, `state` (`pending`, `staging`, `bound` or `retired`) and the operation that wrote it. Its schema is `WorkspaceMarker`. The service writes it with `CREATE_NEW` into a temporary name and then replaces it under the same name, with write-through.

### 3.2 Binding

The profile store holds at most one current binding: `workspace_id`, `copy_id`, kind (`portable_default` or `external`), canonical root and `binding_rev`.

- `binding_rev` starts at 0, when the profile has never bound a workspace. Every select, locate and committed relocate or restore adds 1, in the transaction that changes the binding.
- Mutating workspace requests carry `expected_binding_rev`. A mismatch is `binding_conflict` with the current value. Two Desktop windows or a Desktop and the CLI therefore cannot overwrite each other's choice.
- A replaced binding moves to `previous` with its root and the time it ended. The service keeps the newest 16. Start new keeps the old location, and nothing is deleted.

### 3.3 Status

`GET /v1/workspace` returns `WorkspaceStatus`. Each call checks the bound root again. It opens the root, runs rules 1, 2 and 7, and reads the marker. The marker matches only when all of these hold:

- its state is `bound`;
- its `workspace_id`, `profile_id` and `copy_id` equal the binding.

An absent or unreadable marker is `marker_missing`. Any other marker is `marker_mismatch`, including an older copy of the same workspace, or a `pending`, `staging` or `retired` marker. A mismatch is never `ready`. The bound root is never created by a status call. Document reads and writes, backup, and the source side of relocate apply the same match on the opened bound root before they start. Operations that open a different root instead follow their own marker rules: reuse (4.2), locate (4.4), relocate and restore targets (2.5 rule 8, 4.5, 5.3), and a restore source (5.3). None of them ever makes a root `ready` without writing a matching `bound` marker and committing the binding.

| `state` | Meaning | Fields |
| --- | --- | --- |
| `unselected` | No current binding | `workspace_id`, `kind`, `root` and `reason` are null |
| `ready` | The bound root is present and its marker is `bound` with the bound `workspace_id`, `profile_id` and `copy_id` | `reason` is null |
| `unavailable` | A binding exists, but the root cannot be used | `reason` is `missing`, `not_directory`, `reparse_point`, `not_local`, `unwritable`, `acl_unsafe`, `marker_missing` or `marker_mismatch` |
| `busy` | A relocate or restore holds the workspace | `operation` is set. Reads continue from the bound root. Writes return `workspace_busy` |

`setup` tells the renderer which first-use flow applies, so it does not decide policy itself:

- `first_use`: `binding_rev` is 0 and the profile has no project and no task. Desktop offers the portable default with one confirmation before Home (D2.4b).
- `existing_profile`: `binding_rev` is 0 and the profile already has a project or task. Desktop shows a dismissible Home action. It asks for confirmation only at the first operation that needs the workspace. A dismissal is a renderer preference and the service does not store it.
- `complete`: `binding_rev` is at least 1.

`operation` is the latest relocate, restore or backup that is running or that ended without being seen by a status read since the last restart. `previous` lists replaced bindings. `portable_default_root` is the canonical `<data_root>\workspace`, whether it exists or not.

### 3.4 What needs the workspace

When the state is not `ready`:

- Document content reads, writes, restore, backup and relocate return `workspace_unselected`, `workspace_unavailable` or `workspace_busy` (section 7). The details carry the state and reason. No attempt or document record is created.
- Document metadata, revision history and edges stay readable, because they live in the profile store. A content read of a revision whose bytes cannot be read returns `workspace_unavailable` while the workspace is unavailable, and `revision_unavailable` once it is ready again but the object is missing.
- Home, Activity, Inbox, runs that only use registered project sources, report and evidence views of runs, grants and Settings stay available. First-goal grant behavior is unchanged: a goal against registered notes never needs a workspace.
- A run whose workflow needs the workspace checks it at admission and again before it publishes into a collection. A workspace that is unavailable at admission refuses the submit with the workspace code. A workspace that becomes unavailable before publication fails the run with reason `workspace_unavailable`. Staged bytes stay under the profile `staging/` and nothing becomes visible. FD1.3 qualifies this path.

## 4. Workspace operations

All workspace mutations need the authenticated profile owner, an `Idempotency-Key` and `expected_binding_rev`. A key is compared on the decoded payload, as in the [run identity rules](runs.md#identity-and-admission). The same key with the same payload returns the original receipt with `replayed: true`. A changed payload returns `idempotency_conflict`. Desktop sends them only through bridge intents built from a native pick (section 8). The service serializes all workspace mutations through one lock with document writes.

### 4.1 Check

`POST /v1/workspace/check` with `WorkspaceCheck` validates a target without changing anything except the probe file. It returns `WorkspaceCandidate`:

| `verdict` | `existing` | Meaning |
| --- | --- | --- |
| `create` | `none` | Valid, absent or empty. Select with `mode: create` |
| `reuse` | `own` | Holds a `bound` or `retired` marker of this profile for the current or a previous workspace. Select with `mode: reuse`. `summary` gives the document and revision counts from the profile store |
| `rejected` | `own` | An own marker whose `workspace_id` this profile does not know, for example after the profile store was restored from an older backup. Reason `unknown_workspace`. The recovery path is Restore from backup |
| `rejected` | `foreign` | The marker names another profile. Reason `foreign_profile`. Adoption is deferred |
| `rejected` | `unrecognized` | Other content and no marker. Reason `not_empty` |
| `rejected` | any | A rule in section 2.5 failed. `reason` names it |

`free_bytes` is the free space on the target volume, or null when the target cannot be measured. A check result is advice. Select repeats every rule.

### 4.2 Select

`POST /v1/workspace/select` with `SelectWorkspace` binds a workspace.

| State | `mode: create` | `mode: reuse` |
| --- | --- | --- |
| `unselected` or `unavailable` | Allowed | Allowed |
| `ready` | `workspace_already_selected`. Relocate moves the current workspace | Allowed for a workspace other than the current one. This is how the owner reconnects a previous workspace after Start new. Reusing the current workspace returns `workspace_already_selected` |
| `busy` | `workspace_busy` | `workspace_busy` |

A select that replaces a binding moves the old binding to `previous`. It never changes or deletes the old root.

- `mode: create` creates a new workspace. The steps are:
  1. validate;
  2. create the root if it is absent, with the protected DACL;
  3. write a `pending` marker with a new `workspace_id` and `copy_id`;
  4. create the layout folders;
  5. commit the binding and the default personal collections in one transaction;
  6. rewrite the marker as `bound`.

  From `unavailable`, this is Start new. The old binding moves to `previous`.
- `mode: reuse` binds a folder whose marker is `bound` or `retired`, names this profile, and names the current workspace or one in `previous`. The service verifies every revision object that the profile store records for that workspace before it commits. Missing or mismatched objects do not block reuse. Their revisions read as `revision_unavailable`, and `WorkspaceSelection.unavailable_revisions` counts them. A new `copy_id` is written, because the folder may be an older copy.

The receipt is `WorkspaceSelection`.

### 4.3 First launch and existing profiles

- A fresh profile has state `unselected` and setup `first_use`. Desktop checks the portable default, shows its layout and checks, and asks for one confirmation (`select`, portable default, `create`). Choose a folder runs a `workspace` pick, then a check, then the same confirmation. Cancelling the dialog sends nothing, returns focus to the button and keeps the confirmation screen. A rejected check or select also keeps it. Desktop opens Home only after a select succeeds.
- An existing profile has setup `existing_profile`. Its projects, runs and reports work without a workspace. The first workspace-dependent action leads to the same check and confirmation.
- An existing `<data_root>\workspace` folder is handled by its check result like any other target. Apollo never deletes or rewrites it to make room.

### 4.4 Locate

`POST /v1/workspace/locate` with `LocateWorkspace` repairs a binding whose state is `unavailable` with reason `missing`, `marker_missing` or `marker_mismatch`. The new root must hold a `bound` marker with the bound `workspace_id` and `copy_id`. Locate keeps the `copy_id` and adds 1 to `binding_rev`. Anything else returns `workspace_mismatch` with `found`:

- `none`: no marker;
- `other_workspace`: another workspace of this profile;
- `unknown_workspace`: an own workspace this profile does not know;
- `other_copy`: the same workspace, but another copy, such as a relocation source or a restored backup;
- `pending`: an unfinished create;
- `staging`: an unfinished relocate or restore;
- `retired`: an old copy;
- `foreign`: another profile.

An older copy of the same workspace can therefore never be substituted silently. The owner uses reuse, which verifies every object, or restore for such a folder. Retry is a plain `GET /v1/workspace`.

### 4.5 Relocate

`POST /v1/workspace/relocate` with `RelocateWorkspace` copies the ready workspace to an empty target and switches to it. It returns a `WorkspaceOperation` of kind `relocate`. The phases are:

1. `copying`: write a `staging` marker with a new `copy_id` and the operation ID, then copy the working files and every recorded object into the target. The state is `busy`. Reads continue from the source. Writes return `workspace_busy`.
2. `verifying`: verify the SHA-256 of every object in the target against the profile store, and of every working file against its document head or its detected external edit (section 6.3).
3. `switching`: in one transaction, bind the target with the new `copy_id`, add 1 to `binding_rev`, move the old root to `previous` and mark the operation `committed`. Then rewrite the target marker as `bound` and the source marker as `retired`.
4. `done`.

The source is never deleted or emptied. Its `retired` marker prevents locate. The owner removes it with other tools.

Cancel (`POST /v1/workspace/operations/{operation_id}/cancel`) is accepted during `copying` and `verifying`. The operation ends `cancelled` and the binding is unchanged. After the switch transaction, cancel returns `operation_committed`. A verification failure ends the operation `failed` with `error.code` set to `digest_mismatch` or `object_missing`, and the binding is unchanged.

Recovery after an interruption: on start, under the owner lock and before it accepts mutations, the service reads each operation that was not ended.

- An operation that did not commit ends as `abandoned`, and the binding is unchanged. Its target keeps the `staging` marker and its bytes, and Apollo never deletes them. A later relocate or restore may reuse that target only after it verifies every object again.
- An operation that committed but did not rewrite its markers completes the rewrite.

`WorkspaceStatus.operation` reports the result.

### 4.6 Cancellation and failure summary

| Moment | Effect |
| --- | --- |
| Native dialog cancelled | No request. Focus returns to the control |
| Check, select or locate rejected | Typed error. No binding change. A created root with only a `pending` marker may remain and checks as `create` |
| Crash during select before commit | `pending` marker remains. The same key and payload replay completes it. A new select into that folder treats it as empty |
| Crash during select after commit | The marker is rewritten as `bound` on the next start |
| Relocate or restore cancelled, failed or interrupted before commit | Binding unchanged. The target keeps its `staging` marker and bytes |
| Crash after the switch transaction | Markers completed on the next start. The operation reads `committed` |
| Root disappears while ready | Next status read: `unavailable`, reason `missing`. Writes in flight end with `workspace_unavailable` and never fall back to another root |

## 5. Backup and restore

### 5.1 Content and consistency point

A workspace backup has the manifest (`BackupManifest`), a metadata export of the workspace's collections, documents, revisions, authorship, evidence references and edges, the revision objects, and the working files. Before it reads, the service runs external-edit detection on every working file (section 6.3), so working files match recorded revisions. It then reads the metadata in one store transaction. That transaction is the consistency point. Revision objects are immutable and content addressed. Writes may therefore continue while the backup copies objects, and they do not change the result. The backup leaves out `.apollo/staging/`, probe files and diagnostics logs.

### 5.2 Plan and size review

`POST /v1/workspace/backup-plans` with `BackupPlanRequest` measures the backup and returns `BackupPlan`, which expires after 10 minutes.

- For the portable default, `requires_review` is false.
- For an external workspace, `requires_review` is true. `POST /v1/workspace/backups` then needs `reviewed_bytes` equal to the plan's `bytes`, and Desktop shows that size before the owner confirms. A backup that would exceed `reviewed_bytes` by more than 10 percent at its consistency point, or a plan that has expired, returns `backup_plan_stale` with the current size. External workspace backup stays disabled until the owner makes this explicit selection.

`POST /v1/workspace/backups` with `CreateBackup` returns a `WorkspaceOperation` of kind `backup`. It writes `apollo-workspace-<first 8 hex of workspace_id>-<UTC yyyymmddThhmmssZ>/` under the chosen destination. It writes the manifest last, so a folder without a manifest is not a backup. The destination follows root rules 1, 2, 4, 5 and 6. It must not be inside the workspace. A destination inside a project scope root is refused with `overlaps_project`, so a backup never writes into a read-only source tree. Cancel is accepted until the manifest is written.

### 5.3 Restore

`POST /v1/workspace/restore` with `RestoreWorkspace` restores a backup into an empty target and binds it. It returns a `WorkspaceOperation` of kind `restore`.

- It is allowed when the state is `unselected` or `unavailable`.
- It is allowed when the state is `ready` only for a backup of a workspace other than the current one. The current binding then moves to `previous`. A backup of the current workspace while `ready` returns `workspace_already_selected`. Relocate, or restore-as-new on single documents, covers that case.
- When the state is `busy` it returns `workspace_busy`.

1. The manifest must have format `apollo.workspace-backup`, a known `format_version` and a `schema_version` no newer than the running service. Otherwise `backup_incompatible` with reason `unknown_format` or `newer_schema`.
2. The manifest `profile_id` must be this profile. Otherwise the restore returns `workspace_foreign`, because adoption is deferred. Any `workspace_id` of this profile is accepted. That covers the bound workspace, one in `previous`, and one the profile store does not know. The last case arises on a fresh `unselected` profile, or after the profile store was restored from an older backup. For an unknown workspace the store has no rows, so step 4 imports the whole metadata export.
3. Each object, and the metadata export, must match its digest. Otherwise the operation fails with `digest_mismatch`.
4. Merge the metadata by exact identity, `(document_id, revision)`. A pair that is present on both sides with different digests ends the restore with reason `diverged`, and nothing is changed. Revisions present only in the backup are added.
5. Revisions recorded after the backup keep their records. Their objects are missing, so exact references to them return `revision_unavailable`. They never resolve to older bytes. The service checks each document whose recorded head has no object after the merge. It records a new revision as restore-as-new from the newest revision that has an object, with creator `backup_restore`, and writes that revision's bytes as the working file. The current head therefore never silently rolls back.
6. Switch as in relocate, with a new `copy_id`.

The same cancel and interruption rules as relocate apply.

### 5.4 Profile backup

- R1.0a includes the portable default workspace in the profile backup as a workspace backup taken at the same consistency point.
- An external workspace joins a profile backup only after the plan and size review in section 5.2. Otherwise the profile backup records the binding and states that the workspace was not included.
- A restored profile whose external workspace was not included opens with state `unavailable` and reason `missing` when the old root is gone. Profile restore gives the binding a new `copy_id`, so an old root that is still present reads as `marker_mismatch` until the owner explicitly locates, reuses or restores it ([profile backup](profile-backup.md#6-offline-restore), choice B5). A newer-schema profile backup is refused by R1.0a before FD1 sees it.

## 6. Documents and revisions

### 6.1 Collections

A `Collection` has a UUID `collection_id`, `kind`, `role`, `scope`, `workspace_id` and its fixed `path`:

| `kind` | `role` | `scope` | Path |
| --- | --- | --- | --- |
| `personal_files` | `wiki`, `digest` | `personal` | `files/wiki`, `files/digest` |
| `project_files` | `reports`, `documents` | `project` | `files/projects/<segment>/reports`, `.../documents` |
| `knowledge` | `knowledge` | `project` | `knowledge/<segment>` |

Select with `create` creates the two personal collections. A project's collections are created on first use by F1 or W1. Collections belong to one workspace. Their IDs are not reused.

### 6.2 Documents and exact references

- `document_id` is a UUID assigned at creation. It never changes on rename, move, restore, relocation or backup restore.
- `slug` is fixed after the first revision. A rename adds the old slug to `aliases`.
- `path` is the current path relative to the collection. Two documents with state `active` never share a path in one collection. A path freed by rename, move or Trash may be taken by a new document with a new ID.
- An exact reference (`RevisionRef`) is `collection_id`, `document_id`, `revision` and `sha256`. Every citation, tab and evidence reference that names a revision uses it. A link edge (section 6.9) names its target by `document_id`. When it names an exact revision, it also carries that revision's `sha256`, and the target's collection comes from the document record. Desktop tabs encode it as `doc:<document_id>@<revision>`.

Resolution rules:

1. An exact reference resolves by `document_id` and `revision` only. It never consults a path or slug.
2. Unknown `document_id` returns `not_found`. A known document with an unknown revision returns `not_found`. A known revision whose object is missing or whose bytes fail the digest returns `revision_unavailable`. A recorded `sha256` that differs from the reference's `sha256` returns `revision_mismatch`.
3. Path navigation (`GET /v1/collections/{collection_id}/documents?path=...`) returns the current occupant of a path, or `not_found`. It is the only lookup by path. Its result is never cached as an exact reference.
4. Every resolution checks current authorization (section 6.7) before it returns metadata beyond identity or any content.

A reused path therefore never substitutes a different document, and a missing revision never resolves to another one.

### 6.3 Revisions, conflicts and external edits

A `Revision` records:

- `revision`, starting at 1;
- `parent_revision`, which is `revision - 1`, or null for revision 1;
- `restored_from`;
- `sha256` and `byte_length`;
- `media_type` (`text/markdown; charset=utf-8`);
- `creator`;
- `sections`;
- `evidence`;
- `template`;
- `created_at`.

The history of a document is linear. Revisions are immutable.

- **Optimistic writes.** `WriteRevision` names `expected_parent`. If the head is not `expected_parent`, the write returns `revision_conflict` with the current revision and digest, and nothing is written. The renderer offers Keep both, Use my version and Keep current, with no preselection. Each of those choices is a new write against the current head. Create (`CreateDocument`) names a path. An active document at that path returns `path_occupied` with its `document_id`.
- **External edits.** The service detects an external edit by comparing the SHA-256 of a working file with its head revision. It runs the check on content read, before every write, before backup, relocate and restore verification, at service start for documents opened since the last start, and on an explicit rescan. If they differ, it records the file as a new revision with creator `external_edit` and `user` authorship for each changed section, before it does anything else. A write that finds an external edit records it first and then returns `revision_conflict` with `external_edit_recorded` set, so an external change is never overwritten. A missing working file is not an edit. The document reads as missing in path navigation, and Apollo restores the working file from the head only on an explicit owner action. File watchers are out of scope ([P5](#10-policy-choices)).
- **Writes.** A write stages bytes under `.apollo/staging/`, checks the digest, and places the object with no-replace semantics. It then commits the revision record together with a pending working-file replace, replaces the working file, and clears the pending replace. If the process stops or the replace fails, the revision stands. Detection skips a document with a pending replace. The service settles the replace on the next start or access by the working file's digest:

| Working-file digest | Action |
| --- | --- |
| Equals the new head | The replace already happened. Clear the pending replace and record nothing |
| Equals the parent | Complete the replace, then clear it |
| Anything else, including a missing file | Record an external edit on top of the new head for an existing file, or treat it as missing (above), then clear the replace |

A stale file is therefore never recorded as an edit, the head is never duplicated as an edit, and a real edit is never overwritten.

### 6.4 Rename, move and Trash invariants

F1.2 implements these operations. They change `path`, `aliases` or `state` and never `document_id`, revisions, objects, edges or evidence. Trash keeps every revision. Restore from Trash keeps the ID. If the old path is now taken by another document, the restore asks for a new path. FD1 v1 never purges revision objects ([P6](#10-policy-choices)).

### 6.5 Section authorship

A section is the preamble before the first ATX heading (anchor `_preamble`) or one ATX heading of level 1 to 6 with its body up to the next heading of the same or a higher level. Anchors are lowercase ASCII slugs of the heading text. A repeated slug gets `-2`, `-3` and so on, in document order. Sections nest. Each revision lists every section with its `author` (`user` or `agent`) and the SHA-256 of its exact bytes ([P4](#10-policy-choices)).

- A section the user writes or edits, through Apollo or externally, becomes `user`. A section an attempt writes or edits becomes `agent`. An unchanged section keeps its previous author.
- An attempt's revision must keep every `user` section byte-identical, which means the same anchor and digest, unless the attempt holds an owner decision that names those anchors. Otherwise the write returns `user_section_modified` with the anchors, and nothing is written. FD1.3 uses the same rule as an independent outcome check.
- Restore-as-new copies the authorship of the restored revision.

### 6.6 Restore-as-new

`POST /v1/documents/{document_id}/restore` with `RestoreRevision` (`revision`, `expected_parent`) creates head+1 with the bytes of `revision` and `restored_from` set. Its parent is the current head. The restored revision and every later revision stay unchanged. The same conflict rule as a write applies. Restoring the head returns `invalid_request`.

### 6.7 Authorization, revocation and history

| Collection | Owner access | Run access |
| --- | --- | --- |
| `personal_files` | The authenticated profile owner. There is no grant to revoke | Only through a grant that K1 or W1.1 defines. None in FD1 |
| `project_files`, `knowledge` | Requires the active project grant | The run's effective grants. W1.1 defines Knowledge reads |

After a project grant is revoked:

- Content reads, writes and restore in that project's collections return `grant_revoked`. Metadata reads keep identity, revision numbers, digests, creator kind, timestamps and evidence reference IDs. They omit `path`, `slug`, `aliases`, section anchors, template, the `run_id` of evidence references, and edges to documents outside the reader's grants, as run summaries omit revoked fields.
- Exact references keep resolving to that metadata. They never resolve to a different document.
- A replay of the original registration key does not restore access.

Revision history (`GET /v1/documents/{document_id}/revisions`) is a cursor page, newest first. Content of any past revision is readable under the same current authorization as the head. History reads never need a run.

### 6.8 Evidence references

`DocumentEvidenceRef` extends the accepted C3 evidence reference (`ref_id`, `sha256`, `kind`) with `captured_at`, `media_type` and `grant`, the grant in force at capture:

- `source_snapshot` and `check_input` also carry `run_id`. They are the run's own evidence and resolve only through `GET /v1/runs/{run_id}/evidence/{ref_id}` under the existing evidence rules.
- `document_revision` carries `origin`, a `RevisionRef`, and its `sha256` must equal `origin.sha256`. It resolves through section 6.2 under current authorization. A Knowledge revision that cites a Files revision uses this form. Its `grant` is `workspace_collection` for a personal collection or `project` for a project collection. W1.1 decides when a reader may follow it.

An evidence reference records the grant at capture. Reading it always checks current authorization. A revoked grant returns `grant_revoked`, and missing bytes return `revision_unavailable` or `evidence_unavailable`. A recorded grant never authorizes a read by itself.

### 6.9 Link edges

`LinkEdge` goes from a `(document_id, revision)` to a document or to an `unresolved` slug. A document target is `document_id` with `revision` and `sha256`. Both are set for an exact revision, or both null for the current head (`EdgeTarget`, section 6.2). `edge` is `link`, `citation`, `derived_from`, `contradicts` or `promoted_from`. The service derives edges from each committed revision and stores them with it. Indexes and graphs are rebuilt from revisions and edges, so an edge never outlives the revision that holds it. A slug that later resolves becomes a document edge on the next revision of the source or on a rebuild. It never rewrites an old revision.

## 7. Errors

Errors use the Core `ErrorEnvelope`. Consumers branch on `code`. `details` follows the `DocumentsError` schema for the codes below. Existing codes keep their meaning: `invalid_request`, `not_found`, `grant_revoked`, `scope_escape` (a document path that escapes its collection), `idempotency_conflict`, `evidence_unavailable`, `service_draining`.

| Code | HTTP | CLI exit | Details |
| --- | --- | --- | --- |
| `workspace_root_invalid` | 400 | 2 | `reason` from section 2.5 |
| `workspace_unselected` | 409 | 5 | `setup` |
| `workspace_unavailable` | 409 | 5 | `workspace_id`, `reason` |
| `workspace_busy` | 409 | 5 | `operation_id`, `kind` |
| `workspace_already_selected` | 409 | 5 | `workspace_id`, `binding_rev` |
| `binding_conflict` | 409 | 5 | `expected_binding_rev`, `binding_rev` |
| `workspace_mismatch` | 409 | 5 | `found` from section 4.4 |
| `workspace_foreign` | 409 | 5 | none. The other profile ID is never returned |
| `operation_committed` | 409 | 5 | `operation_id` |
| `backup_plan_stale` | 409 | 5 | `plan_id`, `reviewed_bytes`, `current_bytes` |
| `backup_incompatible` | 409 | 5 | `reason`: `unknown_format`, `newer_schema` or `diverged` |
| `revision_conflict` | 409 | 5 | `document_id`, `expected_parent`, `current_revision`, `current_sha256`, `external_edit_recorded` |
| `path_occupied` | 409 | 5 | `collection_id`, `path`, `document_id` |
| `user_section_modified` | 409 | 5 | `document_id`, `anchors` |
| `revision_mismatch` | 409 | 5 | `document_id`, `revision`, `expected_sha256`, `recorded_sha256` |
| `revision_unavailable` | 410 | 5 | `document_id`, `revision` |

No error detail contains file bytes, a foreign profile ID or a path outside the request's own target. A path in a request's own details is that request's canonical target.

## 8. Operations and Desktop state

### 8.1 Service and CLI

These routes are additive to Core 1.0. Capabilities advertise them with `features.workspace`, `features.document_reads` and `features.documents`. `document_reads` covers the `GET` document routes (WF1.2d), and `documents` adds the document writes. A runner that advertises `documents` serves the reads too. Until FD1.2 they are not served. A client must not call a route whose feature is absent. Mutations take `Idempotency-Key`. Request bodies reject unknown and duplicate keys.

| HTTP | CLI | Request | Response data |
| --- | --- | --- | --- |
| `GET /v1/workspace` | `apollo-runner workspace status` | — | WorkspaceStatus |
| `POST /v1/workspace/check` | `apollo-runner workspace check (--portable-default \| --root PATH)` | WorkspaceCheck | WorkspaceCandidate |
| `POST /v1/workspace/select` | `apollo-runner workspace select (--portable-default \| --root PATH) --mode create\|reuse --expected-binding-rev N --key KEY` | SelectWorkspace | WorkspaceSelection |
| `POST /v1/workspace/locate` | `apollo-runner workspace locate --root PATH --expected-binding-rev N --key KEY` | LocateWorkspace | WorkspaceSelection |
| `POST /v1/workspace/relocate` | `apollo-runner workspace relocate (--portable-default \| --root PATH) --expected-binding-rev N --key KEY` | RelocateWorkspace | WorkspaceOperation |
| `POST /v1/workspace/backup-plans` | `apollo-runner workspace backup plan --destination PATH` | BackupPlanRequest | BackupPlan |
| `POST /v1/workspace/backups` | `apollo-runner workspace backup create --plan ID [--reviewed-bytes N] --key KEY` | CreateBackup | WorkspaceOperation |
| `POST /v1/workspace/restore` | `apollo-runner workspace restore --backup PATH (--portable-default \| --root PATH) --expected-binding-rev N --key KEY` | RestoreWorkspace | WorkspaceOperation |
| `GET /v1/workspace/operations/{operation_id}` | `apollo-runner workspace operation ID` | — | WorkspaceOperation |
| `POST /v1/workspace/operations/{operation_id}/cancel` | `apollo-runner workspace cancel ID` | — | WorkspaceOperation |
| `GET /v1/collections` | `apollo-runner doc collections` | — | CollectionList |
| `GET /v1/collections/{collection_id}/documents` | `apollo-runner doc list --collection ID [--dir PATH \| --path PATH] [--cursor C]` | — | DocumentPage |
| `POST /v1/collections/{collection_id}/documents` | `apollo-runner doc create --collection ID --path PATH --file FILE --key KEY` | CreateDocument | RevisionReceipt |
| `GET /v1/documents/{document_id}` | `apollo-runner doc show DOC` | — | Document |
| `GET /v1/documents/{document_id}/revisions` | `apollo-runner doc history DOC [--cursor C]` | — | RevisionPage |
| `GET /v1/documents/{document_id}/revisions/{revision}` | `apollo-runner doc revision DOC N` | — | Revision |
| `GET /v1/documents/{document_id}/revisions/{revision}/content` | `apollo-runner doc content DOC N` | — | RevisionContent |
| `POST /v1/documents/{document_id}/revisions` | `apollo-runner doc write DOC --expected-parent N --file FILE --key KEY` | WriteRevision | RevisionReceipt |
| `POST /v1/documents/{document_id}/restore` | `apollo-runner doc restore DOC --revision N --expected-parent N --key KEY` | RestoreRevision | RevisionReceipt |
| `GET /v1/documents/{document_id}/edges` | `apollo-runner doc edges DOC [--direction out\|in]` | — | EdgeList |

The content read takes an optional `?sha256=` that returns `revision_mismatch` when the recorded digest differs. Desktop sends it when it reopens an exact reference. Writes through this API have creator `user`. Attempts write through the run path that FD1.3 defines, with creator `attempt`.

### 8.2 Desktop bridge (for D2.4b)

D2.4b adds these commands to the [bridge command table](../../docs/desktop-bridge-contract.md#42-command-table). It uses the same `{g, data}` reads, `BridgeError` and intent custody.

| Command | Arguments | Service call | Result |
| --- | --- | --- | --- |
| `workspace_get` | — | `GET /v1/workspace` | WorkspaceStatus |
| `workspace_check` | `target`: `{kind: "portable_default"}` or `{kind: "external", pick_id}` | `POST /v1/workspace/check` | WorkspaceCandidate |
| `pick_folder` | `purpose`: `project` (default), `workspace`, `backup_destination` or `backup_source` | Native dialog | `Pick` bound to that purpose |
| `intent_create` | kinds `workspace_select`, `workspace_locate`, `workspace_relocate`, `workspace_backup`, `workspace_restore`. Payloads use `pick_id` in place of every path. A backup intent carries the `plan_id` of a plan that `workspace_backup_plan` returned, and `reviewed_bytes` when the plan requires review. Payload fields are in the [bridge contract](../../docs/desktop-bridge-contract.md#48-workspace-commands-fd11-d24b-implemented-by-fd12) | — | `Intent` |
| `workspace_backup_plan` | `pick_id` of a `backup_destination` pick | `POST /v1/workspace/backup-plans` | BackupPlan |
| `workspace_operation_get`, `workspace_operation_cancel` | `operation_id` | operation routes | WorkspaceOperation |

A pick serves only its purpose. The bridge resolves `pick_id` to the path when it builds the request, as for grants. The renderer never sends a path. The renderer shows `root` for an external workspace. For the portable default it shows "Apollo folder › data › workspace", or the bridge's profile root display field. It never shows the raw profile root. Support copies omit workspace paths under the diagnostics policy.

Renderer states for D2.4b, all from typed data:

| Case | Data |
| --- | --- |
| Fresh profile | `setup: first_use`, check of the portable default with `verdict: create` |
| Existing profile without a workspace | `setup: existing_profile`, `state: unselected` |
| Empty chosen folder | check `verdict: create`, `existing: none` |
| Existing own workspace | check `verdict: reuse`, `existing: own`, `summary` |
| Foreign workspace | check `verdict: rejected`, `existing: foreign`, `reason: foreign_profile` |
| Unwritable folder | check `verdict: rejected`, `reason: unwritable` |
| Folder with unsafe permissions (P2) | check `verdict: rejected`, `reason: acl_unsafe`, or status `unavailable` with `reason: acl_unsafe`. Explain that other accounts can change files there, and offer Choose another folder or a new folder that Apollo creates |
| Folder inside a project source | check `verdict: rejected`, `reason: overlaps_project` |
| Reconnect a previous workspace while ready | An entry in `previous`, then a check with `verdict: reuse`, then `select` with `mode: reuse`, or `restore` from its backup |
| Missing workspace | `state: unavailable`, `reason: missing`. Actions: Try again (`workspace_get`), Locate, Restore from backup, Start new (`select` create) |
| Relocate or restore running | `state: busy`, `operation` with `phase` and `progress` |
| Interrupted operation | `operation.state: abandoned` and its `target_root` |
| Cancelled dialog | No request |

## 9. Verification

`scripts/verify_core_contracts.py` loads `documents.schema.json` and `documents.examples.json` with the Core files. Each example names a definition and a `valid` flag. A rejected example also names `rejects`: `schema` or `semantic`. The verifier proves the stated cause by passing the schema for a semantic rejection and failing it for a schema rejection. It also rejects duplicate JSON keys.

Semantic rules, applied in Python and Rust (`apollo_core::documents::check_semantics`):

1. `Revision`: `parent_revision` is null exactly when `revision` is 1, and otherwise equals `revision - 1`. `restored_from`, when set, is less than `revision`. Section anchors are unique. A `document_revision` evidence reference has `sha256` equal to `origin.sha256`.
2. `RevisionReceipt`: the same parent rule. `external_edit_recorded`, when set, is less than `revision`.
3. `DocumentEvidenceRef`: the evidence digest rule.
4. `WorkspaceStatus`: `previous` holds no duplicate `copy_id` and never the current `copy_id`. The schema enforces the state, `setup` and `binding_rev` rules in section 3.3: `unselected` exactly when `binding_rev` is 0.
5. `BackupPlan`: `requires_review` equals `kind == external`.
6. `CreateDocument`, `WriteRevision` and `RevisionContent`: `sha256` is the digest of the decoded `bytes`.
7. `RestoreRevision`: `revision` is less than `expected_parent`. Restoring the head is refused.

The plan link of `CreateBackup`, the authorship rule of section 6.5 and every rule that needs stored state are service checks. FD1.2 verifies them.

FD1.2 adds the service, CLI and disposable-profile verifiers listed in PLAN.

## 10. Policy choices

FD1.1 accepts option (a) for P1–P6. These choices apply to FD1.2 and the Desktop flows that consume this contract.

| ID | Choice | Alternatives | Accepted decision |
| --- | --- | --- | --- |
| P1 | Where document metadata lives | (a) Profile `state.sqlite`, with bytes in the workspace. (b) A second SQLite file inside the workspace | (a). One writer and one transaction for runs, grants and revisions. Profile backup already covers it. Adoption by another profile is deferred, so a self-describing workspace is not needed yet. The cost: an external workspace without its profile has bytes but no history, which is why reuse and restore verify objects against the profile |
| P2 | ACL of an external root | (a) Apollo-created roots get a protected current-user DACL, and existing roots with broad write ACEs are refused. (b) Accept inherited ACLs and rely on digests | (a). Digests protect revision objects. A working file writable by another local user could still become a "user" revision. Folders on secondary drives often inherit `Authenticated Users: Modify`. Desktop explains the refusal and suggests a new folder that Apollo creates |
| P3 | Non-empty folder without a marker | (a) Refuse (`not_empty`). (b) Create an `Apollo workspace` subfolder inside it | (a). Apollo never mixes its layout into unrelated content. Desktop suggests creating a new folder in the dialog. (b) remains a possible later convenience |
| P4 | Unit of section authorship | (a) ATX heading sections with a preamble. (b) Paragraph or block level | (a). Stable anchors that users can see, and they match the conflict and upkeep checks. Blocks change too easily under edits |
| P5 | When external edits are detected | (a) On access, before writes, before backup and relocate, at start for documents opened since the last start, and on explicit rescan. (b) A live file watcher | (a). It is deterministic and testable, and it does not watch the folder in the background. A watcher can later trigger the same detection |
| P6 | Purging revision bytes | (a) No purge in v1. (b) Owner-initiated purge with tombstones | (a). Exact links and evidence stay resolvable. Purge needs its own contract for retention pins (W1.1) and backups |
