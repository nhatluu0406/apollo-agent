# Apollo v1.0.0 implementation plan

Status: C1 accepted. C2.1 is next on `dev/v1.0.0`. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines repository ownership. Claude's [HTML](artifacts/apollo-v0/design/apollo-v0/index.html) is a UX reference. Core proceeds through a headless slice before native integration.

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
- [x] **C0.5** Freeze the [v1 contracts](contracts/v1/) for C1 implementation. Gemini reviewed replay and effect recovery. Commit `1182870` aligned restart settlement with Stop, grant revocation and proven publication ownership. The contract verifier passed 23 valid and 9 rejected examples. Rust and native round-trips occur in C1 and D1.

### C1. Runtime boot

After C0. Owns the Cargo workspace, `crates/core/`, `crates/client/`, `crates/service/`, `apps/cli/` and synthetic profiles.

At `189485b`, Cursor and Gemini reported 38 passing Windows tests under default parallel execution, release test compilation and the contract verifier. The coordinator verified the Gemini terminal result for that SHA and reran the focused read-only row 10 test. Its counter quiet window reduces the readiness probe race. Gemini replaced row 9's process-wide fault injection with a real Windows replacement refusal and added CLI status after crash restart in `adb40ed`. The coordinator followed up with exclusive staging creation and a collision regression test to ensure failed creation preserves an existing staging file. The C1 matrix passed 12 tests in debug and 12 in release. All 38 workspace tests passed in parallel.

