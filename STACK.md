# Apollo v1 stack

- Runtime: independent, Windows-first Rust modular monolith. SQLite holds durable runtime state. Exact artifacts and evidence have stable revision references.
- Clients: CLI and the Tauri 2 Rust bridge use the same authenticated, versioned loopback API. WebView2 presents runtime state through the bridge.
- Design: use the [accepted v0.0.1 design](artifacts/apollo-v0.0.1/README.md) as the offline UX reference and the [coverage map](docs/v1-design-coverage.md) for feature ownership. Put accepted behavior and screen contracts in `docs/` and production UI in `apps/desktop/` when its gate passes.
- Development workflow: LeanLoop tier 0 and 1, installed from upstream commit `dbd8202af74432a04bb5d6bed5316676964807ce` (`1.0.0-rc.1` with installer, skill sync, doctor and nested-directory hook fixes). Verify with `python scripts/leanloop/doctor.py --strict`.

## Project layout

| Path | Responsibility |
| --- | --- |
| `contracts/v1/` | Accepted wire schemas and golden examples, starting at C0 |
| `crates/core/` | Domain use cases, run transitions and workflow verification, starting at C1 |
| `crates/client/` | Shared authenticated API client, Windows profile and discovery checks |
| `crates/service/` | Runtime ownership, local API, persistence and Windows integration, starting at C1 |
| `apps/cli/` | Command parsing, service entry point, and user-facing output and exit codes |
| `apps/desktop/` | Tauri shell, typed bridge and production interface, starting at D1 |
| `tests/fixtures/` | Synthetic fixtures used across packages or clients. Package-specific tests and fixtures live with their package. |
| `docs/` | Product decisions, architecture, accepted screen behavior and review evidence |
| `artifacts/apollo-v0.0.0/` | Historical snapshot of the original Claude handoff, including the clickable HTML, screenshots and supporting documentation |
| `artifacts/apollo-v0.0.1/` | Accepted D2.1 design baseline, clickable HTML, fixture verifiers and side-by-side comparison tooling |
| `scripts/`, `state/` | Developer tools and LeanLoop workflow state. Generate the local repository map as needed. |
| `state/dev/` | Ignored workspace for local development sessions, disposable profiles and verification captures |

## Implementation boundaries

- Use role names for repository directories, feature modules, skills, and documentation. Keep `apollo` for the executable and `apollo-core`, `apollo-service`, and `apollo-cli` as explicit Cargo package identities. Place one-off review inputs in local `state/reports/` and keep decisions and review results in `docs/`.
- Name durable documents for their subject. Keep milestone IDs in the plan and in document references where they aid traceability.
- The service depends on Core. Core keeps its domain types and decisions independent of HTTP, SQLite, Tauri and providers. Use a named boundary for a dependency the workflow actually needs, then introduce shared abstractions when real callers establish a common contract.
- CLI and desktop call the service API. Keep protocol DTOs at the transport boundary. Each operation has one authoritative implementation for grants, run transitions, and effect settlement. `PLAN.md` owns delivery progress. The accepted schemas own wire behavior.
- Implement one vertical slice at a time. Add modules when the slice gives them a callable operation and a verifier. Keep transport handlers and desktop IPC thin. Keep provider payloads inside adapters. In the desktop, compose routes under `src/app/`, keep feature UI under `src/features/`, and share UI primitives through `src/ui/` where there are real consumers.
- Keep fixtures and verifiers on the normal entry points. Name integration-test targets for the behavior they verify and record milestone IDs in the plan or contract that uses the evidence. Define a retirement checkpoint when replacing a route, data path or verifier. Preserve existing callers and historical results until a replacement has parity evidence, then remove the retired path in the same workstream.
- Store build output, local profiles and reports outside the tracked source. Preserve the delivered Claude package as reference. The prototype's runtime data and historical code remain in `C:/Workspace/apollo`.

## Local Windows build workflow

- Keep reproducible Windows development sessions under `state/dev/`. Give each session its own disposable `data/` root and pass that same absolute path to Desktop, CLI and runner. See the [development and diagnostics proposal](docs/development-diagnostics.md). Keep the preview profile separate from development sessions.
- Use the workspace Cargo defaults of one build job and disabled incremental compilation. Keep build, test and clippy invocations sequential and reuse the workspace target directory with consistent flags across batches. Use focused tests for the affected behavior in local work. The full locked workspace gate, the frontend gate and release verification run on hosted GitHub Actions on the exact candidate SHA; run a full suite locally only to investigate a failure that needs it. Measure before cleaning the warm target and retain it unless a cleanup condition in PLAN applies.
- Build a needed artifact once per source, toolchain, target, profile and feature set, and reuse it when that build identity and its inputs still match. Let Cargo determine which build units are dirty. Stage a verified binary pair where process isolation requires it. Use affected tests based on changed behavior and shared dependencies. Run the fast frontend fixture check for design-only iteration.
- Capture long test output in a file and check Cargo's exit code before reading the tail. Set `--test-threads=1` for suites that need serial execution. This controls test execution after compilation. Cargo's build job limit controls compilation and link concurrency.
- If a single MSVC link still exhausts memory, measure the failing target before changing debugger or linker flags. An MSVC process name does not establish its linker options. Preserve the normal release verifier.

## Windows data location

- Distribute Apollo for Windows as a portable ZIP. Extract it to a writable local NTFS folder and launch as a standard user. For the release, both executables default to `data/` beside the executable, independent of the current directory and how the CLI was invoked. Keep every Apollo-owned profile file under that root. An explicit absolute `--data-dir` selects a separate profile deliberately. Report an invalid or inaccessible root as a typed error. R1.0p replaces the current raw CLI default documented in the bootstrap contract. Apollo distribution has no installer, Installed Apps registration, Windows service or startup entries.
- The root holds profile metadata, SQLite and its sidecars, report artifacts, evidence, logs, runtime discovery, WebView2 user data and temporary staging. FD1 keeps document metadata in the profile database. Apollo-managed document bytes live in the confirmed workspace, either `data/workspace/` by default or an explicitly selected external root. The workspace contains Personal Wiki in `files/wiki/` and shared Knowledge in `knowledge/`. Keep user-selected source documents and explicit exports at their authorized locations. See the [documents contract](contracts/v1/documents.md).
- Keep one runnable v1.0.0 preview at the ignored path `artifacts/apollo-v1.0.0/`. Refresh the binaries and guide after the build passes its gate and preserve the existing `data/` root. Ship release archives without profile contents. Verify the Desktop bundle against its documented WebView2 prerequisite. The tracked `artifacts/apollo-v0.0.1/` holds the active design reference. Use ignored `state/reports/` for temporary reviews.
