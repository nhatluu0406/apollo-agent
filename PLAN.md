# Apollo v1.0.0 implementation plan

Status on `dev/v1.0.0`: R0.1, D1.0–D1.2, O1.0–O1.2a, O1.3 and O1.5 are accepted. **Next: D1.3a.1 native Windows J0–J6 verification and Desktop closeout.** The stable scope requires the live CLI and OpenAI gates. The [design coverage map](docs/v1-design-coverage.md) traces Claude's product design to this plan. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines ownership.

## Scope and non-goals

The first workflow runs on Windows without a GUI. A person submits one goal, Apollo compares two registered Markdown revisions, and the runtime produces a versioned internal report with independent checks. The normal case has zero decisions. An incomplete case asks once for a required source from existing grants. Apollo supports two execution modes: installed CLI agents and configured cloud APIs. The portable release targets Desktop Core, the three CLI agents in X1, and at least one qualified cloud API. OpenAI is the first cloud target, with Gemini and DeepSeek explicitly planned. The [coverage map](docs/v1-design-coverage.md#remaining-product-decisions) records release decisions for the additional providers and features.

## Tracking

The checklists below are the release progress record. Use the subtask ID in handoffs, review notes and implementation PRs. Check a subtask after its verifier passes and Codex accepts the candidate, or after its decision is recorded with a link. A stage passes when the required and selected subtasks and the stage gate pass. Record deferred scope and blocked dependencies without marking those implementation steps complete.

### Handoff and closeout

1. The implementing agent commits its candidate and records the SHA, exact verifier results and any blocker in `state/reports/<agent>.md`. Cursor Composer invokes Cursor Grok 4.7 as a read-only reviewer of that exact commit before handoff, unless the brief names another reviewer. Give Grok the base SHA, diff, acceptance criteria and focused verification commands. Grok records its verdict, findings and evidence in `state/reports/grok.md`. Composer addresses in-scope blockers and gets the revised SHA reviewed before handing it to Codex. If review is unavailable, record the blocker and actual evidence. When a brief calls for Agy Gemini, use the [Gemini review script](AGENTS.md#work-in-this-repository).
2. Send one short handoff with the final SHA, implementation and review report paths, and any open blockers. Codex checks the required evidence and unresolved findings and decides acceptance. Rerun targeted checks when the evidence is incomplete, a finding is disputed or the risk warrants it.
3. After each accepted subtask, add the result to `PLAN.md`, keep binding decisions in the relevant contract or docs, and update the current checkpoint. The coordinator clears superseded task briefs, reports, debug logs and disposable fixtures after confirming that their needed evidence is recorded. Retain active evidence, reusable fixtures and research. Keep disposable reports and debug data out of Git.
4. At stage close, use one checked parent item for a completed group of nested subtasks. Summarize the outcomes, accepted SHAs, verifier evidence and unresolved limits in short bullets. Keep child IDs where needed to trace a contract. Open work retains one checkbox per independently verifiable handoff. Review the exact staged paths for scratch output or unrelated files. Refresh the single `artifacts/apollo-v1.0.0/` preview when an accepted stage changes runnable behavior and its smoke gate passes. Preserve its `data/` root. Measure the workspace `target/` and remove generated build output with `cargo clean --target-dir <absolute-workspace-target>` after verification, preview refresh and any active builds are finished. Use `CARGO_INCREMENTAL=0` for full verification runs.

## Preparation and contract review

- [x] **P0.1** Prepare the release branch and validate LeanLoop. Verifier `python scripts/leanloop/doctor.py --strict`.
- [x] **P0.2** Review the [full Claude package](docs/v0-architecture-review.md) and [reference UI](docs/v0-design-review.md). Verifier `node artifacts/apollo-v0/design/apollo-v0/verify-node.js`.
- [x] **P0.3** Draft Core architecture and install project implementation skills. Owns `PLAN.md`, `docs/` and the nine Apollo directories in `.agents/skills/`. Validate skill frontmatter, relative references and LeanLoop invariants.
- [x] **P0.4** Obtain an independent Gemini review of scope, invariants, failure paths, dependency order and skill drift. See [review findings and disposition](docs/core-plan-review.md#pre-c0-plan-review-gemini).
- [x] **P0.5** Rename and sync the project skills. Verifier `python scripts/sync_project_skills.py --check`.

## Core build order

Core stages are high risk and sequential. `apollo-service` and `apollo-cli` are the planned Cargo package names. Within a stage, later subtasks depend on earlier ones unless their evidence is independent.

### C0. Freeze the Core contract

After P0.4. Owns `contracts/v1/` and the architecture decisions in `docs/`.

- [x] **C0.1** Record the shared data-root rules, Windows profile lock, protected discovery, instance-bound loopback TLS and authentication. Define status, capability negotiation and bounded reconnect behavior. See the [accepted runtime bootstrap contract](contracts/v1/runtime-bootstrap.md).
- [x] **C0.2** Define identity, admission, revocation replay, state transitions, event cursors, Stop and retry in the [run contract](contracts/v1/runs.md).
- [x] **C0.3** Define grants, decisions, verified reports and crash recovery in the [outcome contract](contracts/v1/outcomes.md).
- [x] **C0.4** Define the [API and CLI](contracts/v1/api-cli.md), schemas and examples. Verifier `python scripts/verify_core_contracts.py`.
- [x] **C0.5** Freeze the [v1 contracts](contracts/v1/) at `1182870`. The contract verifier passed 23 valid and 9 rejected examples.

### C1. Runtime boot

- [x] **C1.1** Create the Rust workspace and verify frozen payload round-trips with `contract_examples`.
- [x] **C1.2** Implement runtime startup, profile locking, SQLite migrations, protected discovery and authenticated loopback HTTPS. The [Windows acceptance matrix](contracts/v1/runtime-bootstrap.md#c1-windows-acceptance-matrix) passed 13 tests in each build profile and 39 across the workspace at `aafd948`. The [two-account runbook](docs/windows-cross-user-verification.md) remains optional.
- [x] **C1.3** Verify CLI status, capabilities, shutdown and restart. Publish the `aafd948` Windows preview at `artifacts/apollo-v1.0.0/` after smoke testing from a separate working directory. Preserve the existing `data/` root and complete the C1 workspace cleanup.

### C2. Durable runs

After C1. Owns admission, run state, events, journal and the corresponding CLI commands.

- [x] **C2.1** Qualify atomic submission, receipt replay and zero automatic mutation resends.
- [x] **C2.2** Qualify consistent snapshots, ordered watch and cursor recovery.
- [x] **C2.3** Qualify Stop, restart recovery and explicit retry with exact historical attempts.
- [x] **C2.4** Qualify all six CLI run commands with `cargo test -p apollo-service --test run_lifecycle`. Accepted at `e36787a` with 80 Windows workspace tests and a portable preview smoke.

### C3. Scoped comparison and one decision

After C2. Owns source pins, comparison, decisions, verified publication and exact reads.

- [x] **C3.1** Qualify Windows source scope, immutable revision pins and live grant checks with `source_resolution`.
- [x] **C3.2** Qualify ordered comparison, zero decisions for two inputs and same-run continuation after one missing-source decision.
- [x] **C3.3** Qualify independent report verification, no-replace publication and the Stop and grant cutoff at receipt commit.
- [x] **C3.4** Qualify CLI decisions and exact report and evidence reopening with `cargo test -p apollo-service --test comparison_workflow`. Accepted at `3c5fc8c` with 107 Windows workspace tests and a portable preview smoke.

### C4. Crash recovery and headless acceptance

After C3. Owns fault injection, the actual CLI/service fixture harness and Windows CI.

- [x] **C4.1** Qualify abrupt termination, Stop ordering, retained evidence and blocked retry on ambiguous ownership with `effect_recovery`.
- [x] **C4.2** Qualify headless CLI submission, one necessary decision, Stop, restart, exact reopening and replay without duplicate attempts or reports with `headless_core`.
- [x] **C4.3** Qualify `0d923f3` with 116 local Windows workspace tests and a portable release smoke. The [first hosted Windows run](https://github.com/nhatluu0406/apollo-agent/actions/runs/49607877383/job/152768749768) failed LeanLoop doctor on checkout line endings. `e94c260` corrects the manifests for LF checkouts.
- [x] **C4.4** Qualify atomic discovery replacement under concurrent readers. The full [Core Windows gate](https://github.com/nhatluu0406/apollo-agent/actions/runs/49771239410/job/153330264399) passed at `e9e1fdf`, including all four Matrix 9 tests.

### C5. Cloud API qualification

After C4. High risk, sequential by provider. The service owns cloud calls and credentials, and the runtime verifies and publishes the result. An explicit selection determines the adapter, model and destination for the run. Provider availability and credentials are scoped to their respective connections.

C5.4 and C5.5 are follow-on work under R0.1. C5.6 in v1.0.0 exposes the qualified OpenAI connection.

Reuse one cloud execution path for scoped input, credentials, timeouts, cancellation, diagnostics, usage and verified outcomes. When the second provider lands, extract proven shared behavior from the OpenAI path. Reuse protocol code where the actual API contract is compatible. Add a focused adapter only for demonstrated request, response, authentication or capability differences. Provider-specific gates apply the same contract verifier with the provider's fixtures and live evidence.

- [x] **C5.1** Select OpenAI Responses with pinned `gpt-5.4-mini-2026-03-17` for offline qualification. The [provider decision](docs/openai-provider-decision.md) and four `provider_fixture` tests were accepted at `44ce93f`. Destination approval and live qualification remain in C5.3. Host-tool adapters wait for X1.
- [x] **C5.2** Qualify the service-owned OpenAI Responses adapter through loopback replay. Accepted at `2162dd1` with seven `provider_adapter` tests and 26 comparison and recovery tests. Covers scoped input, exact evidence, failure without publication, redaction, CLI Stop and request teardown. The deterministic workflow remains the default.
- [x] **C5.3a** Qualify the service-owned OpenAI HTTPS transport and [run-scoped DPAPI credentials](docs/openai-provider-decision.md#9-c53a-transport-and-credential-decision). Accepted offline at `14cdc7f` with 10 HTTPS replay and 18 admission/dispatch tests on Windows. Covers TLS identity, bounded requests, redaction, Stop, zero outbound connections on denial and usage reconciliation. An existing OpenAI profile below 16 is refused before admission, and at 16 the reservation and request limits agree.
- [ ] **C5.3** The [Windows smoke harness](docs/openai-windows-smoke.md) passed offline acceptance at `6e0399e`, including one TLS replay request and reopening the same receipt, report and both source evidence objects after restart. After owner approval, run the opt-in smoke through the release service and CLI with synthetic inputs. Record the endpoint, model/version, exact report and evidence, independent checks and redacted diagnostics. Keep the default workspace gate offline. X1 can proceed from C5.2.
- [ ] **C5.4** Qualify the Gemini cloud API following C5.3. Review the supported endpoint, model, output capabilities and usage semantics for its intended workflow. Verify offline replay, missing credentials, quota failure, Stop and result checks through service and CLI before an approved synthetic smoke.
- [ ] **C5.5** Qualify the DeepSeek cloud API following C5.3, with its own endpoint, model, output capability and usage review and service/CLI replay. Verify provider failure, budget handling, Stop and result checks before an approved synthetic smoke. Provide the service capability required by M1 if DeepSeek is selected for Manager or Writer.
- **C5.6** Expose the qualified OpenAI connection after D1 and C5.3.
  - [ ] **C5.6a** Qualify service and CLI connection setup, credential custody, model selection and destination/readiness state. Resolve desktop screen gap G11 through a qualified read or readiness projection before enabling controls that display existing destination approval. Verify approval and revocation, including restart, without exposing credentials.
  - [ ] **C5.6b** Verify native setup and selection, missing credentials, usage and CLI/Desktop parity for the exact attempt and result.

### C6. Provisioning and execution selection

After X1.1. These headless prerequisites share Core contracts and migration ownership. Complete them before attempting live CLI or cloud runs.

- [x] **C6.1** Qualify scoped project and source provisioning, revocation, exact evidence reopening, and v5-to-v6 profile upgrade with `project_provisioning`. Accepted at `ec7d4b8` with 137 local Windows workspace tests.
- [x] **C6.2** Qualify offline CLI/API execution selection, v1.0 compatibility, atomic dispatch and Stop, usage caps and recovery, and exact evidence reopening. Accepted at `803a1a7` with 179 Windows workspace tests, including `execution_remediation`. Live adapters qualify in X1 and C5.

## Remaining delivery order

1. **D1.2 → D1.3** qualify native input, build the first-project and goal journey, then connect Chat, Inbox, exact result views and History. Complete O1.1 before D1.2a.2. Qualify bounded local logs in O1.2a before D1.2a.3, then complete O1.3 before the D1.2c.3 preview. Budget one tooling slot for O1.5 after preview acceptance. D1.3 verifies the full deterministic flow and the release executable.
2. **X1.3a–X1.3b → X1.4a–X1.4b** complete offline CLI work. All three live CLI gates feed X1.5. C5.3 feeds C5.6. Keep each dependent capability gated until accepted.
3. **W1.1–W1.2 → S1.1–S1.3** qualify headless Wiki and schedules with deterministic fixtures, independently of live provider gates and Desktop UI. The [R0.1 scope](docs/v1-design-coverage.md#remaining-product-decisions) identifies follow-on features.
4. **R1.0 → R1.1 → R1.2** implement portable profile recovery and packaging, verify a fresh standard-user ZIP launch locally, then qualify the exact hosted Windows release candidate. Serialize all migration and shared contract changes.

Run the deferred C5.3 smoke when the owner approves the destination, synthetic inputs and spend and the credential is available. Finish X1.2 live qualification when its independent prerequisites are met. These checks gate their provider surfaces and release eligibility.
Codex grants one writer slot per shared surface. Each brief records the accepted base SHA and exact files. Rebase and verify on the preceding accepted change before editing the same boundary. Assign a schema version only when a migration is needed.

| Shared surface | Write order |
| --- | --- |
| Shared API, schemas and examples | Give D1.2b.1 priority when ready. W1 → S1 publish in dependency order using available slots. Slot C5.6a when its live gate passes. Optional O1.2b stays outside the default queue |
| Runtime store and migrations | X1.3b → X1.4b → W1.2 → S1.2 for slices that change the store. Reserve a slot after X1.4b for C5.6a if it needs a store change. R1.0a verifies the release store layout |
| Profile layout and diagnostics preference | O1.2a.2 owns the existing-store initialization marker and bootstrap/Desktop layout amendments. O1.3 owns support copy and Settings behavior. R1.0a verifies preference preservation in backup and restore |


- [x] **R0.1** Accept the [v1.0.0 navigation and release scope](docs/v1-design-coverage.md#remaining-product-decisions). Windows baseline `157cc44` passed 215 workspace tests, both contract verifiers, OpenAI offline replay and the portable CLI smoke from an external working directory.

### Agent assignments

Codex Sol 6.2 owns scope, assignment, independent verification and acceptance. Assigned agents own implementation and corrective commits. Execute and verify one named subtask at a time. Record the tool and model in each brief and handoff.

Use Cursor Composer with Cursor Grok 4.7 for bounded implementation against an accepted contract. Composer invokes Grok for read-only review of the exact final SHA. Grok 4.6 can inspect fixtures and logs. Assign Claude Code Sonnet to cohesive native journeys and UI implementation where authority and data boundaries are already defined. Assign Claude Code Opus to design or implement critical boundaries involving authority, secret handling, containment, migrations or ambiguous recovery. Once those boundaries are qualified, Composer can take the remaining wiring and tests. If the required reasoning or environment is unavailable, keep the subtask open and continue eligible work in order.

| Subtasks | Difficulty and principal risk | Proposed lead and review |
| --- | --- | --- |
| C5.3 | Medium execution, high-impact live action | Cursor Composer prepares the smoke and invokes Grok 4.7 for offline review. Composer records live Windows evidence after owner approval. Codex accepts the result |
| M1.0 | Follow-on product decision. Delegated authority and spend | Codex with the owner. A scoped implementation brief follows the recorded decision |
| D1.2a.1 | High. Ambiguous Windows system-menu stall at the native event loop and IPC boundary | Claude Code Opus leads diagnosis and the native fix. Codex reviews the focused reproducer and contract impact |
| O1.1, O1.2a.2 | Medium to high. Repeatable Windows sessions and bounded logging | Cursor Composer with Grok 4.7 implements and verifies against the accepted design. Send unresolved compatibility or redaction choices to Opus |
| D1.2c.3 | Medium. Repeatable staged Windows verification | Cursor Composer runs the portable smoke and invokes Grok 4.7 to check the evidence. Codex accepts the gate before preview refresh |
| O1.5 | Medium tooling work, high if a hang reaches production teardown or lock custody | Cursor Composer measures and improves test tooling and fixtures. Grok 4.7 checks coverage and failure handling on the final SHA. Route a demonstrated production lifecycle defect to Opus as a separate task |
| D1.2a.2a | High leverage. Shared visual system, navigation and first-run experience | Claude Code Opus leads the production shell and J0. Codex accepts the WebView2 journey and visual baseline against the Claude design reference |
| D1.2a.2b–D1.2a.3, D1.2b.2–D1.2b.3, D1.2c.2 | Medium to high. Native journeys over the accepted visual and bridge contracts | Claude Code Sonnet leads. While Agy quota is unavailable, Sonnet prepares the exact-SHA brief for the owner to relay to Grok 4.7 and addresses findings before Codex acceptance. Send changes to authority, intent custody or containment to Opus |
| D1.2b.1 | Medium. Bounded protocol parity | Claude Code Sonnet leads and invokes focused Agy review on the final SHA. Codex accepts the evidence |
| D1.2c.1 | High. Untrusted Markdown and exact, revocable content | Claude Code Opus owns the result renderer and its scope boundary. Codex checks the native evidence |
| X1.5b, C5.6b, W1.3, S1.4 | Medium to high. Native UX over qualified contracts | Claude Code Sonnet leads. Opus reviews new authority or credential boundaries. Require WebView2 evidence |
| X1.2 live, X1.3a–X1.3c, X1.4a–X1.4c | Very high. Per-CLI controls, account identity and whole-tree Stop and recovery | Cursor Grok 4.7 inventories capabilities and failure cases. Claude Code Opus owns unresolved adapter boundaries. Cursor Composer with Grok 4.7 takes bounded wiring and offline fixtures. Live verification requires the relevant account and approval |
| C5.4–C5.5, C5.6a, X1.5a | Medium to high. Provider semantics, spend and credential custody | Claude Code Opus takes new authentication, authority or accounting boundaries. Cursor Composer with Grok 4.7 qualifies service and CLI behavior against accepted boundaries |
| M1.1, F1.2, W1.1–W1.2, S1.1–S1.2 | High to very high. Delegation, file writes, historical evidence and unattended execution | Claude Code Opus takes shared invariants and unresolved failure paths. Cursor Composer with Grok 4.7 implements bounded slices after review |
| D1.3a.1, D1.3b | Medium execution, high release impact. Native journey quality | Claude Code Sonnet runs the Windows matrix, owns scoped UX fixes and invokes focused Agy review. Opus reviews cross-journey visual consistency at D1.3b |
| S1.3, R1.1a–R1.1b | Medium execution, high release impact. Reproducible native and portable verification | Cursor Composer with Grok 4.7 runs the Windows matrix |
| D1.3a.2 | High. Release-binary IPC and WebView2 network isolation | Claude Code Opus leads bounded V11 verification and any required containment remediation |
| R1.0a, R1.0b, R1.2 | High. Backup, restore, rollback and release sign-off | Claude Code Opus owns backup and recovery. Cursor Composer with Grok 4.7 handles packaging. Codex verifies the exact hosted gate and records owner approval |

For a Claude Code Sonnet candidate, the brief may assign Agy Gemini one focused independent verification pass on the exact final SHA. Use the review script and preserve enough Agy quota for X1.3 live qualification. If Agy or its verification environment is unavailable, Codex assigns Grok 4.7 or reviews the relevant evidence directly. Use Claude Code in short scoped sessions. Keep credential values out of briefs and reports. Assess Windows, WebView2 and live-provider evidence in an environment with the relevant access.

### X1. CLI agents

After C5.2 and Core cancellation qualification. High risk, sequential. Codex CLI, Antigravity (`agy`) and Claude Code are v1.0.0 release requirements, as described by the [v0 architecture](artifacts/apollo-v0/docs/apollo-v0/ARCHITECTURE.md) and [agent decisions](artifacts/apollo-v0/docs/apollo-v0/DECISIONS.md). The service owns execution and policy. The CLI and Desktop share the agent and run contracts. Full Manager routing, provider fallback, Labs, skill installation and MCP have separate scope and acceptance decisions.

- [x] **X1.1** Accept the [shared CLI/cloud execution contract](contracts/v1/execution.md) after [independent review](docs/core-plan-review.md#x11-contract-review-opus-and-coordinator). Candidate `e834f30` passed the Core and execution schema verifiers (23/9 and 22/19), 9 legacy and 14 projection checks, and the Core Rust round-trip. C6.2, C5.3a and X1.2–X1.4 own the deferred runtime acceptance cases.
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
- **D1.2** Deliver a runnable Desktop development build for the [Desktop Core journeys](docs/desktop-screen-contract.md#5-acceptance-journeys).
  - **D1.2a** Qualify native input, then deliver the first project and first goal.
    - [x] **D1.2a.1** Resolve the bare Alt/F10 IPC stall. At `8decf47`, Windows workspace 311/311 and the [interactive keyboard gate](docs/desktop-bridge-contract.md#interactive-windows-keyboard-gate) 7/7 passed on WebView2 `159.0.4402.55`.
    - **D1.2a.2** Establish the shared shell and Welcome with Opus, then extend the accepted UI into Settings with Sonnet.
      - [x] **D1.2a.2a** Accepted the production shell and setup portion of [J0](docs/desktop-screen-contract.md#j0-fresh-profile-to-first-goal) at `076ae3c`. Native Desktop and CLI matched profile, instance, project and two source IDs. WebView2 captures covered Light/Dark at 720/1024/1180/1280 CSS px with EN/VI samples. Native keyboard journey 14/14 and Windows workspace 313/313 passed.
      - [x] **D1.2a.2b** Accepted Settings General and Runner at `f78d86d`. Verified preference reload and reopen, live System theme, V8 Stop and Start, and the same profile and sources with a new runner instance. Native Settings 4/4, staged journey 32/32 and Windows workspace 317/317 passed.
    - [x] **D1.2a.3** Accepted Home and [J1 submission](docs/desktop-screen-contract.md#j1-zero-decision-success) at `5459a6a`. Staged binaries at `d67372e` submitted both scoped notes in service list order without approval and opened the same attempt as CLI. Native tests verified draft reload, explicit replay of the same intent and exact routing across receipt cleanup. Desktop 85/85 on `5459a6a`, Windows workspace 338/338 on `d67372e`.
  - **D1.2b** Connect Chat, Inbox and run controls after D1.2a.
    - [x] **D1.2b.1** Accepted [terminal Retry snapshot parity](contracts/v1/runs.md#lifecycle-and-stop) at `442cc07`. Service and CLI verified v1.0 and v1.1 projections, receipt or explicit null, no new attempt on terminal rejection, and unchanged same-key replay. Windows workspace 342/342 and offline Codex CLI fixture 1/1 passed.
    - [x] **D1.2b.2** Accepted shared Chat and Inbox decisions and verified outcomes at `70a2a71`. J1 and J2 covered exact IDs, five checks, stale answers, denial, expiry, revocation and focus. Windows workspace 348/348 and staged CLI parity passed. Grok 4.7 reviewed the final SHA.
    - [x] **D1.2b.3** Accepted Stop, explicit Retry and reconnect at `651834e`. J3 and J5 verified attempt lineage, blocked Retry, cursor recovery and no automatic resubmit. Windows workspace 355/355 and staged CLI parity passed. Lost responses and unresolved effects used native fixtures.
  - **D1.2c** Connect exact results and History, then qualify the development preview.
    - [x] **D1.2c.1** Accepted exact report and evidence routes at `62fff6b` with 359 Windows workspace tests and staged J1/J4/J6. Verified inert Markdown, citation line focus, CLI byte and digest parity after reopening, and eviction of displayed bytes and in-flight reads when a refresh observes CLI revocation.
    - [x] **D1.2c.2** Accepted paged History, loaded-page search and the command palette at `f9110a3` with 368 Windows workspace tests. Verified exact attempt links, revocation and stale-read eviction, and omission of Stop while a request is in flight. Staged J4/J6 passed at `2a0eeaf`.
    - [x] **D1.2c.3** Accepted portable preview build `43f2ad7` on WebView2 `159.0.4402.55`. J0/J1 passed from another working directory with CLI parity, exact report and cited evidence, zero run decisions, and diagnostics Off/On read-back. Reused the workspace gate from `69424cc` with identical product source. Refreshed `artifacts/apollo-v1.0.0/` after verifying both binary hashes and kept its sibling `data/` root.
- **D1.3** Qualify native Windows WebView2 on disposable profiles.
  - **D1.3a** Verify end-to-end parity and the release executable.
    - [ ] **D1.3a.1** Run J0–J6 end to end. Record approval counts, recovery and exact CLI/Desktop IDs and digests after restart. Close the [V4 mismatch detail gap](docs/desktop-bridge-contract.md#25-attach) and verify the production UI keeps Start unavailable for unresolved Stop. Compare each in-scope journey against the Claude design using the [Desktop acceptance criteria](docs/v1-design-coverage.md#desktop-acceptance). Resolve the [settled-attempt event history gap](docs/desktop-screen-contract.md#46-run-details-report-and-evidence-runsrunid-reportrefid-evidencerefid) before Desktop release acceptance. Investigate the intermittent WebView test callback JSON EOF in the native History journey and record the bounded reproducer or the remaining evidence gap.
    - [ ] **D1.3a.2** Exercise IPC through the release Desktop executable and repeat V11 on its supported WebView2 Runtime, including observable TCP and DNS behavior with disposable fixtures. Record the Runtime version and repeat V11 when it changes. Qualify the network boundary before release because the Chromium flag has no supported compatibility guarantee.
  - [ ] **D1.3b** Verify keyboard and focus return, including real Ctrl+K, NVDA reading order and decision activation during background refresh, reduced motion, contrast and Light/Dark at 720/1024/1180/1280 CSS px. Verify visible runner status text at 720 px, EN/VI copy, locale-aware dates and native Telex/VNI in goal entry, History search and the palette without premature actions. Record owner review of the Vietnamese permission copy and rerun any impacted D1.3 checks after fixes.

### O1. Development workspace and local diagnostics

Sequence with D1 as listed above. The [development and diagnostics proposal](docs/development-diagnostics.md) records the current gaps, design choices and failure cases. Keep support data local and preserve the API/CLI output and portable storage boundaries.

- [x] **O1.0** Reviewed scope, sequencing, development sessions and diagnostics with Opus. Recorded the [decisions](docs/development-diagnostics.md#o10-review-decisions).
- [x] **O1.1** Accepted the [stage-only Windows dev workflow](docs/windows-dev-session-runbook.md) at `df47dac`. Verified Desktop reopen with stable CLI profile and instance, CLI relink while the staged runner served, session isolation, scoped shutdown and no write through a reparse ancestor.
- **O1.2a** Qualify separate bounded Desktop and runner logs and a shared profile preference.
  - [x] **O1.2a.1** Accepted the [writer and preference design](docs/development-diagnostics.md#o12a1-writer-and-preference-design) with Windows verification conditions.
  - [x] **O1.2a.2** Accepted bounded local JSONL writers at `289a1e4`. Verified exact preference read-back, Off/On without backfill, lock custody during stalled I/O on local NTFS, unsafe-path refusal, rotation, and staged runner/Desktop redaction. Windows workspace and NTFS probes passed on the production parent `5db93a3`. The final test-only change passed the focused read-back and preference gates. CLI stdout and mutation no-replay passed. Windows CI explicitly selects the offline Codex fixture test. Directory and file symlink probes were skipped on the local host.
- **O1.2b** Follow-on candidate. Revisit optional request-ID correlation if O1.2a/O1.3 cannot distinguish concurrent failures. Review compatibility and no-replay after D1.2b.1 before granting an API change slot.
- [x] **O1.3** Accepted Settings logging control and redacted support summaries at `69424cc`. Native diagnostics 4/4 and Windows workspace 375/375 passed. Verified persistent read-back, stale-read ordering, canaries and CLI output semantics. Pre-window clipboard delivery was checked manually in the foreground on `f020550`. Repeat portable release triage in R1.1a.
- [ ] **O1.4** Optional, outside the release gate. Qualify a one-shot, read-only dev quota helper for Antigravity, then add Codex after its local integration is qualified. Use fixtures for unsupported versions, sign-in, missing data, quota windows and timeouts. Verify zero model calls and redacted output.
- [x] **O1.5** Accepted [Windows verification tooling](docs/windows-verification-latency.md) at `96768af`. The warm offline OpenAI harness takes about one second using synthetic fixtures. Verified x12 deadlines, owned process cleanup and recovery on a fresh profile. The final serial workspace rerun passed 376/376. Carry the first-run History callback EOF into D1.3a.1. Whole-workspace speedup, cold timing and the cause of the earlier x12 stall remain unestablished. Retain one build job, existing test coverage and the separate interactive gate.

### M1. Manager and delegation

Follow-on after v1.0.0 and X1. High risk. Claude's default proposal is DeepSeek for Manager and Writer. Qualify a bounded delegation path before considering concurrency or fallback.

- [ ] **M1.0** Review the bounded Manager scope with the owner. Draft an executable fixture for one goal with two ordered agent steps, inherited grants, bounded spend, cancellation and one checked outcome with linked receipts. Verify that the proposed plan cannot widen scope or change destination. Record the selected adapter and destination.
- [ ] **M1.1** After M1.0 approval, qualify the two-step Manager fixture through service and CLI. Verify direct selection, one durable exception decision and Stop/restart without duplicate effects.
- [ ] **M1.2** After M1.1, verify one native Manager journey with the shared result, parent/child evidence and visible decision state.

### F1. Project Files and follow-ups

Follow-on after v1.0.0 and D1.0a. Sequential ownership of scoped file reads and writes. D1 already opens exact run artifacts.

- [ ] **F1.1** Qualify authorized project tree/read through service and CLI with exact revision references.
- [ ] **F1.2** Qualify Markdown edits, optimistic conflicts, preservation of originals and explicit export. Verify a follow-up uses the selected revision and creates a new checked output version.
- [ ] **F1.3** After the corresponding service gates, qualify native browsing, editing and revision-aware follow-up. Office/PDF and OnlyOffice have separate release decisions.

### W1. Wiki

Headless design can start after O1.0. W1.2 takes its store slot after X1.3b and X1.4b and uses deterministic fixtures. High risk, sequential wire/migration ownership. Use F1's file contract if general file editing or external reconciliation is selected.

- [ ] **W1.1** Define scoped Markdown ownership, source and evidence retention pins, optimistic external-edit checks and restore semantics.
- **W1.2** Qualify headless Wiki after W1.1.
  - [ ] **W1.2a** Verify scoped ingest, query and audit through service and CLI, with exact citations and cross-project denial.
  - [ ] **W1.2b** Verify conflict detection, protection of user-authored edits, restart and restore-as-new. Reopen an old revision with its original citations.
- [ ] **W1.3** Follow-on. Integrate native Wiki after W1.2 and the Desktop Core gate. Verify exact topic revisions and citations, conflict recovery and restore-as-new in WebView2.

### S1. Schedules

Design after W1.1. S1.2 takes its store slot after W1.2. High risk, sequential wire/migration ownership. Qualify a deterministic scheduled goal first, then enable scheduled Wiki audit against the accepted W1.2 operations.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- **S1.2** Qualify deterministic scheduling after S1.1.
  - [ ] **S1.2a** Verify occurrence timing and claims with a fake clock, including overlap, DST, missed work, duplicate ticks and restart during claim/dispatch.
  - [ ] **S1.2b** Verify unattended authority and lifecycle, including unexpected decisions, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.
- [ ] **S1.4** Follow-on. Integrate Agenda and Home catch-up after S1.3 and D1. Verify runner status, Pause/Resume versus Stop of an occurrence, missed-run behavior and exact occurrence links in WebView2.

### R1. Release

After D1, X1, live OpenAI acceptance (C5.3), C5.6, headless Wiki and schedules, and the [R0.1 scope](docs/v1-design-coverage.md#remaining-product-decisions). High risk. Deliver one portable ZIP for the selected Windows target with runnable binaries and an explicit launch entry point. First launch initializes the profile in the sibling `data/` directory. Document supported external CLI versions, sign-in prerequisites and cloud connection setup.

- **R1.0** Prepare portable packaging and recovery.
  - [ ] **R1.0a** Agree and qualify consistent backup/restore excluding diagnostics logs, with exact evidence, credential handling, paused schedules and newer-schema refusal on disposable profiles.
  - [ ] **R1.0b** Build and inspect a portable ZIP with the qualified launcher and WebView2 prerequisite guidance. Verify package contents, version consistency and absence of profile data.
- **R1.1** Rehearse the extracted release candidate as a standard Windows user.
  - [ ] **R1.1a** Verify clean launch from another cwd, the shared sibling `data/` root, a first verified result, missing WebView2 and absence of Installed Apps registration, startup entries, Windows service or separate profile. Verify local diagnostics and redaction in the portable bundle (O1.3). On a disposable Windows host, exercise actual HKCU/HKLM WebView2 policy against the packaged executable and verify typed refusal with no runner start or writes outside the profile.
  - [ ] **R1.1b** Verify binary replacement, backup/restore and rollback across schema versions. Compare exact evidence and diagnostics and confirm restored schedules stay paused.
- [ ] **R1.2** Record green hosted Windows checks including both contract verifiers and compile-only keyboard lint, plus a passing [interactive keyboard gate](docs/desktop-bridge-contract.md#interactive-windows-keyboard-gate) for the exact candidate, and review licenses for redistributed dependencies, fonts and assets. Confirm the stable scope with the owner. Follow the [Git workflow](AGENTS.md#git-workflow) to verify the one-commit squash and tag the release commit.

### E1. Product research

- [x] **E1.1** [CLI quota readiness](docs/research/cli-quota-readiness.md). Carry read-only quota into X1.5 and add an optional dev helper. Defer notifications and quota-aware continuation to an S1 follow-on.
- [x] **E1.2** [AICoworker evaluation](docs/research/aicoworker.md). Carry exact Wiki citations and insufficient-evidence handling into W1.2.
