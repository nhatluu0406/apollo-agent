# Apollo v1 runtime bootstrap contract

Status: accepted at C0.1. Behavior here is binding for service, CLI and desktop client bootstrap. JSON schemas, HTTP status envelopes and CLI exit mappings freeze at C0.4. Implementation and the Windows acceptance matrix below qualify at C1.

Sources: [Windows data location](../../STACK.md#windows-data-location), [Core architecture draft](../../docs/core-architecture.md).

## Scope and non-goals

This contract covers:

- Shared data-root resolution and failure behavior for one profile.
- Windows path identity, reparse-point rejection and ACL checks on the profile and discovery paths.
- Startup ordering, the exclusive owner lock and atomic discovery publication.
- Instance-bound loopback HTTPS, bearer authentication and Host or Origin policy.
- Bootstrap status, protocol-version negotiation and capability advertisement rules at runtime startup.
- Bounded client rediscovery after transport or instance failures.

Out of scope for C0.1 (owned elsewhere):

- Task and run identity, idempotent mutation replay and reconciliation after transport loss (C0.2).
- API route payloads, golden JSON examples and HTTP error mapping tables (C0.4).
- Contract freeze sign-off (C0.5).
- Rust implementation, Defender interaction retries and automated Windows tests (C1).

## Threat boundary

Defends against other Windows user accounts on the same machine, browser-driven loopback abuse (DNS rebinding, CORS or CSRF over HTTPS), stale or rebound loopback ports, concurrent second-owner corruption, junction or alias lock bypasses, and proxy or redirect credential exfiltration.

Does not defend against malicious code already running as the same Windows user (which can read discovery and profile contents) or an elevated Administrator or SYSTEM attacker.

## Data root selection

All Apollo-managed state for one profile lives beneath a single protected local NTFS root. The service, CLI and desktop resolve the same root for a given invocation.

| Mode | Resolution |
| --- | --- |
| Default (no `--data-dir`) | `data\` beside the canonical executable image: `apollo.exe` for Desktop, `apollo-runner.exe` for the runner and CLI. Resolved from the opened image (`current_exe`, final path by handle, reparse points rejected), independent of the cwd and of whether the CLI was invoked through `PATH`. Never `%LOCALAPPDATA%` |
| Explicit profile or fixture | Absolute `--data-dir` path. A relative path returns `invalid_request` |

Desktop and runner share one rule (`apollo_client::profile::portable_data_root`), so both executables in an extracted bundle select the same profile. Profiles that earlier builds created under `%LOCALAPPDATA%\Apollo\data` stay in place and are never read or migrated automatically. Select one with an explicit `--data-dir`, or move it as described in [portable data](../../docs/windows-portable-data.md).

Failure behavior:

- The service may create a valid, absent root on first start. Clients use the resolved root to discover an existing service and do not create profile state. The Desktop owns the only exception: `desktop.lock` and `webview/`, created after an existing root passes the [client checks](#windows-path-identity-and-acl). An invalid explicit path, failed creation or inaccessible root returns a typed error without falling back to the default root.
- Service, CLI and desktop use the same effective root for a given profile. A client must never switch to a different profile automatically.

Layout (create feature directories when their stage first needs them):

```text
<data_root>/
  profile.json
  diagnostics.pref      shared logging preference (O1.2a.2)
  state.sqlite          (+ SQLite sidecars)
  runtime/              owner lock and endpoint discovery
  artifacts/            verified reports (C3+)
  evidence/             source snapshots and check evidence (C3+)
  logs/                 bounded JSONL diagnostics (runner + Desktop writers)
  staging/              temporary files when needed
  workspace/            portable default document workspace, created only on owner confirmation (FD1, documents.md)
  desktop.lock          Desktop instance lock (D1+)
  webview/              WebView2 user data (D1+)
```

User-selected source documents and explicit exports remain at their authorized locations outside the root. Token-bearing discovery and browser profile contents stay inside the data root.

Single portable preview bundle (first published at C1):

```text
apollo-v1.0.0/
  apollo.exe            Desktop entry point
  apollo-runner.exe     runner and CLI
  README.md
  data/                 default profile root (sibling to both executables)
```

## Windows path identity and ACL

Apply these checks to the service on startup and to native clients before trusting discovery read from disk. Profile verification and discovery reads must target the same opened object used for path and ACL validation.

Path identity:

1. Open the effective data root with reparse-point and backup semantics; reject if `FILE_ATTRIBUTE_REPARSE_POINT` is set on the root or on any required ancestor in the profile path (`profile_path_reparse_point`).
2. Canonicalize the opened root (for example via `GetFinalPathNameByHandleW`) so case variants, 8.3 aliases, trailing separators and relative segments collapse to one identity.
3. Reject paths replaceable by other standard users through unsafe parent ACLs or reparse points in ancestors leading to the root.

Access control on `<data_root>` and `<data_root>/runtime/` (and sensitive files beneath them):

- Owner SID must equal the current process user SID.
- DACL must be present, non-null and protected (`SE_DACL_PROTECTED`). A null DACL permits broad access. An empty DACL grants no access and fails the required owner-access check. Return `profile_acl_unsafe` for either. See [Windows DACL semantics](https://learn.microsoft.com/en-us/windows/win32/secauthz/null-dacls-and-empty-dacls).
- Reject foreign ownership and unexpected ACEs that grant access outside the allowed principal set.
- **Allowed principals (C0.1):** current user SID only for sensitive profile objects at C1. Do not silently rewrite drifted ACLs; fail closed before lock acquisition, SQLite open, socket bind or discovery write.

Clients repeat equivalent checks before parsing discovery so a trojan path or ACL cannot substitute credentials.

## Startup and lock ordering

Only one `apollo-runner serve` instance may own a profile at a time. `apollo-runner serve` executes strictly in order:

1. **Validate or create data root** — verify existing ancestors before creating the root with a protected user-SID DACL. Verify the opened root before writing beneath it.
2. **Validate or create `runtime/`** — reject reparse points; verify ACL on the opened directory handle.
3. **Acquire exclusive owner lock** — open `<data_root>/runtime/owner.lock` with share mode zero, non-inheritable handle, no delete-on-close. Verify that the opened lock object is a regular file with the required owner and ACL and has no reparse point before proceeding. `ERROR_SHARING_VIOLATION` returns `profile_locked`. A losing starter may have helped create the protected directories. Only the lock owner may initialize metadata, open SQLite, bind or publish discovery.
4. **Profile metadata** — under the lock: first start writes `profile.json` (immutable `profile_id`, owner SID, schema version) atomically; restart reads and verifies owner SID matches (`profile_owner_mismatch` on mismatch). Missing profile identity alongside an existing store is a recovery error (`profile_identity_missing`).
5. **SQLite** — open `state.sqlite`, verify `profile_id`, apply migrations (run-state recovery semantics belong to C0.2).
5a. **Diagnostics preference (O1.2a.2)** — under the owner lock, before creating default-on collection: insert `meta.diagnostics_pref_created` when absent, then create `diagnostics.pref` with `CREATE_NEW` only when the file is absent. A missing file after the meta marker is **unavailable** (no silent re-enable). Only an explicit Desktop Settings choice may create it again (O1.3): create-new with the chosen state, writer `desktop`, generation 1, verified by read-back. The runner creates `logs/` only during a validated-On append inside the diagnostics writer gate (not at service init). Desktop never creates `logs/`. Each process uses one synchronous writer thread; shutdown stops admitting records, discards the queued backlog without draining, calls `CancelSynchronousIo` until the worker exits, then releases the owning lock. Unbounded driver cancellation is not assumed; unresolved worker exit keeps `shutdown_unconfirmed` and refuses Start. The runner owns `runner.*.jsonl` append while the lock is held; it never overwrites an existing preference file.
6. **Instance material** — generate in memory only: `instance_id`, bearer credential, ephemeral CA and server leaf for `127.0.0.1`; discard CA private key after signing the leaf.
7. **Listener** — bind `127.0.0.1:0` with `SO_EXCLUSIVEADDRUSE` (verify via WinSock `setsockopt` before bind); start TLS 1.3 HTTPS listener.
8. **Discovery publication (last)** — write only after the listener accepts connections; see below.

Clean shutdown (order): mark draining → stop accepting and drain in-flight → remove discovery → close listener → close SQLite → release owner lock.

The authenticated trigger for that order is `POST /v1/service/shutdown` (`apollo-runner shutdown`). The first accepted request marks draining, signals the instance-local shutdown latch, and returns `ShutdownAck` before drain completes. `serve_foreground` then runs the same `RunningService::shutdown` path used for console stop when available. Shutdown is exempt from the `service_draining` mutation gate and does not use `Idempotency-Key`.

Crash: the OS releases the owner lock; the next start acquires the lock and publishes fresh discovery, superseding stale files.

## Desktop-owned entries

The Desktop creates two entries beneath an existing validated root. It never creates the root, and the service does not read either entry.

- `desktop.lock` follows the `owner.lock` open rules: share mode zero, non-inheritable handle, protected user-SID DACL, regular file, no reparse point. A sharing violation returns `desktop_already_open`, and the second Desktop exits without stopping the runner. The file stays after exit. The open handle is the lock.
- `webview/` is created with the protected user-SID DACL after the lock is held. Validate the opened directory on every start and reject drift without rewriting it. Keep a handle without delete sharing open until the window is gone, so WebView2 opens the folder that was validated.

## Protected discovery

Discovery lives at `<data_root>/runtime/endpoint.json`, readable only under the ACL rules above. It binds one coherent instance tuple including at minimum:

- `discovery_version`, `scheme` (`https`), `host` (`127.0.0.1`), `port`
- `profile_id`, `instance_id`
- `tls_ca_cert_pem` (ephemeral instance CA, not OS-trusted roots)
- `bearer_token` (independent of TLS keys)
- `protocol_version` and bootstrap fields needed for status exchange
- `started_at`, process identity for diagnostics

Publication:

- Write `endpoint.<instance_id>.tmp` with protected DACL, flush, and close the staging handle. Replace `endpoint.json` on the same local NTFS volume with `SetFileInformationByHandle` / `FileRenameInfoEx` and `FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS` so delete-sharing production readers can stay open. Failed replacement must leave the prior `endpoint.json` readable with its protected ACL; the staging file may be removed afterward. Other protected metadata files may keep `MoveFileExW` replace when not subject to sustained concurrent readers.
- Readers must observe only complete old-or-new records under concurrent read and publish-failure scenarios; an existing open handle continues reading the complete prior record after POSIX replacement until closed, while fresh opens see the new record.
- Clean shutdown removes `endpoint.json`; crash may leave stale discovery until the next successful publication.

Native clients pin one HTTP client stack per discovered tuple (port, CA, bearer, `profile_id`, `instance_id`). Do not mix discovery from different roots or instances in one pooled client.

## Loopback TLS and authentication

Transport: HTTPS on IPv4 loopback `https://127.0.0.1:<port>` only.

Per service instance:

- Fresh ephemeral instance CA and server leaf with IP SAN `127.0.0.1`, server-auth EKU, leaf not marked CA; keep leaf private key in memory only; discard CA signing key after issuance.
- Fresh bearer credential per instance, cryptographically independent of TLS material.
- TLS 1.3 only; disable early data and session resumption on server and client (`max_early_data_size = 0`, no ticket issuance, client `enable_early_data = false`, `Resumption::disabled()`).
- Client trust store contains only the CA from verified discovery for that instance.

Every new TCP connection (including pooled reconnects) completes full TLS verification against `127.0.0.1` before any HTTP bytes. A rebound server without a certificate and private key that validate against the instance trust anchor must see zero HTTP requests from Apollo clients.

Authenticated requests require:

- Valid TLS to the pinned instance CA.
- `Authorization: Bearer <bearer_token>` and `X-Apollo-Instance-Id: <instance_id>` verified in constant time.
- `Host` exactly `127.0.0.1:<bound_port>`; reject missing, duplicate or alternate hosts (`invalid_host`).
- Reject any `Origin`, CORS preflight, or `Sec-Fetch-*` browser headers (`origin_not_allowed`); emit no `Access-Control-Allow-*` headers.

Disable HTTP proxies, redirects and automatic request retry at the transport layer. C1 implements with Hyper and rustls as recommended in the C0.1 review; exact crate wiring is an implementation choice if behavior matches this contract.

**Mutation replay:** the transport layer must never automatically resend a mutation. After loss of a request in flight, rediscovery can confirm the new connection and the caller still receives an interrupted-transport outcome for the original request. C0.2 owns explicit idempotent replay and state reconciliation.

## Bootstrap status and protocol negotiation

After TLS and request authentication succeed, clients may call read-only bootstrap endpoints (full paths and payloads freeze at C0.4):

- **Status** — confirms `profile_id`, `instance_id`, service and schema versions, `started_at`, and service state (`ready` or `draining`).
- **Capabilities** — advertises only capabilities implemented in the current release stage; within major version, unknown capability keys are ignored by clients.

Keep the authenticated bootstrap exchange compatible within each supported discovery format. Bootstrap status confirms the service's supported API major and inclusive minimum and maximum minors. The client selects the highest shared minor within the same major before invoking versioned operations. Fail with `protocol_major_incompatible` on a major mismatch or `protocol_minor_unsupported` on disjoint minor ranges.

Versioned operations carry the selected version in `X-Apollo-Protocol-Version: <major>.<minor>`. The server rejects a version outside its advertised range before routing. Minor changes within a major are additive. Capability responses reflect the selected version and the features available on that instance.

Canonical Apollo protocol error codes for bootstrap (HTTP mapping table in C0.4): `protocol_major_incompatible`, `protocol_minor_unsupported`, `capability_unavailable`, `invalid_credential`, `instance_mismatch`, `invalid_host`, `origin_not_allowed`, `service_draining`, plus profile and path codes named above.

Capability advertisement by stage:

| Stage | Advertised capabilities (minimum) |
| --- | --- |
| C1 | `status`, `capabilities`, protocol metadata and limits |
| C2+ | add run and task surfaces when their gate lands |
| C3+ | add comparison workflow surfaces when their gate lands |
| D1, W1, S1 | add native surfaces only after each feature gate |

## Bounded reconnect (rediscovery)

Automatic client rediscovery is allowed only for:

- TCP connect failure or connection loss
- TLS verification failure against the pinned CA
- `service_draining` or `instance_mismatch` from the previous instance

Algorithm (bounded):

1. Drop the prior pooled client and TLS trust state.
2. Re-read and re-validate `endpoint.json` under the path and ACL rules.
3. Reject a changed `profile_id` before making a request. Build a new client pinned to the new tuple.
4. Issue read-only bootstrap calls with finite deadlines. Require the response profile and instance IDs to match the discovery tuple, then negotiate the API version.
5. Allow one rediscovery attempt per transport failure, with no recursive retry. If it fails, return a typed failure.

Rediscovery success attaches to the same profile with a verified instance; it does not replay in-flight mutations.

## C1 Windows acceptance matrix

C1 automates or documents manual runs of these scenarios. Expected observations are normative.

| # | Scenario | Setup | Action | Expected observation |
| --- | --- | --- | --- | --- |
| 1 | Concurrent first startup | Absent synthetic profile under a verified parent | Start two `apollo-runner serve` processes against the same root and hold the winning service open | Exactly one initializes metadata and SQLite and publishes discovery. The other returns `profile_locked` |
| 2 | Path aliases and junctions | Running service and an alias or junction pointing into its profile path | Start a service via a case alias, leaf junction or ancestor junction | Case alias hits the same lock. Both junction paths return `profile_path_reparse_point` |
| 3 | ACL drift | Add an unsafe ACE to the root or runtime directory, or alter the discovery file ACL | Start the service or resolve discovery as a client | `profile_acl_unsafe`; no ACL rewrite, discovery trust or service publication |
| 4a | Discovery access | Live service publishes `endpoint.json` on NTFS | Evaluate its live security descriptor with Windows Authz using the owner token and a modeled non-owner SID with ordinary user groups. Exercise an in-memory grant as a positive control | Owner-only protected DACL. Owner read allowed, non-owner read denied, and the same non-owner probe allowed by the in-memory grant |
| 4b | Loopback API rejection | Live service and a client in the same standard Windows session | Connect over validated HTTPS with a missing or wrong bearer, invalid Host or foreign Origin. Then issue an authenticated status request | `invalid_credential`, `invalid_host` or `origin_not_allowed`; no state disclosure; authenticated status succeeds |
| 5 | Stale port rebound | Kill serve; rogue TLS on stale port | Client status using old discovery | TLS handshake fails; rogue server sees zero HTTP requests |
| 6 | Pooled reconnect | Warm pool after successful status | (a) Drop TCP, rebind rogue cert, reuse pool; (b) restart real serve | (a) Full handshake fails; zero HTTP to rogue; (b) rediscovery, same `profile_id`, new `instance_id` |
| 7 | Protocol negotiation | Service and client fixtures with equal, overlapping and disjoint ranges or different majors | Bootstrap and send versioned requests | Select highest common minor. Disjoint ranges, a major mismatch or headers outside the supported range fail before routing mutations |
| 8 | Clean and crash restart | Record ids and bearer | (a) clean stop and restart; (b) crash restart; replay old bearer | New instance; old bearer rejected; same `profile_id`; CLI status succeeds |
| 9 | Discovery replacement | Existing discovery record and concurrent readers | Publish a new record and inject publish failure | Readers see complete records. Failed publication never exposes a partial new instance |
| 10 | Rediscovery limits | Force connection loss during a mutation and make rediscovery fail or identify a different profile | Observe client and service traffic | At most one rediscovery attempt, zero automatic mutation resends and no request to a different profile |
| 11 | Proxy and redirect suppression | Configure an environment proxy and an authenticated fixture returning a redirect | Request status | Zero connections to the proxy or redirect target |

## Portable preview check (C1)

From a **different working directory**, run the C1 preview executable with the sibling `data/` root selected explicitly. Service and CLI must report the same root and place all Apollo-managed output beneath it. Repeat with an inaccessible explicit root and confirm the same typed failure at service and CLI without partial writes.

Since R1.0p the same check also runs without `--data-dir`: invoked from another cwd, directly or through `PATH`, the runner and Desktop select the bundle's sibling `data/` with the same profile ID and write nothing to the cwd or `%LOCALAPPDATA%` (`apollo-cli` test `portable_default_root`, `apollo-desktop` test `portable_paths`).

Verifier (planned at C1.3): documented smoke steps in `artifacts/apollo-v1.0.0/README.md` plus automated checks in `runtime_lifecycle` and `status_cli` where applicable. Refreshing the preview must preserve its existing `data/` directory.

## Open implementation notes (non-blocking for C0.1)

- Profile metadata `MoveFileExW` replace preserves its short bounded retry on transient sharing or access-denied errors. Discovery POSIX replace does not use `ReplaceFileW` (no backup path) and does not extend retries as the primary correctness fix.
- Rows 4a and 4b gate C1.2 on one standard Windows account in debug and release through `cargo test -p apollo-service --test c1_matrix`. Authz evaluates a modeled authorization context against the live descriptor. The [two-account runbook](../../docs/windows-cross-user-verification.md) provides optional end-to-end evidence with a real non-owner logon token.
