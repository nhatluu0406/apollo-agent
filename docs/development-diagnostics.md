# Development workspace and local diagnostics

Status is proposed for the [O1 review](../PLAN.md#o1-development-workspace-and-local-diagnostics). The development workspace location is a repository convention. The logging contract, retention limits and diagnostic export fields require O1.0 review before implementation.

## What exists today

- Runner startup uses `tracing` on stderr. The Desktop launcher directs the spawned runner's stderr to a null sink. The CLI keeps stdout for its machine-readable envelopes. See [service bootstrap](../crates/service/src/bootstrap.rs), [Desktop spawn](../apps/desktop/src/spawn.rs) and the [CLI contract](../contracts/v1/api-cli.md#operations).
- The Desktop bridge keeps up to 20 recent error codes in memory and can copy versions, attach state and recent errors. This helps with an active window. The history disappears on process exit. The [bridge contract](desktop-bridge-contract.md#47-rediscovery-generations-and-diagnostics) lists the data the bridge may disclose.
- The [portable profile](../contracts/v1/runtime-bootstrap.md) reserves `logs/`. The code paths above do not provide a persistent, correlated Desktop-to-runner trail. Durable run states, events and exact evidence in the runtime store already answer what a run did. Operational diagnostics should explain failures around or before that durable record, including failures that create no run.

## Local development sessions

Use ignored `state/dev/<session>/` for reproducible Windows development sessions and retained verification output. Each session can hold `data/` for its disposable profile, `inputs/` for copies of synthetic notes, and `captures/` for test command output or sanitized diagnostics. Source fixtures stay tracked at their existing locations. Pass the same absolute `data/` path to Desktop, CLI and runner using the supported development entry points. A fresh session uses a new name. Reopening an existing session is explicit and reuses that profile. Start from another working directory in the smoke test so no component depends on cwd.

Interactive verification uses a Windows desktop reserved for the test. Record when foreground ownership or the host environment interrupted the verifier and rerun the affected gate. Automated cases may keep independently isolated temporary profiles, especially when they exercise path, ACL or startup behavior. Keep Cargo output under `target/`, agent handoffs under `state/reports/`, and the packaged preview profile under the preview's sibling `data/`. O1.1 should document the shortest supported launch workflow and add a helper only if the existing commands cannot make it repeatable. Reset only the chosen disposable session after its processes stop. Use a synthetic preview sentinel for reset tests.

Before O1.2, reproduce a runner issue with synthetic data by launching `apollo --data-dir <absolute-session-data> serve` in a terminal and capturing stderr under that session's `captures/`. Start the Desktop development build with the same data root so it attaches to that runner. Pair the CLI or bridge error code and incident time with the runner output. Keep raw captures local pending the redaction gate. If a run exists, inspect its exact record through the normal CLI rather than copying profile files into a support report.

## Minimum diagnostic trail

Use structured events in Rust with a small allowlist of fields. The portable build keeps diagnostics under the existing profile root in `data/logs/`. The Desktop bridge, shared client and service should report a stable operation name, UTC time, component, typed outcome code and elapsed time where measured. Include build information at startup and the runner instance or attach generation where relevant. Add a fresh, opaque correlation ID for an operation where the boundary supports it. Associate a `run_id` only after one is known and authorized for diagnostics. Keep diagnostics separate from durable run events, receipts and evidence references. A logging error must preserve the original operation result, CLI output and mutation semantics.

| Failure boundary | First evidence to preserve |
| --- | --- |
| Desktop startup, attach or IPC | Typed startup/attach code, versions, and whether a typed call reached Rust. A hang can leave only the last successful event |
| Local API or transport | Operation, negotiated version when known, timeout or rejection code, request correlation and runner instance. Pre-dispatch failures can have no run ID |
| Runner and adapters | Run and instance IDs, transition or typed recovery/failure code, and a safe provider category. Exact results remain in run evidence |

Start with launch, attach changes, failed or slow operations, and transitions needed for the Core smoke. Keep frequent successful polls out of the default log volume. Use separate writers or another concurrency-safe design with bounded files and retention. Verify both storage exhaustion and abrupt process loss. When no profile can be safely opened, use existing typed CLI and Desktop startup diagnostics. Preserve CLI stdout and safe stderr output, including when logging is unavailable.

## Privacy and support

Keep diagnostics on the device. The existing Copy diagnostics flow is the place to offer a short, reviewable support summary. Record the relevant timestamp, versions, component, code and IDs that are safe to share. Use redaction at event construction and verify the stored logs and copied summary with synthetic canaries. Exclude bearer tokens, credentials, idempotency keys, raw headers, discovery contents, absolute private paths, prompts, document/report contents, and raw provider or child-process streams. Keep user-controlled strings out of generic diagnostics unless the accepted contract explicitly permits a redacted field. Log writing or copying grants no new file access to the renderer.

The initial triage workflow should let a maintainer tell whether the failure stopped in Desktop, reached local transport, or became a runner outcome. Validate with API rejection, runner loss and reattach, and a simulated provider failure. Include the version and correlation ID in test evidence so a second reviewer can follow the same trail. Record the case where no run was admitted. A persistent trace helps explain what was observed before a hang or crash. It cannot establish that a missing event occurred.

## Questions for O1.0

- Which minimum correlation mechanism preserves mixed v1.0/v1.1 client and runner compatibility, and which pre-attach failures need only a local event? Compare an additive, bounded diagnostic header with correlation using existing identifiers and document what each can prove. An ID must never become an authority check or a replay token.
- Which writer placement, size/count caps and retention policy fit independent runner and Desktop lifetimes? Check rotation while another process reads, undeliverable writes, startup before a validated root, and behavior after restart.
- Which fields should be local-only versus copied explicitly for support? Agree on a default volume, the treatment of identifiers and untrusted error strings, and a redaction verifier before wiring new events. Check that the UI presents useful failure codes without raw log access.
- Which Windows tests genuinely need a reserved interactive desktop, and which can run in the regular fixture workspace? Record the gate and its evidence requirements so a focus collision is distinguishable from a defect.
