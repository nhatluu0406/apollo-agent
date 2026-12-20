# Apollo v1.0.0 implementation plan

Status on `dev/v1.0.0`: R0.1, D1.0–D1.2, D1.3a.1, O1.0–O1.2a, O1.3 and O1.5 are accepted. **Next: O1.6 hosted Windows verification.** The stable scope requires the live CLI and OpenAI gates. The [design coverage map](docs/v1-design-coverage.md) traces Claude's product design to this plan. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines ownership.

## Scope and non-goals

The first workflow runs on Windows without a GUI. A person submits one goal, Apollo compares two registered Markdown revisions, and the runtime produces a versioned internal report with independent checks. The normal case has zero decisions. An incomplete case asks once for a required source from existing grants. Apollo supports two execution modes: installed CLI agents and configured cloud APIs. The portable release targets Desktop Core, the three CLI agents in X1, and at least one qualified cloud API. OpenAI is the first cloud target, with Gemini and DeepSeek explicitly planned. The [coverage map](docs/v1-design-coverage.md#remaining-product-decisions) records release decisions for the additional providers and features.

### Binding product decisions

- Apollo owns routine planning, delegation, execution, verification and reporting. The user submits a request, answers a concise question only when authority or material judgment requires it, and receives a checked outcome with exact links. Apply the [Desktop acceptance criteria](docs/v1-design-coverage.md#desktop-acceptance) to new native journeys, including progress, empty and failure states, recovery, EN/VI, keyboard and visual consistency.
- **Files** is the native document workspace for both personal collections and project files. The personal collection holds the documents Apollo produces or the user adds, including project reports, specifications, research notes, Hacker News digests, GitHub analyses and arXiv articles. Apollo manages the folder structure, Markdown, related assets, revisions and the personal document graph. Apollo is the complete authoring and viewing experience. `C:/Workspace/knowledge-base` is a workflow and template reference.
- **Memory** is the shared LLM Wiki for all Apollo agents, subject to the effective read scope of each run. Users can inspect, edit and restore its sourced knowledge. Memory has its own graph. Files and Memory may share revision, citation, search and graph components. Their collections and graph queries remain separately scoped. Using a Files revision as Wiki evidence records the exact revision and the applicable grant.
- Apollo assigns agents to maintain both collections. New or supplemental evidence from an authorized request or workflow triggers a targeted update of relevant entries. Preserve user edits, past revisions and source provenance. Ask when evidence conflicts or a material change exceeds the standing authority. Personal Files has no default periodic sweep of external sources. Scheduled Wiki audit remains in S1 and checks recorded knowledge and evidence.
- **v1.0.0 stable covers the full accepted product design.** R0.1 remains the accepted Core and navigation baseline for the first portable milestone. The [release milestones](#release-milestones) stage delivery through R1–R6 before the R7 stable gate. Every committed capability needs an owner, milestone and observable verifier. Research and open design options stay labelled as such. Proposed changes to an accepted scope require an owner decision recorded here.

## Tracking

The checklists below are the release progress record. Use the subtask ID in handoffs, review notes and implementation PRs. Check a subtask after its verifier passes and Codex accepts the candidate, or after its decision is recorded with a link. A stage passes when the required and selected subtasks and the stage gate pass. Record deferred scope and blocked dependencies without marking those implementation steps complete.

Track regressions and added scope as new items in the owning workstream, with a link to the accepted baseline and a verifier. Reopen a completed item only if evidence invalidates its recorded acceptance.

### Handoff and closeout

1. The implementing agent commits its candidate and records the SHA, exact verifier results and any blocker in `state/reports/<agent>.md`. Cursor Composer invokes Cursor Grok 4.7 as a read-only reviewer of that exact commit before handoff, unless the brief names another reviewer. Give Grok the base SHA, diff, acceptance criteria and focused verification commands. Grok records its verdict, findings and evidence in `state/reports/grok.md`. Composer addresses in-scope blockers and gets the revised SHA reviewed before handing it to Codex. If review is unavailable, record the blocker and actual evidence. When a brief calls for Agy Gemini, use the [Gemini review script](AGENTS.md#work-in-this-repository).
2. Send one short handoff with the final SHA, implementation and review report paths, and any open blockers. Codex checks the required evidence and unresolved findings and decides acceptance. Rerun targeted checks when the evidence is incomplete, a finding is disputed or the risk warrants it.
3. After each accepted subtask, add the result to `PLAN.md`, keep binding decisions in the relevant contract or docs, and update the current checkpoint. The coordinator clears superseded task briefs, reports, debug logs and disposable fixtures after confirming that their needed evidence is recorded. Retain active evidence, reusable fixtures and research. Keep disposable reports and debug data out of Git.
4. At stage close, use one checked parent item for a completed group of nested subtasks. Summarize the outcomes, accepted SHAs, verifier evidence and unresolved limits in short bullets. Keep child IDs where needed to trace a contract. Open work retains one checkbox per independently verifiable handoff. Review the exact staged paths for scratch output or unrelated files. Refresh the single `artifacts/apollo-v1.0.0/` preview when an accepted stage changes runnable behavior and its smoke gate passes. Preserve its `data/` root. Measure the workspace `target/` and remove generated build output with `cargo clean --target-dir <absolute-workspace-target>` after verification, preview refresh and any active builds are finished. Use `CARGO_INCREMENTAL=0` for full verification runs.

## Preparation and contract review

- [x] **P0** Prepared the release branch, Core architecture and implementation skills.
  - Qualified LeanLoop and project skill sync. Verifiers `python scripts/leanloop/doctor.py --strict` and `python scripts/sync_project_skills.py --check`.
  - Reviewed the [Claude package](docs/v0-architecture-review.md) and [reference UI](docs/v0-design-review.md). Verifier `node artifacts/apollo-v0/design/apollo-v0/verify-node.js`.
  - Drafted the [Core architecture](docs/core-architecture.md) and resolved the [pre-contract review](docs/core-plan-review.md#pre-c0-plan-review-gemini) findings on scope, invariants, failure paths and sequencing.

## Core build order

Core stages are high risk and sequential. `apollo-service` and `apollo-cli` are the planned Cargo package names. Within a stage, later subtasks depend on earlier ones unless their evidence is independent.

### C0. Freeze the Core contract

- [x] **C0** Froze the [Core v1 contracts](contracts/v1/) at `1182870` with 23 valid and 9 rejected examples.
  - [Bootstrap](contracts/v1/runtime-bootstrap.md) defines profile locks, protected discovery, instance-bound loopback authentication and reconnect.
  - [Runs](contracts/v1/runs.md) and [outcomes](contracts/v1/outcomes.md) define admission, replay, events, decisions, Stop, retry and recovery.
  - [API and CLI](contracts/v1/api-cli.md) pair operations with schemas and examples. Verifier `python scripts/verify_core_contracts.py`.

### C1. Runtime boot

- [x] **C1** Qualified [runtime boot](contracts/v1/runtime-bootstrap.md) at `aafd948`.
  - Rust contract round-trips, profile locking, SQLite migrations, protected discovery and authenticated loopback HTTPS.
  - Windows acceptance matrix, CLI lifecycle and portable preview from another working directory passed. [Two-account verification](docs/windows-cross-user-verification.md) remains optional.

### C2. Durable runs

- [x] **C2** Qualified durable runs at `e36787a` with 80 Windows workspace tests and portable smoke.
  - Atomic submission, receipt replay and zero automatic mutation resends.
  - Consistent snapshots, ordered watch, cursor recovery, Stop, restart and retry with exact attempt history. Verifier `run_lifecycle`.

### C3. Scoped comparison and one decision

- [x] **C3** Qualified scoped comparison at `3c5fc8c` with 107 Windows workspace tests and portable smoke.
  - Scoped revision pins, live grant checks, zero decisions for two inputs and same-run continuation after one missing-source decision.
  - Independent verification, no-replace publication, Stop and grant cutoff at receipt commit, and exact reopening. Verifiers `source_resolution` and `comparison_workflow`.

### C4. Crash recovery and headless acceptance

- [x] **C4** Qualified headless recovery and portable operation.
  - **C4.1** `effect_recovery` covers abrupt termination, Stop ordering, retained evidence and blocked retry during ambiguous ownership.
  - **C4.2** `headless_core` covers submission, one necessary decision, Stop, restart, exact reopening and replay without duplicate results.
  - **C4.3** Qualified portable release smoke and normalized manifests for LF checkouts.
  - **C4.4** Qualified atomic discovery replacement under concurrent readers with Matrix 9.

### C5. Cloud API qualification

After C4. High risk, sequential by provider. The service owns cloud calls and credentials, and the runtime verifies and publishes the result. An explicit selection determines the adapter, model and destination for the run. Provider availability and credentials are scoped to their respective connections.

C5.6 exposes the qualified OpenAI connection at R1. C5.4 and C5.5 follow in R4 for the broader provider milestone, subject to their per-provider qualification.

Reuse one cloud execution path for scoped input, credentials, timeouts, cancellation, diagnostics, usage and verified outcomes. When the second provider lands, extract proven shared behavior from the OpenAI path. Reuse protocol code where the actual API contract is compatible. Add a focused adapter only for demonstrated request, response, authentication or capability differences. Provider-specific gates apply the same contract verifier with the provider's fixtures and live evidence.

- [x] **C5.1** Selected [OpenAI Responses and pinned model](docs/openai-provider-decision.md) `gpt-5.4-mini-2026-03-17`. Offline fixtures passed at `44ce93f`. Live acceptance is C5.3.
- [x] **C5.2** Qualified service-owned OpenAI loopback replay at `2162dd1`: scoped input, exact evidence, redaction, Stop, request teardown and failure without publication. The deterministic workflow remains the default.
- [x] **C5.3a** Qualified OpenAI HTTPS and [run-scoped DPAPI credentials](docs/openai-provider-decision.md#9-c53a-transport-and-credential-decision) offline at `14cdc7f`: TLS identity, no outbound connection on denial, bounded Stop and usage reconciliation. Admission and payload enforce the same 16-token minimum.
- [ ] **C5.3** The [Windows smoke harness](docs/openai-windows-smoke.md) passed offline acceptance at `6e0399e`, including one TLS replay request and reopening the same receipt, report and both source evidence objects after restart. After owner approval, run the opt-in smoke through the release service and CLI with synthetic inputs. Record the endpoint, model/version, exact report and evidence, independent checks and redacted diagnostics. Keep the default workspace gate offline. X1 can proceed from C5.2.
- [ ] **C5.4** Qualify the Gemini cloud API following C5.3. Review the supported endpoint, model, output capabilities and usage semantics for its intended workflow. Verify offline replay, missing credentials, quota failure, Stop and result checks through service and CLI before an approved synthetic smoke.
- [ ] **C5.5** Qualify the DeepSeek cloud API following C5.3, with its own endpoint, model, output capability and usage review and service/CLI replay. Verify provider failure, budget handling, Stop and result checks before an approved synthetic smoke. Provide the service capability required by M1 if DeepSeek is selected for Manager or Writer.
- **C5.6** Expose the qualified OpenAI connection after D1 and C5.3.
  - [ ] **C5.6a** Qualify service and CLI connection setup, credential custody, model selection and destination/readiness state. Resolve desktop screen gap G11 through a qualified read or readiness projection before enabling controls that display existing destination approval. Verify approval and revocation, including restart, without exposing credentials.
  - [ ] **C5.6b** Verify native setup and selection, missing credentials, usage and CLI/Desktop parity for the exact attempt and result.

### C6. Provisioning and execution selection

After X1.1. These headless prerequisites share Core contracts and migration ownership. Complete them before attempting live CLI or cloud runs.

- [x] **C6.1** Qualified scoped provisioning, revocation, exact evidence reopening and v5-to-v6 migration at `ec7d4b8` (`project_provisioning`).
- [x] **C6.2** Qualified offline execution selection, v1.0 compatibility, atomic dispatch and Stop, usage caps, recovery and exact evidence at `803a1a7` (`execution_remediation`).

## Remaining delivery order

1. **O1.6 → D1.3a.2 → D1.3b → D1.3c** restore hosted Windows verification, then qualify release IPC, accessibility and the native icon.
2. **X1.3a–X1.3b → X1.4a–X1.4b** qualify Antigravity and Claude Code offline. Run **X1.2 Live, X1.3c and X1.4c** as each becomes eligible. All three feed **X1.5a → X1.5b** for readiness, usage and native direct selection.
3. **C5.3 → C5.6a → C5.6b** qualify live OpenAI, then service and CLI setup, then native setup and selection after D1. C5.3 can run when its live prerequisites are met. Sequence C5.6 contract or migration work through the shared slots below.
4. **W1.1–W1.2 → S1.1–S1.3** qualify headless Wiki and schedules with deterministic fixtures after the offline CLI store slots. This chain can proceed while live provider checks are blocked.
5. **R1.0 → R1.1 → R1.2** qualify profile recovery and a portable Core preview after the required gates above. Deliver the remaining accepted capabilities in R2–R6. **R7** qualifies and releases v1.0.0 stable after those milestones pass.

Run the deferred C5.3 smoke when the owner approves the destination, synthetic inputs and spend and the credential is available. Finish X1.2 live qualification when its independent prerequisites are met. These checks gate their provider surfaces and release eligibility.
Codex grants one writer slot per shared surface. Each brief records the accepted base SHA and exact files. Rebase and verify on the preceding accepted change before editing the same boundary. Assign a schema version only when a migration is needed.

| Shared surface | Write order |
| --- | --- |
| Shared API, schemas and examples | Start from the accepted D1.2 Retry contract. W1 → S1 publish in dependency order using available slots. Slot C5.6a when its live gate passes. Optional O1.2b stays outside the default queue |
| Runtime store and migrations | X1.3b → X1.4b → W1.2 → S1.2 for slices that change the store. Reserve a slot after X1.4b for C5.6a if it needs a store change. R1.0a verifies the release store layout |
| Profile layout and diagnostics preference | Start from the accepted O1.2a/O1.3 layout and preference behavior. R1.0a verifies preference preservation in backup and restore |

- [x] **R0.1** Accepted [Core scope and navigation](docs/v1-design-coverage.md#remaining-product-decisions) at `157cc44`: 215 Windows tests, contract verification, offline OpenAI replay and portable CLI smoke.

### Agent assignments

Codex Sol 6.2 owns scope, assignment, independent verification and acceptance. Assigned agents own implementation and corrective commits. Execute and verify one named subtask at a time. Record the tool and model in each brief and handoff.

Use Cursor Composer with Cursor Grok 4.7 for bounded implementation against an accepted contract. Composer invokes Grok for read-only review of the exact final SHA. Grok 4.6 can inspect fixtures and logs. Assign Claude Code Sonnet to cohesive native journeys and UI implementation where authority and data boundaries are already defined. Assign Claude Code Opus to design or implement critical boundaries involving authority, secret handling, containment, migrations or ambiguous recovery. Once those boundaries are qualified, Composer can take the remaining wiring and tests. If the required reasoning or environment is unavailable, keep the subtask open and continue eligible work in order.

| Subtasks | Difficulty and principal risk | Proposed lead and review |
| --- | --- | --- |
| C5.3 | Medium execution, high-impact live action | Cursor Composer records live Windows evidence after owner approval. Codex accepts the result |
| M1.0 | Follow-on product decision. Delegated authority and spend | Codex with the owner. A scoped implementation brief follows the recorded decision |
| X1.5b, C5.6b, M1.2, F1.3, W1.3, S1.4 | Medium to high. Native UX over qualified contracts | Claude Code Sonnet leads. Opus reviews new authority or credential boundaries. Require WebView2 evidence |
| X1.2 live, X1.3a–X1.3c, X1.4a–X1.4c | Very high. Per-CLI controls, account identity and whole-tree Stop and recovery | Cursor Grok 4.7 inventories capabilities and failure cases. Claude Code Opus owns unresolved adapter boundaries. Cursor Composer with Grok 4.7 takes bounded wiring and offline fixtures. Live verification requires the relevant account and approval |
| C5.4–C5.5, C5.6a, X1.5a | Medium to high. Provider semantics, spend and credential custody | Claude Code Opus takes new authentication, authority or accounting boundaries. Cursor Composer with Grok 4.7 qualifies service and CLI behavior against accepted boundaries |
| M1.1, F1.2, W1.1–W1.2, S1.1–S1.2 | High to very high. Delegation, file writes, historical evidence and unattended execution | Claude Code Opus takes shared invariants and unresolved failure paths. Cursor Composer with Grok 4.7 implements bounded slices after review |
| O1.4, F1.1 | Bounded quota tooling and scoped read qualification | Cursor Composer with Grok 4.7 works against the accepted research and contracts |
| O1.6 | Bounded Windows test harness compatibility | Cursor Composer invokes Grok 4.7 and verifies local and hosted behavior |
| D1.3b–c | Accessibility and native visual verification | Claude Code Sonnet leads, with focused exact-SHA review. Opus reviews cross-journey visual consistency at D1.3b |
| S1.3, R1.1a–R1.1b | Medium execution, high release impact. Reproducible native and portable verification | Cursor Composer with Grok 4.7 runs the Windows matrix |
| D1.3a.2 | High. Release-binary IPC and WebView2 network isolation | Claude Code Opus leads bounded V11 verification and any required containment remediation |
| R1.0a | High. Backup, restore and rollback | Claude Code Opus owns backup and recovery |
| R1.0b | Medium. Portable packaging | Cursor Composer with Grok 4.7 handles packaging |
| R1.2, R7.1–R7.2 | High release impact. Exact-candidate qualification and stable sign-off | Codex verifies the preview and stable gates and records owner release approval at R7.2 |

For a Claude Code Sonnet candidate, the brief may assign Agy Gemini one focused independent verification pass on the exact final SHA. Use the review script and preserve enough Agy quota for X1.3 live qualification. If Agy or its verification environment is unavailable, Codex assigns Grok 4.7 or reviews the relevant evidence directly. Use Claude Code in short scoped sessions. Keep credential values out of briefs and reports. Assess Windows, WebView2 and live-provider evidence in an environment with the relevant access.

### X1. CLI agents

After C5.2 and Core cancellation qualification. High risk, sequential. Codex CLI, Antigravity (`agy`) and Claude Code are v1.0.0 release requirements, as described by the [v0 architecture](artifacts/apollo-v0/docs/apollo-v0/ARCHITECTURE.md) and [agent decisions](artifacts/apollo-v0/docs/apollo-v0/DECISIONS.md). The service owns execution and policy. The CLI and Desktop share the agent and run contracts. Full Manager routing, provider fallback, Labs, skill installation and MCP have separate scope and acceptance decisions.

- [x] **X1.1** Accepted the [CLI and cloud execution contract](contracts/v1/execution.md) at `e834f30` after [independent review](docs/core-plan-review.md#x11-contract-review-opus-and-coordinator) and schema, projection and Rust round-trip checks.
- **X1.2** Qualify the Codex CLI Coder profile for scoped Markdown comparison through the Apollo service and CLI.
  - [x] **Offline.** Accepted at `08fcece` with 13 `execution_codex_cli` tests and the `codex_cli_headless` journey. Covers executable binding, zero-effect denials, bounded Windows tree teardown, unresolved retry protection, output verification, and exact evidence reopening.
  - [ ] **Live.** Prove required controls on the real Codex build, then run an approved synthetic comparison using the configured account and destination. Production readiness stays blocked while required controls are unverified.
- **X1.3** Qualify Antigravity (`agy`) Researcher using the [execution contract](contracts/v1/execution.md).
  - [ ] **X1.3a** Review protocol, sign-in/account identity, usage signals, supported versions and fail-closed controls. Requalify the current CLI and confirm its quota output for supported sign-in modes.
  - [ ] **X1.3b** Verify offline Windows service/CLI comparison, zero dispatch on denial, exact citations, bounded Stop and recovery.
  - [ ] **X1.3c** Verify real CLI controls and complete one approved synthetic run with readiness, usage provenance and exact evidence.
- **X1.4** Qualify Claude Code Reviewer after X1.3.
  - [ ] **X1.4a** Review protocol, sign-in/account identity, usage signals, supported versions and fail-closed controls. Requalify the current CLI and documented auth-status probe. Verify that print mode settles within the runner deadline at quota exhaustion, including native continuation settings.
  - [ ] **X1.4b** Verify offline Windows service/CLI comparison, zero dispatch on denial, exact citations, bounded Stop and recovery.
  - [ ] **X1.4c** Verify real CLI controls and complete one approved synthetic run with readiness, usage provenance and exact evidence.
- **X1.5** Connect Agents after D1 and X1.2–X1.4.
  - [ ] **X1.5a** Verify service/CLI readiness and usage data required by the UI, including missing telemetry, sign-in and incompatibility. Qualify [read-only quota observations](docs/research/cli-quota-readiness.md) for supported Antigravity and Codex versions. Verify missing, stale and multi-window observations and that they leave dispatch decisions unchanged. Ship the Codex observation only after its auth and distribution model is qualified.
  - [ ] **X1.5b** Verify native Agents and direct selection for all three qualified adapters. Match the selected adapter, attempt and evidence to CLI and show actual, estimated or unknown usage as recorded. Verify quota provenance and unknown or stale observations in Agents and Usage at 720 CSS px.

### D1. Desktop Core

After C4 and R0.1. The deterministic Core flow can qualify independently of C5. Exposing the live C5 provider requires C5.3 acceptance. The Agents screen depends on the X1 service and CLI gates. Desktop owns `apps/desktop/` and its screen contract. Shared read API changes must be sequenced with other Core changes.

- [x] **D1.0** Accepted the Desktop screen contract and its shared run-summary reads.
  - The [screen contract](docs/desktop-screen-contract.md) covers exact attempt routes, authority states and native journeys.
  - [Service and CLI run summaries](contracts/v1/api-cli.md#operations) cover exact and paged reads, revoked History rows and authorized pending-decision pagination. Windows workspace gate at `84fd755` (224 tests).
- [x] **D1.1** Accepted the [Desktop bridge and runner lifecycle](docs/desktop-bridge-contract.md) at `cd6d284` with the locked Windows workspace gate.
  - Authenticated service/CLI shutdown at `c084d78`. Pinning prevented POSTs to the replacement runner. Four CLI test target renames verified at `13e0002`.
  - Portable launcher `6e7fdf4` and native shell `5c09dde`. V4/V7/V9/V10 covered incompatible attach, detached survival, protected WebView state and one window per root. Registry override tests used private hives. R1.1a verifies host policy.
  - Typed IPC `034d7e2`, native picks and mutation custody `8b74531`, and versioned terminal Stop details `550716a`. V3/V6/V11 covered CLI parity, sender checks, redaction, reload, explicit same-key replay and profile isolation. TCP isolation was observed on WebView2 159. D1.3a.2 verifies IPC and network behavior in the release executable.
  - Poll/watch recovery `1f6312f` and Stop/Start `cd6d284`. Native V5 and V8 (5/5) covered cursor and generation recovery, same-profile restart, bounded lost-ack observation and refusal of a second launch without spawning.
- [x] **D1.2** Delivered the runnable Desktop development build for the [Desktop Core journeys](docs/desktop-screen-contract.md#5-acceptance-journeys).
  - Resolved the Alt/F10 IPC stall and passed the [keyboard gate](docs/desktop-bridge-contract.md#interactive-windows-keyboard-gate) at `8decf47`. Welcome, persistent Settings and zero-decision Home submission established J0/J1.
  - Chat and Inbox decisions, [terminal Retry parity](contracts/v1/runs.md#lifecycle-and-stop), Stop, explicit Retry and reconnect preserve attempt lineage without automatic resubmit. Last control gate at `651834e`.
  - Exact reports and evidence at `62fff6b`, plus paged History, loaded-page search and palette at `f9110a3`. Native checks cover CLI digest parity, exact links, citation focus and revocation.
  - Portable preview `43f2ad7` passed J0/J1 on WebView2 `159.0.4402.55` from another working directory. Verified both binary hashes and preserved the sibling `data/`.

- **D1.3** Qualify native Windows WebView2 on disposable profiles.
  - **D1.3a** Verify end-to-end parity and the release executable.
    - [x] **D1.3a.1** Qualified the J0–J6 native matrix and CLI parity at `feb1568`. Windows workspace 384/384 on the same source tree and staged smoke 39/39.
      - The matrix covers [V4 mismatch details](docs/desktop-bridge-contract.md#25-attach), unresolved Stop, [settled event replay](docs/desktop-bridge-contract.md#46-per-run-watch-and-cursor-recovery), and recovery after runner loss while waiting and while running, without resubmitting.
      - [Settings, Projects](docs/desktop-screen-contract.md#47-settings-settingssection) and CLI revocation cover stale-selection confirmation, cleared decision labels, metadata-only exact Stop, and retained History. The incompatible panel uses the existing redacted diagnostics command. Its checks and running J5 use native fixtures. Dark reference comparison completed; accessibility and theme coverage remain in D1.3b.
    - [ ] **D1.3a.2** Exercise IPC through the release Desktop executable and repeat V11 on its supported WebView2 Runtime, including observable TCP and DNS behavior with disposable fixtures. Record the Runtime version and repeat V11 when it changes. Qualify the network boundary before release because the Chromium flag has no supported compatibility guarantee.
  - [ ] **D1.3b** Verify keyboard and focus return, including real Ctrl+K, NVDA reading order and decision activation during background refresh, reduced motion, contrast and Light/Dark at 720/1024/1180/1280 CSS px. Verify visible runner status text at 720 px, EN/VI copy, locale-aware dates and native Telex/VNI in goal entry, History search and the palette without premature actions. Record owner review of the Vietnamese permission copy and rerun any impacted D1.3 checks after fixes.
  - [ ] **D1.3c** Match the Windows app icon and in-app mark to the [reference Apollo sunrise](artifacts/apollo-v0/design/apollo-v0/assets/ui.js). Verify the rebuilt executable in Explorer and on the taskbar at standard and scaled sizes.

### O1. Development workspace and local diagnostics

Sequence with D1 as listed above. The [development and diagnostics proposal](docs/development-diagnostics.md) records the current gaps, design choices and failure cases. Keep support data local and preserve the API/CLI output and portable storage boundaries.

- [x] **O1.0** Recorded [development workspace and diagnostics decisions](docs/development-diagnostics.md#o10-review-decisions).
- [x] **O1.1** Qualified the [Windows staging workflow](docs/windows-dev-session-runbook.md) at `df47dac`: reopen, CLI relink while the staged runner serves, session isolation, scoped shutdown and reparse refusal.
- [x] **O1.2a** Qualified [bounded local diagnostics](docs/development-diagnostics.md#o12a1-writer-and-preference-design) at `289a1e4`.
  - Shared preference read-back, Off/On without backfill, JSONL rotation and redaction. Preserved CLI output and mutation replay behavior.
  - NTFS stalled-I/O lock custody and unsafe-path refusal passed. Directory and file symlink probes were skipped on the local host.
- **O1.2b** Deferred without implementation. Revisit optional local request-ID correlation if O1.2a/O1.3 cannot distinguish a concrete concurrent failure. Review mixed-version compatibility and verify no automatic replay before assigning an API change slot.
- [x] **O1.3** Qualified Settings logging control and redacted support summaries at `69424cc`. Verified preference read-back, stale-read ordering, canaries and CLI output. Foreground clipboard was checked manually on `f020550`. R1.1a repeats portable release triage.
- [ ] **O1.4** Optional, outside the release gate. Qualify a one-shot, read-only dev quota helper for Antigravity, then add Codex after its local integration is qualified. Use fixtures for unsupported versions, sign-in, missing data, quota windows and timeouts. Verify zero model calls and redacted output.
- [x] **O1.5** Qualified [Windows test tooling](docs/windows-verification-latency.md) at `96768af`: about one second for the warm offline OpenAI harness, bounded x12 waits, owned process cleanup and fresh-profile recovery. Final serial workspace 376/376. D1.3a.1 tracks the intermittent History EOF. Whole-workspace speedup and the original x12 stall cause remain unestablished.
- [ ] **O1.6** Restore hosted Windows smoke compatibility. The OpenAI harness failed on the pre-O1.5 baseline because Windows PowerShell could not resolve `Get-FileHash`. Verify the current offline harness under the hosted test shell, preserve digest and provenance checks, and obtain a green Windows gate on the candidate.

### M1. Manager and delegation

R4 work after X1. High risk. Claude's default proposal is DeepSeek for Manager and Writer. Qualify a bounded delegation path before considering concurrency or fallback.

- [ ] **M1.0** Review the bounded Manager scope with the owner. Draft an executable fixture for one goal with two ordered agent steps, inherited grants, bounded spend, cancellation and one checked outcome with linked receipts. Verify that the proposed plan cannot widen scope or change destination. Record the selected adapter and destination.
- [ ] **M1.1** After M1.0 approval, qualify the two-step Manager fixture through service and CLI. Verify direct selection, one durable exception decision and Stop/restart without duplicate effects.
- [ ] **M1.2** After M1.1, verify one native Manager journey with the shared result, parent/child evidence and visible decision state.

### F1. Files and follow-ups

R2 and R5 work after D1.0a. Sequential ownership of scoped file reads and writes. D1 already opens exact run artifacts.

- [ ] **F1.1** Qualify authorized project tree/read through service and CLI with exact revision references.
- [ ] **F1.2** Qualify Markdown edits, optimistic conflicts, preservation of originals and explicit export. Verify a follow-up uses the selected revision and creates a new checked output version.
- [ ] **F1.3** After the corresponding service gates, qualify native browsing, editing and revision-aware follow-up. From a run result, open its exact saved revision in Files and return to the originating attempt.
- [ ] **F1.4** Qualify document attachments, isolated Office/PDF preview and Office output through format-specific gates. Start with DOCX, then cover XLSX, PPTX and PDF preview. Verify unsupported, corrupt and large inputs, read-only preview and exact artifact links. Qualify optional OnlyOffice editing separately from embedded preview and agent-created output.

### K1. Personal document collection

Apollo-managed Files collection. Sequence shared revision and evidence contracts with F1 and W1. Qualify each new source and destination before enabling it.

- [ ] **K1.1** Define collection ownership, versioned templates, authorized source collection and Markdown/asset layout. Qualify a local document and one supported URL through service and CLI, from pinned evidence to an independently checked Markdown revision. Verify publication survives restart and refuses stale writes.
- [ ] **K1.2** Open the personal collection in Files. Verify folder browsing, search, exact report and evidence links, revision history, manual edit and restore. Route an incoming document or URL from the request to a saved file without a manual copy step.
- [ ] **K1.3** Assign agents to update affected documents when new evidence arrives. Verify unchanged inputs produce no revision, supplemental evidence updates the right document, conflicts preserve user edits and unrelated files remain untouched. Qualify separate workflows for Hacker News digests, GitHub analysis and arXiv summaries. Track supporting assets and any generated illustration provenance.
- [ ] **K1.4** Qualify the personal document graph from document links and citations. Verify navigation to exact revisions, filtering, focused and empty states, keyboard access and a list alternative. Add evidence-based research suggestions with reasons and dismiss controls.

### W1. Shared agent Memory

Headless design can start after O1.0. W1.2 takes its store slot after X1.3b and X1.4b and uses deterministic fixtures. High risk, sequential wire/migration ownership. Use F1's file contract if general file editing or external reconciliation is selected.

- [ ] **W1.1** Define shared agent Wiki ownership, source and evidence retention pins, optimistic external-edit checks and restore semantics. Define scoped retrieval for all eligible agents and the explicit reference from Wiki evidence to a Files revision.
- **W1.2** Qualify headless Wiki after W1.1.
  - [ ] **W1.2a** Verify scoped ingest, query and audit through service and CLI, with exact citations and cross-project denial.
  - [ ] **W1.2b** Verify conflict detection, protection of user-authored edits, restart and restore-as-new. Reopen an old revision with its original citations.
- [ ] **W1.3** Follow-on. Integrate native Wiki after W1.2 and the Desktop Core gate. Verify exact topic revisions and citations, conflict recovery and restore-as-new in WebView2.
- [ ] **W1.4** Qualify the separate Memory graph and assigned agent upkeep. Verify scoped lookup by two eligible agents, a targeted update from supplemental evidence, retained citations and links to exact topic revisions. Verify denied scope, keyboard access and a list alternative.

### S1. Schedules

Design after W1.1. S1.2 takes its store slot after W1.2. High risk, sequential wire/migration ownership. Qualify a deterministic scheduled goal first, then enable scheduled Wiki audit against the accepted W1.2 operations.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- **S1.2** Qualify deterministic scheduling after S1.1.
  - [ ] **S1.2a** Verify occurrence timing and claims with a fake clock, including overlap, DST, missed work, duplicate ticks and restart during claim/dispatch.
  - [ ] **S1.2b** Verify unattended authority and lifecycle, including unexpected decisions, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.
- [ ] **S1.4** Follow-on. Integrate Agenda and Home catch-up after S1.3 and D1. Verify runner status, Pause/Resume versus Stop of an occurrence, missed-run behavior and exact occurrence links in WebView2.

## Release milestones

R1–R6 are delivery IDs for independently verifiable increments on `dev/v1.0.0`. Refresh the single portable preview after the applicable gate passes. Keep one preview bundle and preserve its profile. R7 is the stable release gate and the only v1.0.0 squash and tag. Before scheduling work beyond R1, reconcile every accepted screen, journey and design decision with these milestones. Split missing capabilities into tracked tasks with an owner, dependencies and a verifier. Record open options separately.

### R1. Portable Core qualification

After D1, X1, live OpenAI acceptance (C5.3), C5.6, headless Wiki and schedules, and the [R0.1 scope](docs/v1-design-coverage.md#remaining-product-decisions). High risk. Deliver one portable ZIP for the selected Windows target with runnable binaries and an explicit launch entry point. First launch initializes the profile in the sibling `data/` directory. Document supported external CLI versions, sign-in prerequisites and cloud connection setup.

- **R1.0** Prepare portable packaging and recovery.
  - [ ] **R1.0a** Agree and qualify consistent backup/restore excluding diagnostics logs, with exact evidence, credential handling, paused schedules and newer-schema refusal on disposable profiles.
  - [ ] **R1.0b** Build and inspect a portable ZIP with the qualified launcher and WebView2 prerequisite guidance. Verify package contents, version consistency and absence of profile data.
- **R1.1** Rehearse the extracted release candidate as a standard Windows user.
  - [ ] **R1.1a** Verify clean launch from another cwd, the shared sibling `data/` root, a first verified result, missing WebView2 and absence of Installed Apps registration, startup entries, Windows service or separate profile. Verify local diagnostics and redaction in the portable bundle (O1.3). On a disposable Windows host, exercise actual HKCU/HKLM WebView2 policy against the packaged executable and verify typed refusal with no runner start or writes outside the profile.
  - [ ] **R1.1b** Verify binary replacement, backup/restore and rollback across schema versions. Compare exact evidence and diagnostics and confirm restored schedules stay paused.
- [ ] **R1.2** Qualify the exact portable Core preview with green hosted Windows checks, both contract verifiers, compile-only keyboard lint, the [interactive keyboard gate](docs/desktop-bridge-contract.md#interactive-windows-keyboard-gate), and license review for its redistributed dependencies, fonts and assets.

### R2. Files and personal documents

F1.1–F1.3 and K1.1–K1.2. From a local document or approved URL, produce a browsable Markdown revision in native Files. Verify preservation of user edits and reopening from a project result.

### R3. Personal Knowledge, shared Memory and schedules

K1.3–K1.4, W1.3–W1.4 and S1.4. Verify targeted updates from new evidence, separate graphs with exact links, native schedule controls and catch-up. Apply the source and grant gates before native integration.

### R4. Delegation and agent tooling

M1, C5.4–C5.5, remaining team configuration, Skills and MCP. Verify routing, approved fallback, profile configuration, usage visibility, skill policy and recorded scoped tool calls. Review the proposed Q1 workflow and evaluation before assigning an implementation slot.

### R5. Document formats and Labs

F1.4 and Labs. Verify Office/PDF previews and outputs and the separate OnlyOffice add-on. On supported Docker hosts, verify isolation, logs, test results, reviewed diffs and promotion.

### R6. Remaining product journeys

Map remaining committed schedule, notification, settings and lifecycle journeys to verifiable work. Record placement and decisions for voice, channels, updates and other explicitly later or open options in the [design coverage map](docs/v1-design-coverage.md).

### R7. v1.0.0 stable release gate

- [ ] **R7.1** Reconcile the approved feature inventory against qualified R1–R6 evidence. Verify the exact integrated portable candidate on hosted Windows and in native user journeys, including the interactive keyboard gate, a fresh profile, upgrade/recovery from the previous preview and license review.
- [ ] **R7.2** Record the owner's release approval. Follow the [Git workflow](AGENTS.md#git-workflow) to squash the verified release into one commit on `main` and tag it `v1.0.0`.

### E1. Product research

- [x] **E1** Recorded product research and routed selected changes.
  - [CLI quota readiness](docs/research/cli-quota-readiness.md) goes to X1.5 as read-only display, with an optional O1.4 dev helper. Notifications and continuation are an S1 follow-on.
  - [AICoworker evaluation](docs/research/aicoworker.md) adds exact Wiki citations and insufficient-evidence handling to W1.2.
