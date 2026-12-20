# Apollo v1.0.0 implementation plan

Status on `dev/v1.0.0`: R0.1, D1.0–D1.2, D1.3a, O1.0–O1.2a, O1.3, O1.5 and the whole-product UX review are accepted. **Next: Sonnet D1.3b–D1.3d, then Composer O1.6 + O1.7.** The stable scope requires the live CLI and OpenAI gates. The [design coverage map](docs/v1-design-coverage.md) traces Claude's product design to this plan. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines ownership.

## Scope and non-goals

The first workflow runs on Windows without a GUI. A person submits one goal, Apollo compares two registered Markdown revisions, and the runtime produces a versioned internal report with independent checks. The normal case has zero decisions. An incomplete case asks once for a required source from existing grants. Apollo supports two execution modes: installed CLI agents and configured cloud APIs. The R1 portable Core preview targets Desktop Core, the three CLI agents in X1, and at least one qualified cloud API. OpenAI is the first cloud target, with Gemini and DeepSeek explicitly planned. v1.0.0 stable covers the full accepted product design through the [release milestones](#release-milestones). The [coverage map](docs/v1-design-coverage.md#remaining-product-decisions) records release decisions for the additional providers and features, and the [open options](#open-options-and-superseded-design) below stay outside the commitment until the owner decides.

### Binding product decisions

- Apollo owns routine planning, delegation, execution, verification and reporting. The user submits a request, answers a concise question only when authority or material judgment requires it, and receives a checked outcome with exact links. Apply the [Desktop acceptance criteria](docs/v1-design-coverage.md#desktop-acceptance) to new native journeys, including progress, empty and failure states, recovery, EN/VI, keyboard and visual consistency.
- **Files** is the native document workspace for both personal collections and project files. The personal collection holds the documents Apollo produces or the user adds, including project reports, specifications, research notes, Hacker News digests, GitHub analyses and arXiv articles. Apollo manages the folder structure, Markdown, related assets, revisions and the Files graph. Apollo is the complete authoring and viewing experience. `C:/Workspace/knowledge-base` is a read-only workflow and template reference.
- **Knowledge** is the shared LLM Wiki for all Apollo agents, subject to the effective project and read scope of each run. Users can inspect, edit and restore its sourced topics. Knowledge has its own graph. A run reads a topic only when its effective grants cover the topic and the exact cited source revisions. A collection grant alone does not authorize a separately restricted source. Revoking a source grant hides dependent topics from new runs and flags them for audit, while History keeps its metadata.
- **Agent Memory** belongs to one agent profile and appears under Agents. It holds the agent's preferences and lessons. Authorized runs of that profile can read it within their effective scope. Other profiles, shared retrieval and Manager plans have no implicit access. Moving an item into Knowledge requires an explicit recorded action that creates a new cited Knowledge revision. Agent Memory never changes Knowledge automatically.
- Files and Knowledge share the [FD1 document foundation](#fd1-shared-document-foundation): revisions, evidence references, section authorship, restore-as-new and link edges. Their collections, search and graph queries remain separately scoped. Using a Files revision as Knowledge evidence records the exact revision and the applicable grant.
- Apollo maintains both collections through a designated maintainer profile per collection. New or supplemental evidence from an authorized request or workflow triggers a targeted update of the affected entries only. Preserve user-authored sections, past revisions and source provenance. Ask when evidence conflicts or a material change exceeds the standing authority. Personal Files has no default periodic sweep of external sources. Scheduled Wiki audit remains in S1 and checks recorded knowledge and evidence. Manager routing (M1) may later choose the maintainer.
- **v1.0.0 stable covers the full accepted product design.** R0.1 remains the accepted Core and navigation baseline for the first portable milestone. The [release milestones](#release-milestones) stage delivery through R1–R11 before the [v1.0.0 stable release gate](#v100-stable-release-gate). Every committed capability needs an owner, milestone and observable verifier. Each slice that adds durable state extends the R1.0a backup and restore verifier in the same slice. Research and open design options stay labelled as such. Proposed changes to an accepted scope require an owner decision recorded here.

### Open options and superseded design

Explicitly open options require an owner decision before implementation. The numbered decisions below govern how committed features are delivered.

- **Open options:** voice input and local STT, Telegram/Discord channels, Gemini CLI as a fourth adapter, parallel plan fan-out with file leases, remote publication (git push, pull requests, Knowledge remote sync), embedding search, generated illustrations, import of an existing external vault, web and YouTube personal sources, an in-app update check, and opt-in resume of read-only interrupted steps. The proposed Q1 requirement-comparison workflow and evaluation remain under review.
- **Superseded by the portable distribution decision in [STACK.md](STACK.md#windows-data-location):** installer and Installed Apps registration, sign-in start, Windows service, and the Task Scheduler wake entry. Catch-up on the next launch replaces wake-to-run. Binary replacement (R1.1b) is the update path.
- **Superseded by accepted run contracts:** automatic continuation of interrupted mutating runs. Recovery settles the attempt and Retry stays explicit.
| Decision | Current direction and evidence required |
| --- | --- |
| OD-1. Windows toasts | Keep the in-app drawer as the baseline. Verify whether native Windows delivery can meet the portable distribution boundary before accepting it. Any registration requires a separate owner decision. |
| OD-2. Calendar behavior | Month and Week are part of the accepted schedule design. Confirm detailed controls, including quota bands where providers expose trustworthy observations, in S1.5. |
| OD-3. Upkeep execution | Choose a provider after offline qualification. Obtain approval for destination, synthetic inputs and spend before live validation. Keep automatic updates within standing authority and request review for material conflicts. |
| OD-4. First external source | Qualify one supported source for K1.1. Wikipedia is a candidate. Review its connector contract and obtain destination approval before the first live fetch. |
| OD-5. Recurring Hacker News | Qualify user-triggered digests. Recurring collection requires an explicit approved policy and scope. |
| OD-6. Search and graph performance | Measure a representative corpus on the reference Windows host. Record the accepted thresholds before native graph qualification. |

## Tracking

The checklists below are the release progress record. Use the subtask ID in handoffs, review notes and implementation PRs. Check a subtask after its verifier passes and Codex accepts the candidate, or after its decision is recorded with a link. A stage passes when the required and selected subtasks and the stage gate pass. Record deferred scope and blocked dependencies without marking those implementation steps complete.

Track regressions and added scope as new items in the owning workstream, with a link to the accepted baseline and a verifier. Reopen a completed item only if evidence invalidates its recorded acceptance.

### Delivery snapshot

Baseline after candidate `9a34690`. Count accepted mandatory checkbox rows, excluding optional O1.4 and research E1. R1 counts the preparation, Core and delivery items required through R1.2. Update after accepted batches. Checkbox sizes vary and consolidation can change the denominator. The ratios show verified checklist coverage. Milestone exits are the release-readiness measure.

| Scope | Accepted | State |
| --- | --- | --- |
| R1 checklist | 24 / 56 (43%) | Desktop Core runs. Native closeout, hosted Windows, live providers, headless documents and schedules, and packaging remain open |
| v1.0.0 checklist | 24 / 111 (22%) | Includes the later R2–R11 capabilities and stable gates |
| R1–R11 exit gates | 0 / 11 | R0.1 baseline accepted separately |
| Local development preview | `43f2ad7` | Both executable hashes match its README. Refresh after the next preview smoke |

### Handoff and closeout

1. Give one agent a batch of adjacent subtasks with a shared context and no unresolved approval between them. Work sequentially, verify and commit each named subtask, and record its SHA, evidence and blockers in `state/reports/<agent>.md`. Pause at explicit approval or contract acceptance gates. When the batch is ready, use one read-only Cursor Grok 4.7 review of its full base-to-tip diff, with the per-subtask criteria and focused checks. Composer invokes Grok directly. Claude Code prepares one brief for the owner to relay. Grok records findings and evidence in `state/reports/grok.md`. The implementer fixes in-scope blockers, reruns affected checks and requests a focused review of the fixes on the revised SHA. Record any unavailable review as a blocker. When a brief calls for Agy Gemini, use the [Gemini review script](AGENTS.md#work-in-this-repository).
2. Send one short handoff with the final SHA, implementation and review report paths, and any open blockers. Codex checks the required evidence and unresolved findings and decides acceptance. Rerun targeted checks when the evidence is incomplete, a finding is disputed or the risk warrants it.
3. After each accepted subtask, add the result to `PLAN.md`, keep binding decisions in the relevant contract or docs, and update the current checkpoint. The coordinator clears superseded task briefs, reports, debug logs and disposable fixtures after confirming that their needed evidence is recorded. Retain active evidence, reusable fixtures and research. Keep disposable reports and debug data out of Git.
4. At stage close, use one checked parent item for a completed group of nested subtasks. Summarize the outcomes, accepted SHAs, verifier evidence and unresolved limits in short bullets. Keep child IDs where needed to trace a contract. Open work retains one checkbox per independently verifiable handoff. Review the exact staged paths for scratch output or unrelated files.
5. Refresh the single `artifacts/apollo-v1.0.0/` development preview after a reviewed runnable batch passes a focused portable smoke. Stage both binaries from one identified source with hashes, then smoke launch from another working directory against a disposable profile. Verify J0/J1, CLI parity and clean shutdown. Check profile compatibility before replacing the preview binaries, preserve its `data/`, and record the build mode, hashes, evidence and pending release checks in the preview README. This preview gate can pass while interactive and hosted release qualification remain open. R1.2 and the stable release retain their exact-candidate gates.
6. Reuse the warm workspace `target/` across batches with consistent build flags and one build job. Measure build/link time, copied bundles and test execution separately. Remove owned, obsolete staging directories once evidence is retained. Clean `target/` for space pressure, invalid build state or a required cold-build measurement after all builds finish. Use `CARGO_INCREMENTAL=0` for full verification runs.

### UX delivery

Accepted the whole-product UX pass against `03fee94`. The [UX baseline](docs/v1-design-coverage.md#whole-product-ux-baseline) records shared behavior and delivery ownership. The reviewed synthetic fixtures passed 208 browser cells. Native interaction and service behavior retain their own gates. Finish the R1 corrections under D1.3, then prioritize backend implementation and integration by milestone. Enable production routes and controls after their underlying operations and permissions qualify.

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

C5.6 exposes the qualified OpenAI connection at R1. C5.4 and C5.5 follow in R6 for the broader provider milestone, subject to their per-provider qualification.

Reuse one cloud execution path for scoped input, credentials, timeouts, cancellation, diagnostics, usage and verified outcomes. When the second provider lands, extract proven shared behavior from the OpenAI path. Reuse protocol code where the actual API contract is compatible. Add a focused adapter only for demonstrated request, response, authentication or capability differences. Provider-specific gates apply the same contract verifier with the provider's fixtures and live evidence.

- [x] **C5.1** Selected [OpenAI Responses and pinned model](docs/openai-provider-decision.md) `gpt-5.4-mini-2026-03-17`. Offline fixtures passed at `44ce93f`. Live acceptance is C5.3.
- [x] **C5.2** Qualified service-owned OpenAI loopback replay at `2162dd1`: scoped input, exact evidence, redaction, Stop, request teardown and failure without publication. The deterministic workflow remains the default.
- [x] **C5.3a** Qualified OpenAI HTTPS and [run-scoped DPAPI credentials](docs/openai-provider-decision.md#9-c53a-transport-and-credential-decision) offline at `14cdc7f`: TLS identity, no outbound connection on denial, bounded Stop and usage reconciliation. Admission and payload enforce the same 16-token minimum.
- [ ] **C5.3** The [Windows smoke harness](docs/openai-windows-smoke.md) passed offline acceptance at `6e0399e`, including one TLS replay request and reopening the same receipt, report and both source evidence objects after restart. After owner approval, run the opt-in smoke through the release service and CLI with synthetic inputs. Record the endpoint, model/version, exact report and evidence, independent checks and redacted diagnostics. Keep the default workspace gate offline. X1 can proceed from C5.2.
- **C5.4** Qualify the Gemini cloud API following C5.3.
  - [ ] **C5.4a** Review the supported endpoint, model, output capabilities and usage semantics for its intended workflow. Verify offline replay, missing credentials, quota failure, Stop and result checks through service and CLI before an approved synthetic smoke.
  - [ ] **C5.4b** After C5.4a is accepted and the approved synthetic smoke passes, and after C5.6b, verify native connection setup, selection, missing credentials, usage and CLI/Desktop parity for Gemini on the same Settings and Welcome surfaces.
- **C5.5** Qualify the DeepSeek cloud API following C5.3.
  - [ ] **C5.5a** Review its own endpoint, model, output capability and usage semantics and verify service/CLI replay. Verify provider failure, prepaid balance and budget handling, Stop and result checks before an approved synthetic smoke. Provide the service capability required by M1 if DeepSeek is selected for Manager or Writer.
  - [ ] **C5.5b** After C5.5a is accepted and the approved synthetic smoke passes, and after C5.6b, verify native connection setup, selection, prepaid balance display, missing credentials and CLI/Desktop parity for DeepSeek.
- **C5.6** Expose the qualified OpenAI connection after D1 and C5.3.
  - [ ] **C5.6a** Qualify service and CLI connection setup, credential installation and removal, model selection, and redacted destination/readiness reads. Verify approval and revocation across restart. Use controlled provisioning for C5.3 qualification and qualify operator provisioning here. Budget editing belongs to TC1.2.
  - [ ] **C5.6b** Qualify a native Rust prompt for key entry and native-only custody up to the service. Verify cancellation, replacement, removal, missing credentials, usage and CLI/Desktop parity. A synthetic key must stay out of the WebView, renderer IPC payloads and results, diagnostics and captures. Verify an unapproved transfer preserves the draft and makes zero provider requests.

### C6. Provisioning and execution selection

After X1.1. These headless prerequisites share Core contracts and migration ownership. Complete them before attempting live CLI or cloud runs.

- [x] **C6.1** Qualified scoped provisioning, revocation, exact evidence reopening and v5-to-v6 migration at `ec7d4b8` (`project_provisioning`).
- [x] **C6.2** Qualified offline execution selection, v1.0 compatibility, atomic dispatch and Stop, usage caps, recovery and exact evidence at `803a1a7` (`execution_remediation`).

## Remaining delivery order

1. **D1.3d + D1.3b + D1.3c → O1.6 + O1.7** apply the accepted Core UX corrections before the native checks and preview smoke so the batch can reuse one build. Owner-assisted checks can finish separately once the Desktop candidate is fixed and there is no active writer. Then batch hosted WebView2 remediation with test-latency, staging and Cargo manifest work. Review and close O1.6–O1.7 on a green full hosted gate.
2. **X1.3a → X1.4a** establish both adapter boundaries in one contract batch. After acceptance, **X1.3b → X1.4b** qualify both offline implementations in order. Use one controlled live verification batch for eligible **X1.2 Live, X1.3c and X1.4c** after approval for each provider. An unavailable account holds its own gate. **X1.5a → X1.5b** follow the three CLI qualifications for readiness, usage and native direct selection.
3. **C5.3 → C5.6a → C5.6b** qualify live OpenAI, then service and CLI setup, then native setup and selection after D1. Slot C5.6a through the shared write order below. When both native provider prerequisites pass, give Agy Claude Sonnet **X1.5b + C5.6b** together. A blocked provider holds only its own surface.
4. **FD1.1 → W1.1 → S1.1** define the shared revision, Knowledge scope and schedule contracts in sequence. After contract acceptance and the offline CLI store slots, **FD1.2 → W1.2a–b → S1.2a–b → S1.3** qualify the deterministic stores and headless journeys. Split the Composer implementation at FD1.2 acceptance. FD1.1 must be accepted before W1.2, F1.2 or K1.1 commits a storage assumption. This chain can proceed while live provider checks are blocked.
5. **R1.0p → R1.0a → R1.0b + R1.1a–b → R1.2** unify the portable data root, qualify profile recovery, then batch packaging and rehearsal against one extracted candidate. R1.2 requires all R1 prerequisites. The ignored development preview can be refreshed before R1 passes under the [Tracking](#handoff-and-closeout) rules.
6. **R2 → R11** deliver the remaining accepted capabilities in the order of the [release milestones](#release-milestones). Each milestone closes on its own user-facing exit gate. The [v1.0.0 stable release gate](#v100-stable-release-gate) follows R11.

Run the deferred C5.3 smoke when the owner approves the destination, synthetic inputs and spend and the credential is available. Finish X1.2 live qualification when its independent prerequisites are met. These checks gate their provider surfaces and release eligibility.
Codex grants one writer slot per shared surface. Each brief records the accepted base SHA and exact files. Rebase and verify on the preceding accepted change before editing the same boundary. Assign a schema version only when a migration is needed. A slice listed below takes its slot only if it changes that surface.

| Shared surface | Write order |
| --- | --- |
| Shared API, schemas and examples | Start from the accepted D1.2 Retry contract. Before R1: FD1.1 → W1.1 → S1.1 in dependency order. Slot C5.6a when its live gate passes. After R1: CV1.1 → FD1.3 → K1.1 → N1.1 → N1.3 → S1.5 → M1.0 → AM1.1 → TC1.1 → SK1.1 → MCP1.1 → L1.1 → ST1.1. Optional O1.2b stays outside the default queue |
| Runtime store and migrations | Before R1: X1.3b → X1.4b → FD1.2 → W1.2 → S1.2. Reserve a slot after X1.4b for C5.6a if it needs a store change. After R1: F1.2 → CV1.2 → FD1.3 → FD1.4 → K1.1 → N1.1 → N1.3 → S1.5 → M1.1 → AM1.2 → TC1.2 → SK1.2 → MCP1.2 → L1.2 → ST1.2. R1.0a verifies the release store layout. The stable gate verifies the full migration chain from the R1 preview |
| Profile layout and diagnostics preference | Start from the accepted O1.2a/O1.3 layout and preference behavior. R1.0a verifies preference preservation in backup and restore. FD1.2, K1.1 and ST1.1 add their roots beneath the profile root and extend the same verifier |
| Desktop shared components | The first consumer owns each shared component: revision history and restore view (F1.3), graph renderer (W1.4), notification drawer (N1.2), workspace side panel (F1.3). Later consumers reuse it |

- [x] **R0.1** Accepted [Core scope and navigation](docs/v1-design-coverage.md#remaining-product-decisions) at `157cc44`: 215 Windows tests, contract verification, offline OpenAI replay and portable CLI smoke.

### Agent assignments

Codex Sol 6.2 owns scope, assignment, independent verification and acceptance. Use Medium for progress, scheduling and evidence checks and High for release, contract, security or ambiguous failures. Assigned agents own implementation and corrective commits. Execute and verify one named subtask at a time. Record the tool and model in each brief and handoff.

Use Cursor Composer for implementation against accepted contracts and reproducible verification. Use Claude Code Sonnet for native Windows qualification and cohesive Desktop journeys. Assign Agy Claude Sonnet a complete renderer-led batch over qualified service operations, with native evidence where its environment allows. Use Agy Neon for bounded headless work, telemetry fixtures and provider evidence analysis. Reserve Claude Code Opus for unresolved authority, secret custody, containment, migrations and recovery invariants. Use Cursor Grok 4.7 for one combined batch review and focused rechecks of fixes. An Agy implementation is reviewed independently by Grok. If required reasoning or environment is unavailable, keep the affected gate open and continue eligible work in order.

| R1 batch | Lead | Handoff boundary |
| --- | --- | --- |
| D1.3d + D1.3b + D1.3c and development preview | Claude Code Sonnet | Apply the Core UX corrections, then close the remaining native checks and isolate IME state changes. Produce one staged preview pair with focused smoke evidence for Codex to publish |
| O1.6 + O1.7 and Cargo manifest audit | Cursor Composer | Fix the hosted test, audit stale binaries, copied bundles, expected dialogs and repeated tests, and measure a focused run against a comparable baseline. Commit substantiated warning cleanup separately. Codex checks one full hosted gate |
| X1.3a + X1.4a | Claude Code Opus | One accepted controls packet for both adapters, with fail-closed cases and provider-specific evidence |
| X1.3b + X1.4b | Cursor Composer | One offline batch after the controls packet is accepted. Preserve store order and test Stop and recovery on each adapter |
| X1.2 Live + X1.3c + X1.4c | Cursor Composer | Collect evidence for eligible CLI providers in one Windows session where possible. Keep approvals and verdicts per provider. Escalate an unresolved control or teardown issue to Opus |
| X1.5a and eligible O1.4 | Agy Neon | Keep quota/readiness observations read-only. Prioritize X1.5a and add the optional developer helper in the same batch only if it can reuse the qualified probes without delaying R1 |
| C5.6a and eligible OpenAI live verification | Cursor Composer | Batch with C5.3 when its owner approval and account are available. Pause for acceptance of live evidence before exposing setup. Opus resolves new custody or approval boundaries |
| X1.5b + C5.6b | Agy Claude Sonnet | One Agents and OpenAI Settings batch once the service gates pass. Require native parity evidence and route to Claude Code Sonnet if the assigned environment cannot provide it |
| FD1.1 + W1.1 + S1.1 | Claude Code Opus | One contract review covering revision integrity, scoped Knowledge access and unattended authority |
| FD1.2, then W1.2a–b + S1.2a–b + S1.3 | Cursor Composer | Use the accepted contracts and deterministic fixtures. Keep FD1.2 as a separate store acceptance. Combine Wiki and schedule verification after that gate |
| R1.0p, then R1.0a | Cursor Composer, then Claude Code Opus | Qualify the profile-root default before Opus owns the backup and recovery invariants |
| R1.0b + R1.1a–b | Cursor Composer | Use the same extracted build for packaging, standard-user rehearsal and binary replacement |
| R1.2 | Codex | Exact preview candidate and release evidence |

Group later work within each milestone using the same rules. Finalize the batch and acceptance boundaries when that milestone becomes eligible.

| Later subtasks | Difficulty and principal risk | Proposed lead |
| --- | --- | --- |
| M1.0 | R6 product decision. Delegated authority and spend | Codex with the owner. A scoped implementation brief follows the recorded decision |
| C5.4a + C5.5a, C5.4b + C5.5b | Medium to high. Provider semantics, spend and credential custody | Composer qualifies service and CLI, then Sonnet batches the native surfaces. Opus resolves new authentication, authority or accounting boundaries |
| M1.1, F1.2 | High. Delegation, file writes and durable effects | Claude Code Opus takes shared invariants and unresolved failure paths. Cursor Composer implements bounded slices after review |
| FD1.3, K1.1, AM1.1, N1.3, MCP1.2, L1.3 | High. Shared revision and evidence invariants, new outbound or tool authority, containment and decision semantics | Claude Code Opus owns the boundary and its failure cases. Cursor Composer implements bounded follow-up slices |
| FD1.4, CV1.1–CV1.2, K1.3, M1.3, AM1.2, TC1.1–TC1.2, SK1.1–SK1.2, MCP1.1, L1.1–L1.2, L1.4, N1.0–N1.1, ST1.1–ST1.2 | Medium to high. Service and CLI behavior against accepted contracts | Cursor Composer. Opus resolves migration or authority uncertainties |
| F1.3 + CV1.3, W1.3 + W1.4, K1.2 + K1.4, S1.4 + S1.5 + N1.2, M1.2, AM1.3 + TC1.3, SK1.3 + MCP1.3, L1.5, F1.4 native, ST1.3 | Medium to high. Native UX over qualified contracts | Claude Code Sonnet leads with WebView2 evidence. Opus resolves new authority and shared graph boundary uncertainties |
| F1.4 service and CLI | High. Document parsing and preview isolation | Opus resolves the isolation boundary. Composer qualifies each format against it |
| F1.1 and the eligible read-only Files fixtures | Agy Neon | Scoped read qualification against accepted contracts before write support |
| VS.1–VS.6 | High release impact. Exact-candidate qualification and stable sign-off | Codex verifies the stable gates and records owner release approval at VS.5 |

Use one writer on the version branch. Follow the [Git workflow](AGENTS.md#git-workflow) if isolation is required. Keep credential values out of briefs and reports. Run focused verifiers after each local change and reuse valid evidence for unchanged code. Retain the hosted full gate for pushes and PRs, and run native interactive suites serially. Assess Windows, WebView2 and live-provider evidence in an environment with the relevant access.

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
- **X1.4** Qualify Claude Code Reviewer. Review X1.4a after X1.3a. Qualify X1.4b after X1.3b in the shared store write order. X1.4c requires its own live approval and offline qualification.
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
    - [x] **D1.3a.2** Qualified release IPC and V11 on WebView2 `159.0.4402.72` at `6381786`: staged release 14/14, native read 7/7 and mutation 9/9 across the qualification and focused recheck. The release exercised approved IPC and override refusal. Negative IPC, listener and resolver observations use the native harness with the production builder and capability. Release DNS evidence is indirect and endpoint sampling can miss short connections. The harness resolver control is local and its observations are bounded by the settle windows. Repeat both parts on Runtime changes per the [V11 contract](docs/desktop-bridge-contract.md#62-verifiers).
  - [ ] **D1.3b** Verify keyboard and focus return, including real Ctrl+K, NVDA reading order and decision activation during background refresh, reduced motion, contrast and Light/Dark at 720/1024/1180/1280 CSS px. Verify visible runner status text at 720 px, EN/VI copy, locale-aware dates and native Telex/VNI in goal entry, History search and the palette without premature actions. Make the WebView2 refusal dialog show the full refused setting name at 100% and 125% Windows scale while preserving the refusal and redacted diagnostics. Record owner review of the Vietnamese permission copy and rerun any impacted D1.3 checks after fixes.
    - Reviewed `9a34690`. Native matrix, real-key journeys and VNI passed across the candidate commits. Complete NVDA, Telex, 100% display and owner copy review. Ensure the IME test restores any input mode it changes on failure. Check the contrast of cues needed to identify inputs and focus, including the blocking panels omitted from the first matrix. Track the intermittent Inbox expiry test with the O1.7 timing audit.
  - [ ] **D1.3c** The Windows app icon and in-app mark match the [reference Apollo sunrise](artifacts/apollo-v0/design/apollo-v0/assets/ui.js) at `e8fa486`. The rebuilt Desktop contains all nine ICO frames. The native check covered Explorer and the taskbar at 125% display scale. Verify both at standard 100% display scale during D1.3b to close this item.
  - [ ] **D1.3d** Bring the existing Core views into line with the [screen contract](docs/desktop-screen-contract.md). Lead Chat with the goal, verified outcome and bounded report preview. Move raw check codes and report identity to Details. Clarify source labels, remove duplicate copy, and distinguish a new grant from access to past results. Verify J1, exact content links and J6 with native fixtures, including removal of an in-flight preview after revocation or profile change. Use the existing service and IPC.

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
- [ ] **O1.6** Restore hosted Windows verification. OpenAI and startup deadline fixes cleared their hosted failures. On `423b55e`, the WebView2 Runtime `158.0.4370.61` positive control in `the_policy_agrees_with_webview2` reported the debug-port argument absent and stopped before the corresponding Apollo refusal assertion. Separate product refusal from the upstream behavior observation, retain a checked fixture for both, and qualify the integrated candidate on hosted Windows.
- [ ] **O1.7** Qualify focused local Windows verification and full hosted verification on pushes and PRs. The reviewed `bf3b057` stack provides the named release probe with binary provenance and the focused local slices. Record both timings and verify that failures identify the responsible check. Keep native suites serial and preserve the interactive keyboard gate.

In the O1.6–O1.7 batch, audit unused Cargo manifest declarations against actual consumers. Keep any substantiated cleanup separate from the test fix. Agree the actual Rust minimum before inheriting a workspace `rust-version`. Track the V11 marker match and settle-window limits if Runtime requalification exposes ambiguity.

### M1. Manager and delegation

R6 work after X1 and FD1.3. High risk. Claude's default proposal is DeepSeek for Manager and Writer. Qualify a bounded delegation path before considering concurrency or fallback. Parallel fan-out and file leases remain open options. Manager routing may later select the FD1.3 collection maintainer without changing its outcome checks.

- [ ] **M1.0** Review the bounded Manager scope with the owner. Draft an executable fixture for one goal with two ordered agent steps, inherited grants, bounded spend, cancellation and one checked outcome with linked receipts. Verify that the proposed plan cannot widen scope or change destination. Record the selected adapter and destination.
- [ ] **M1.1** After M1.0 approval, qualify the two-step Manager fixture through service and CLI. Verify direct selection, one durable exception decision and Stop/restart without duplicate effects. Show the estimated spend before plan acceptance and trim or ask once when it exceeds the budget. Stop with a partial result and a reason after three replans, a per-step tool-call cap or three identical calls in a row.
- [ ] **M1.2** After M1.1, verify one native Manager journey with the shared result, parent/child evidence and visible decision state. Keep the outcome and next action in the default view. Verify that the plan, spend and receipts are available through Chat details and Plan & runs.
- [ ] **M1.3** After M1.1 and X1.5a, qualify quota and degraded-adapter handling. A fixture adapter emits its vendor limit message mid-step. Verify `waiting: quota` with the reset time, reassignment only when the routing policy allows fallback, a handoff packet (goal, step, changes so far, check status, short summary) and no duplicate effect. An adapter outside its tested version range is marked Degraded and is either refused or routed around under policy.

### FD1. Shared document foundation

FD1.1–FD1.2 precede W1.2 and therefore R1. FD1.3–FD1.4 are R3 work. High risk, sequential wire/migration ownership. FD1 removes the former W1/F1 dependency: W1, F1 and K1 consume FD1 and do not define their own revision, evidence or authorship model.

The minimum common contract has five parts:

| Part | Fields and rules |
| --- | --- |
| Collection | `collection_id`, kind `project_files`, `personal_files` or `knowledge`, project or personal scope, root under an explicit grant or the profile root |
| Document | `document_id`, collection, slug fixed after first publication (a rename adds an alias) |
| Revision | Revision number, parent revision, content digest, creator (attempt, user or detected external edit), section authorship (`user` or `agent` per section anchor), evidence references, optional template ID and version. Writes name the expected parent; a mismatch is a typed conflict. Restore creates a new revision pointing to the old one |
| Evidence reference | Reuses accepted C3 evidence objects: digest, origin, origin revision, capture time, media type and the grant in force at capture. Exact links survive later edits and revocation under the existing history rules |
| Link edge | From revision to document or unresolved slug, kind `link`, `citation`, `derived_from`, `contradicts` or `promoted_from`. Indexes and graphs are rebuilt from revisions and edges |

- [ ] **FD1.1** Accept the FD1 contract with schemas, valid and rejected examples, Rust round-trips and a contract verifier entry. Cover optimistic conflict, external-edit detection by digest, section authorship, restore-as-new, revocation and history access, and the Files-revision reference used as Knowledge evidence.
- [ ] **FD1.2** Qualify the headless FD1 store through service and CLI on disposable profiles: revision write and read, conflict, external edit becoming a user revision, restore-as-new, edge maintenance, revocation, restart, and a focused backup/restore round trip. R1.0a later verifies recovery for the integrated portable profile.
- [ ] **FD1.3** Qualify the first upkeep path with a designated maintainer profile per collection. New or supplemental evidence selects affected documents, stages revisions and publishes only after independent outcome checks: exact citations resolve in currently authorized evidence, links resolve or are recorded as unresolved, user-authored sections are byte-identical, and unrelated documents are untouched. Use separate fixture assertions for semantic support, contradictions, unsupported claims and materially incomplete updates. Stage uncertain changes for review. Use a representative new-evidence fixture with ten documents, one supplemental source, one user-edited section, one unchanged source, one contradiction and one injected instruction. Pass offline with a replay maintainer before any live qualification. Select the live provider after adapter-specific offline qualification. Qualify that provider on an approved synthetic upkeep run before enabling production upkeep [OD-3]. A content-triggered decision shows the source document and span that requested it.
- [ ] **FD1.4** Qualify scoped search and the edge query API per collection with a synthetic corpus generator. Proposed thresholds [OD-6]: 10,000 documents and 10,000 topics, p95 scoped search at most 150 ms, a 2,000-node graph area interactive within 1 s, and background index rebuild while the old index serves.

### F1. Files and follow-ups

R2 and R10 work after D1.0 and FD1.2. Sequential ownership of scoped file reads and writes through the FD1 revision contract. D1 already opens exact run artifacts.

- [ ] **F1.1** Qualify authorized project tree/read through service and CLI with exact revision references.
- [ ] **F1.2** Qualify Markdown edits as FD1 revisions, optimistic conflicts, external-edit detection, preservation of originals and explicit export. Verify a follow-up uses the selected revision and creates a new checked output version.
- [ ] **F1.3** After the corresponding service gates, qualify native browsing, editing and revision-aware follow-up. From a run result, open its exact saved revision in Files and return to the originating attempt. Deliver the shared revision history and restore view and the workspace side panel (Ctrl+.) with its Files tab.
- [ ] **F1.4** Qualify document attachments, isolated Office/PDF preview and Office output through format-specific gates. Start with DOCX, then cover XLSX, PPTX and PDF preview. Verify unsupported, corrupt and large inputs, read-only preview and exact artifact links. Qualify optional OnlyOffice editing separately from embedded preview and agent-created output, including its licence and the Settings › Documents section.

### K1. Personal document collection

R4 work. Apollo-managed Files collection on FD1, after FD1.3 and F1.3. Qualify each new source and destination before enabling it. Use the slug, folder, deduplication and per-source template conventions of `C:/Workspace/knowledge-base` as a read-only reference. Do not run its scripts or copy its credentials.

- [ ] **K1.1** Define collection ownership, the personal root beneath the profile, versioned templates and Markdown/asset layout. Define the outbound collection authority: approved destinations, rate limits, redaction and evidence pins per source. Pins are a content digest plus the source's own revision: MediaWiki `oldid`, arXiv `vN`, GitHub repository commit SHA, Hacker News item IDs with snapshot time. Qualify a local document and one supported URL type [OD-4] through service and CLI with a fixture server, from pinned evidence to an independently checked Markdown revision. Verify publication survives restart, refuses stale writes and makes no outbound request without the authority.
- [ ] **K1.2** Open the personal collection in Files. Verify folder browsing, scoped search, exact report and evidence links, revision history, manual edit and restore. Route an incoming document or URL from the request to a saved file without a manual copy step. Add `@` selection of personal files in the composer.
- [ ] **K1.3** Bind the personal collection to its FD1.3 maintainer. Verify unchanged inputs produce no revision and no model call, supplemental evidence updates the right document, conflicts preserve user-authored sections and unrelated files remain byte-identical. Qualify separate user-triggered workflows for Hacker News digests by date, GitHub analysis and arXiv summaries, each with its injection fixture. A recurring digest is created only as an explicit S1 policy [OD-5]. Track supporting assets with source and licence. Record provenance for any generated illustration; generation itself stays an open option.
- [ ] **K1.4** Qualify the Files graph from document links and citations, reusing the W1.4 renderer. Verify navigation to exact revisions, filtering, focused and empty states, keyboard access, a list alternative with the same nodes and edges, and the FD1.4 performance fixture. Add up to five evidence-based research suggestions (missing links, missing evidence, stale sources) with reasons, Dismiss, Snooze and Pause.

### W1. Shared Knowledge

Headless design can start after O1.0 and builds on FD1.1. W1.2 takes its store slot after FD1.2 and uses deterministic fixtures. High risk, sequential wire/migration ownership. W1.1–W1.2 are R1 requirements. W1.3–W1.4 are R3 work.

- [ ] **W1.1** Define Knowledge on the FD1 contract: project and read scope, the read rule for topics that cite collections outside a run's grants, the revocation effect on dependent topics, source and evidence retention pins, and scoped retrieval for all eligible agents. Define the explicit reference from Knowledge evidence to a Files revision and grant.
- **W1.2** Qualify headless Wiki after W1.1 and FD1.2.
  - [ ] **W1.2a** Verify scoped ingest, query and audit through service and CLI, with exact citations, cross-project denial and denial of topics that cite an ungranted collection.
  - [ ] **W1.2b** Verify conflict detection, protection of user-authored edits, restart and restore-as-new. Reopen an old revision with its original citations. Verify that revoking a cited source grant hides the topic from new runs and flags it for audit.
- [ ] **W1.3** Integrate native Knowledge after W1.2, F1.3 and the Desktop Core gate. Verify exact topic revisions and citations, user edit with the maintainer notified, conflict recovery and restore-as-new in WebView2. Own the audit report view: stale, missing and contradicted evidence with one action per item.
- [ ] **W1.4** Bind Knowledge to its FD1.3 maintainer and qualify the separate Knowledge graph. Verify scoped lookup by two eligible agents, a targeted update from supplemental evidence, retained citations and links to exact topic revisions. Deliver the shared graph renderer with area filters, growth replay, an evidence lens for stale or disputed nodes, agent overlay, focus by hops and a list alternative. Verify denied scope, keyboard access and the FD1.4 performance fixture.

### AM1. Agent Memory

R7 work after W1.2 and X1.5. Private memory per agent profile, exposed under Agents. High risk for isolation.

- [ ] **AM1.1** Define Agent Memory: owner profile, item kinds (preference, lesson, how-to), revision and restore, a bounded load per run, the receipt of what a run loaded, and the explicit Promote to Knowledge action. Promotion copies the item as a new Knowledge revision with a `promoted_from` link and required citations, after Knowledge checks. Nothing syncs back.
- [ ] **AM1.2** Qualify Agent Memory through service and CLI. **Isolation verifier:** a run of profile A loads only A's items and records their revisions; profile B, Knowledge queries, Files search and Manager plans never return A's items; deleting or restoring A's items creates revisions; backup and restore preserve ownership. Verify that promotion without the explicit action is impossible and that a promoted item without a citation is refused.
- [ ] **AM1.3** Integrate Agents › Memory in WebView2. Verify view, edit, restore, Promote to Knowledge with its receipt, empty and denied states, EN/VI and keyboard access.

### S1. Schedules

Design after W1.1. S1.2 takes its store slot after W1.2. High risk, sequential wire/migration ownership. Qualify a deterministic scheduled goal first, then enable scheduled Wiki audit against the accepted W1.2 operations. S1.1–S1.3 are R1 requirements. S1.4–S1.5 are R5 work. Automatic Windows wake and sign-in start are superseded by the portable distribution decision.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- **S1.2** Qualify deterministic scheduling after S1.1.
  - [ ] **S1.2a** Verify occurrence timing and claims with a fake clock, including overlap, DST, missed work, duplicate ticks and restart during claim/dispatch.
  - [ ] **S1.2b** Verify unattended authority and lifecycle, including unexpected decisions, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.
- [ ] **S1.4** Integrate Agenda and Home catch-up after S1.3 and D1. Verify runner status, Pause/Resume versus Stop of an occurrence, Run now, missed-run behavior with `run_once`, `run_all`, `skip` and `ask`, grace windows, at most two concurrent catch-up runs and exact occurrence links in WebView2. Verify a scheduled Wiki audit occurrence opens its W1.3 report.
- [ ] **S1.5** [OD-2] Add the Month and Week calendar, agent lanes, quota-reset bands from X1.5a observations, overdue markers, dated one-off tasks and per-item catch-up policy editing. Verify with a fake clock across a week boundary, DST and a missed dated task.

### CV1. Conversation and follow-ups

R2 work after F1.2. Chat continues one task across turns. Voice input remains an open option.

- [ ] **CV1.1** Define the conversation thread: ordered turns bound to one task, each follow-up an explicit new attempt that names its input revisions, and Markdown or text attachments pinned as evidence.
- [ ] **CV1.2** Qualify follow-ups through service and CLI. "Make section 2 shorter" produces revision r2 of the same artifact with a diff. When the user has edited the artifact, the next run reads the user's revision, never its own older copy. Verify restart, Stop and replay without duplicate revisions.
- [ ] **CV1.3** Integrate multi-turn Chat, attachments with drag and drop, and the `#` workflow and `@` source pickers in WebView2. Show only qualified workflows and currently readable sources. Keep the explicit source list available and verify keyboard focus, IME composition and exact links from each turn to its attempt and revision.

### N1. Notifications and decision timing

R5 work after S1.3. Notifications derive from durable state and never carry authority.

- [ ] **N1.0** Record evidence on a disposable profile for Windows toasts from the unpackaged portable executable: with and without an HKCU AppUserModelID, the registry writes made, and click activation. Toasts ship only in a form consistent with the portable distribution decision, otherwise the in-app drawer is the delivery [OD-1].
- [ ] **N1.1** Qualify notification events and levels through service and CLI: decisions always, results only for tasks the user started, routine scheduled results batched into a daily digest, quiet hours and per-project mute. Verify that no event is lost across restart and that muted items stay in History.
- [ ] **N1.2** Integrate the notifications drawer (F8) and the selected toast form in WebView2, with exact links to the attempt or decision, EN/VI, keyboard and screen-reader access.
- [ ] **N1.3** Extend decisions with grouped questions, expiry and a default answer chosen in advance. Verify that an authorized receipt identifies the answer and its recorded time. With a fake clock, verify the default never widens authority, and a default that would cause an external effect expires to the no-effect option.

### TC1. Team configuration and usage

R7 work after X1.5 and C6.2.

- [ ] **TC1.1** Qualify profile authoring through service and CLI: name, role, versioned instructions, adapter, model and supported parameters, permissions tier, allowed projects and concurrency. Several profiles may share one adapter. Verify a run records the exact profile revision.
- [ ] **TC1.2** Qualify per-agent monthly budgets and subscription shares on the C6.2 budget scopes. Verify a capped agent stops at its cap, an 80 % alert, and prepaid balance exhaustion for DeepSeek after C5.5a.
- [ ] **TC1.3** Integrate Agents profile, Budget and Activity tabs and the full Usage screen in WebView2: ledger, spend chart, routing policy display after M1.3 and quota calibration. A calibration entry changes estimated values and their label, never recorded actuals.

### SK1. Skills

R8 work after X1.5 and TC1.1. Native CLI skills stay with each CLI. Apollo adds only missing skills and never writes to global CLI configuration.

- [ ] **SK1.1** Define the skill registry: bundled, user and project skills with metadata, provenance, revision pins, capability tags and risk tier. Define Off, Auto, Always and Block per profile and the deduplication against native skills.
- [ ] **SK1.2** Qualify run-scoped injection for each qualified adapter and the API path, with a receipt per enabled skill. A T0/T1 skill self-enables with a reason, T2 follows the profile, T3 or any install becomes one decision. Verify by digest that global CLI configuration directories are unchanged.
- [ ] **SK1.3** Integrate the Skills screen, the Agents › Skills tab and the `/` composer picker. Show usage counts and promote or remove suggestions that the user confirms.

### MCP1. MCP tools

R8 work after SK1.1. High risk for tool authority.

- [ ] **MCP1.1** Qualify server registration (stdio or remote URL), tool classification (read or write, risk tier), health and version through service and CLI.
- [ ] **MCP1.2** Qualify the Apollo MCP proxy for CLI agents and tool definitions for API agents, with per-profile allow lists. Every call is checked and recorded. Repeat X1 Stop, tree teardown and zero-dispatch-on-denial checks for each adapter with the proxy enabled.
- [ ] **MCP1.3** Integrate the MCP screen and Agents › MCP tab with health, per-tool counts and assignment.

### L1. Labs

R9 work after MCP1.2 and F1.2. Docker Desktop on WSL2 through the Docker Engine API. CLI tokens never enter a container. Remote publication remains an open option.

- [ ] **L1.1** Detect Docker availability and run the isolation qualification on first use and after Docker updates. Labs report "Docker not running" with a Start Docker action. Steps that need no lab continue. Lab steps wait up to 10 minutes and then ask once.
- [ ] **L1.2** Qualify lab lifecycle through service and CLI: create from a project folder or worktree, resource and time limits, the default network allow list, logs, test reports and safe cleanup.
- [ ] **L1.3** Run the CLI agent on the host in an Apollo-owned worktree and expose untrusted execution as the `lab.exec` MCP tool. Answer CLI permission requests by policy and turn an unanswered prompt into one decision within 60 seconds. Verify by environment and filesystem scan that no credential reaches the container.
- [ ] **L1.4** Promote a reviewed lab diff through the F1.2 checked write. Verify conflict handling and that promotion never pushes to a remote.
- [ ] **L1.5** Integrate Labs and the Chat side-panel Lab tab: terminal, tests, changes, preview on a random local port, configuration and Promote.

### ST1. Storage, privacy and settings completion

R11 work. Extends R1.0a.

- [ ] **ST1.1** Qualify storage reporting and retention through service and CLI: size and monthly growth per store, retention settings for revisions and evidence snapshots, archive before any cleanup, and one-archive export.
- [ ] **ST1.2** Qualify automatic backup while the runner is active, keeping seven daily copies, and the optional keep-awake-while-running setting on AC power. Verify restore from an automatic backup leaves schedules paused, and that keep-awake is held only while a run is active.
- [ ] **ST1.3** Integrate Settings › Storage & privacy, Settings › About with third-party notices matching the reviewed licence inventory, and the density preference with read-back.

## Release milestones

R1–R11 are delivery IDs for independently verifiable increments on `dev/v1.0.0`. Each has one user-facing exit gate. The owner may authorize a milestone tag such as `R1` after its gate passes. Refresh the single portable preview after the applicable gate passes. Keep one preview bundle and preserve its profile. Every native slice applies the [Desktop acceptance criteria](docs/v1-design-coverage.md#desktop-acceptance) to its routes, including EN/VI, keyboard, focus, contrast, reduced motion and Light/Dark at 720/1024/1180/1280 CSS px. The [v1.0.0 stable release gate](#v100-stable-release-gate) authorizes the squash and the `v1.0.0` tag.

### R1. Portable Core qualification

After D1, X1, live OpenAI acceptance (C5.3), C5.6, headless Wiki and schedules (with their FD1.1–FD1.2 prerequisite), and the [R0.1 scope](docs/v1-design-coverage.md#remaining-product-decisions). High risk. Deliver one portable ZIP for the selected Windows target with runnable binaries and an explicit launch entry point. First launch initializes the profile in the sibling `data/` directory. Document supported external CLI versions, sign-in prerequisites and cloud connection setup.

- **R1.0** Prepare portable packaging and recovery.
  - [ ] **R1.0p** Implement the shared portable default before packaging. Update the bootstrap contract and CLI help. From a different cwd, verify raw CLI, the runner and Desktop observe the same executable-sibling `data/` and profile ID, including invocations through `PATH`. Verify explicit absolute overrides still isolate profiles, invalid or unwritable roots fail without fallback, and no default invocation writes a profile to `%LOCALAPPDATA%` or the cwd. Leave existing profiles at their current locations and document explicit backup and restore for anyone who chooses to move one.
  - [ ] **R1.0a** Agree and qualify consistent backup/restore excluding diagnostics logs, with exact evidence, credential handling, paused schedules and newer-schema refusal on disposable profiles.
  - [ ] **R1.0b** Build and inspect a portable ZIP with the qualified launcher and WebView2 prerequisite guidance. Verify package contents, version consistency and absence of profile data.
- **R1.1** Rehearse the extracted release candidate as a standard Windows user.
  - [ ] **R1.1a** Verify clean launch from another cwd, the shared sibling `data/` root, a first verified result, missing WebView2 and absence of Installed Apps registration, startup entries, Windows service or separate profile. Verify local diagnostics and redaction in the portable bundle (O1.3). On a disposable Windows host, exercise actual HKCU/HKLM WebView2 policy against the packaged executable and verify typed refusal with no runner start or writes outside the profile.
  - [ ] **R1.1b** Verify binary replacement, backup/restore and rollback across schema versions. Compare exact evidence and diagnostics and confirm restored schedules stay paused.
- [ ] **R1.2** Qualify the exact portable Core preview with green hosted Windows checks, both contract verifiers, compile-only keyboard lint, the [interactive keyboard gate](docs/desktop-bridge-contract.md#interactive-windows-keyboard-gate), and license review for its redistributed dependencies, fonts and assets. Refresh `artifacts/apollo-v1.0.0/` from the exact candidate and preserve its `data/` root.

### R2. Project Files and follow-ups

F1.1–F1.3 and CV1.1–CV1.3, after R1. **Exit gate:** in native Files, the user edits a project Markdown file, follows up from a run result in the same Chat, and receives r2 of the same artifact that was built from the edited revision. A concurrent external edit surfaces as a conflict without losing either version.

### R3. Shared Knowledge and upkeep

FD1.3–FD1.4, W1.3–W1.4, after R2. **Exit gate:** a run adds supplemental evidence; the Knowledge maintainer updates only the affected topic with exact citations and leaves a user-authored section unchanged; a second eligible agent retrieves the new revision; the Knowledge graph opens that exact revision.

### R4. Personal Files

K1.1–K1.4, after R3. **Exit gate:** a local document and an approved URL become browsable documents in the personal collection in Files; new evidence updates only the affected document while preserving the user's edits; the Files graph navigates to exact revisions and its list alternative.

### R5. Schedules, catch-up and notifications

S1.4–S1.5 and N1.0–N1.3, after R3. **Exit gate:** with the GUI closed and the runner active, a scheduled Wiki audit runs; on the next launch Home shows one catch-up summary; a pending decision appears in the drawer (and as a toast if qualified) and expires to its recorded default.

### R6. Providers and delegation

C5.4a–b, C5.5a–b and M1.0–M1.3, after R3 and the M1.0 owner review. **Exit gate:** a two-step Manager plan returns one checked result with receipts; when the first adapter reports a quota limit, the step waits or moves under the approved policy with a handoff receipt.

### R7. Team configuration and Agent Memory

TC1.1–TC1.3 and AM1.1–AM1.3, after R6. **Exit gate:** the user creates a profile with instructions and a budget, runs it to its cap, and sees the ledger. Another profile cannot read its Agent Memory. After an explicit promotion, an eligible agent can read the cited Knowledge revision under the usual grants.

### R8. Skills and MCP

SK1.1–SK1.3 and MCP1.1–MCP1.3, after R7. **Exit gate:** in Agents, a T1 skill self-enables for one run with a receipt, a T3 skill asks once, and an assigned MCP tool call is recorded with its policy result.

### R9. Labs

L1.1–L1.5, after R8 and F1.2. **Exit gate:** `!coder` fixes a failing test in a lab, returns a passing test report and a reviewed diff, and Promote applies the diff to the project. Remote push stays out unless the owner commits it.

### R10. Document formats

F1.4, after R2. **Exit gate:** the user attaches a PDF, receives a DOCX report previewed in the side panel, asks for a shorter section and receives r2. OnlyOffice editing passes as a separate add-on gate.

### R11. Storage and settings completion

ST1.1–ST1.3, after R5. **Exit gate:** from Settings, the user sees storage sizes, exports one archive, restores an automatic backup with schedules paused, and reads the third-party notices in About.

### v1.0.0 stable release gate

After R1–R11. Codex verifies, the owner approves.

- [ ] **VS.1** Reconcile the accepted feature inventory and the [coverage map](docs/v1-design-coverage.md) against qualified R1–R11 evidence. Every accepted capability has a passing verifier; open options are absent from navigation and the palette.
- [ ] **VS.2** Build the exact versioned `v1.0.0` portable ZIP. Verify contents, version consistency across binaries and About, absence of profile data, and the licence inventory including document preview libraries and any OnlyOffice components actually redistributed.
- [ ] **VS.3** On the exact candidate: green hosted Windows checks, both contract verifiers, native journeys on a fresh profile including the composite Manager, Files, Knowledge and Labs journey, the interactive keyboard gate, and accessibility across all shipped routes (keyboard, focus, NVDA, contrast, reduced motion, EN/VI, Light/Dark at four widths).
- [ ] **VS.4** Upgrade the R1 preview profile through the full migration chain to the final schema. Exact reports, evidence, revisions and citations reopen. Verify backup and restore, restored schedules paused, rollback by restoring the previous binary and its matching profile snapshot, and refusal of a newer schema.
- [ ] **VS.5** Record the owner's release approval.
- [ ] **VS.6** Follow the [Git workflow](AGENTS.md#git-workflow): open the release PR from `dev/v1.0.0` and verify its merge tree matches the tested candidate before authorizing the squash into `release: v1.0.0`, verify that its sole parent is the recorded `main` tip **and that its tree hash equals the tested candidate's tree hash**, then tag `v1.0.0`.

## E1. Product research

- [x] **E1** Recorded product research and routed selected changes.
  - [CLI quota readiness](docs/research/cli-quota-readiness.md) goes to X1.5 as read-only display, with an optional O1.4 dev helper. Notifications and continuation are an S1 follow-on.
  - [AICoworker evaluation](docs/research/aicoworker.md) adds exact Wiki citations and insufficient-evidence handling to W1.2.
