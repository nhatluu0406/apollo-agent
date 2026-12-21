# Apollo v1 Core architecture draft

The [Core v1 API/CLI contract](../contracts/v1/api-cli.md) governs the first headless comparison workflow. The [implementation plan](../PLAN.md) sets delivery order. The [design coverage map](v1-design-coverage.md) traces later runtime and native boundaries. The [Core plan review](core-plan-review.md) and [v0 architecture review](v0-architecture-review.md) record provenance.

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

- The per-user service owns tasks, policy decisions, state transitions, output publication and cancellation. It has one writer per profile and a foreground `apollo-runner serve` entry. CLI and desktop use the same service state. `apollo-core` owns use cases and types. `apollo-service` owns transport, storage and OS integration. Keep one workspace and add supervised sidecars only when a qualified integration needs them.
- Resolve one protected local NTFS data root per profile, shared by the service, CLI and desktop. See the [Windows data location rules](../STACK.md#windows-data-location). An OS-enforced profile lock protects startup, SQLite and discovery updates. Validate the effective path and permissions on both discovery reads and service startup.
- The C0.1 review selected HTTPS on IPv4 loopback. Use a fresh TLS identity and separate bearer credential per service instance. Keep private keys in memory and publish discovery inside the protected profile only after the listener is ready. Native clients authenticate TLS on every new connection before sending HTTP bytes. Reject unapproved Host and browser-origin traffic. The WebView uses only the typed Rust bridge. Binding rules live in the [runtime bootstrap contract](../contracts/v1/runtime-bootstrap.md); qualify them on Windows in C1.
- The [HTTP and CLI operation table](../contracts/v1/api-cli.md#operations) defines the shared surface. Core projects and grants come from a synthetic profile with a controlled revocation hook.

## Identity, workflow and decision

- `task_id` identifies the user goal. `run_id` identifies one execution attempt. Reconnecting preserves both. The [run contract](../contracts/v1/runs.md#lifecycle-and-stop) defines recovery and eligibility for explicit retry. Apply the [effect recovery rules](../contracts/v1/outcomes.md#publication-and-recovery) before settling an active attempt after restart.
- Submit one goal against a registered project and source references. Resolve the two Markdown inputs against its active read grant and pin their bytes by revision and digest before execution. The report destination is the internal profile artifact store for the first slice. Workspace publication and external delivery are future capabilities.
- For routine authorized submissions, resolve both inputs and compare with zero decisions. Allow one selection for a missing second source. A valid answer resumes the same attempt. The [decision contract](../contracts/v1/outcomes.md#decision-and-checks) defines expiry, denial and settlement.
- The [run contract](../contracts/v1/runs.md#identity-and-admission) defines atomic admission, stable receipts and replay authorization after revocation.

## Durable execution and effects

- The [run lifecycle](../contracts/v1/runs.md#lifecycle-and-stop) defines transitions and the Stop cutoff. Serialize Stop, recovery and receipt settlement through the state owner. Retain established partial evidence.
- Commit durable events with state changes and expose them through the [SSE watch contract](../contracts/v1/runs.md#snapshot-watch-and-reconnect). A client resumes from a consistent snapshot cursor or refreshes on expiry.
- Verify staged report bytes first and publish through the [effect contract](../contracts/v1/outcomes.md#publication-and-recovery). The final receipt is the visibility boundary. Prove crash boundaries on Windows.
- The fixture adapter returns structured comparison material. The runtime independently checks source revisions, resolves the cited excerpts and verifies report bytes and workflow requirements through deterministic code. Outcomes carry exact check, report and evidence refs. A new attempt or later file edit cannot change historical evidence.

## Authority and verification boundaries

- Resolve a registered source only inside its effective grant. Verify the opened Windows file identity against the authorized scope, read through the verified identity and retain bounded immutable source bytes. Test junction escapes, replacement during resolution, live revocation and reading exact evidence after the source changes. Recheck current authority at the effect boundary. C0 defines replay access after revocation separately from authority for new work.
- The Core fixture is local and synthetic. C5 uses structured provider output with no host tool calls, native skill activation or provider-side effects. An approved provider destination is required before synthetic inputs leave the machine. C5 tests one path through Core. The [X1 release gate](../PLAN.md#x1-cli-agents) owns the separate Codex CLI, Antigravity and Claude Code integrations, including effective grants, per-run tool and skill controls, budget enforcement and Windows process lifecycle. Manager routing and fallback extend capability later.
- X1.1 defines one additive per-run execution contract for CLI and cloud. The service checks the project's approved destination before any external call or CLI process startup. Record provider, model and adapter identity when known, and keep credentials out of snapshots and outcomes. Cloud adapters handle provider protocols and credentials inside the service. CLI adapters separately qualify effective scope enforcement and Windows process-tree cleanup on Stop and runner exit. CLI configuration flags record supported controls. The adapter gate must demonstrate their effective isolation before enabling the capability.
- [C6](../PLAN.md#c6-provisioning-and-execution-selection) adds owner-authorized project and source registration plus per-run execution selection through the normal service and CLI. The existing deterministic submission contract remains compatible. [C5](../PLAN.md#c5-cloud-api-qualification) and [X1](../PLAN.md#x1-cli-agents) qualify cloud and CLI behavior on that path.
- Keep Wiki facts, task checkpoints and exact artifacts separate. The Wiki and schedule stages own their contracts. An authorized schedule needs an active runner; boot or sign-in startup requires a separate Windows lifecycle gate.

## Verification boundaries

Core retains event, receipt and evidence metadata by default. Long-term pruning remains outside this slice. C1 qualifies the Windows bootstrap and Rust round-trips. C3 and C4 qualify the Windows publication primitive, exact evidence and crash recovery. D1 qualifies the native bridge.
