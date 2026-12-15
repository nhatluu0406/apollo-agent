# Apollo v1.0.0 implementation plan

Status: C4.2 and C4.3 implemented; Gemini review pending on the committed candidate on `dev/v1.0.0`. The [Core architecture](docs/core-architecture.md) links to the [v1 contracts](contracts/v1/). [STACK.md](STACK.md) defines repository ownership. Claude's [HTML](artifacts/apollo-v0/design/apollo-v0/index.html) is a UX reference. Core proceeds through a headless slice before native integration.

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

- [x] **C4.1** Qualify abrupt process termination around intent, publication and receipt. Verify Stop ordering, retained evidence and blocked retry on ambiguous ownership. Accepted at `cbd35b5` with eight `effect_recovery` tests and 115 Windows workspace tests.
- [x] **C4.2** Exercise real CLI/service with the GUI closed, including typed exits, one necessary decision, Stop, restart and exact reopening. Verify the repeat submission creates no duplicate attempt or effect with `cargo test -p apollo-cli --test headless_core`.
- [x] **C4.3** Run Windows acceptance from a clean synthetic profile and configure Windows CI for the same gate. Run `cargo fmt --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo build --locked --release -p apollo-cli`, `cargo test --locked --workspace`, `python scripts/leanloop/doctor.py --strict`, `python scripts/sync_project_skills.py --check` and `git diff --check`. Review changed module boundaries and confirm every new entry point has a caller and verifier. Record the exact revision, commands, local results and hosted CI status.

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
