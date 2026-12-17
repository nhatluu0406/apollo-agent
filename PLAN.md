# Apollo v1.0.0 implementation plan

Status: R0.1, the pre-Desktop Windows baseline and D1.0–D1.0a are accepted on `dev/v1.0.0`. D1.1 is next. C6, X1.1, X1.2 offline and the C5.3 offline harness are accepted. C5.3 live is deferred pending owner approval and a local credential. The live Codex CLI gate remains open. The [design coverage map](docs/v1-design-coverage.md) traces Claude's product design to this plan. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines ownership.

## Scope and non-goals

The first workflow runs on Windows without a GUI. A person submits one goal, Apollo compares two registered Markdown revisions, and the runtime produces a versioned internal report with independent checks. The normal case has zero decisions. An incomplete case asks once for a required source from existing grants. Apollo supports two execution modes: installed CLI agents and configured cloud APIs. The portable release targets Desktop Core, the three CLI agents in X1, and at least one qualified cloud API. OpenAI is the first cloud target, with Gemini and DeepSeek explicitly planned. The [coverage map](docs/v1-design-coverage.md#remaining-product-decisions) records release decisions for the additional providers and features.

## Tracking

The checklists below are the release progress record. Use the subtask ID in handoffs, review notes and implementation PRs. Check a subtask after its verifier passes and Codex accepts the candidate, or after its decision is recorded with a link. A stage passes when the required and selected subtasks and the stage gate pass. Record deferred scope and blocked dependencies without marking those implementation steps complete.

### Handoff and closeout

1. The implementing agent commits its candidate and records the SHA, exact verifier results and any blocker in `state/reports/<agent>.md`. Cursor Composer invokes Cursor Grok 4.7 as a read-only reviewer of that exact commit before handoff, unless the brief names another reviewer. Give Grok the base SHA, diff, acceptance criteria and focused verification commands. Grok records its verdict, findings and evidence in `state/reports/grok.md`. Composer addresses in-scope blockers and gets the revised SHA reviewed before handing it to Codex. If review is unavailable, record the blocker and actual evidence. When a brief calls for Agy Gemini, use the [Gemini review script](AGENTS.md#work-in-this-repository).
2. Send one short handoff with the final SHA, implementation and review report paths, and any open blockers. Codex checks the required evidence and unresolved findings and decides acceptance. Rerun targeted checks when the evidence is incomplete, a finding is disputed or the risk warrants it.
3. After each accepted subtask, add the result to `PLAN.md`, keep binding decisions in the relevant contract or docs, and update the current checkpoint. The coordinator clears superseded task briefs, reports, debug logs and disposable fixtures after confirming that their needed evidence is recorded. Retain active evidence, reusable fixtures and research. Keep disposable reports and debug data out of Git.
4. At stage close, condense the completed steps in the style of C1 and C2. Keep the accepted SHA, verifier and unresolved limits visible. Review the exact staged paths for scratch output or unrelated files. Refresh the single `artifacts/apollo-v1.0.0/` preview when an accepted stage changes runnable behavior and its smoke gate passes. Preserve its `data/` root. Measure the workspace `target/` and remove generated build output with `cargo clean --target-dir <absolute-workspace-target>` after verification, preview refresh and any active builds are finished. Use `CARGO_INCREMENTAL=0` for full verification runs.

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
- [x] **C1.2** Implement runtime startup, profile locking, SQLite migrations, protected discovery and authenticated loopback HTTPS. The [Windows acceptance matrix](contracts/v1/runtime-bootstrap.md#c1-windows-acceptance-matrix) passed 13 tests in each build profile and 39 across the workspace at `aafd948`. The [two-account runbook](docs/c1-windows-verification.md) remains optional.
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

- [x] **C5.1** Select OpenAI Responses with pinned `gpt-5.4-mini-2026-03-17` for offline qualification. The [provider decision](docs/c5-provider-decision.md) and four `provider_fixture` tests were accepted at `44ce93f`. Destination approval and live qualification remain in C5.3. Host-tool adapters wait for X1.
- [x] **C5.2** Qualify the service-owned OpenAI Responses adapter through loopback replay. Accepted at `2162dd1` with seven `provider_adapter` tests and 26 comparison and recovery tests. Covers scoped input, exact evidence, failure without publication, redaction, CLI Stop and request teardown. The deterministic workflow remains the default.
- [x] **C5.3a** Qualify the service-owned OpenAI HTTPS transport and [run-scoped DPAPI credentials](docs/c5-provider-decision.md#9-c53a-transport-and-credential-decision). Accepted offline at `14cdc7f` with 10 HTTPS replay and 18 admission/dispatch tests on Windows. Covers TLS identity, bounded requests, redaction, Stop, zero outbound connections on denial and usage reconciliation. An existing OpenAI profile below 16 is refused before admission, and at 16 the reservation and request limits agree.
- [ ] **C5.3** The [Windows smoke harness](docs/openai-windows-smoke.md) passed offline acceptance at `6e0399e`, including one TLS replay request and reopening the same receipt, report and both source evidence objects after restart. After owner approval, run the opt-in smoke through the release service and CLI with synthetic inputs. Record the endpoint, model/version, exact report and evidence, independent checks and redacted diagnostics. Keep the default workspace gate offline. X1 can proceed from C5.2.
- [ ] **C5.4** Qualify the Gemini cloud API following C5.3. Review the supported endpoint, model, output capabilities and usage semantics for its intended workflow. Verify offline replay, missing credentials, quota failure, Stop and result checks through service and CLI before an approved synthetic smoke.
- [ ] **C5.5** Qualify the DeepSeek cloud API following C5.3, with its own endpoint, model, output capability and usage review and service/CLI replay. Verify provider failure, budget handling, Stop and result checks before an approved synthetic smoke. Provide the service capability required by M1 if DeepSeek is selected for Manager or Writer.
- [ ] **C5.6** After D1 and the selected cloud gates, expose the qualified cloud connections alongside CLI agents. Verify connection and model selection, clear missing-credential and unavailable states, selected destination, usage, and exact results shared by Desktop and CLI. Keep credential storage and provider authentication in the service.

### C6. Provisioning and execution selection

After X1.1. These headless prerequisites share Core contracts and migration ownership. Complete them before attempting live CLI or cloud runs.

- [x] **C6.1** Qualify scoped project and source provisioning, revocation, exact evidence reopening, and v5-to-v6 profile upgrade with `project_provisioning`. Accepted at `ec7d4b8` with 137 local Windows workspace tests.
- [x] **C6.2** Qualify offline CLI/API execution selection, v1.0 compatibility, atomic dispatch and Stop, usage caps and recovery, and exact evidence reopening. Accepted at `803a1a7` with 179 Windows workspace tests, including `execution_remediation`. Live adapters qualify in X1 and C5.

## Remaining delivery order

1. **D1.0 → D1.0a → D1.1–D1.3** define the screen contract against the accepted R0.1 scope, qualify the shared reads, and build and verify Desktop Core on the deterministic workflow.
2. **X1.3–X1.5 and C5.6** qualify the remaining CLI adapters, connect the native Agents UI, and expose the OpenAI connection after C5.3. Each UI gate depends on its corresponding adapter acceptance.
3. **W1.1–W1.2 → S1.1–S1.3** qualify headless Wiki and schedules. The [R0.1 scope](docs/v1-design-coverage.md#remaining-product-decisions) identifies follow-on features.
4. **R1.0 → R1.1 → R1.2** implement portable profile recovery and packaging, verify a fresh standard-user ZIP launch locally, then qualify the exact hosted Windows release candidate. Serialize all migration and shared contract changes.

Run the deferred C5.3 smoke when the owner approves the destination, synthetic inputs and spend and the credential is available. Finish X1.2 live qualification when its independent prerequisites are met. These checks gate their provider surfaces and release eligibility.

- [x] **R0.1** Accept the [v1.0.0 navigation and release scope](docs/v1-design-coverage.md#remaining-product-decisions). Windows baseline `157cc44` passed 215 workspace tests, both contract verifiers, OpenAI offline replay and the portable CLI smoke from an external working directory.

### Agent assignments

Codex Sol 6.2 owns scope, assignment, independent verification and acceptance. Assigned agents own implementation and corrective commits. Execute and verify one named subtask at a time. Record the tool and model in each brief and handoff.

Use Cursor Composer for implementation with a fixed contract and executable acceptance criteria. Use Cursor Grok 4.7 for focused read-only review, ambiguous failures and adversarial test cases. Grok 4.6 can inspect fixtures and logs. Use Claude Code Sonnet for screen contracts and cohesive UX work. Reserve Claude Code Opus for unresolved authority, secret handling, containment, migrations and recovery. Once that boundary is agreed, Composer can handle bounded wiring and tests. If the required reasoning or environment is unavailable, keep the subtask open and continue eligible work in order.

| Subtasks | Difficulty and principal risk | Proposed lead and review |
| --- | --- | --- |
| C5.3 | Medium execution, high-impact live action | Cursor Composer prepares the smoke and invokes Grok 4.7 for offline review. Composer records live Windows evidence after owner approval. Codex accepts the result |
| M1.0 | Follow-on product decision. Delegated authority and spend | Codex with the owner. A scoped implementation brief follows the recorded decision |
| D1.0, D1.0a | Medium to high. Screen contract and backwards-compatible shared reads | Claude Code Sonnet owns the screen contract. Cursor Composer implements the bounded reads after contract review |
| D1.1 | High. Native IPC, runner attachment and profile ownership | Claude Code Opus owns the security and lifecycle boundary. Cursor Composer owns bounded launcher and bridge wiring after review |
| D1.2, X1.5, W1.3, S1.4 | Medium to high. Permission states, native journeys and exact links | Cursor Composer integrates the accepted contracts. Claude Code Sonnet handles cohesive UX changes. Require WebView2 evidence |
| X1.2 live, X1.3–X1.4 | Very high. Per-CLI controls, account identity and whole-tree Stop and recovery | Cursor Grok 4.7 inventories capabilities and failure cases. Claude Code Opus owns unresolved adapter boundaries. Cursor Composer implements bounded protocol wiring and fixtures once those controls are agreed |
| C5.4–C5.5, C5.6 | Medium to high. Provider semantics, spend and secure credential entry | Cursor Composer implements against accepted boundaries. Claude Code Opus handles new authentication, authority and accounting decisions. Establish service and CLI evidence before wiring native controls |
| M1.1, F1.1, W1.1–W1.2, S1.1–S1.2 | High to very high. Delegation, file writes, historical evidence and unattended execution | Claude Code Opus owns the shared invariants and unresolved failure paths. Cursor Composer implements bounded slices after review |
| D1.3, S1.3, R1.1 | Medium execution, high release impact. Reproducible native and portable verification | Cursor Composer runs the Windows matrix. Cursor Grok 4.7 diagnoses failures. Claude Code Sonnet handles UX issues that cross journeys |
| R1.0, R1.2 | High. Backup, restore, rollback and release sign-off | Claude Code Opus owns the recovery boundary. Cursor Composer handles packaging and rehearsals. Codex verifies the exact hosted gate and records owner approval |

Reserve Agy Gemini for a focused independent review when a disputed or high-impact finding warrants it, and preserve enough access for X1.3 live qualification. Use Claude Code in short scoped sessions. Claude availability determines scheduling, and the acceptance gates still apply. Keep credential values out of briefs and reports. Assess Windows, WebView2 and live-provider evidence in an environment with the relevant access.

### X1. CLI agents

After C5.2 and Core cancellation qualification. High risk, sequential. Codex CLI, Antigravity (`agy`) and Claude Code are v1.0.0 release requirements, as described by the [v0 architecture](artifacts/apollo-v0/docs/apollo-v0/ARCHITECTURE.md) and [agent decisions](artifacts/apollo-v0/docs/apollo-v0/DECISIONS.md). The service owns execution and policy. The CLI and Desktop share the agent and run contracts. Full Manager routing, provider fallback, Labs, skill installation and MCP have separate scope and acceptance decisions.

- [x] **X1.1** Accept the [shared CLI/cloud execution contract](contracts/v1/execution.md) after [independent review](docs/core-plan-review.md#x11-contract-review-opus-and-coordinator). Candidate `e834f30` passed the Core and execution schema verifiers (23/9 and 22/19), 9 legacy and 14 projection checks, and the Core Rust round-trip. C6.2, C5.3a and X1.2–X1.4 own the deferred runtime acceptance cases.
- **X1.2** Qualify the Codex CLI Coder profile for scoped Markdown comparison through the Apollo service and CLI.
  - [x] **Offline.** Accepted at `08fcece` with 13 `execution_codex_cli` tests and the `x1_2_codex_headless` journey. Covers executable binding, zero-effect denials, bounded Windows tree teardown, unresolved retry protection, output verification, and exact evidence reopening.
  - [ ] **Live.** Prove required controls on the real Codex build, then run an approved synthetic comparison using the configured account and destination. Production readiness stays blocked while required controls are unverified.
- [ ] **X1.3** Qualify the Antigravity (`agy`) Researcher profile using the same scoped comparison and Windows acceptance, with its own protocol, sign-in and usage evidence. Verify exact citations for the two pinned inputs.
- [ ] **X1.4** Qualify the Claude Code Reviewer profile using the same scoped comparison and Windows acceptance, with its own protocol, sign-in and usage evidence. Dedicated role workflows require separate scope and verifiers recorded through R0.1.
- [ ] **X1.5** Connect Agents, direct selection and usage after D1 and X1.2–X1.4. Verify in WebView2 that each profile shows service-reported availability, uses the selected adapter, exposes actual or explicitly estimated/unknown usage, and reopens the same attempt and evidence as the CLI. Exercise disconnected, not signed in, incompatible and quota-blocked cases.

### D1. Desktop Core

After C4 and R0.1. The deterministic Core flow can qualify independently of C5. Exposing the live C5 provider requires C5.3 acceptance. The Agents screen depends on the X1 service and CLI gates. Desktop owns `apps/desktop/` and its screen contract. Shared read API changes must be sequenced with other Core changes.

- [x] **D1.0** Accepted the [Desktop Core screen contract](docs/desktop-screen-contract.md) for the deterministic workflow, including exact attempt routes, authority states and native acceptance journeys.
- [x] **D1.0a** Qualified paged and exact run summaries through the [Core API and CLI](contracts/v1/api-cli.md#operations), including revoked History rows and authorized pending-decision pagination. Windows locked workspace gate passed at `84fd755` (224 tests).
- **D1.1** Implement the [Desktop bridge and runner lifecycle contract](docs/desktop-bridge-contract.md) in order. The design is reviewed. Implementation and verification remain open.
  - [ ] **D1.1a** Qualify authenticated runner shutdown through the service and CLI, including instance binding, no automatic resend, lock release and restart. Run G-S and V1–V2 before Desktop integration.
  - [ ] **D1.1b** Build the portable Tauri shell and per-profile launcher. Verify attach and version mismatch, competing launches, runner survival, and the effective WebView2 data directory from a different working directory and a path with spaces and Vietnamese characters (V4, V7, V9–V10).
  - [ ] **D1.1c** Qualify typed IPC, native picker and intent custody over the shared client. Verify CLI payload parity, reload and containment (V3, V6, V11).
  - [ ] **D1.1d** Connect bounded polling, watch recovery and explicit Stop runner. Verify reconnect and cursor recovery, graceful stop, lock release and explicit Start (V5, V8).
- [ ] **D1.2** Connect the Desktop Core journeys to real service state. Verify zero decisions for two inputs, a shared Chat/Inbox decision when required, Stop, eligible retry, explicit unavailable and recovery states, and exact History/report/evidence links through direct entry, reload and Back. Verify the scoped picker, command palette, sanitized Markdown and scoped links with renderer tests.
- [ ] **D1.3** Qualify native Windows WebView2 on a disposable profile. Compare CLI and Desktop IDs after disconnect, restart and reattach. Record keyboard and target-specific focus return, Light/Dark at 720/1024/1180/1280 CSS px, EN/VI operational copy and local date/time, native Telex/VNI, contrast and NVDA reading order. Portable bundle acceptance follows in R1.

### M1. Manager and delegation

Follow-on after v1.0.0 and X1. High risk. Claude's default proposal is DeepSeek for Manager and Writer. Qualify a bounded delegation path before considering concurrency or fallback.

- [ ] **M1.0** Review the bounded Manager scope with the owner. Draft an executable fixture for one goal with two ordered agent steps, inherited grants, bounded spend, cancellation and one checked outcome with linked receipts. Verify that the proposed plan cannot widen scope or change destination. Record the selected adapter and destination.
- [ ] **M1.1** After M1.0 approval, qualify the two-step Manager fixture through service and CLI, then one native result journey. Verify that a direct selection preserves the chosen agent, an exception uses one durable decision, and Stop/restart retains parent and child evidence without duplicating effects.

### F1. Project Files and follow-ups

Follow-on after v1.0.0 and D1.0a. Sequential ownership of scoped file reads and writes. D1 already opens exact run artifacts.

- [ ] **F1.1** Qualify authorized project tree/read and text/Markdown edits through CLI/service with exact revisions, optimistic conflicts, preservation of originals and explicit export destination. Verify a follow-up starts from the chosen revision and creates a new checked output version. Gate native file browsing, editing and follow-up on those tests. Office/PDF and OnlyOffice have separate release decisions.

### W1. Wiki

After D1 and X1. High risk, sequential wire/migration ownership. Use F1's file contract if general file editing or external reconciliation is selected.

- [ ] **W1.1** Define scoped Markdown ownership, source and evidence retention pins, optimistic external-edit checks and restore semantics.
- [ ] **W1.2** Qualify CLI/service scoped ingest, query and audit, cross-project denial, conflict detection, protection of user-authored text, restart and restore-as-new. Check that an exact historical topic retains its own citations after edits and restores.
- [ ] **W1.3** Follow-on. Integrate native Wiki after W1.2 and the Desktop Core gate. Verify exact topic revisions and citations, conflict recovery and restore-as-new in WebView2.

### S1. Schedules

After W1. High risk, sequential wire/migration ownership. Qualify a deterministic scheduled goal first, then enable scheduled Wiki audit against the accepted W1.2 operations.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- [ ] **S1.2** Run fake-clock checks for overlap, DST, missed work, claim/dispatch interruption, unexpected decisions, duplicate ticks, restart, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.
- [ ] **S1.4** Follow-on. Integrate Agenda and Home catch-up after S1.3 and D1. Verify runner status, Pause/Resume versus Stop of an occurrence, missed-run behavior and exact occurrence links in WebView2.

### R1. Release

After D1, X1, at least one live cloud API and C5.6 acceptance, headless Wiki and schedules, and the [remaining scope decisions](docs/v1-design-coverage.md#remaining-product-decisions). High risk. Deliver one portable ZIP for the selected Windows target with runnable binaries and an explicit launch entry point. First launch initializes the profile in the sibling `data/` directory. Document supported external CLI versions, sign-in prerequisites and cloud connection setup.

- [ ] **R1.0** Build the portable ZIP on the D1.1 launcher and implement consistent profile backup and restore, version mismatch handling and WebView2 prerequisite guidance. Verify history and exact evidence survive backup and restore on disposable profiles, newer schemas are refused without modification, and recovery procedures account for credentials and paused schedules.
- [ ] **R1.1** Extract to a supported local NTFS folder and launch as a standard user from another working directory. Resolve the sibling `data/` root for CLI, runner and Desktop, including WebView2 data. Register a project and produce the first verified result from a fresh profile. Verify the portable launcher uses an explicit root and creates no Installed Apps registration, Windows service, startup entries or separate Apollo profile. Test the documented WebView2 prerequisite and missing-runtime behavior. Verify binary replacement preserves `data/`, and verify backup/restore and rollback across schema changes, diagnostics and exact evidence. Keep schedules paused during restore.
- [ ] **R1.2** Record release evidence, green hosted Windows checks for the exact candidate, and license review for redistributed dependencies, fonts and assets. Confirm the stable scope with the owner. Follow the [Git workflow](AGENTS.md#git-workflow) to verify the one-commit squash and tag the release commit.
