# Windows verification latency (developer runbook)

Local Windows gates use one Cargo job (`-j 1`), incremental off (`CARGO_INCREMENTAL=0`), and a single workspace `target/` tree unless a slice documents a disposable `CARGO_TARGET_DIR`.

## Modes (O1.7)

| Mode | When | Entry |
| --- | --- | --- |
| **Focused** | Routine PR / domain edits | `python scripts/windows_verify.py --mode focused` |
| **Full** | Push to `main` / `dev/v*`, shared runtime, contracts, CI, toolchain | `python scripts/windows_verify.py --mode full` |
| **Auto** | Local pre-push routing | `python scripts/windows_verify.py --mode auto --diff-base origin/dev/v1.0.0` |
| **Route** | Inspect routing only | `python scripts/windows_verify.py --mode route --diff-base HEAD~1` |
| **Inventory** | List integration surfaces | `python scripts/windows_verify.py --mode inventory` |

Hosted **Core Windows gate** (`.github/workflows/core-windows.yml`) keeps the required job name `core-windows`:

- **pull_request** → route from diff vs base (`windows_verify.py --mode route`); unmapped, shared runtime, contracts, toolchain, or unreadable diff → **full**.
- **push** → always **full** (workspace tests, Codex qualification, release probe, contracts, doctor, skill sync, whitespace).

### Focused coverage (representative slices)

| Slice | Command fragment | Covers |
| --- | --- | --- |
| `cli_harness` | `cargo test -p apollo-cli --test openai_smoke_harness_gates` | OpenAI negative gates + restricted `PSModulePath` |
| `cli_runner_shutdown` | `cargo test -p apollo-cli --test runner_shutdown_cli` | V2 CLI shutdown gate (debug `apollo` via `CARGO_BIN_EXE_apollo`) |
| `desktop_launcher` | `startup_deadline`, `launcher_v4`, `launcher_race`, `portable_paths` | Launcher deadline, portable paths, attach race |

Also runs: `cargo fmt --check`, `clippy` on `apollo-cli` + `apollo-desktop`, **one** `cargo build --release -p apollo-cli`, the **named release serve probe**, contracts, doctor, skill sync, `git diff --check`.

### Full-only coverage

Everything in focused, plus:

- `cargo clippy --locked --workspace --all-targets`
- `cargo test --locked --workspace` (default harness **skips** ignored release probe)
- `cargo test -p apollo-cli --features qualification-fixture --test codex_cli_headless`

### Conservative full fallback (`auto` / `route`)

Diffs touching any of the following route to **full** (unknown or unavailable diffs included when `auto` cannot read git):

- Root `Cargo.toml` / `Cargo.lock`
- `.github/workflows/`
- `contracts/`
- `crates/` (shared runtime)
- `rust-toolchain*` files
- Any path under `migrations/`
- `scripts/sync_project_skills.py`, `scripts/leanloop/`
- Any path outside `apps/cli/`, `apps/desktop/`, or `scripts/openai*` (even when mixed with mapped paths)
- Unavailable or empty `git diff` in **auto** / PR **route** mode

### Named release serve probe

Release-only assertion moved out of the default workspace path:

1. Build candidate once: `cargo build --locked --release -p apollo-cli`
2. Run probe with verified digest: `python scripts/windows_release_probe.py`

The probe sets `APOLLO_RELEASE_PROBE_EXE` and `APOLLO_RELEASE_PROBE_SHA256`, then runs the **ignored** test `release_serve_ignores_shutdown_test_fixture_env` in `apps/cli/tests/runner_shutdown_release_probe.rs`. Missing path, missing digest, or digest mismatch fails before spawn. This is independent of the OpenAI live harness clean-tree release build.

`cargo test -p apollo-cli --test runner_shutdown_cli` no longer nests a release `cargo build`.

## Baseline slices (O1.5)

| Slice | Command | Notes |
| --- | --- | --- |
| Warm CLI + desktop | `$env:CARGO_INCREMENTAL='0'; cargo build -j 1 --locked -p apollo-cli -p apollo-desktop` | Report **compile/link wall** separately from test wall. |
| OpenAI harness gates | `cargo test --locked -p apollo-cli --test openai_smoke_harness_gates -- --test-threads=1` | PowerShell `HarnessGates` uses **synthetic** release fixtures; no nested release `cargo build`. Live mode always runs a clean-tree `cargo build --release -p apollo-cli --locked` and records source SHA + exe digest. |
| Codex headless CLI gate | `cargo test --locked -p apollo-cli --features qualification-fixture --test codex_cli_headless -- --test-threads=1` | Separate from service `execution_codex_cli` teardown tests. |
| Service x12 teardown | `cargo test --locked -p apollo-service --test execution_codex_cli unconfirmed_teardown -- --test-threads=1` | Bounded `wait_for_run` / service shutdown in the x12 fixture path only. |
| Native goal UI | `cargo test --locked -p apollo-desktop --test native_goal -- --test-threads=1` | Desktop tests resolve `apollo.exe` beside the desktop test binary or via **Cargo JSON** (`cargo build -p apollo-cli`), not `target/debug/apollo.exe` existence alone. |

## Hosted baseline (pending re-measure on O1.7 SHA)

Prior full gate on `3de68c0` ancestor (~39 min total before unrelated fail): clippy ~7m20s, release build ~8m07s, workspace test compile ~11m37s, nested release build inside `runner_shutdown_cli` ~2m51s (removed by O1.7), `native_goal` ~4m38s. Re-record build/link vs test execution after coordinator’s acceptance hosted run.

## Hang hygiene

- Do not add automatic retries or skips for intermittent Windows teardown; fix fixtures or bound waits instead.
- Native WebView2, clipboard, and keyboard cases stay serial on one desktop (`--test-threads=1` for those suites).
- `native_keyboard` remains a separate interactive release step.

## Timing comparisons

- Do **not** compare O1.3 aggregated **test execution** totals with a new full-workspace **wall** time as proof of regression or improvement; match scope, thread flags, and whether compile/link is included.
- Cold slice behavior needs a disposable `CARGO_TARGET_DIR` or an explicit note when shared `target/` prevents a true cold measurement.
- Route map unit tests: `python -m unittest discover -s scripts -p test_windows_verify_routing.py`

## Failure surfaces (actionable)

| Failure | Typical message / exit |
| --- | --- |
| Focused slice regression | `Slice cli_runner_shutdown failed` or named slice from `windows_verify.py` |
| Full-only gap on PR | Coordinator push path; locally use `--mode full` when diff hits contracts/toolchain |
| Release probe without provenance | `APOLLO_RELEASE_PROBE_EXE is not set` / `digest mismatch` |
| Missing candidate binary | `release probe: missing candidate executable` from `windows_release_probe.py` |