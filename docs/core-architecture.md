# Apollo v1 Core architecture draft

Status: revised after [Gemini's independent review](core-plan-review.md), pending contract freeze. This draft applies to the first headless comparison workflow. The [full implementation plan](../PLAN.md) governs delivery order. The [v0 architecture review](v0-architecture-review.md) records the source proposals and differences.

## Ownership and entry points

```mermaid
flowchart LR
  CLI[CLI] --> API[Authenticated loopback API]
  Desktop[Tauri Rust bridge] --> API
  API --> Service[Apollo service]
  Service --> Core[Core domain and workflow]
  Service --> DB[SQLite state, events and journal]
  Service --> Artifacts[Versioned reports and evidence]
  Core --> Adapter[Deterministic adapter interface]
```

- The per-user service owns tasks, policy decisions, state transitions, output publication and cancellation. It has one writer per profile and a foreground `apollo serve` entry. CLI and desktop use the same service state. `apollo-core` owns use cases and types. `apollo-service` owns transport, storage and OS integration. Keep one workspace and add supervised sidecars only when a qualified integration needs them.
- Resolve one protected local NTFS data root per profile, shared by the service, CLI and desktop. See the [Windows data location rules](../STACK.md#windows-data-location). An OS-enforced profile lock protects startup, SQLite and discovery updates. Validate the effective path and permissions on both discovery reads and service startup.
- The C0.1 review selected HTTPS on IPv4 loopback. Use a fresh TLS identity and separate bearer credential per service instance. Keep private keys in memory and publish discovery inside the protected profile only after the listener is ready. Native clients authenticate TLS on every new connection before sending HTTP bytes. Reject unapproved Host and browser-origin traffic. The WebView uses only the typed Rust bridge. Binding rules live in the [runtime bootstrap contract](../contracts/v1/runtime-bootstrap.md); qualify them on Windows in C1.
- Candidate API surface includes `/v1/status`, `/v1/capabilities`, `/v1/tasks`, `/v1/runs/{run_id}`, `/v1/runs/{run_id}/events?after=…`, scoped project/grant resolution, typed stop/retry and decision responses, and exact report and source snapshot reads. The initial registered projects and grants may come from a fixture-backed profile with a controlled revocation hook. CLI exposes distinct submit and wait, show/watch/stop/retry, decision response, report and evidence reads, with machine output and typed exits. Names and payload examples become binding at C0.

## Identity, workflow and decision

- `task_id` identifies the user goal. `run_id` identifies one execution attempt. Reconnecting a client preserves both. On restart, recover queued and waiting-for-input runs as they were and check decision expiry. Reconcile publication intents for active attempts before classifying an interrupted attempt. A fully evidenced publication can settle the original attempt. An unsettled active attempt is interrupted. Core requires explicit retry to create a new attempt after reconciliation permits it.
- Submit one goal against a registered project and source references. Resolve the two Markdown inputs against its active read grant and pin their bytes by revision and digest before execution. The report destination is the internal profile artifact store for the first slice. Workspace publication and external delivery are future capabilities.
- For routine authorized submissions, resolve both inputs and compare with zero decisions. If a required source is genuinely ambiguous or missing, ask once for one selection from already authorized candidates. A response binds the decision, run, permitted options and expiry. Accept it once, replay the same response, reject a conflicting or stale one, and retain evidence on denial, Stop or expiry. A valid answer resumes the same attempt without a new submission. Agree on denial and expiry reason codes and exit behavior at C0.
- Bind idempotency to profile, command and canonical request. Equivalent replay returns the same task/run. A changed request with that key conflicts. Authenticate and authorize before returning existing state. Persist admission and its idempotency outcome atomically and test concurrent requests.

## Durable execution and effects

- Candidate lifecycle `queued → running ↔ waiting_for_input → verifying → succeeded`, with `failed`, `cancelled` and `interrupted` as explicit terminal outcomes. A cancellation request is distinct from the terminal state. Serialize Stop, recovery and final receipt settlement through the state owner. Stop before the final receipt wins and prevents the report from becoming visible as a verified result. A committed success receipt wins thereafter and Stop returns `already_terminal`. Retain established partial evidence.
- Commit durable events in the same transaction as their state change. Assign a monotonic sequence per run. Read the snapshot and cursor from one consistent database view. A client resumes after that cursor, or refreshes a snapshot on a typed expired-cursor response. Transient progress may be coalesced outside the durable sequence. Select the HTTP watch transport at C0.
- Verify staged report bytes first. On failure, store the check records and a failed outcome, with no verified report reference. Before writing the verified internal blob, persist publication intent with digest, verified check records and owned target identity. The blob remains inaccessible as a report through the API until the final receipt commits. Recovery settles the original attempt only when intent, verification, owned publication and Stop state agree. A digest match on unrelated content is insufficient. When identity is ambiguous, preserve evidence and set `reconciliation_required` to reject retry. Prove crash boundaries on Windows.
- The fixture adapter returns structured comparison material. The runtime independently checks source revisions, resolves the cited excerpts and verifies report bytes and workflow requirements through deterministic code. Outcomes carry exact check, report and evidence refs. A new attempt or later file edit cannot change historical evidence.

## Authority and verification boundaries

- Resolve a registered source only inside its effective grant. Verify the opened Windows file identity against the authorized scope, read through the verified identity and retain bounded immutable source bytes. Test junction escapes, replacement during resolution, live revocation and reading exact evidence after the source changes. Recheck current authority at the effect boundary. C0 defines replay access after revocation separately from authority for new work.
- The Core fixture is local and synthetic. C5 uses structured provider output with no host tool calls, native skill activation or provider-side effects. An approved provider destination is required before synthetic inputs leave the machine. A CLI adapter is eligible only if tool-off behavior can be verified. Adapters that require host tools move to X1, where isolation and budget enforcement are qualified separately. Manager and fallback extend capability later.
- Keep Wiki facts, task checkpoints and exact artifacts separate. The Wiki and schedule stages own their contracts. An authorized schedule needs an active runner; boot or sign-in startup requires a separate Windows lifecycle gate.

## Questions for contract freeze

1. ~~Which exact Windows path, ACL, discovery and reconnect rules meet the selected C0.1 design?~~ Recorded in the [runtime bootstrap contract](../contracts/v1/runtime-bootstrap.md) with C1 verifiers; remain subject to C0.5 freeze review.
2. Which exact normalization, validity window and conflict semantics do CLI and HTTP share for idempotency and decision responses?
3. Which atomic publication and recovery primitives give enough evidence to distinguish a settled report, a staging file and an unrelated file after interruption?
4. Which source selection and CLI exit fixtures make the zero-decision, one-decision, denied, cancelled and interrupted outcomes unambiguous?
5. What remains in the long-term event and artifact retention policy, and how does a historical read represent intentionally unavailable evidence?
