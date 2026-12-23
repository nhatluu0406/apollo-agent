# Windows verification latency (developer runbook)

Local Windows gates use one Cargo job (`-j 1`), incremental off (`CARGO_INCREMENTAL=0`), and a single workspace `target/` tree unless a slice documents a disposable `CARGO_TARGET_DIR`.

## Hosted Core Windows gate

Job name **`core-windows`** (`.github/workflows/core-windows.yml`). Every **push** and **pull_request** to `main` / `dev/v*` runs the **full** gate:

```powershell
python scripts/windows_verify.py --mode full --ci
```

No diff-based routing on hosted runners.

## Local modes

| Mode | Entry | Builds release / probe? |
| --- | --- | --- |
| **Full** | `python scripts/windows_verify.py --mode full` | Yes — one `cargo build --release -p apollo-cli`, manifest, named probe |
| **Focused** | `python scripts/windows_verify.py --mode focused --slices <name>[,…]` | No — only packages required by named slices |
| **Inventory** | `python scripts/windows_verify.py --mode inventory` | Lists hosted steps and local slice names |

### Focused slices

| Slice | Packages built | Test command |
| --- | --- | --- |
| `cli_harness` | `apollo-cli` | `openai_smoke_harness_gates` |
| `cli_runner_shutdown` | `apollo-cli` | `runner_shutdown_cli` |
| `desktop_launcher` | `apollo-desktop` | `startup_deadline`, `launcher_v4`, `launcher_race`, `portable_paths` |
| `desktop_v11` | `apollo-desktop` | `native_read_bridge` filtered to `v11_` (the three V11 capture-startup scenarios) |
| `desktop_webview2` | `apollo-desktop` | `webview2_overrides` |

Focused runs `cargo fmt --check`, **per-slice** `cargo build` / `clippy` (not both apps unless both slice families are selected), then the slice tests only.

Example:

```powershell
$env:CARGO_INCREMENTAL='0'
python scripts/windows_verify.py --mode focused --slices desktop_webview2
```

For shared crates, contracts, migrations or toolchain changes, identify impacted packages and test their dependents. Use the hosted full gate for integration sign-off and reproduce it locally when the task needs that evidence. Use the full release gate for release qualification.

Keep one warm build directory and reuse artifacts for the same source inputs, toolchain, target, profile and feature set. Cargo can rebuild changed units while reusing unchanged inputs. When staging runtime bundles, resolve and verify the binary pair once and reuse the pair across disposable profiles. Count Cargo test executables separately from staged copies. Avoid starting a second build inside a test when the verified artifact is available.

### Named release probes (full gate only)

1. `cargo build --locked --release -p apollo-cli`
2. `python scripts/windows_release_probe.py --write-manifest-for target/release/apollo-runner.exe` → `target/.apollo-release-candidate.json`
3. `python scripts/windows_release_probe.py --manifest target/.apollo-release-candidate.json`

The probe runs two ignored tests of `runner_shutdown_release_probe` by exact name against the verified executable and fails unless both ran and passed. `release_serve_ignores_shutdown_test_fixture_env` proves release `serve` ignores the shutdown test fixture variables. `release_runner_uses_sibling_data_from_another_cwd` copies the candidate into a disposable bundle, serves it with no `--data-dir` from an unrelated working directory and checks the sibling `data/`, one profile identity for implicit and explicit clients, graceful shutdown with a clean exit and no writes outside the bundle.

The manifest records schema `apollo.release_probe_manifest.v1`, absolute exe path, and SHA-256 from **immediately after** this gate's release build. The probe rejects missing manifest, digest mismatch (stale/replaced exe), or missing `APOLLO_RELEASE_PROBE_MANIFEST` in the ignored Rust test. Passing only `--exe` without a gate manifest is not supported.

`cargo test -p apollo-cli --test runner_shutdown_cli` does **not** nest a release `cargo build`.

### Full gate coverage (hosted = local full)