At `aafd948`, Gemini and the coordinator verified the [Windows acceptance matrix](contracts/v1/runtime-bootstrap.md#c1-windows-acceptance-matrix) with 13 tests in debug, 13 in release and 39 workspace tests. Row 4a uses Windows Authz on the published descriptor with owner, modeled non-owner and positive control decisions. Row 4b checks live authenticated HTTPS behavior and error responses. The [optional two-account check](docs/c1-windows-verification.md) was not run. The in-flight mutation case in row 10 gates C2.1, when the first executable mutation is available.

Commit `86c1aaa` writes and syncs the full staged file through the original protected handle. Discovery and profile metadata return write or sync failures before publication. The fresh release build, all 37 Windows tests, formatting, Clippy, and the contract verifier passed. An OS-reported sync error was not injected.

- [x] **C1.1** Create the workspace and add Rust round-trips for frozen payloads. The `contract_examples` suite passed at `3c0f331`.
- [x] **C1.2** Implement `serve`, profile locking, SQLite migrations, protected discovery and authenticated loopback HTTPS. The Windows matrix passed at `aafd948`, including the single-account Authz and live HTTPS checks.
- [x] **C1.3** Implement service status and capabilities plus the CLI status command. Lifecycle and CLI suites passed at `189485b`. Cursor refreshed the single Windows preview at `artifacts/apollo-v1.0.0/` and reported preserving `data/`. The coordinator matched the release and preview executable hashes and ran the preview from an empty external working directory with a disposable sibling data root. Status, capabilities, clean shutdown, reopening the same profile with a new instance, and typed failures for inaccessible explicit roots passed. The caller directory remained empty.

At C1 closeout the shared preview was refreshed to the `aafd948` release executable after a disposable smoke from a separate working directory. The existing preview data root was preserved. The coordinator refreshed the repository map, checked the engineering document links and module ownership, and removed superseded local logs and scripts. The preview, profile data, binaries, discovery records and temporary reports are excluded from Git.

### C2. Durable runs

After C1. Owns admission, run state, events, journal and the corresponding CLI commands.

- [ ] **C2.1** Qualify durable submission through `POST /v1/tasks` and the shared Rust client. Follow [admission semantics](contracts/v1/runs.md#identity-and-admission) and the [wire contract](contracts/v1/api-cli.md#operations). Keep this work sequential across Core, service and client. Use only projects and grants supplied by the synthetic profile. C2.4 owns the CLI command, and C3.1 owns opening and pinning source files.
  - [ ] **C2.1a** Implement the SQLite migration and atomic admission. Validate project and ordered source references against current fixture grants inside the serialization boundary. Commit the task, first run, initial event and receipt together. Verify a C1 profile upgrades, failed admission writes none of those records, and a successful receipt survives restart.
  - [ ] **C2.1b** Connect authenticated HTTPS and the shared Rust client. Verify equivalent concurrent submissions admit exactly once, changed semantic payloads conflict, and explicit replay after a lost response returns the original receipt. After grant revocation, verify an authenticated equivalent replay returns only the original admission while new work is denied. Verifier for C2.1a–b `cargo test -p apollo-service --test task_admission`.
  - [ ] **C2.1c** Pass [bootstrap matrix row 10](contracts/v1/runtime-bootstrap.md#c1-windows-acceptance-matrix) through the shared client's real submission path. Interrupt an in-flight request and verify `transport_interrupted`, at most one rediscovery, zero automatic resends and zero requests to a different profile. Verifier `cargo test -p apollo-service --test mutation_rediscovery`.
- [ ] **C2.2** Persist run state and events together. Implement consistent snapshot/cursor, replay and expired-cursor recovery.
- [ ] **C2.3** Implement journal state, Stop, restart classification for queued/waiting/active attempts, and explicit retry that preserves the original attempt.
- [ ] **C2.4** Connect CLI submit, wait, show, watch, Stop and retry. Close the stage with `cargo test -p apollo-service --test run_lifecycle`.

### C3. Scoped comparison and one decision

After C2. Owns the scoped Markdown workflow from source resolution to verified internal report.

- [ ] **C3.1** Use the fixture projects and grants from C2.1 to resolve authorized sources and pin immutable bytes. Add Windows path escape, replacement and live-revocation tests.
- [ ] **C3.2** Implement the deterministic comparison adapter and one missing-source decision. Verify zero decisions for two authorized inputs and same-run continuation when a needed option is supplied. Cover denied, stale and expired responses.
- [ ] **C3.3** Independently verify cited source revisions and staged Markdown, then publish the internal report. Test failed checks and the absence of verified output on failure.
- [ ] **C3.4** Expose CLI decision response, report and evidence reads. Verify exact reopening after source changes with `cargo test -p apollo-service --test comparison_workflow`.

### C4. Crash recovery and headless acceptance

After C3. Owns fault injection, the actual CLI/service fixture harness and Windows CI.

- [ ] **C4.1** Inject failure before and after intent, publication and receipt. Verify Stop races, recovery evidence and blocked retry on ambiguous identity with `cargo test -p apollo-service --test effect_recovery`.
- [ ] **C4.2** Exercise real CLI/service with the GUI closed, including typed exits, one necessary decision, Stop, restart and exact reopening. Verify the repeat submission creates no duplicate attempt or effect with `cargo test -p apollo-cli --test headless_core`.
- [ ] **C4.3** Run Windows acceptance from a clean synthetic profile. Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `python scripts/leanloop/doctor.py --strict`, `python scripts/sync_project_skills.py --check` and `git diff --check`. Review changed module boundaries and confirm every new entry point has a caller and verifier. Record the exact revision, commands and results.

### C5. Provider qualification

After C4. Owns one approved, scoped structured-output adapter with verifiably disabled host tools.

- [ ] **C5.1** Choose and pin a supported adapter version and approved destination. Verify the capability and fail closed if tool-off behavior is unavailable. Adapters requiring host tools wait for X1.
- [ ] **C5.2** Qualify supervisor behavior, cancellation, capability checks and contract replay with local fixtures.
- [ ] **C5.3** Run an opt-in Windows synthetic smoke and record the provider version, same report contract, independent checks and redacted diagnostics.

## Later slices

### D1. Desktop Core

After C4 and qualification of any provider exposed. Medium risk, separate UI footprint after contract lock.

- [ ] **D1.1** Implement the narrow typed Tauri bridge for Core only. Round-trip payloads and verify service attach, version mismatch, matching CLI/native IDs and close/reopen.
- [ ] **D1.2** Connect Core screens with safe Markdown and scoped links. Record WebView2 acceptance for exact links, focus, themes, compact layout and EN/VI IME.

### W1. Wiki

After C4. High risk, sequential wire/migration ownership.

- [ ] **W1.1** Define scoped Markdown ownership, source and evidence retention pins, optimistic external-edit checks and restore semantics.
- [ ] **W1.2** Qualify CLI/service writes, cross-project denial, protection of user-authored text, restart and restore-as-new. Enable native Wiki after the gate.

### S1. Schedules

After C4. High risk, sequential wire/migration ownership.

- [ ] **S1.1** Define versioned standing policies and durable occurrences with stable submit keys and unattended decision behavior.
- [ ] **S1.2** Run fake-clock checks for overlap, DST, missed work, claim/dispatch interruption, unexpected decisions, duplicate ticks, restart, Pause, Stop occurrence and restore-paused.
- [ ] **S1.3** Prove two exact occurrence reports with GUI closed and runner active before enabling native schedules.

### X1. Optional execution

After a qualified Core adapter and cancellation. High risk. Select capabilities according to release scope.

- [ ] **X1.1** Qualify local spend admission, reservation, reconciliation and cancellation before fallback or workers.
- [ ] **X1.2** Freeze and qualify separate contracts for selected workers, Skills registry, MCP and Labs. Test effective grants, restart, exact evidence and Windows containment and cleanup where tools execute.

### R1. Release

After agreement on stable scope and all selected feature/native gates. High risk.

- [ ] **R1.1** Verify clean Windows install, upgrade/rollback, export/import with schedules paused, diagnostics and retained evidence.
- [ ] **R1.2** Record release evidence and confirm the stable scope with the owner. Follow the [Git workflow](AGENTS.md#git-workflow) to verify the one-commit squash and tag the release commit.

Keep Core changes sequential while wire types, migrations and journal semantics are shared. Once C4 is green, Desktop and downstream feature work may overlap with fixed contracts, distinct owned files and isolated worktrees. Serialize W1 and S1 changes to shared migrations and wire outputs.
