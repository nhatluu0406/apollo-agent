# Apollo v1.0.0 implementation plan

Status: C5.2 accepted offline on `dev/v1.0.0`. X1.1 is next. C5.3 awaits approval for a separate live OpenAI smoke. The [design coverage map](docs/v1-design-coverage.md) traces Claude's product design to this plan. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines ownership.

## Scope and non-goals

The first workflow runs on Windows without a GUI. A person submits one goal, Apollo compares two registered Markdown revisions, and the runtime produces a versioned internal report with independent checks. The normal case has zero decisions. An incomplete case asks once for a required source from existing grants. Apollo supports two execution modes: installed CLI agents and configured cloud APIs. The portable release targets Desktop Core, the three CLI agents in X1, and at least one qualified cloud API. OpenAI is the first cloud target, with Gemini and DeepSeek explicitly planned. The [coverage map](docs/v1-design-coverage.md#remaining-product-decisions) records release decisions for the additional providers and features.

## Tracking

The checklists below are the release progress record. Use the subtask ID in handoffs, review notes and implementation PRs. Check a subtask when its named verification passes or its decision is recorded with a link. A stage passes when all its subtasks and the stage gate pass. Keep blocked items unchecked and record the dependency or open decision next to the item. The test commands named below are planned entry points until their owning subtasks land.

## Preparation and contract review

- [x] **P0.1** Prepare the release branch and validate LeanLoop. Verifier `python scripts/leanloop/doctor.py --strict`.
- [x] **P0.2** Review the [full Claude package](docs/v0-architecture-review.md) and [reference UI](docs/v0-design-review.md). Verifier `node artifacts/apollo-v0/design/apollo-v0/verify-node.js`.
- [x] **P0.3** Draft Core architecture and install project implementation skills. Owns `PLAN.md`, `docs/` and the nine Apollo directories in `.agents/skills/`. Validate skill frontmatter, relative references and LeanLoop invariants.
- [x] **P0.4** Obtain an independent Gemini review of scope, invariants, failure paths, dependency order and skill drift. See [review findings and disposition](docs/core-plan-review.md).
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
- [x] **C4.3** Qualify `0d923f3` with 116 Windows workspace tests and a portable release smoke. The [first hosted Windows run](https://github.com/nhatluu0406/apollo-agent/actions/runs/49607877383/job/152768749768) passed release build, workspace tests and contract checks. LeanLoop doctor failed on checkout line endings. `e94c260` corrects the manifests for LF checkouts. Hosted confirmation of the fix is pending.

### C5. Cloud API qualification

After C4. High risk, sequential by provider. The service owns cloud calls and credentials, and the runtime verifies and publishes the result. An explicit selection determines the adapter, model and destination for the run. Provider availability and credentials are scoped to their respective connections.

- [x] **C5.1** Select OpenAI Responses with pinned `gpt-5.4-mini-2026-03-17` for offline qualification. The [provider decision](docs/c5-provider-decision.md) and four `provider_fixture` tests were accepted at `44ce93f`. Destination approval and live qualification remain in C5.3. Host-tool adapters wait for X1.
- [x] **C5.2** Qualify the service-owned OpenAI Responses adapter through loopback replay. Accepted at `2162dd1` with seven `provider_adapter` tests and 26 comparison and recovery tests. Covers scoped input, exact evidence, failure without publication, redaction, CLI Stop and request teardown. The deterministic workflow remains the default.
- [ ] **C5.3** Add the service-owned OpenAI HTTPS transport and run-scoped credential handling. Verify the transport and failure paths offline. After destination approval, run one opt-in Windows smoke through the normal service and CLI with synthetic inputs. Record the endpoint, model/version, exact report and evidence, independent checks and redacted diagnostics. Keep the default workspace gate offline. X1 can proceed from C5.2.
- [ ] **C5.4** Qualify the Gemini cloud API following C5.3. Review the supported endpoint, model, output capabilities and usage semantics for its intended workflow. Verify offline replay, missing credentials, quota failure, Stop and result checks through service and CLI before an approved synthetic smoke.
- [ ] **C5.5** Qualify the DeepSeek cloud API following C5.3, with its own endpoint, model, output capability and usage review and service/CLI replay. Verify provider failure, budget handling, Stop and result checks before an approved synthetic smoke. Provide the service capability required by M1 if DeepSeek is selected for Manager or Writer.
- [ ] **C5.6** After D1 and the selected cloud gates, expose the qualified cloud connections alongside CLI agents. Verify connection and model selection, clear missing-credential and unavailable states, selected destination, usage, and exact results shared by Desktop and CLI. Keep credential storage and provider authentication in the service.

## Remaining delivery order

Run handoffs sequentially from X1.1 through X1.2, D1, then X1.3–X1.5. If X1.2 awaits a live prerequisite after X1.1 passes, proceed with D1 on the deterministic Core path and resume X1 at the first unchecked item. Schedule C5.3 as a separate handoff when ready, and complete the selected cloud gates and C5.6 before R1. Review scope in M1.0, deliver any selected M1.1 and F1 work, then qualify W1 and S1. Sequence a selected Manager provider before M1.1. Serialize changes to wire types, migrations and effect settlement.

### X1. CLI agents

After C5.2 and Core cancellation qualification. High risk, sequential. Codex CLI, Antigravity (`agy`) and Claude Code are v1.0.0 release requirements, as described by the [v0 architecture](artifacts/apollo-v0/docs/apollo-v0/ARCHITECTURE.md) and [agent decisions](artifacts/apollo-v0/docs/apollo-v0/DECISIONS.md). The service owns execution and policy. The CLI and Desktop share the agent and run contracts. Full Manager routing, provider fallback, Labs, skill installation and MCP have separate scope and acceptance decisions.

- [ ] **X1.1** Freeze the worker and agent contracts before live execution. Record per-CLI protocol, capability, version and sign-in evidence, effective grants and approved destinations, per-run native tool and skill controls, normalized events, exact receipts, usage/admission and Windows process supervision. Verify schema examples and offline transcripts for missing login, unknown capability, timeout, access denial, cap reservation/reconciliation, Stop and restart. Record unsupported controls and block affected capabilities. Confirm global CLI configuration is preserved.
- [ ] **X1.2** Qualify Codex CLI as Coder. Run a synthetic scoped goal through the Apollo service and CLI on Windows. Verify detected version and sign-in, approved data scope, process-tree Stop, independent result checks and exact evidence after reconnect or restart.
- [ ] **X1.3** Qualify Antigravity (`agy`) as Researcher against the same Windows service and CLI gate with its own protocol, sign-in and usage evidence. Verify a scoped research goal and exact source citations. A Gemini CLI run cannot substitute for `agy` evidence.
- [ ] **X1.4** Qualify Claude Code as Reviewer against the same Windows service and CLI gate with its own protocol, sign-in and usage evidence. Verify scoped review and checked findings with exact evidence.
- [ ] **X1.5** Connect Agents, direct selection and usage after D1 and X1.2–X1.4. Verify in WebView2 that each profile shows service-reported availability, uses the selected adapter, exposes actual or explicitly estimated/unknown usage, and reopens the same attempt and evidence as the CLI. Exercise disconnected, not signed in, incompatible and quota-blocked cases.

### D1. Desktop Core

After C4. The deterministic Core flow can qualify independently of C5. Exposing the live C5 provider requires C5.3 acceptance. The Agents screen depends on the X1 service and CLI gates. Desktop owns `apps/desktop/` and its screen contract. Shared read API changes must be sequenced with other Core changes.

- [ ] **D1.0** Freeze the desktop screen contract for Welcome/runner attach, Home, Chat, Inbox, History, reports/evidence and Settings using the [design map](docs/v1-design-coverage.md#screen-and-workflow-map). Give each route a field and operation map, stable IDs, typed loading/empty/error states, permission copy and acceptance journeys. Identify shared reads and keep the layout focused on the goal and actual outcome.
- [ ] **D1.0a** Qualify the required shared reads for project/source selection, run History and pending decisions through service and CLI before wiring the screens. Extend the [Core API](contracts/v1/api-cli.md) with the smallest compatible contracts. Test scope, pagination where required, empty profiles, stable links and historical or revoked entries.
- [ ] **D1.1** Build the Tauri 2 shell and typed Rust bridge over the shared client. Verify Rust/renderer payloads against golden examples, profile and ID parity with CLI, attach and version mismatch, cursor resume and snapshot fallback, and window close/reopen while the independent service continues. Keep credentials in Rust, constrain IPC to Core commands and place WebView2 data beneath the selected profile root.
- [ ] **D1.2** Connect the Desktop Core journeys to real service state. Verify zero decisions for two inputs, a shared Chat/Inbox decision when required, Stop, eligible retry, explicit unavailable and recovery states, and exact History/report/evidence links through direct entry, reload and Back. Verify the scoped picker, command palette, sanitized Markdown and scoped links with renderer tests.
- [ ] **D1.3** Qualify native Windows WebView2 on a disposable profile. Compare CLI and Desktop IDs after disconnect, restart and reattach. Record keyboard and target-specific focus return, Light/Dark at 720/1024/1180/1280 CSS px, EN/VI operational copy and local date/time, native Telex/VNI, contrast and NVDA reading order. Portable bundle acceptance follows in R1.

### M1. Manager and delegation

After X1. High risk. Claude's default proposal is DeepSeek for Manager and Writer. Qualify a bounded delegation path before considering concurrency or fallback.

- [ ] **M1.0** Review the [remaining release decisions](docs/v1-design-coverage.md#remaining-product-decisions) with the owner. Draft an executable fixture for one goal with two ordered agent steps, inherited grants, bounded spend, cancellation and one checked outcome with linked receipts. Verify that the proposed plan cannot widen scope or change destination. Record whether the bounded Manager enters v1.0.0 and which adapter and destination it uses.
- [ ] **M1.1** If approved for this release, qualify the two-step Manager fixture through service and CLI, then one native result journey. Verify that a direct selection preserves the chosen agent, an exception uses one durable decision, and Stop/restart retains parent and child evidence without duplicating effects.

### F1. Project Files and follow-ups

After D1.0a and the additional release-scope decision. Sequential ownership of scoped file reads and writes. D1 already opens exact run artifacts.

- [ ] **F1.1** If selected, qualify authorized project tree/read and text/Markdown edits through CLI/service with exact revisions, optimistic conflicts, preservation of originals and explicit export destination. Verify a follow-up starts from the chosen revision and creates a new checked output version. Gate native file browsing, editing and follow-up on those tests. Office/PDF and OnlyOffice have separate release decisions.

### W1. Wiki

After D1 and X1. High risk, sequential wire/migration ownership. Use F1's file contract if general file editing or external reconciliation is selected.

- [ ] **W1.1** Define scoped Markdown ownership, source and evidence retention pins, optimistic external-edit checks and restore semantics.
- [ ] **W1.2** Qualify CLI/service scoped ingest, query and audit, cross-project denial, conflict detection, protection of user-authored text, restart and restore-as-new. Check that an exact historical topic retains its own citations after edits and restores.
- [ ] **W1.3** If native Wiki is selected, integrate it after W1.2 and the Desktop Core gate. Verify exact topic revisions and citations, conflict recovery and restore-as-new in WebView2.

### S1. Schedules

After W1. High risk, sequential wire/migration ownership. Qualify a deterministic scheduled goal first, then enable scheduled Wiki audit against the accepted W1.2 operations.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- [ ] **S1.2** Run fake-clock checks for overlap, DST, missed work, claim/dispatch interruption, unexpected decisions, duplicate ticks, restart, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.
- [ ] **S1.4** If native schedules are selected, integrate Agenda and Home catch-up after S1.3 and D1. Verify runner status, Pause/Resume versus Stop of an occurrence, missed-run behavior and exact occurrence links in WebView2.

### R1. Release

After D1, X1, at least one live cloud API and C5.6 acceptance, headless Wiki and schedules, and the [remaining scope decisions](docs/v1-design-coverage.md#remaining-product-decisions). High risk. Deliver one portable ZIP for the selected Windows target with runnable binaries and an explicit launch entry point. First launch initializes the profile in the sibling `data/` directory. Document supported external CLI versions, sign-in prerequisites and cloud connection setup.

- [ ] **R1.1** Extract to a supported local NTFS folder and launch as a standard user from another working directory. Resolve the sibling `data/` root for CLI, runner and Desktop, including WebView2 data. Verify the portable launcher uses an explicit root and creates no Installed Apps registration, Windows service, startup entries or separate Apollo profile. For Desktop, test the documented WebView2 prerequisite and missing-runtime behavior. Verify binary replacement preserves `data/`, and verify backup/restore and rollback across schema changes, diagnostics and exact evidence. Keep schedules paused during restore if included.
- [ ] **R1.2** Record release evidence, green hosted Windows checks for the exact candidate, and license review for redistributed dependencies, fonts and assets. Confirm the stable scope with the owner. Follow the [Git workflow](AGENTS.md#git-workflow) to verify the one-commit squash and tag the release commit.