- `cargo fmt --check`
- `cargo clippy --locked --workspace --all-targets`
- Release build + manifest-backed probe
- `cargo test --locked --workspace` (ignored release probe excluded by default)
- `cargo test -p apollo-cli --features qualification-fixture --test codex_cli_headless`
- `python scripts/verify_core_contracts.py`
- `python scripts/verify_execution_contract.py`
- `python scripts/leanloop/doctor.py --strict`
- `python scripts/sync_project_skills.py --check`
- `git diff --check`

Native WebView2 / goal suites stay serial per desktop (`--test-threads=1`). `native_keyboard` remains a separate interactive release check.

## Baseline slices (O1.5)

| Slice | Command | Notes |
| --- | --- | --- |
| Warm CLI + desktop | `$env:CARGO_INCREMENTAL='0'; cargo build -j 1 --locked -p apollo-cli -p apollo-desktop` | Report **compile/link wall** separately from test wall. |
| OpenAI harness gates | `cargo test --locked -p apollo-cli --test openai_smoke_harness_gates -- --test-threads=1` | Synthetic fixtures in harness gates; live OpenAI uses its own clean-tree release build. |
| Codex headless CLI gate | `cargo test --locked -p apollo-cli --features qualification-fixture --test codex_cli_headless -- --test-threads=1` | Separate from service `execution_codex_cli` teardown tests. |
| Service x12 teardown | `cargo test --locked -p apollo-service --test execution_codex_cli unconfirmed_teardown -- --test-threads=1` | Bounded waits in the x12 fixture path only. |
| Native goal UI | `cargo test --locked -p apollo-desktop --test native_goal -- --test-threads=1` | The current helper uses a sibling `apollo-runner.exe` if present and falls back to Cargo JSON. O1.7 verifies or replaces the sibling shortcut so a stale runner cannot qualify a candidate. |

## Hosted baseline (O1.7)

Measured on the full hosted gate at `9808cb3` (O1.7), wall seconds per step, each including any nested build:

| Step | Seconds |
| --- | --- |
| Release build | 352 |
| Release probe | 172 |
| Workspace test build | 553 |
| Workspace test execution | 1,243 |

Clippy was not timed separately in that record; the earlier full gate on a `3de68c0` ancestor measured about 7m20s. The nested release build inside `runner_shutdown_cli` (about 2m51s) is removed. The contract verifiers, doctor and skill check take seconds. The gate prints per-step timings at the end of each run; compare like scopes only.

## Trigger scope and evidence reuse

The hosted gate has no path filter. No gate input reads `docs/`: doctor reads skills, adapters, the install manifest and `TOOLS.lock`; both contract verifiers read `contracts/v1`; Rust sources embed no `docs/` file. `git diff --check` is a no-op on a clean CI checkout, so whitespace in a pushed docs commit is caught only locally. Ignoring `docs/**` would therefore skip no executed check for a docs-only change. It must not be applied while `core-windows` is a required status check: GitHub leaves a required check from a path-skipped workflow pending and blocks the pull request. Keep `contracts/`, `PLAN.md`, `STACK.md`, skills and adapters inside the trigger, and dispatch the full gate on any docs-only release candidate SHA.

A passing local frontend gate report (`state/reports/frontend-verify/gate-*.json`) already records the candidate SHA, a clean-tree flag, the pair digests and the runtime (WebView2, Windows, rustc, cargo, Python). Reuse it for the same SHA instead of rerunning. Rerun when any recorded field differs, when the tree was dirty, when the run failed, was interrupted or was retried, when environment flags or features differ, or when the step needs fresh evidence by plan, such as a release candidate.

## Hang hygiene

- Do not add automatic retries or skips for intermittent Windows teardown; fix fixtures or bound waits instead.
- Do not compare mismatched scopes (aggregated test time vs full wall including compile).

## Failure surfaces

| Failure | Message / exit |
| --- | --- |
| Focused slice | `Slice <name> failed (exit …)` from `windows_verify.py` |
| Missing manifest | `release probe: --manifest is required` |
| Stale exe vs manifest | `on-disk executable digest does not match manifest` |
| Probe without provenance env | `APOLLO_RELEASE_PROBE_MANIFEST is not set` (Rust test) |
