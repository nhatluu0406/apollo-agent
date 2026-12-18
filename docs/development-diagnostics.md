# Development workspace and local diagnostics

The [O1 plan](../PLAN.md#o1-development-workspace-and-local-diagnostics) sequences implementation. The decisions below follow the O1.0 read-only review. The writer and shared preference mechanism still require a focused design check before implementation.

## O1.0 review decisions

- Keep the v1.0.0 provider scope, with live gates for Codex CLI, Antigravity, Claude Code and OpenAI. Headless Wiki and schedules use deterministic fixtures and proceed independently of live approval and Desktop UI. A reduced stable scope would require a release decision and proof that deferred providers cannot be invoked through Desktop, CLI or API.
- O1.2a uses separate runner and Desktop JSON Lines writers under the validated profile. Each writer owns its files while holding the corresponding runtime lock. Use only typed, allowlisted events. Keep at most six 1 MiB files in total, with up to four for the runner and two for Desktop. Exclude logs from profile backup. A sink failure must preserve the original operation result and be visible through safe diagnostics. Qualify full storage, concurrent reads, abrupt exits and unsafe paths before shipping. The cap is a limit, not a target volume.
- Enable diagnostic file logging on new profiles. Provide one persistent per-profile Settings switch that governs both writers even when the Desktop is closed or the runner restarts. Turning it off stops future writes once the setting takes effect and leaves existing bounded files available for local inspection. Define the effective state, acknowledgement and failure behavior before implementation so the UI cannot report logging off while a writer still collects. An invalid or unreadable existing preference must not silently enable collection. Logging and the user-initiated Copy diagnostics action never send data.
- Use timestamp, operation, runner instance and run identity when available. O1.2a changes no API formats. A future optional request ID must be bounded, independent of credentials and authority, and have mixed-version and no-replay tests. Revisit it only if acceptance evidence shows that the current metadata cannot distinguish concrete concurrent failures.
- Support copies, including the startup dialog, show a profile-root class such as portable, explicit or default, or unavailable. They never disclose a path. CLI diagnostic stderr uses typed codes and fixed safe messages. Keep the intentional Settings path display and CLI machine-readable output under their existing contracts.
- Reserve real foreground input only for tests that need it. Batch the accepted keyboard gate once per final candidate and arrange a separate D1.3b session for NVDA and actual IME input. Native window suites remain in the standard Windows workspace gate. Hosted and locked-session compatibility still need evidence. The hosted gate should lint the keyboard target without running it and run both contract verifiers.

## What exists today

- Runner startup uses `tracing` on stderr. The Desktop launcher directs the spawned runner's stderr to a null sink. The CLI keeps stdout for its machine-readable envelopes. See [service bootstrap](../crates/service/src/bootstrap.rs), [Desktop spawn](../apps/desktop/src/spawn.rs) and the [CLI contract](../contracts/v1/api-cli.md#operations).
- The Desktop bridge keeps up to 20 recent error codes in memory and can copy versions, attach state and recent errors. This helps with an active window. The history disappears on process exit. The [bridge contract](desktop-bridge-contract.md#47-rediscovery-generations-and-diagnostics) lists the data the bridge may disclose.
- The [portable profile](../contracts/v1/runtime-bootstrap.md) reserves `logs/`. The code paths above do not provide a persistent, correlated Desktop-to-runner trail. Durable run states, events and exact evidence in the runtime store already answer what a run did. Operational diagnostics should explain failures around or before that durable record, including failures that create no run.

## Local development sessions

Use ignored `state/dev/<session>/` for reproducible Windows development sessions. Stage copies of `apollo.exe` and `apollo-desktop.exe` next to their disposable `data/` folder. Launch Desktop from another cwd using its sibling-root default and pass that same absolute root to the staged CLI. Keep synthetic inputs in `inputs/` and command output or sanitized diagnostics in `captures/`. A fresh session uses a new name. Reopening an existing session explicitly reuses that profile. O1.1 verifies a rebuild while a detached staged runner remains active and measures whether a helper is needed.

Interactive verification uses a Windows desktop reserved for the test. Record when foreground ownership or the host environment interrupted the verifier and rerun the affected gate. Automated cases may keep independently isolated temporary profiles, especially when they exercise path, ACL or startup behavior. Keep Cargo output under `target/`, agent handoffs under `state/reports/`, and the packaged preview profile under the preview's sibling `data/`. O1.1 should document the shortest supported launch workflow and add a helper only if the existing commands cannot make it repeatable. Reset only the chosen disposable session after its processes stop. Use a synthetic preview sentinel for reset tests.

Before O1.2a, reproduce a runner issue with synthetic data by launching the staged `apollo --data-dir <absolute-session-data> serve` in a terminal and capturing stderr under that session's `captures/`. Start the staged Desktop on the same data root so it attaches to that runner. Pair the CLI or bridge error code and incident time with the runner output. Keep raw captures local pending the redaction gate. If a run exists, inspect its exact record through the normal CLI rather than copying profile files into a support report.

## Minimum diagnostic trail

Use structured events in Rust with a small allowlist of fields. The portable build keeps diagnostics under the existing profile root in `data/logs/`. Report a stable operation name, UTC time, component, typed outcome code and elapsed time where measured. Include build information at startup and the runner instance or attach generation where relevant. Associate a `run_id` only after one is known and authorized for diagnostics. Keep diagnostics separate from durable run events, receipts and evidence references. A logging error must preserve the original operation result, CLI output and mutation semantics.

| Failure boundary | First evidence to preserve |
| --- | --- |
| Desktop startup, attach or IPC | Typed startup/attach code, versions, and whether a typed call reached Rust. A hang can leave only the last successful event |
| Local API or transport | Operation, negotiated version when known, timeout or rejection code, request correlation and runner instance. Pre-dispatch failures can have no run ID |
| Runner and adapters | Run and instance IDs, transition or typed recovery/failure code, and a safe provider category. Exact results remain in run evidence |

Start with launch, attach changes, failed or slow operations, and transitions needed for the Core smoke. Keep frequent successful polls out of the default log volume. Use separate writers or another concurrency-safe design with bounded files and retention. Verify both storage exhaustion and abrupt process loss. When no profile can be safely opened, use existing typed CLI and Desktop startup diagnostics. Preserve CLI stdout and safe stderr output, including when logging is unavailable.

## Privacy and support

Keep diagnostics on the device. The existing Copy diagnostics flow is the place to offer a short, reviewable support summary. Record the relevant timestamp, versions, component, code and IDs that are safe to share. Use redaction at event construction and verify the stored logs and copied summary with synthetic canaries. Exclude bearer tokens, credentials, idempotency keys, raw headers, discovery contents, absolute private paths, prompts, document/report contents, and raw provider or child-process streams. Keep user-controlled strings out of generic diagnostics unless the accepted contract explicitly permits a redacted field. Log writing or copying grants no new file access to the renderer.

The initial triage workflow should let a maintainer tell whether the failure stopped in Desktop, reached local transport, or became a runner outcome. Validate with API rejection, runner loss and reattach, and a simulated provider failure. Include the version and correlation ID in test evidence so a second reviewer can follow the same trail. Record the case where no run was admitted. A persistent trace helps explain what was observed before a hang or crash. It cannot establish that a missing event occurred.

## Focused checks before O1.2a and O1.3

- Review how the protected preference is read and updated across independent Desktop and runner lifetimes. Check concurrent writers, restart, invalid settings, acknowledgement while disconnected and failure to persist a change. Define the first point at which the UI can claim both writers are off.
- Check that rotation and unavailable storage cannot indefinitely delay an operation. Verify reader contention, startup before a validated root, bounded buffers or writes, and behavior after abrupt exit. Keep arbitrary tracing messages out of file sinks.
- Verify stored and copied fields with synthetic credentials, paths inside and outside the Windows user profile, goal text, document content and provider errors. Include encoded and punctuation-masked variants and the pre-window Copy diagnostics action. Check that the renderer has access only to the reviewed summary.
