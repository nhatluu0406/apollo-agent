# Windows verification latency (developer runbook)

Local Windows gates use one Cargo job (`-j 1`), incremental off (`CARGO_INCREMENTAL=0`), and a single workspace `target/` tree unless a slice documents a disposable `CARGO_TARGET_DIR`.

## Baseline slices (O1.5)

| Slice | Command | Notes |
| --- | --- | --- |
| Warm CLI + desktop | `$env:CARGO_INCREMENTAL='0'; cargo build -j 1 --locked -p apollo-cli -p apollo-desktop` | Report **compile/link wall** separately from test wall. |
| OpenAI harness gates | `cargo test --locked -p apollo-cli --test openai_smoke_harness_gates -- --test-threads=1` | PowerShell `HarnessGates` uses **synthetic** release fixtures; no nested release `cargo build`. Live mode always runs a clean-tree `cargo build --release -p apollo-cli --locked` and records source SHA + exe digest. |
| Codex headless CLI gate | `cargo test --locked -p apollo-cli --features qualification-fixture --test codex_cli_headless -- --test-threads=1` | Separate from service `execution_codex_cli` teardown tests. |
| Service x12 teardown | `cargo test --locked -p apollo-service --test execution_codex_cli unconfirmed_teardown -- --test-threads=1` | Bounded `wait_for_run` / service shutdown in the x12 fixture path only. |
| Native goal UI | `cargo test --locked -p apollo-desktop --test native_goal -- --test-threads=1` | Desktop tests resolve `apollo.exe` beside the desktop test binary or via **Cargo JSON** (`cargo build -p apollo-cli`), not `target/debug/apollo.exe` existence alone. |

## Hang hygiene

- Do not add automatic retries or skips for intermittent Windows teardown; fix fixtures or bound waits instead.
- Native WebView2, clipboard, and keyboard cases stay serial on one desktop (`--test-threads=1` for those suites).
- `native_keyboard` remains a separate interactive release step.

## Timing comparisons

- Do **not** compare O1.3 aggregated **test execution** totals with a new full-workspace **wall** time as proof of regression or improvement; match scope, thread flags, and whether compile/link is included.
- Cold slice behavior needs a disposable `CARGO_TARGET_DIR` or an explicit note when shared `target/` prevents a true cold measurement.