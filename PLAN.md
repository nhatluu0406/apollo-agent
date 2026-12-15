# Apollo v1.0.0 implementation plan

Status: C4 accepted on Windows. C5.1 is next in Core on `dev/v1.0.0`. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines repository ownership. Claude's [HTML](artifacts/apollo-v0/design/apollo-v0/index.html) is a UX reference.

## Scope and non-goals

Prove one complete workflow on Windows without a GUI process. A person submits one goal, Apollo compares two registered Markdown revisions, and the runtime produces a versioned internal report with independent checks. The normal case has zero decisions. A deliberately incomplete case asks once for a required source from existing grants. Develop in release order, with later capabilities gated individually. Broad filesystem writes, arbitrary shell, Labs, worker fan-out, cross-provider fallback, skill installation, MCP, Office, voice, and channels are outside Core.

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

### C5. Provider qualification

After C4. High risk, sequential. Owns one scoped structured-output adapter. The service owns provider calls and the existing runtime owns verification and publication.

- [ ] **C5.1** Record the selected transport, endpoint, model and supported version, authentication, request shape and tool-off proof in a provider decision. Prefer a structured-output API. Verify eligibility with documented behavior and an offline request/capability fixture. Fail closed when tool or skill activation cannot be disabled. Adapters requiring host tools wait for X1.
- [ ] **C5.2** Qualify a single adapter through the existing workflow with replayable local responses. Check that only authorized pinned input enters the request, and cover unavailability, timeouts, malformed or tool-call output, redaction and Stop during the call. Verify through service and CLI fixtures that cancellation or invalid output cannot publish a report and that successful output passes the existing independent checks.
- [ ] **C5.3** Run one opt-in Windows smoke with synthetic inputs after the destination is approved. Record the endpoint, model/version, exact report and evidence, independent checks and redacted diagnostics. Keep the default workspace gate offline.

## Later slices

### D1. Desktop Core

After C4. The deterministic Core flow can qualify while C5 is in progress. Exposing a live provider requires C5 acceptance. Desktop owns `apps/desktop/` and its screen contract. Shared read API changes must be sequenced with other Core changes.

- [ ] **D1.0** Map Home/submit, run details, decision, History, report/evidence and runner status to the [Core API](contracts/v1/api-cli.md) in a desktop screen contract. Record route inputs, durable IDs, errors, acceptance journeys and local theme/language preferences. The current API opens runs by ID and accepts registered source IDs. A shared History list or source picker needs dedicated read operations. If the approved journeys require either, review the smallest contract addition and qualify it through CLI and service tests before connecting the screen. Use [Claude's design](docs/v0-design-review.md) as the UX reference.
- [ ] **D1.1** Build the Tauri 2 shell and typed Rust bridge over the shared client. Verify Rust/renderer payloads against golden examples, profile and ID parity with CLI, attach and version mismatch, cursor resume and snapshot fallback, and window close/reopen while the independent service continues. Keep credentials in Rust, constrain IPC to Core commands and place WebView2 data beneath the selected profile root.
- [ ] **D1.2** Connect the Desktop Core journeys to real service state. Verify zero decisions for two inputs, one same-run decision when required, Stop and eligible retry, explicit runner-unavailable and recovery states, and exact report/evidence links through direct entry, reload and Back. Verify sanitized Markdown and scoped link handling with renderer tests.
- [ ] **D1.3** Qualify the native Windows WebView2 app on a disposable profile. Run the same journeys against the real service and compare exact CLI and Desktop IDs after disconnect, restart and reattach. Record automated results and human checks for keyboard/focus return, Light/Dark at 720/1024/1180/1280 CSS px and EN/VI input, including native Telex/VNI. Portable bundle acceptance follows in R1.

### W1. Wiki

After C4. High risk, sequential wire/migration ownership.

- [ ] **W1.1** Define scoped Markdown ownership, source and evidence retention pins, optimistic external-edit checks and restore semantics.
- [ ] **W1.2** Qualify CLI/service writes, cross-project denial, protection of user-authored text, restart and restore-as-new.
- [ ] **W1.3** If native Wiki is selected, integrate it after W1.2 and the Desktop Core gate. Verify exact topic revisions and citations, conflict recovery and restore-as-new in WebView2.

### S1. Schedules

After C4. High risk, sequential wire/migration ownership.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- [ ] **S1.2** Run fake-clock checks for overlap, DST, missed work, claim/dispatch interruption, unexpected decisions, duplicate ticks, restart, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.
- [ ] **S1.4** If native schedules are selected, integrate them after S1.3 and the Desktop Core gate. Verify runner status, Pause/Resume versus Stop of an occurrence, missed-run behavior and exact occurrence links in WebView2.

### X1. Optional execution

After a qualified Core adapter and cancellation. High risk. Select capabilities according to release scope.

- [ ] **X1.1** Qualify local spend admission, reservation, reconciliation and cancellation before fallback or workers.
- [ ] **X1.2** Freeze and qualify separate contracts for selected workers, Skills registry, MCP and Labs. Test effective grants, restart, exact evidence and Windows containment and cleanup where tools execute.

### R1. Release

After agreement on stable scope and all selected feature/native gates. High risk. Deliver one portable ZIP for the selected Windows target. The bundle contains runnable binaries and an explicit launch entry point. It creates local profile data on first launch and ships without a populated profile.

- [ ] **R1.1** Extract to a supported local NTFS folder and launch as a standard user from another working directory. Resolve the sibling `data/` root for CLI, runner and Desktop, including WebView2 data. Verify the portable launcher uses an explicit root and creates no Installed Apps registration, Windows service, startup entries or separate Apollo profile. For Desktop, test the documented WebView2 prerequisite and missing-runtime behavior. Verify binary replacement preserves `data/`, and verify backup/restore and rollback across schema changes, diagnostics and exact evidence. Keep schedules paused during restore if included.
- [ ] **R1.2** Record release evidence and confirm the stable scope with the owner. Follow the [Git workflow](AGENTS.md#git-workflow) to verify the one-commit squash and tag the release commit.

Run the current implementation handoffs sequentially, starting with C5.1. Serialize changes to shared wire types, migrations and journal semantics.
