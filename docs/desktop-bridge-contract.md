# Desktop bridge and runner lifecycle contract (D1.1)

Status: accepted implementation baseline for D1.1. This contract governs portable launch, runner attach, authenticated runner shutdown, the Tauri 2 IPC bridge and its recovery behavior. It resolves [G5, G8, G9, G10 and G12](desktop-screen-contract.md#gap-register) of the screen contract. The implementation gates in section 6 own the corresponding changes to the [bootstrap](../contracts/v1/runtime-bootstrap.md), [run](../contracts/v1/runs.md) and [API/CLI](../contracts/v1/api-cli.md) contracts.

Sources: [PLAN D1](../PLAN.md#d1-desktop-core), [STACK](../STACK.md#windows-data-location), the [screen contract](desktop-screen-contract.md), the shared client ([`connect.rs`](../crates/client/src/connect.rs), [`watch.rs`](../crates/client/src/watch.rs), [`profile/mod.rs`](../crates/client/src/profile/mod.rs)), and the service lifecycle ([`bootstrap.rs`](../crates/service/src/bootstrap.rs), [`runtime.rs`](../crates/service/src/runtime.rs), [`api.rs`](../crates/service/src/api.rs)). External behavior is cited inline to Tauri 2 and Microsoft Learn documentation, read on 2026-12-17.

Out of scope: Desktop screens (D1.2), native journey verification (D1.3), provider runs, installer work, portable ZIP packaging, backup and restore (R1.0), and agent, cloud and destination surfaces (X1.5, C5.3, C5.6).

## 1. Boundaries

| Party | Owns | Never holds |
| --- | --- | --- |
| Runner (`apollo-runner.exe serve`) | Profile lock, SQLite, discovery, policy, run state, drain and recovery | Window state |
| Launcher and bridge (Rust side of `apollo.exe`) | Path resolution, runner process spawn, discovery reads, `ApiClient` per attach generation, intents and idempotency keys, picks, watches, polling, native dialogs, diagnostics | Policy decisions. It forwards the service answer |
| Renderer (WebView2) | Routes, presentation state, preferences in WebView2 storage | Bearer token, CA, discovery contents, process IDs, idempotency keys, picked paths before registration, any filesystem or network access |

The renderer reaches the service only through the commands in section 4.2. The bridge uses only the shared client. It never opens its own HTTP stack and never reads `endpoint.json` outside [`profile::read_discovery`](../crates/client/src/profile/mod.rs).

## 2. Portable launch and attach

### 2.1 Bundle layout and path resolution

```text
apollo-v1.0.0/
  apollo.exe           Desktop and launcher
  apollo-runner.exe    CLI and runner
  README.md
  data/                profile root
```

`apollo.exe` is the only Desktop entry point. It has no runner commands, so `apollo.exe --data-dir <root> serve` fails before it opens a window or touches the profile. Run the CLI and runner through `apollo-runner.exe`. Both executables embed a Windows icon resource: the orange Apollo sunrise for Desktop and the slate double-horizon companion for the runner.

The launcher resolves every path from its own image, never from the working directory, `PATH` or the registry:

1. Take `std::env::current_exe()`, open it, and canonicalize the opened handle as the bootstrap contract does for the root ([path identity](../contracts/v1/runtime-bootstrap.md#windows-path-identity-and-acl)). The bundle directory is its parent.
2. The runner is `<bundle>\apollo-runner.exe`. It must be a regular file and not a reparse point. Otherwise fail with `runner_missing`.
3. The profile root is `<bundle>\data`, absolute. In portable mode the launcher never falls back to `%LOCALAPPDATA%\Apollo\data` ([data root selection](../contracts/v1/runtime-bootstrap.md#data-root-selection)).
4. All paths stay `PathBuf`/UTF-16. The runner is spawned with `std::process::Command::new(runner).arg("--data-dir").arg(root).arg("serve")`, which quotes each argument for the Windows command line. Never go through `cmd.exe` or a hand-built command string. Paths containing spaces and Vietnamese characters must round-trip exactly (verifier V9).

A development build may accept `--data-dir PATH` on `apollo.exe`. The same rules apply: absolute only, no fallback, and the typed failure for an inaccessible root.

### 2.2 Profile root ownership

- The runner creates and validates `data/` on first start ([startup ordering](../contracts/v1/runtime-bootstrap.md#startup-and-lock-ordering)). The Desktop never creates `data/` itself. When `data/` is absent, the launcher starts the runner first (section 2.3).
- Once the root exists and passes the client path and ACL checks, the Desktop owns two entries beneath it. Use protected directory creation for the UDF and protected file creation for the lock. Validate the opened objects and reject reparse points:
  - `data/webview/`, the WebView2 user data folder (UDF). It is already reserved in the [bootstrap layout](../contracts/v1/runtime-bootstrap.md#data-root-selection).
  - `data/desktop.lock`, the Desktop instance lock (section 2.4). This is a layout addition that the bootstrap contract must record at acceptance.
- The UDF is set explicitly with `WebviewWindowBuilder::data_directory` ([Tauri `WebviewWindowBuilder`](https://docs.rs/tauri/latest/tauri/webview/struct.WebviewWindowBuilder.html)). Without it, WebView2 places the UDF beside the executable or in a per-app folder outside the root ([WebView2 UDF, "The default UDF location"](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)), which breaks the portable data boundary. The UDF holds cookies, local storage, IndexedDB and cache ([same page, "What kind of data is stored in the UDF"](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)). Theme and language (G9) persist in its local storage.
- The upstream [Tauri runtime](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-runtime-wry/src/lib.rs) forwards the data directory into Wry, whose [WebView2 backend](https://github.com/tauri-apps/wry/blob/dev/src/webview2/mod.rs) passes it to WebView2 environment creation. Verify this path against the pinned dependencies. [WebView2 can override the folder through environment or registry settings](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl#createcorewebview2environmentwithoptions). Check these settings before the runtime lookup, the runner start and WebView creation. V9 must verify the actual UDF and include refused settings.
- **Pinned SDK (checked 2026-12-25 from local locked sources):** `Cargo.lock` pins `webview2-com` and `webview2-com-sys` 0.39.1 (crates.io checksums `3f89fca7…` and `b3a07132…`). The crate's bundled x64 `WebView2Loader.dll` reports file and product version 1.0.3800.47, so the SDK is WebView2 1.0.3800.47. The loader is linked statically (`WebView2LoaderStatic.lib`, sha256 `89c6b872…`), and the release ZIP ships no loader DLL. The runtime is the installed Evergreen WebView2; the SDK version sets the minimum interfaces, not the runtime build.
  - **UDF:** `WEBVIEW2_USER_DATA_FOLDER` and the `UserDataFolder` policy are allowed only when they name `data/webview/`. Any other value fails with `webview2_user_data_conflict`. That includes an empty value, which makes WebView2 use a folder beside the executable. A `*` policy does not count, because WebView2 ignores it for the UDF.
  - **Everything else is refused:** if one of these settings exists, with any value, the launch fails with `webview2_override_refused`. Apollo does not classify individual browser switches.
    - Browser arguments: `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` and the `AdditionalBrowserArguments` policy.
    - Browser selection: `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`, `WEBVIEW2_RELEASE_CHANNELS`, `WEBVIEW2_CHANNEL_SEARCH_KIND`, `WEBVIEW2_RELEASE_CHANNEL_PREFERENCE`, `WEBVIEW2_USE_EDGE_VIEW`, and the `BrowserExecutableFolder`, `ReleaseChannels`, `ChannelSearchKind`, `ReleaseChannelPreference` and `DowngradeVersion` policies.
    - Debuggers: `WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER` and `WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER`.
  - **Policy lookup:** values sit under `Software\Policies\Microsoft\Edge\WebView2\<policy>` in HKLM and HKCU. Check the process application ID, the executable name and `*`. A value that is not readable text counts as a conflict or a refused setting.
  - Review the list when the pinned loader changes. Display-only variables such as `WEBVIEW2_DEFAULT_BACKGROUND_COLOR` are not refused, because a parent application can leave them in the environment.
- No Tauri plugin may persist outside the root, for example window-state or store plugins using app data directories. Verifier V9 checks that no `%LOCALAPPDATA%` or `%APPDATA%` entry is created for the app identifier.
- WebView2 browser processes can still hold UDF files after the window closes. The UDF can be deleted only after the browser process and its children exit ([WebView2 UDF, "Deleting user data folders"](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)). R1.0 backup and restore must wait for that.

### 2.3 Launch sequence

| Step | Action | Failure |
| --- | --- | --- |
| L1 | Resolve the bundle, runner and root (2.1). | `runner_missing`, `invalid_request` for a bad explicit path |
| L2 | Check the WebView2 Runtime with `GetAvailableCoreWebView2BrowserVersionString`. Use the loader that Wry links statically on MSVC, so no `WebView2Loader.dll` is resolved from the bundle, the working directory or `PATH`. A null version means it is missing ([distribution, "Detect if a WebView2 Runtime is already installed"](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)). | `webview2_missing`. R1.0 owns the guidance text. `webview2_user_data_conflict` or `webview2_override_refused` for an external setting (2.2), checked first |
| L3 | If the root exists, validate it with the client checks. | Profile codes (`profile_acl_unsafe`, `profile_path_reparse_point`, …) |
| L3a | If the root exists, try to open `desktop.lock` without creating it. A held lock fails before L5 so a refused second launch never spawns a runner. | `desktop_already_open` |
| L4 | Try to attach (2.5). On success skip to L6. | Continue to L5 on `discovery` absent or unreachable |
| L5 | Start the runner (2.6) once, then attach. | Section 2.6 |
| L6 | Acquire `desktop.lock`, then create or validate `webview/` (2.4). L3a already refused a competing Desktop before L4–L5. | `desktop_already_open` if lock acquisition or `webview/` creation fails |
| L7 | Create the single `main` window with the UDF and the security settings of section 4. The route is `#/home`, or `#/welcome` when no active project exists. | — |

Failures before L7 have no UDF to render into. They show a native message dialog with the typed code, one next step and "Copy diagnostics", then exit with a non-zero code. Failures after L7 use the screen contract states (`profile_error`, `incompatible`, `disconnected`).

L5 runs at most once per launch. After the owner stops the runner explicitly (section 3), the Desktop never restarts it on its own. The owner presses Start.

### 2.4 Competing Desktop instances

One Desktop process serves one profile root. `desktop.lock` is opened with share mode zero, not inheritable, as the runner opens `owner.lock`. A second `apollo.exe` on the same root fails L6. It shows "Apollo is already open for this data folder." and exits without touching the runner. Bundles with different roots run side by side.

The Tauri single-instance plugin passes the second launch's arguments and working directory to the first instance ([single-instance](https://v2.tauri.app/plugin/single-instance/)). It is keyed by app identifier, not by profile root, so it would merge separate bundles. Focusing the existing window is decision U3.

### 2.5 Attach

Attach is `ApiClient::connect(root)` from the shared client. It reads discovery with ACL checks, pins TLS, calls status, verifies profile and instance IDs, and negotiates the version ([negotiation](../contracts/v1/runtime-bootstrap.md#bootstrap-status-and-protocol-negotiation)). It then reads capabilities at the negotiated version. Each success opens a new attach generation `g`. The bridge stores `{g, ApiClient, profile_id, instance_id, runner_pid, negotiated, capabilities, service_version, schema_version}`.

| Observation | Attach state | Renderer state | Next step |
| --- | --- | --- | --- |
| Status `ready`, versions compatible | `attached` | normal | — |
| Status `draining` | `draining` | `disconnected` "Runner is stopping" | Wait for exit (3.3), then Start |
| No `endpoint.json` | `stopped` | `disconnected` "Runner is stopped" | Start (L5 on first launch) |
| Discovery present, connect or TLS fails | `stale` | `disconnected` | Start. A crash leaves discovery behind ([protected discovery](../contracts/v1/runtime-bootstrap.md#protected-discovery)). The new runner replaces it |
| `protocol_major_incompatible`, `protocol_minor_unsupported` | `incompatible` | `incompatible` with Desktop range, runner range and versions | The owner stops that runner from its own CLI. The Desktop does not shut down a runner it cannot negotiate with |
| `status.schema_version` above the Desktop's known maximum | `incompatible` | Same | Same. R1.0 owns migrations |
| `profile_mismatch`, profile and path codes | `profile_error` | `profile_error` | Owner action. Never select another root |
| `invalid_credential` after one rediscovery | `stale` | `disconnected` with Reconnect | Reconnect |

The Desktop and runner from one bundle share the workspace version. A different `service_version` with a compatible protocol is allowed and shown in Settings, Runner.

At D1.2a.2b, the incompatible panel shows the typed code and Reconnect. D1.3a.1 closes the V4 detail gap. Display the Desktop range and the rejected handshake's runner metadata when verified. Show unavailable fields as unknown and never present the last attached runner's values as the rejected runner's. Verify a compatible attach followed by an incompatible replacement and no mutation to that replacement. `AttachView.incompatible` carries these values only in `incompatible`: `{desktop_version, desktop_range, desktop_schema_version, runner_version, runner_range, runner_schema_version}`. The runner fields come from the rejected handshake's authenticated status and are null when it did not prove them. `diagnostics_copy` uses the same rule.

### 2.6 Runner start

1. Spawn `apollo-runner.exe --data-dir <root> serve` with:
   - `CREATE_NO_WINDOW`, so the console runner opens no window ([process creation flags](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags)).
   - `CREATE_NEW_PROCESS_GROUP`, so console control events aimed at the Desktop's group never reach the runner (same page).
   - `CREATE_BREAKAWAY_FROM_JOB`. Children join the parent's job by default ([job objects, "Managing Processes in Jobs"](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)). A job with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` would kill the runner with the Desktop ([`JOBOBJECT_BASIC_LIMIT_INFORMATION`](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information)). Breakaway requires the job to set `JOB_OBJECT_LIMIT_BREAKAWAY_OK` ([process creation flags](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags)). If spawn fails with access denied, spawn again without the flag and record the warning `runner_job_bound` in diagnostics and Settings, Runner: "The runner may stop when the program that opened Apollo closes."
   - stdin and stderr set to null. stdout is a pipe used only as the startup channel (step 3).
2. Keep the child process handle. Poll discovery every 100 ms for up to 15 s, attaching (2.5) when `endpoint.json` names a new `instance_id`.
3. If the child exits before attach, read its stdout. The runner gate (section 6, G-S5) makes `serve` write exactly one JSON error envelope to stdout on startup failure, and nothing to stdout after readiness. Map the code to the attach states above. Close the pipe after attach or exit.
4. If the child exits with `profile_locked`, another runner owns the profile, for example a concurrent launcher or a console `apollo-runner serve`. Continue polling discovery until the deadline and attach to whichever instance publishes. If none publishes, show `profile_error` with `profile_locked` and "Another Apollo runner holds this data folder." Never kill a process the Desktop did not start or confirm (3.3).
5. Deadline without discovery and without exit: show `disconnected` with "The runner has not started yet" and Retry attach. Do not spawn a second runner.

The runner survives the Desktop window closing. Closing the window exits the Desktop process and never calls shutdown. The runner process is detached, has no console and has broken away from the job where permitted. Verifier V7.

## 3. Runner lifecycle

### 3.1 Stop runner versus Stop run

| | Stop run | Stop runner |
| --- | --- | --- |
| Target | One `run_id` | One runner instance (`instance_id`) |
| Operation | `POST /v1/runs/{run_id}/stop`, `apollo-runner stop RUN` | `POST /v1/service/shutdown`, `apollo-runner shutdown` (3.2) |
| Effect | Cancels that attempt per the [run contract](../contracts/v1/runs.md#lifecycle-and-stop) | Drains and exits the process. Runs are not cancelled. Restart recovery settles them |
| Where in Desktop | Chat, Inbox, palette "Stop current run" | Settings, Runner only. Not in the palette |
| Copy | "Stop" | "Stop Apollo runner" |

Effects on runs, from startup recovery in the [run contract](../contracts/v1/runs.md#lifecycle-and-stop): queued and waiting attempts recover unchanged on the next start, and a decision can expire while the runner is down. Running and verifying attempts settle under the [effect recovery rules](../contracts/v1/outcomes.md#publication-and-recovery). For the deterministic workflow that is `interrupted` with `service_restarted` and `reconciliation_required: false`. The current executor returns from active work on shutdown without settling it ([`executor.rs`](../crates/service/src/executor.rs)), which matches this.

Desktop confirmation: before sending, read `GET /v1/run-summaries?state=queued,running,waiting_for_input,verifying` (first page) and show "Stopping the runner interrupts N attempts in progress. They will show as Interrupted and can be retried. M attempts waiting for your decision keep waiting, but a decision can expire while the runner is stopped." Use "N+" when the page has a next cursor. With no active attempts the dialog says "No work is in progress."

### 3.2 Shutdown operation (API and CLI)

| HTTP | CLI | Data |
| --- | --- | --- |
| `POST /v1/service/shutdown` | `apollo-runner shutdown [--timeout-secs N]` | `ShutdownAck` |

`ShutdownAck`: `{"profile_id": uuid, "instance_id": uuid, "pid": integer, "state": "draining", "already_draining": boolean}`. All fields required, additional properties allowed as in `Status`.

Rules:

- Additive under Core `1.0`, advertised by `features.shutdown: true` in capabilities. The Desktop hides Stop runner when the feature is absent.
- Full authentication: TLS to the pinned CA, bearer, `X-Apollo-Instance-Id`, exact Host, no Origin or `Sec-Fetch-*` ([authentication](../contracts/v1/runtime-bootstrap.md#loopback-tls-and-authentication)), and `X-Apollo-Protocol-Version` within range. No body (a non-empty body is `400 invalid_request`). No `Idempotency-Key`.
- **Instance-bound.** The required `X-Apollo-Instance-Id` names the target. A request naming any other instance fails `401 instance_mismatch` before routing, and that runner keeps serving. A stale caller can therefore never stop a newer runner.
- **Idempotent.** The first accepted request marks draining and returns `already_draining: false`. A later request that reaches the handler returns `already_draining: true`. Drain can close idle connections before they receive another request. Verify the repeat with controlled overlap, without relying on a second real request winning a drain race. Shutdown is exempt from the `service_draining` mutation gate.
- **Acknowledgement before drain completes.** The handler marks draining and signals a latched, instance-local shutdown request before returning 200. The service then runs the existing clean shutdown order: mark draining → stop accepting and drain in-flight with the bounded grace period → remove discovery → close the listener → close SQLite → release the owner lock ([startup and lock ordering](../contracts/v1/runtime-bootstrap.md#startup-and-lock-ordering), [`RunningService::shutdown`](../crates/service/src/bootstrap.rs)). The ack's connection can complete during graceful drain. A lost ack remains ambiguous. `serve_foreground` waits for authenticated shutdown or Ctrl+C when available. An unavailable console signal handler must not abort the runner. Clean shutdown exits with status 0.
- From the moment draining is set, other mutations return `503 service_draining` and open watch streams close (current behavior). Reads may complete within the grace period.
- Errors: `400 invalid_request`, `400 protocol_*`, `401 invalid_credential`, `401 instance_mismatch`, `403 invalid_host`, `403 origin_not_allowed`, `409 capability_unavailable` if the feature is disabled. No new HTTP error code.
- The shared client sends shutdown through the mutation path. It never resends, including after its single rediscovery (see the [rediscovery rules](../contracts/v1/runtime-bootstrap.md#bounded-reconnect-rediscovery)).

CLI `apollo-runner shutdown`:

1. Read discovery and open the runner process by `pid` with `SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION` ([process access rights](https://learn.microsoft.com/en-us/windows/win32/procthread/process-security-and-access-rights)) **before** sending. Then send the request.
2. On a 200 ack whose `instance_id` and `pid` match discovery, the handle is known to refer to the runner. The runner answered after the handle was opened, so the handle cannot belong to a later process that reused the PID. Wait on the handle for `--timeout-secs` (default 30).
3. A matching ack plus exit of the confirmed process establishes the target is gone. CLI success also requires a zero runner exit status. Verify lock release by restarting against the same root in the acceptance test.
4. Output and exit codes:

| Result | stdout | Exit |
| --- | --- | --- |
| Ack and zero exit observed | `{"data": ShutdownAck}` | 0 |
| Ack and nonzero exit observed | Error `shutdown_failed` with `instance_id`, `pid` and runner exit status | 10 |
| Ack, no exit within the timeout | Error `shutdown_unconfirmed` with `instance_id`, `pid` | 3 |
| No discovery or no live runner | Client error code (for example `discovery_unreadable`, `transport_interrupted`) | 3 |
| Lost response | `transport_interrupted`, no resend | 3 |
| Authentication or protocol rejection | Code | 4 |
| Invalid usage | `invalid_request` | 2 |

`shutdown_unconfirmed` and `shutdown_failed` are client-side codes. D1.1a qualifies the handle-based wait on Windows. A platform without a qualified wait must return an unavailable error before sending the request.

### 3.3 Desktop Stop runner and Start

1. Settings, Runner: "Stop Apollo runner" opens the confirmation in 3.1. The bridge opens the process handle from the current generation's discovery `pid` before sending, as in the CLI.
2. Attach state becomes `stopping`. Polling and watches pause without showing the error banner, and Send and other mutations are disabled.
3. On ack, wait on the handle (30 s). On exit, the state becomes `stopped` and Start is enabled. On timeout, show "The runner has not stopped yet" with the PID in Copy diagnostics, and keep Start disabled while the process lives. The Desktop never terminates the runner.
4. **Ambiguous disconnect** (one wall-clock window equal to the post-ack wait in step 3; pinned status and profile reads are capped to the remaining time in that window) (`transport_interrupted`, no ack): the bridge does not resend. It resolves the outcome by observation within the same timeout as step 3:
   - A **confirmed** process handle signals exit only after a matching shutdown acknowledgement, or after **authenticated status on the pinned transport** to that instance (opened before the POST) answers `draining`. A PID-only handle with no such confirmation is insufficient, including a signalled handle while discovery is missing or stale.
   - Missing `endpoint.json`, a fresh discovery read alone, or generic reachability failure does not establish exit and does not enable Start. Background observation and `attach_retry` preserve the unresolved result until positive evidence arrives.
   - If positive exit evidence never arrives, the result stays `unresolved` with attach `disconnected` and code `shutdown_unconfirmed` while the target process may still run. Start stays disabled.
   - Status `ready` on the pinned transport for the same instance: attach state `attached`, outcome `not_confirmed`. Allow an explicit repeat against that instance.
   - Discovery names a different live instance: attach to it (outcome `replaced`) with zero shutdown POSTs to that instance.
   - Inconclusive profile observations during resolution (`incompatible`, `profile_error`, or other non-exit reads) keep Start disabled until a qualified attach clears the unresolved guard; Reconnect cannot publish `stopped` or `stale` while that guard is set.
5. Start: the launcher spawn of 2.6. `profile_locked` while the old process is still releasing is handled by 2.6 step 4. Start is enabled only when attach state is `stopped` or `stale` and Stop is not unresolved.

`runner_stop` returns `RunnerStopResult { outcome, exit_status?, attach }`. `outcome` is one of `stopped`, `unconfirmed`, `not_confirmed`, `replaced`, `unresolved`. While `link` is `stopping`, polling and watches pause, mutations return `service_draining` (`rejected`), and `runner_start` is refused.
6. Quitting the Desktop never stops the runner. There is no "stop runner on exit" option in v1.0.0.

## 4. Native bridge

### 4.1 Window, IPC and content security

| Control | Setting | Basis |
| --- | --- | --- |
| Windows | Exactly one webview window labelled `main`. New-window requests are denied. | Capabilities bind to window labels, not titles ([capabilities, "Security Boundaries"](https://v2.tauri.app/security/capabilities/)) |
| App command allowlist | `tauri_build::Attributes::new().app_manifest(AppManifest::new().commands(&[...]))` lists exactly the commands in 4.2. A capability `desktop-core` for `windows: ["main"]`, `platforms: ["windows"]`, with no `remote` entry, grants them. | App commands are otherwise allowed for every window ([capabilities](https://v2.tauri.app/security/capabilities/)). API access defaults to bundled code only ([capabilities, "Remote API Access"](https://v2.tauri.app/security/capabilities/)) |
| Plugin permissions | Event listening required for 4.5 only. No dialog, opener, fs, shell, http or store permissions to the renderer | Dangerous plugin commands are blocked unless granted ([opener](https://v2.tauri.app/plugin/opener/)) |
| Sender check | Every command takes `tauri::WebviewWindow`, rejects a label other than `main` and rejects a current URL outside the bundled app origin with `sender_rejected` | Caller window available in commands ([calling Rust, "Accessing the WebviewWindow in Commands"](https://v2.tauri.app/develop/calling-rust/)). WebView2 guidance to check the message source ([WebView2 security](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/security)) |
| Navigation | `on_navigation` allows only the bundled app origin. Hash route changes stay in-document. External links are inert in v1.0.0 (screen contract 4.6) | "Returning `false` cancels the navigation" ([`WebviewWindowBuilder::on_navigation`](https://docs.rs/tauri/latest/tauri/webview/struct.WebviewWindowBuilder.html)). WebView2 guidance to block untrusted navigation ([WebView2 security](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/security)) |
| Network | The window starts WebView2 with `--host-resolver-rules="MAP * ~NOTFOUND"`. Tauri answers the pages, IPC and isolation frame in process, so the window resolves no host | Measured on WebView2 159: the request of an external navigation leaves before `on_navigation` cancels it, and a `preconnect` hint opens a connection. On 159.0.4402.72 the Chromium network log shows every resolver request as `~NOTFOUND` with no DNS or system resolution task, including WebView2's own service lookups. V11 repeats this on every Runtime change |
| CSP | `default-src 'self'`. No remote script, style, font, image or connect sources. `connect-src` limited to Tauri's IPC origin. No `unsafe-inline` or `unsafe-eval` | Tauri adds hashes and nonces for bundled assets ([CSP](https://v2.tauri.app/security/csp/)) |
| File drag and drop | Disabled, so dropped paths never reach the renderer. Sources come only from the native pickers | Keeps picks consented (4.3) |
| DevTools and context menu | Release builds compile without devtools and disable the default context menu | Reduce surface |
| Isolation pattern | Decision U4 (recommended on) | Tauri recommends it against compromised frontend dependencies. On Windows it inlines isolation scripts and does not load ES modules in the isolation frame ([isolation](https://v2.tauri.app/concept/inter-process-communication/isolation/)) |
| Command execution | All commands are `async` and never build windows synchronously | Documented deadlock of `WebviewWindowBuilder::new` in synchronous commands on Windows ([`WebviewWindowBuilder`](https://docs.rs/tauri/latest/tauri/webview/struct.WebviewWindowBuilder.html)) |

### 4.2 Command table

Names are bridge command names owned here. Each command validates arguments into typed structs with `deny_unknown_fields`. UUIDs parse as `Uuid`, opaque IDs through `validate_opaque_id`, and strings are bounded by `limits.max_request_bytes`. A service read returns `{g, data}`: the attach generation and the service `data` value unchanged, with the same JSON as the CLI's `data` for the same operation (verifier V3).

| Command | Arguments | Shared client call | Result | Screen |
| --- | --- | --- | --- | --- |
| `attach_get` | — | (bridge state) | `AttachView` | All |
| `attach_retry` | — | `ApiClient::connect` | `AttachView` | Banner Reconnect |
| `runner_start` | — | Launcher 2.6 | `AttachView` | Banner Start, Settings Runner |
| `runner_stop` | `instance_id` | Shutdown (3.2) | `RunnerStopResult` | Settings Runner |
| `status_get` | — | `status` | Status | Settings Runner |
| `projects_list`, `project_get` | `project_id` | `list_projects`, `get_project` | ProjectList, ProjectRecord | First grant, Home, Settings |
| `sources_list`, `source_get` | `project_id`, `source_id` | `list_sources`, `get_source` | SourceList, SourceRecord | Home picker, Inbox options |
| `project_revoke`, `source_revoke` | IDs | `revoke_project`, `revoke_source` | GrantRevocation | Settings Projects |
| `pick_folder` | `purpose?` (4.8) | Native dialog (4.3) | `Pick` | First grant, Settings |
| `pick_sources` | `project_id` | Native dialog (4.3) | `Pick[]` | First grant, Settings |
| `intent_create` | `kind`, `payload` (4.4) | — | `Intent` in state `ready` | Home, Chat, first grant |
| `intent_send` | `intent_id` | `submit_task`, `submit_task_workflow`, `retry_run`, `register_project`, `register_source` | `IntentResult` | Same |
| `intent_list`, `intent_discard` | —, `intent_id` | — | `Intent[]`, none | Reload restore |
| `run_get` | `run_id` | `get_run` | Snapshot | Chat, details |
| `run_summary_get` | `run_id` | `get_run_summary` | RunSummary | Chat header, details |
| `run_step_get` (WF1.2) | `run_id`, `step` (`write` or `review`) | `get_run_step` | ExecutionReceipt, or `not_found` before the step is dispatched ([workflows](../contracts/v1/workflows.md)) | Report details |
| `profiles_list` (WF1.2) | — | `list_execution_profiles` | ProfileList: active revisions and readiness freshness, without account identity ([execution 1.3a](../contracts/v1/execution.md#13a-profile-list)) | Composer Writer and Reviewer |
| `agents_setup` (WF1.2c, `features.reviewed_report`) | `project_id` | `put_execution_profile`, `set_destination_approval`, `probe_profile` | `{created: [profile_id], profiles: [{profile_id, readiness_state, capability_state, sign_in_state}]}`, never account identity | Composer "Set up Codex agents": creates the missing `writer` and `reviewer` profiles on `cli:codex` with no model and never changes an existing one, approves the canonical Codex destination for that project, then probes both. The owner's click is the approval. |
| `profiles_check` (WF1.2c, `features.reviewed_report`) | 1 to 8 `profile_ids` | `probe_profile` | `{profiles: [{profile_id, readiness_state, capability_state, sign_in_state}]}` | Composer "Check agents again" |
| `run_summaries_list` | Filters and cursor as [api-cli](../contracts/v1/api-cli.md#operations) | `list_run_summaries` | RunSummaryPage | Activity, Load more |
| `run_stop` | `run_id` | `stop_run` | Snapshot, or the error `already_terminal` with the snapshot in `details` | Chat, Inbox |
| `decision_answer` | `run_id`, `decision_id`, `response` (`DecisionResponse`) | `decide` | DecisionReceipt | Chat, Inbox |
| `artifact_get`, `evidence_get` | `run_id`, `ref_id` | `get_artifact`, `get_evidence` | Content | Report, evidence |
| `watch_open`, `watch_close` | `run_id` | `watch_from_snapshot` / `open_watch` (4.6) | Subscription ID | Chat |
| `surfaces_set` | Visible surfaces and window visibility (4.5) | — | — | Home, the app frame (Inbox badge, running count and Recent rail), Activity (surface id `history`) |
| `diagnostics_get` | — | (`diagnostics.pref`, `logs/` metadata) | DiagnosticsView (4.7) | Settings, About |
| `diagnostics_set` | `enabled` | (`diagnostics.pref`) | DiagnosticsView after the confirmed change, or `diagnostics_pref_busy`, `diagnostics_pref_unavailable`, `diagnostics_pref_unconfirmed` | Settings, About |
| `diagnostics_copy` | — | (bridge state) | Redacted text (4.7) | About, error panels |

`AttachView`: `{state, g, profile_root_display, profile_id, instance_id, service_version, schema_version, protocol_range, negotiated, features, runner_owned_by_desktop, warnings[]}`. It contains no bearer, CA, discovery path, port or PID.

`run_stop`, `decision_answer` and the revoke commands return `{g, data}` like a read. Pick and intent commands return their own value, because it is bridge state.

Stop run, decision answer and revoke take no idempotency key. They resolve an ambiguous result by an explicit repeat. Stop is idempotent by target. A repeated answer returns the receipt with its replay marker, `decision_conflict` or `decision_closed`. Revoke returns `already_revoked`.

Errors cross IPC as `BridgeError {code, message, details, disposition}`:

- `code` is the service or client code.
- `message` is the service message (at most 2048 characters by schema) after redaction (4.7). Attach failures, `internal_error` and answers without a typed envelope get fixed text instead, because their source text is diagnostic.
- `details` passes through only for codes the screen contract consumes: `cursor_expired`, `already_terminal`, protocol range errors and `invalid_request` field details.
- `disposition` is `rejected` (definite service answer), `unknown` (the mutation may have taken effect), or `unavailable` (attach failure).
  - On a mutation, `transport_interrupted`, `invalid_response` and `internal_error` are `unknown`: none of them rules the effect out.
  - The shared client also reports `service_draining` and `instance_mismatch` as `transport_interrupted` on a mutation, so they are `unknown` too.

Arguments that fail local validation are `invalid_request` with `rejected`, and no request is sent. That includes a `cursor` outside the base64url alphabet. A well-formed cursor that the service does not accept is `invalid_cursor`.

Bridge-only codes, never on the wire: `invalid_response`, `runner_missing`, `runner_start_failed`, `webview2_missing`, `webview2_user_data_conflict`, `webview2_override_refused`, `webview2_start_failed`, `desktop_already_open`, `sender_rejected`, `pick_expired`, `intent_unknown`, `shutdown_unconfirmed`. `runner_job_bound` is a warning, not an error. Raw `reqwest` and OS error strings stay in Rust diagnostics.

### 4.3 Native pickers (G12)

The dialogs run from Rust through `tauri_plugin_dialog::DialogExt` ([dialog](https://v2.tauri.app/plugin/dialog/)). The renderer has no dialog permission. One dialog is open at a time; a second request gets `invalid_request`.

- `pick_folder` returns `Pick {pick_id, display_name, display_path}`. `pick_sources` returns one pick per selected Markdown file. A cancelled dialog returns an empty result (`null` or `[]`), not an error. `display_path` shows the account folder as `%USERPROFILE%`.
- The bridge holds `pick_id → absolute path` for 10 minutes, bound to the attach profile. Registration payloads reference `pick_id`, never a path from the renderer. The bridge substitutes the path when it builds `RegisterProject` or `RegisterSource`. An unknown or expired pick is `pick_expired`.
- A pick serves only its own kind of registration. A source pick also keeps its `project_id`. Any other use is `invalid_request`.
- The path is fixed when `intent_create` succeeds. A later replay needs the same payload, so the expiry does not apply to an existing intent.
- A dialog that was opened for one profile and answered after a switch to another gives `pick_expired`.
- Every grant therefore follows a native gesture by the owner. The service remains authoritative for the Windows boundary, containment and Markdown limits ([provisioning](../contracts/v1/api-cli.md#project-and-source-provisioning)).

### 4.8 Workspace commands (FD1.1, D2.4b; implemented by FD1.2)

The commands and shapes of [documents 8.2](../contracts/v1/documents.md#82-desktop-bridge-for-d24b) join the command table when FD1.2 serves the routes. The renderer calls them only when `AttachView.features.workspace` is true, so a runner without them is never asked.

| Command | Arguments | Service call | Result |
| --- | --- | --- | --- |
| `workspace_get` | — | `GET /v1/workspace` | WorkspaceStatus |
| `workspace_check` | `target`: `{kind: "portable_default"}` or `{kind: "external", pick_id}` | `POST /v1/workspace/check` | WorkspaceCandidate |
| `workspace_backup_plan` | `pick_id` of a `backup_destination` pick | `POST /v1/workspace/backup-plans` | BackupPlan |
| `workspace_operation_get`, `workspace_operation_cancel` | `operation_id` | operation routes | WorkspaceOperation |
| `pick_folder` | `purpose`: `project` (default), `workspace`, `backup_destination`, `backup_source` | Native dialog | `Pick` bound to that purpose |

Intent kinds (4.4) and their payloads. Each `pick_id` is replaced by its path when the bridge builds the request, as for grants, and a pick serves only its own purpose.

| `kind` | `payload` | Request |
| --- | --- | --- |
| `workspace_select` | `target`, `mode` (`create` or `reuse`), `expected_binding_rev` | `POST /v1/workspace/select` |
| `workspace_locate` | `pick_id` (`workspace`), `expected_binding_rev` | `POST /v1/workspace/locate` |
| `workspace_relocate` | `target`, `expected_binding_rev` | `POST /v1/workspace/relocate` |
| `workspace_restore` | `backup_pick_id` (`backup_source`), `target`, `expected_binding_rev` | `POST /v1/workspace/restore` |
| `workspace_backup` | `plan_id`, and `reviewed_bytes` when the plan `requires_review` | `POST /v1/workspace/backups` |

`target` is `{kind: "portable_default"}` or `{kind: "external", pick_id}` with a `workspace` pick. A rejected result removes the intent. An uncertain result keeps it for Send again and Discard, and the bridge never sends it again by itself. Relocate, restore and backup settle with the `WorkspaceOperation`, which the renderer follows with `workspace_operation_get` while it runs.

### 4.8b Profile backup commands (R1.0a)

The renderer calls them only when `AttachView.features.profile_backup` is true. [Profile backup 8](../contracts/v1/profile-backup.md#8-desktop) owns the shapes.

| Command | Arguments | Service call | Result |
| --- | --- | --- | --- |
| `profile_backup_plan` | `pick_id` of a `backup_destination` pick, `include_workspace` | `POST /v1/profile/backup-plans` | ProfileBackupPlan |
| `profile_backup_get` | `operation_id` | `GET /v1/profile/backups/{id}` | ProfileBackupOperation |

Intent kind `profile_backup` takes `plan_id`, and `reviewed_bytes` when the plan `requires_review`, and sends `POST /v1/profile/backups`. Error details reach the renderer only for `backup_busy` (`reason`) and `backup_plan_stale` (sizes). Restore has no command: it runs offline through `apollo-runner profile restore`.

Until FD1.2, the fixture scenes in `apps/desktop/tests/fixture/` replace the matching methods of the renderer's `bridge` module in the test page. Tauri freezes `__TAURI_INTERNALS__.invoke`, so the module object is the seam. No fixture code ships.

### 4.8a Document commands (FD1.1, D2.6; reads by WF1.2d, writes by F1.3)

Reads: `collections_list`, `documents_list(collection_id, cursor?)`, `document_get`, `revisions_list(document_id, cursor?)`, `revision_content_get(document_id, revision, sha256)` and `edges_list`. Each is one `GET` on the documents API with the arguments as path and query parts, through the shared client. The renderer calls them when `AttachView.features.document_reads` or `features.documents` is true. `document_reads` shows Files read-only: the generated reports of each project, their history and exact revision bytes, with no edit, restore or create action. Writes go through intents only and need `features.documents`, which stays off until F1.3 qualifies them. Intent kinds and payloads:

- `document_write {document_id, expected_parent, text}`
- `document_restore {document_id, revision, expected_parent}`
- `document_create {collection_id, path, text}`

A `revision_conflict` is a rejected result, never a resend. An unknown result offers Send again and Discard.

### 4.4 Intent custody (G10)

Submit, report submit, retry, project registration and source registration need an `Idempotency-Key` ([run identity](../contracts/v1/runs.md#identity-and-admission)). The bridge owns key and payload together:

| `kind` | `payload` |
| --- | --- |
| `submit` | `project_id`, `goal`, `source_ids` |
| `submit_report` (WF1.2, `features.reviewed_report`) | `project_id`, `goal`, 1 to 8 `source_ids`, and `workflow`: the `reviewed_report` selection without `kind` (`writer`, `reviewer`, `report`, `spend`) |
| `retry` | `run_id` |
| `register_project` | `project_id`, `pick_id`, `grant_read: true` |
| `register_source` | `project_id`, `source_id`, `pick_id`, `grant_read: true` |

`intent_create` refuses `submit_report` with `capability_unavailable` unless the attached runner advertises `features.reviewed_report`. Its summary names the goal, IDs, both profile IDs and the report path. The result link of a reviewed report is the snapshot's `workflow.published` revision. Its bytes read through `artifact_get` with the outcome's `report.ref_id`, which serves the retained copy of the published r1 while `features.documents` is off. The Reviewer's verdict is `check_input` evidence with media type `application/json`. The renderer shows it as raw text lines after the same digest check as Markdown evidence. The Home composer offers the workflow only with `features.reviewed_report`, and fills Writer and Reviewer from `profiles_list` ([design additions](v1-design-coverage.md#wf12-reviewed-report-design-additions)).

1. `intent_create(kind, payload)` validates the payload, creates key `d1-<uuid-v4>` (valid against the key pattern), binds it to the canonical payload and the attach `profile_id`, and returns `{intent_id, kind, state: "ready", summary}`. The summary is display-safe: the goal, IDs, and the pick display names.
2. `intent_send(intent_id)` sends once and returns `IntentResult {g, intent_id, state, data | error}`:
   - Success, including `replayed: true`: state `settled` with the receipt in `data`. The intent stays listed with this result, so a reload cannot lose it, until the renderer calls `intent_discard`. Sending it again returns the same result without a request. The bridge keeps the last 32 settled intents.
   - A definite service error: state `rejected` with the error. The intent is removed, and a new attempt needs a new intent. An attach failure on the first send counts too, because the runner refused it before admission.
   - An `unknown` disposition (4.2): state `unknown`. The intent and key stay.
   - On the replay of an `unknown` intent, an attach failure such as `invalid_credential` keeps it `unknown`. The refusal says nothing about the earlier send.
   - While a request is in flight the state is `sending`. Other calls for the same intent wait for that request and get its result, including an uncertain one. `intent_discard` is refused. The bridge holds no lock during the request.
3. For an `unknown` intent the renderer offers "Send again" and "Discard". "Send again" calls `intent_send` on the same intent, which sends the same key and payload: the explicit replay the run contract allows. The bridge never sends again by itself, including after rediscovery or a new attach generation.
4. Intents live in Rust memory. They survive renderer reload and route changes, and `intent_list` restores them. After Desktop exit, Activity may locate a previously admitted attempt. An absent or similar Activity row cannot establish whether the original submit committed. Explain this limitation before quitting with unknown intents. A fresh submission uses a new key and may create another attempt.
5. At most 32 intents that are not settled. Intents and picks never cross profiles: a different `profile_id` on attach clears them. A request in flight at that moment finishes on the runner that received it, and its result carries that `g`.

### 4.5 Coalesced, visibility-aware polling (G5)

Watch is per run, so the bridge polls the [run summaries](../contracts/v1/api-cli.md#operations) for cross-run surfaces.

| Surface | Query (first page only) | Emits |
| --- | --- | --- |
| Inbox badge and Home Needs you | `pending_decisions=true&limit=20` | Count, with `partial` when `next_cursor` exists |
| Home Running | `state=queued,running,verifying&limit=20` | Rows |
| Home Recent results | `terminal_only=true&limit=5` | Rows |
| Activity | Default list, first page | Rows. Later pages load only on Load more and are not refreshed automatically |

Cadence:

- The renderer reports visible surfaces and `document.visibilityState` through `surfaces_set`. The bridge also listens to native window focus and minimize events and applies the more restrictive of the two.
- The Inbox badge polls every 5 s while the window is visible and focused, and every 15 s while visible and unfocused. Other visible surfaces follow the same cadence. Hidden or minimized windows do not poll.
- Refresh immediately on becoming visible or focused, on a new attach generation, and after any acknowledged local mutation (settled intent, Stop, decision, revoke).
- Activity polls nothing on a timer. It refreshes its first page on entry, on focus, and on explicit Refresh.
- Single-flight per query: overlapping triggers share one request, and a trigger that arrives during a request sets one follow-up. At most two summary requests are in flight in total.
- Emit only when the page differs from the last emitted page.
- A non-attach error on one query backs off that query from 5 s to 60 s. An attach failure pauses all polling until a new generation.

### 4.6 Per-run watch and cursor recovery

- `watch_open(run_id)` reads the snapshot, emits it, then watches after `cursor_seq`. Duplicate opens share one watch.
- A run that is already terminal when a watch first reads it is replayed from sequence 0, so a settled attempt shows its retained events. This is the read that `apollo-runner watch RUN` performs, through the same command and channel. An expired cursor leaves the snapshot alone.
- The bridge keeps `last_applied_seq` per run across attach generations. Events are emitted in order and deduplicated by `(run_id, seq)`. A terminal event closes the watch after prior events ([watch and reconnect](../contracts/v1/runs.md#snapshot-watch-and-reconnect)).
- On stream loss the watch state is `recovering`. On the next generation the bridge resumes with `open_watch(run_id, last_applied_seq)`.
- `cursor_expired` or `invalid_cursor` triggers a fresh snapshot, emitted with `stale: true`, and a watch from its cursor.
- `grant_revoked` or `not_found` closes the watch with that code. The renderer applies the screen-contract state.
- A watch never mutates. On shutdown by the owner, watches close as `paused`, not as errors.

### 4.7 Rediscovery, generations and diagnostics

- **One rediscovery per failure.** The shared client allows one rediscovery per `ApiClient` lifetime: its `rediscovery_used` flag is never reset ([`connect.rs`](../crates/client/src/connect.rs)). The bridge therefore builds a new `ApiClient` for every attach generation and never reuses one across generations. When a client's rediscovery is spent or fails, the bridge moves to `disconnected` and starts a new generation only on:
  - A change of `instance_id` in discovery, checked every 2 s while disconnected and visible. This reads the file only, with the client ACL checks, and makes no network call.
  - Reconnect, Start, or window focus.
- **No replay.** Generation changes never resend mutations (4.4).
- **Diagnostics** (`diagnostics_copy`, logs) include:
  - Desktop, runner, protocol and schema versions; the attach state and generation; `profile_id` and `instance_id`.
  - Recent error codes with timestamps; the WebView2 Runtime version; the Windows build; warnings such as `runner_job_bound`.
- **O1.2a.2 local file writers:** While `desktop.lock` is held, Desktop may append bounded `desktop.*.jsonl` lines only when validated `logs/` already exists (Desktop never creates `logs/`). Append and slot mutations run only inside the validated-On writer gate; shutdown discards queued records and cancels in-flight synchronous I/O before releasing `desktop.lock`. Desktop updates `<root>/diagnostics.pref` in place under an exclusive handle (Settings in O1.3); it never creates the default-on file or the `meta.diagnostics_pref_created` marker. The bridge does not expose preference state on the wire in this slice.
- **O1.3 Settings switch:** `diagnostics_get` returns `DiagnosticsView {preference: on|off|unavailable|busy, reason?: missing|invalid|unsafe, can_choose, changed_at, desktop_writer: running|not_started, runner_writer: unknown, logs, desktop_version}`. `logs` is `absent`, `unsafe` or file count, bytes and last write per writer, observed from `logs/` metadata only. `diagnostics_set` is serialized in the bridge and answers only after the exclusive update, flush and read-back complete; the renderer shows the pending choice and changes the displayed state only from that answer. The renderer runs reads and changes one at a time: the switch is unavailable while a read is in flight, a read asked for during a change starts after its answer, and a read that overlapped a change is discarded, so an answer from before a confirmed choice never replaces it. A sharing conflict after retries is `diagnostics_pref_busy` (rejected, file unchanged). An I/O failure is `diagnostics_pref_unconfirmed` (disposition unknown; the renderer re-reads). An invalid or unsafe record is `diagnostics_pref_unavailable`; Desktop never repairs it. A missing record after the runner's one-time creation is Unavailable until an explicit Settings choice, which creates it create-new with writer `desktop` and generation 1 and verifies it by read-back. Re-enabling never backfills the Off interval because queued records are discarded across the change.
- **O1.3 support summary:** `diagnostics_copy` adds `profile_root: portable|explicit|unavailable`, the preference and its reason, the Desktop and runner writer conditions and log metadata. Versions pass only `[A-Za-z0-9.+-]{1,64}` and error codes only `[a-z][a-z0-9_]{0,63}`; anything else becomes `unrecognized`. The pre-window dialog copies `launch_summary` (Desktop version, `stage: before_window`, code, profile root class, Windows build) and stays open after Copy. It opens the clipboard with the dialog window as owner; Windows may refuse clipboard access to a dialog that is not in the foreground.
- Diagnostics exclude:
  - The bearer, CA PEM and discovery file contents.
  - Idempotency keys, goals, report or evidence text, source and folder paths, and decision options.
- The interactive Settings path display replaces the user-profile prefix with `%USERPROFILE%`. For O1.3 acceptance, both Copy diagnostics surfaces, including the pre-window failure dialog, use a profile-root class or unavailable and exclude absolute paths and raw error strings. The [diagnostics policy](development-diagnostics.md#o10-review-decisions) also applies to persisted events and CLI support diagnostics.

## 5. Mapping to screen-contract gaps

| Gap | Resolution |
| --- | --- |
| G5 | Section 4.5, with the cadence and coalescing values above |
| G8 | Sections 3.2 and 3.3. The Desktop action is enabled only after gate G-S passes |
| G9 | WebView2 local storage in `data/webview/` (2.2) |
| G10 | Intent custody 4.4 |
| G11 | Unchanged. Hidden in Desktop Core |
| G12 | Pickers 4.3 |

## 6. Acceptance

### 6.1 Gates

**G-S (service and CLI shutdown) must pass before the Desktop exposes Stop runner.** It is the first implementation slice.

| ID | Requirement |
| --- | --- |
| G-S1 | `ShutdownAck` and `ShutdownAckEnvelope` in `core.schema.json` with golden examples. The api-cli operation row, `features.shutdown` and the CLI exit table updated |
| G-S2 | Route and handler with full authentication, instance binding, idempotent ack, exemption from the draining gate, and no body |
| G-S3 | `serve_foreground` waits on Ctrl+C or the shutdown request and runs the unchanged `RunningService::shutdown` |
| G-S4 | `ApiClient::shutdown` on the mutation path, with no resend, plus the Windows open-then-confirm process wait in the client crate |
| G-S5 | `apollo-runner serve` startup failure writes exactly one JSON error envelope to stdout. Diagnostics go to stderr: today `tracing_subscriber::fmt::init()` writes to stdout, contrary to [api-cli](../contracts/v1/api-cli.md#operations). Nothing is written to stdout after readiness |
| G-S6 | `apollo-runner shutdown [--timeout-secs N]` with the output and exits of 3.2 |

### 6.2 Verifiers

| ID | Verifier | Expected | Gate |
| --- | --- | --- | --- |
| V1 | `cargo test -p apollo-service --test runtime_shutdown` (new) | Ack fields match status. A wrong instance gets `instance_mismatch` and the service still serves. A missing bearer, wrong Host or an Origin is rejected and the service keeps running. A repeat that reaches the handler during drain gets `already_draining: true`; verify with controlled overlap. Mutations during drain get `service_draining`. Discovery is removed before the lock is released, and a second `start_service` on the root then succeeds with the same `profile_id` and a new `instance_id`. A running deterministic attempt with no committed publication is recovered as `interrupted` with `service_restarted` when no effect remains unresolved | G-S |
| V2 | `cargo test -p apollo-cli --test runner_shutdown_cli` (new) | Spawn real `apollo-runner serve` from another cwd at `<tmp>\Dữ liệu thử nghiệm\data`. `apollo-runner shutdown` exits 0 after the process exits 0. `apollo-runner serve` restarts on the same profile. `apollo-runner shutdown` with no runner exits 3. A fixture that drops the response gives exit 3 `transport_interrupted` with exactly one request observed, then `apollo-runner status` resolves the state. `--timeout-secs 0` on a delayed drain gives `shutdown_unconfirmed` | G-S |
| V3 | Bridge parity test in `apps/desktop/tests/native_read_bridge.rs` | For status, projects, sources, run, run summary, summary page, artifact and evidence, the bridge result `data` equals CLI `data` as JSON values for the same IDs. Invalid arguments are rejected before any request | D1.1 bridge slice |
| V4 | Attach and version mismatch | Disjoint minor, different major and newer `schema_version` fixtures give `incompatible` with no mutation request sent. A different `profile_id` in discovery gives `profile_error`. Stale discovery with no listener gives `stale` and Start | D1.1 |
| V5 | Same-profile restart and cursor recovery | With a watch open on an active run, shut down and restart. The bridge creates a new generation with the same `profile_id`. The watch resumes from `last_applied_seq` with no duplicate or missing `seq`. A forced `cursor_expired` produces a fresh snapshot. An unknown submit intent is not resent until `intent_send` is called | D1.1 |
| V6 | Intent and pick custody in `apps/desktop/tests/native_mutation_bridge.rs` | The renderer cannot supply an idempotency key or path. An unknown intent survives renderer reload. Concurrent sends of one intent make one request. A lost submit is sent again only by `intent_send`, with the same key and payload, and returns the original receipt. An expired pick gives `pick_expired`. Another profile sees none of it | D1.1 |
| V7 | Runner survives window close | Launch the Desktop inside a test job with `KILL_ON_JOB_CLOSE \| BREAKAWAY_OK`. Close the window by `WM_CLOSE` and close the job. The runner PID stays alive and `apollo-runner status` succeeds. Repeat in a job without `BREAKAWAY_OK`: the warning `runner_job_bound` is recorded | D1.1 |
| V8 | Explicit Stop runner from Desktop | The confirmation shows the active counts. The process exits, `owner.lock` can be acquired by a new `apollo-runner serve`, and Start reattaches | D1.1 after G-S |
| V9 | Paths | Launch `apollo.exe` from another cwd in a bundle at `<tmp>\Apollo thử nghiệm\apollo-v1.0.0`. Runner, CLI and Desktop report the same root. Verify the effective WebView2 UDF is `data/webview/`. A conflicting UDF and every refused WebView2 setting (2.2) fail with a typed code before the runner or a browser process starts, with no write outside the root. No `%LOCALAPPDATA%` or `%APPDATA%` entry exists for the app identifier. `webview/` and `desktop.lock` exist under `data/` with owner-only DACLs. An inaccessible explicit root gives the same typed code at CLI and Desktop without partial writes | D1.1 |
| V10 | Competing starts | Two Desktop launches on one fresh root give one runner and one Desktop. The second Desktop shows `desktop_already_open`, and the losing spawn's `profile_locked` attaches to the winner | D1.1 |
| V11 | IPC containment in `native_read_bridge.rs` and `native_mutation_bridge.rs`, and the staged release executable through `scripts/desktop_release_qualify.ps1` | From the renderer, a command missing from the allowlist and a command from a non-`main` label are rejected. Navigation to an external URL is cancelled. No renderer-visible value contains the bearer, CA or port. TCP and host resolution are observed separately, each with a positive control on a local fixture: a listener counts connections, and the Chromium network log records resolver requests. The release executable accepts no outside script, so its check drives the production UI and native pickers, reads the effective browser command line, samples the TCP and UDP endpoints of its process tree, and confirms refusal of a debugging override. Repeat both when the WebView2 Runtime changes | D1.1, renderer test plus native check in D1.3. Release check D1.3a.2 |

Each slice also runs `cargo fmt --check`, `cargo test --workspace --locked`, `python scripts/verify_core_contracts.py`, `python scripts/leanloop/doctor.py --strict` and `git diff --check`.

#### Interactive Windows keyboard gate

In the main Desktop window, pressing Alt or F10 alone delivers the key to the page without opening the native system menu or stalling IPC. Alt+Space still opens the Windows system menu. IPC may pause while that menu is open and must resume when it closes. Alt+F4 closes the window normally. Shift+F10 and the Menu key deliver a context-menu event to the focused page element. Keyboard navigation and native file and folder dialogs preserve focus return and IPC responsiveness.

Run `cargo test --locked -p apollo-desktop --features interactive --test native_keyboard` on an unlocked Windows desktop reserved for the run. The default workspace suite omits this target. A session without usable foreground input or with interfering input leaves the gate pending until a valid rerun passes. D1.2a.1 acceptance and R1.2 release qualification require passing workspace and interactive keyboard evidence for the same candidate. Record its SHA, Windows build, WebView2 Runtime version and both results.

### 6.3 First slice for Composer

Slice 1 is G-S only. It needs no Tauri dependency. Start with:

1. `contracts/v1/core.schema.json`, `contracts/v1/examples.json`, `contracts/v1/api-cli.md` (operation row, `features.shutdown`, CLI exit table). Update `contracts/v1/runtime-bootstrap.md` to name the shutdown operation as the authenticated trigger for the existing clean shutdown order.
2. `crates/core/src/wire.rs`: `ShutdownAck` and its envelope.
3. `crates/service/src/runtime.rs`: a shutdown-request notifier beside `drain_notify`. `crates/service/src/api.rs`: route and handler. `crates/service/src/bootstrap.rs`: `serve_foreground` selects on Ctrl+C or the request, `tracing` writes to stderr, and startup failure prints the envelope.
4. `crates/client/src/connect.rs`: `shutdown()`. A new `crates/client/src/process.rs`: the Windows open-then-confirm wait.
5. `apps/cli/src/main.rs`: the `shutdown` subcommand and the serve stdout envelope.
6. Tests `crates/service/tests/runtime_shutdown.rs` and `apps/cli/tests/runner_shutdown_cli.rs`.

Commands: `python scripts/verify_core_contracts.py`, `cargo test -p apollo-service --test runtime_shutdown`, `cargo test -p apollo-cli --test runner_shutdown_cli`, `python scripts/windows_release_probe.py` (named release serve qualification), `cargo test --workspace --locked`, strict doctor, and `git diff --check`.

Later slices, in order:

- Slice 2: the Tauri shell in `apps/desktop/src-tauri` as workspace member `apollo-desktop`, with launcher and attach (2.1–2.6, 4.1). Verifiers V4, V7, V9 and V10.
- Slice 3: the command table, intents and picks (4.2–4.4). Verifiers V3, V6 and V11.
- Slice 4: polling and watch recovery (4.5–4.7) and the Desktop Stop runner. Verifiers V5 and V8.

## 7. Accepted implementation decisions

| ID | Decision | Baseline |
| --- | --- | --- |
| U1 | Names `POST /v1/service/shutdown` and `apollo-runner shutdown` | Accept as proposed. They differ from Stop run in both verb and scope |
| U2 | Intents do not survive Desktop exit | Keep intents in memory. Activity helps locate an admitted run; it does not prove whether an ambiguous request committed |
| U3 | Second Desktop on the same root exits with a message instead of focusing the first window | Accept for v1.0.0. A per-root focus handoff needs a profile-scoped channel. The single-instance plugin is keyed by app identifier |
| U4 | Tauri isolation pattern | Enable explicitly in slice 2. Bring any required deviation to contract review |
| U5 | Executable names `apollo.exe` (Desktop) and `apollo-runner.exe` (runner and CLI) | Accepted at R1.0n. The CLI was renamed so the Desktop entry point can take the product name |
| U6 | `desktop.lock` and Desktop-created `webview/` amend the bootstrap rule that clients create no profile state | Accept, limited to these two entries, created only after the root validates |
| U7 | Polling cadence 5 s focused and 15 s unfocused | Confirm in D1.3 against CPU and battery observations |
