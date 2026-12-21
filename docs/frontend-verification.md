# Frontend verification

`scripts/frontend_verify.py` is the single entry point for Desktop frontend verification (D2.2). It keeps fixture verdicts and service-backed verdicts separate and records the provenance of the executable pair it checked.

## Modes

| Mode | Suites | Required for exit 0 |
| --- | --- | --- |
| `fixture` | `native_fixture` and the bundle exclusion check | `fixture_status: passed` |
| `native` | `native_welcome`, `native_goal` | `native_status: passed` |
| `gate` | All of the above | Both statuses passed on a clean tree |

```powershell
python scripts/frontend_verify.py --mode fixture
python scripts/frontend_verify.py --mode native
python scripts/frontend_verify.py --mode gate
```

`--reuse` reuses the staged `target/apollo-test-cli/apollo-runner.exe` only when `target/.apollo-frontend-candidate.json` records it for the same clean source SHA and its digest still matches. Otherwise the runner is rebuilt in the warm target. `--allow-dirty` lets `gate` pass with uncommitted tracked changes for local iteration. An exact-candidate gate runs without it.

The suites need an interactive Windows session with the WebView2 Runtime. They send no foreground input.

## What each run records

The JSON report goes to `state/reports/frontend-verify/<mode>-<UTC stamp>.json`, with a copy at `latest-<mode>.json` and one log per suite. It records:

- `source`: `git rev-parse HEAD` and any uncommitted tracked paths.
- `pair`: path and SHA-256 of `apollo.exe` and `apollo-runner.exe`. `cargo_fresh` is Cargo's `fresh` flag, `true` when the artifact was already up to date, or `null` for a runner reused through `--reuse`. `apollo.exe` is the `CARGO_BIN_EXE_apollo` of the suites. The suites embed the shipping renderer, `apps/desktop/ui`, through `shell::context()` from the same build. `apollo-runner.exe` is passed to the suites through `APOLLO_TEST_APOLLO_EXE` and `APOLLO_TEST_APOLLO_SHA256`, which the tests verify before use.
- `staged_smoke`: both executables copied into a disposable `Apollo thử nghiệm/apollo-v1.0.0` bundle, digests compared, `apollo-runner.exe --version` run, and the bundle checked to still hold only the two executables.
- `runtime`: WebView2 Runtime and Edge versions from the EdgeUpdate registration in each hive, Windows, rustc, Cargo and Python versions.
- `suites`: per suite the command, exit code, duration and per-scene outcome. Scenes come from the suite's `--list` output. A listed scene without a result is `missing` and fails the suite.
- `pair_recheck`: both digests again after the suites. A change fails both statuses.
- `fixture_status`, `native_status` and the overall `status`.

## Bundle exclusion

Fixture data lives only in test targets. The fixture mode checks that:

1. `frontendDist` in `apps/desktop/tauri.conf.json` is `apps/desktop/ui` and lies outside `apps/desktop/tests`.
2. No shipped UI file name mentions fixtures, mocks, scenes or qualification.
3. No shipped UI text file contains the scene sentinel, the fixture runner bearer token, or references to fixtures, qualification helpers or test paths.
4. `apollo.exe` contains neither the sentinel nor the fixture bearer token, in UTF-8 or UTF-16.

Tauri embeds the UI into `apollo.exe` compressed, so the executable scan cannot see UI text. Checks 1–3 cover the shipped UI. Check 4 catches test code linked into the shipped binary. The sentinel is `SENTINEL` in `apps/desktop/tests/fixture/scenes.rs`.

## Fixture scenes

`apps/desktop/tests/native_fixture.rs` opens the production window on the TLS fixture runner (`tests/common/api_fixture.rs`) and answers each scene from a table. Scenes cover Home with no project and the first-grant prompt, Home with empty sections, a settled attempt in Recent results with its exact attempt link, and a failed summaries read. D2.3–D2.7 add scenes here for the remaining screen states. Workspace scenes (D2.4b) install `tests/fixture/workspace_bridge.js`, which replaces the matching methods of the renderer's `bridge` module until FD1.2 serves the commands. Files scenes (D2.6) use `tests/fixture/files_bridge.js` the same way for the document routes. The page policy blocks `style` attributes, so a component sets styles through the `style` object of `h()`, which uses CSSOM.

## Other native checks

These D1 suites remain separate gates. Run them as focused checks when a change touches their surface:

| Check | Command | Notes |
| --- | --- | --- |
| Settings | `cargo test -p apollo-desktop --test native_settings` | No foreground input |
| Diagnostics | `cargo test -p apollo-desktop --test native_diagnostics` | No foreground input |
| Bridge suites | `cargo test -p apollo-desktop --test native_read_bridge --test native_mutation_bridge --test native_live_bridge --test native_runner_bridge` | Inert bridge page, not the shipping renderer |
| Keyboard | `cargo test -p apollo-desktop --features interactive --test native_keyboard` | Sends real keys. Needs an unlocked desktop reserved for the run |
| Accessibility matrix | `cargo test -p apollo-desktop --features interactive --test native_a11y` | Keyboard, focus, Vietnamese input and visual matrix. Same desktop requirement |
| Launcher and WebView2 | `python scripts/windows_verify.py --mode focused --slices desktop_launcher,desktop_webview2` | Windows verifier slices |

D2.8a proves the review-host boundary and D2.8b automates the clickable full-product review session on the shipping renderer with test-only data. D2.9–D2.11 close the screen groups with focused checks and paired captures. D2.12 combines the independent visual review, Telex/VNI, NVDA, DPI, and service-backed checks on the exact portable candidate. Keep the fixture session's verdict separate from the runnable preview's enabled behavior.

D2.7 scenes (`tests/fixture/space.rs`) register view-model sources from `tests/fixture/space_bridge.js` in the renderer's `surfaces` registry. The first scene proves production registers none, so the screens have no entry point there.

## Shared renderer handoff

Keep the shipping renderer and its CSP in the review host. Use the style object in `h()` for computed geometry through CSSOM. Keep the shared surface registry capability-gated and fixture data outside `apps/desktop/ui`. Run bundle exclusion for fixture sentinels, test paths and names. Check EN/VI keys and accessible names when changing common components. Record fixture, visual, interactive accessibility and service-backed results separately.
