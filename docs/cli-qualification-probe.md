# CLI qualification probe harness (offline)

Batch A (X1.2 Live, X1.3c, X1.4c) needs real-build evidence that the adapter fixtures cannot collect. The fixtures prove Apollo's gating, parsing and teardown ([F] evidence in the [execution contract](../contracts/v1/execution.md#43-antigravity-and-claude-code-boundaries-x13a-x14a)); they say nothing about a vendor build. The harness in `crates/service/tests/qual_probe/` is the wrapper a separately approved live probe would have to pass through. Today it can start only the synthetic `apollo-qual-fake` CLI. It changes no production dispatch, readiness or provider gate. It is **not** sufficient for a real binary: see "Open before a real binary".

## What it adds to the existing fixture tests

| Gap | Harness behavior | Test |
| --- | --- | --- |
| No record of what the owner approved | An `Approval` names the image SHA-256, each exact command, the model, the turn count, the deadline and the byte bounds | `stage_one_needs_a_pinned_model_proven_billing_and_a_stage_zero_without_turns` |
| Unapproved executable | The digest must match the approval. Offline mode also requires a known fixture digest, so approving a real binary's digest still refuses it. The approved bytes are copied into the disposable folder, the copy is held open without write or delete sharing, and it is re-hashed through that handle and its canonical path re-checked before every call | `an_unapproved_executable_never_starts` |
| Real account input | Paths are normalised lexically (`..`, `/`, JSON-escaped backslashes) before the sandbox check. The approval may name only path-shaped provider variables (`*_HOME`, `*_DIR`), never a secret-like or reserved name (`PATH`, `USERPROFILE`, proxies). A run-time value must lie inside the disposable folder and carry nothing secret-shaped. Input needs the synthetic marker and is refused if it holds an account, a vendor token, a long hex run that is not a labeled `sha256=` digest, or a real-profile reference (profile roots, `\users\`, `~`, 8.3 names, `%VAR%`, provider config folders, and any `..` component after the sandbox path in the same token). Secret scans run on the raw text, before any case or slash normalisation. These are text heuristics, not a substitute for OS-level isolation | `real_account_input_is_refused_before_a_process_exists` |
| Zero-turn commands | A real provider's Stage 0 command must be on a per-provider allowlist (Codex `--version`, `login status`; agy `--version`, `login --status`, `models`, `usage --json`; Claude `--version`, `auth status --json`) | same |
| Count ceiling | Turns are counted in a ledger written and flushed before the process starts, under an exclusive handle, so a failed call consumes its slot and a new probe over the same folder sees the count | `a_failed_turn_uses_its_slot_and_the_count_survives_a_new_probe` |
| Model and paid-credit fallback | A Stage 1 approval is refused unless every turn has exactly one `--model` equal to the approved model, no `--`, no `--flag=value` or attached `-mvalue` form, no dash-led token directly before `--model` or `--settings` (it could take them as its value), and exactly one `--settings` overlay (strict JSON, no duplicate keys) carrying each approved key and value. A provider with no documented switch (Codex) is blocked as `BillingUnproven` | `stage_one_needs_...` |
| Teardown | One Job Object per call, with a proof that no process remains. A descendant is gone after a timeout. An unproven teardown halts every later call | `the_deadline_...`, `an_unproven_teardown_stops_every_later_call` |
| Preserved set | The disposable home is snapshotted with `preservation` (content hashes, credential metadata only) | `a_write_into_the_disposable_home_is_a_preservation_finding` |
| Raw vendor output in handoffs | The evidence record holds digests, counts, timings and enumerated results, and no provider text. Free text is limited to a short plain version string. Only the record's own digests are removed before the secret scan | `nothing_the_provider_prints_reaches_the_evidence` |
| Sandbox placement | A disposable folder inside a provider's own configuration folder, or equal to a profile root, is refused | `a_sandbox_inside_a_provider_folder_is_refused` |

## What is enforced and what is only observed

Enforced by the harness: the number of model turns, the deadline, the stdin bytes, the **stdout** bytes, the exact approved command, the image digest, and the approved model name and overlay text in the command.

Observed or not covered: tokens and provider quota (token counts are parsed from output and recorded as observations only), stderr bytes, and the network. The harness does not check that a provider cap flag such as `--max-budget-usd` works; it only keeps the text of the approved command. The preserved-set check covers the disposable home only, not the real profile or any outside location.

## Residual TOCTOU

The image is pinned with a read-sharing handle and re-verified before each call, but the launch itself uses the path, not that handle. A race between the final verification and the process creation, and adjacent DLLs or runtimes, are not covered. Production `LockedImage` in `codex.rs` binds the final path and file ID; the live launcher must reuse that approach.

## Open before a real binary

These are controls the offline harness does not provide. Each needs its own change and review before any real-binary use:

1. OS-level profile and credential isolation. Environment overrides do not stop Credential Manager, DPAPI or shell-folder APIs from reaching the real profile.
2. Host preservation and monitoring of outside locations (`HomeSpec.outside` is empty here).
3. A locked image launch with final-path and file-ID binding, an owner-only ACL, and coverage of adjacent DLLs and runtimes.
4. Per-provider enforcement of subcommands and file-based `--settings` overlays, plus pre-checks of host settings and managed policy that could override an overlay.
5. A canonical path and environment guard shared with production, in place of the lexical checks here.
6. A fail-closed lockout that survives a process restart after an unproven teardown, a ledger that cannot be reset by recreating the sandbox, and a persisted, hashed approval.
7. Network observation and a stderr bound.
8. Controlled handling of raw output, which the harness currently returns to the caller in memory.

The live mode needs a `LiveAuthorization` value that nothing in the crate can construct. Adding it, and a launcher for a real build, is a separate change with its own review and the owner's per-provider approval.

Run: `cargo test --locked -p apollo-service --test qualification_probe_offline`.

## Codex launcher (option A)

`crates/service/tests/codex_launcher/` is the live-capable launcher for `cli:codex` only. It collects CX-Q0 and CX-Q1 evidence and never writes the qualified table (execution contract §4.3.9 and §4.3.9a). It is a test target, so no production or release binary can construct or call it. The hosted bundle step checks that neither release executable carries its marker. It reuses the production primitives through `apollo_service::execution::codex::qualification`: the locked image, the child command and environment, the `exec` argv, the event reader with the §4.3.9a turn checks, the version and sign-in parsers and the local policy observation.

| Open item above | Launcher | Status |
| --- | --- | --- |
| 1. OS-level isolation | `CODEX_HOME` is the approved home. `USERPROFILE`, `TEMP` and `cwd` are a disposable folder, with the production cleared environment. Credential Manager and DPAPI stay reachable | Residual |
| 2. Outside locations | `CODEX_HOME` is snapshotted before and after each call, with credential files by metadata only. Nothing outside it is monitored | Residual |
| 3. Locked image | Production `LockedImage`: no write or delete sharing, hashed through the handle, final path and file ID re-checked before the spawn. No owner-only ACL check and no adjacent DLL coverage | Partly closed |
| 4. Subcommands and policy | Exact argv per stage: CX-Q0 only `--version`, `login status`, `exec --help`; CX-Q1 only the production `exec` argv with one `-m`. Every local managed-policy source must be absent before each call | Closed for Codex |
| 5. Shared guard | Production command and environment builder | Closed |
| 6. Lockout, ledger, approval | The approval's exact bytes are hashed and kept on first use. The ledger is written and flushed before the process starts, outside the disposable folder, so each command runs once even after a restart or a recreated folder. An unproven teardown writes a lockout that refuses every later call until the owner removes it | Closed (the owner can still delete the state folder) |
| 7. Network and stderr | stderr is bounded and only its length is kept. The network is not observed; `login status` may refresh a token | Residual |
| 8. Raw output | Output stays in memory. Evidence holds digests, counts and enumerated facts. The only provider text is a short plain `--version` line | Closed |

Live mode needs a `LiveAuthorization`. Only a PASS review recorded in the approval, plus the owner-set `APOLLO_CODEX_LIVE_APPROVAL_SHA256` naming that approval's digest, can build one. CX-Q0 also records whether `exec --help` lists each production flag and puts options before the stdin prompt, which pins flag placement on the exact build.

Every spent slot of every approval is appended to `turns.log` in the state folder before its process starts, with its turn count. The launcher refuses a turn once the log holds `LAUNCHER_TURN_BUDGET` (one, CX-Q1), so a new approval cannot add a launcher turn, and a damaged log fails closed. CX-Q1 starts only when `accepted-cx-q0.json`, written by the reviewer, names a CX-Q0 approval whose three records are clean, report `codex-cli 0.172.0`, a `chatgpt` sign-in and a clean help page, on the same image.

A `CODEX_HOME` snapshot that cannot read an entry stops the call; nothing is skipped. The refusal and a `failure-<approval>-<index>-<phase>.json` record beside the ledger name only fixed values:
- the phase: `before`, when no process started and no slot was spent, or `after`, when the slot was spent;
- the operation: `list`, `entry`, `meta`, `open` or `read`;
- the `io::ErrorKind` and the Windows code;
- a class: `not_found` (listed, then gone), `sharing_violation`, `lock_violation`, `access_denied`, `path_too_long`, `cannot_access` or `other`;
- the folder depth and an extension class.

They never carry a path, a name or content. Files are hashed in 64 KiB chunks. A home diff counts each change by shape (`<op> <top-level name> d<depth> <kind> <extension class>`), so a change can be located without naming it. Any change outside credential metadata is a finding, including under `CODEX_HOME\tmp`. After a `before` fault the same command is unspent and may be started again by hand once the cause is removed; nothing retries on its own. An `after` fault leaves the slot spent. Another Codex process using the same home, such as the Codex app or an editor extension, changes and holds files there, so every other `codex.exe` must be closed before a live stage.

Offline run: `cargo test --locked -p apollo-service --test codex_qualification_launcher` (fixture only).

Live entry points: the ignored tests `live_cx_q0` and `live_cx_q1`. Only the owner runs them, from a shell where they set the approval digest for that one process. Each reads `state/dev/codex-qualification/<stage>.approval.json` (ignored by Git), requires a clean checkout at exactly the reviewed candidate the approval names, resolves `codex.exe` as production does, and keeps the ledger, turn log and evidence in `state/dev/codex-qualification/state/`. Without the owner value each refuses before any process. CX-Q1's stdin is the production comparison prompt of the two synthetic Price list notes with fixed source references; `the_live_q1_input_is_fixed` pins its digest. A refusal or an unclean record stops the stage, and nothing is retried.

```powershell
$env:APOLLO_CODEX_LIVE_APPROVAL_SHA256 = '<digest of the stage approval>'
cargo test --locked -p apollo-service --test codex_qualification_launcher -- --ignored --exact live_cx_q0 --nocapture
Remove-Item Env:APOLLO_CODEX_LIVE_APPROVAL_SHA256
```
