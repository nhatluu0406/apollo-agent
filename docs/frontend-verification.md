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

D2.8a proves the review-host boundary and D2.8b automates the clickable full-product review session on the shipping renderer with test-only data. D2.9–D2.11 close the screen groups with focused checks and paired captures. D2.12 combines the independent visual review, the R1 interactive session below and the service-backed checks on the exact portable candidate. NVDA, VNI, DPI beyond 100 % and disposable-machine WebView2 policy belong to VS.3. Keep the fixture session's verdict separate from the runnable preview's enabled behavior.

D2.12 adds four checks. `fixture_space_alt_digits` proves that Alt+1 to Alt+9 follow the sidebar order with every screen registered, including Files and Knowledge, and that Alt+0 does nothing. `a11y_alt_digit_targets` in `native_a11y` sends the real keys to the production window, including Alt+0 and the key past the last entry. `fixture_space_maximized` maximizes the window, checks that it fills the width of the monitor's work area and that the page has laid out at that width, and opens each main route in both languages and themes without horizontal overflow. It then checks that the window leaves the maximized state and draws at 1024 CSS px. The width depends on the host, and a hosted runner can be as narrow as 1024 CSS px. `fixture_space_wide` therefore repeats the route checks at a set 1440 CSS px, above the 1280 of the matrix. Both write capture cells when `APOLLO_FRONTEND_CAPTURES` is set.

### R1 interactive session

The owner runs it once on the primary machine, announced, on a desktop reserved for it, with the exact candidate built and the Windows Vietnamese keyboard set to Telex. Real keys go to the foreground window, so nothing else may take focus.

1. `cargo test -p apollo-desktop --features interactive --test native_keyboard`: Tab and shortcuts reach the page, Alt and F10 leave the bridge answering, Alt+Space opens the system menu, Alt+F4 closes, folder and file dialogs by keyboard.
2. `cargo test -p apollo-desktop --features interactive --test native_a11y`: the keyboard journey with focus return, real Alt+digit targets (including Alt+0 and the key past the last entry), real pointer, the input mode restored on failure, the EN/VI matrices and `a11y_vietnamese_input` (it reports which of Telex or VNI the input method had on; R1 needs Telex).
3. Launch by hand: extract the candidate ZIP into a new folder whose path has a space and Vietnamese letters, open `apollo.exe`, confirm that the first launch creates the sibling `data/` and reaches Home, then close and open it again.
4. With Telex, type a Vietnamese goal and report name in the Home composer and confirm that the composed text is kept and that Enter during composition does not send.

Record the four results with the candidate SHA in the handoff. NVDA, VNI, other scales and the disposable-host policy check stay in VS.3.

D2.7 scenes (`tests/fixture/space.rs`) register view-model sources from `tests/fixture/space_bridge.js` in the renderer's `surfaces` registry. The first scene proves production registers none, so the screens have no entry point there.

## Review session

`python scripts/review_host.py` opens one window on the shipping renderer with the four test seams (D2.8a). `--hold-seconds N` (1–60) keeps the window open for a person to click through. `--capture` adds the D2.8b capture matrix: every route of the [review ledger](frontend-review-ledger.md) in EN and VI, Light and Dark, at 720, 1024, 1180 and 1280 CSS px, about 600 cells in two minutes after the build. Each cell is a PNG and a measurement file of the same page state, written to `state/reports/review-host/captures-<stamp>/`. The report keeps five verdicts apart:

| Evidence | Value | Meaning |
| --- | --- | --- |
| `fixture` | `passed` | Provenance, boundary, ledger routes opened with the expected title and state, negative controls, one action per seam, zero egress |
| `visual_parity` | `captured` or `not_run` | Every cell exists and is intact. Parity itself is judged with the paired comparison and by reviewers |
| `static_accessibility` | `measured` or `not_run` | Overflow and controls with no accessible name per cell (the first five are named in the measurement file). Not an assistive-technology result |
| `interactive_accessibility` | `not_run` | The real-key and Telex pass belongs to the R1 interactive session (D2.12). NVDA, VNI and DPI belong to VS.3 |
| `service_integration` | `not_run` | The host runs on stand-ins. Service journeys stay in `native_goal` and the owning gates |

The ledger is `apps/desktop/tests/fixture/review_ledger.json`. The host opens exactly the routes it lists, and `python scripts/review_ledger.py --check` verifies that every scene, capture, v0.0.1 reference scene, suite and PLAN subtask it names exists and that the generated page is current. An action without a fixture must be explained by the screen's `missing` list.

Native scenes write the same cell pair when `APOLLO_FRONTEND_CAPTURES` names a folder (`cargo test -p apollo-desktop --test native_fixture`), so state captures such as an open picker or a conflict use the same measurements.

### Host mode only

The review runs on the host under the owner's account, in a disposable profile folder and a rebuilt environment (`APOLLO_REVIEW_SANDBOX` names the folder to the harness, which checks that every profile root lies inside it). The tool keeps the pinned executables with a digest recheck, the opt-in feature set, loopback-only fixture traffic and the 60-second hold bound (`MAX_HOLD_SECONDS`, `--hold-seconds`). The Windows Sandbox guest runner, its manifest and its export validator were retired in O1.8, because no guest run is part of D2 acceptance. Product Labs and their isolated environments remain with R9.

### Paired comparison

```powershell
node scripts/review_reference.mjs --out <dir> --scale 1.25      # v0.0.1 frame alone, headless Edge, loopback only
node scripts/review_compare.mjs --desktop <captures> --reference <dir> --noise <second capture> --out <file>
```

Use the Desktop capture's device pixel ratio as `--scale` (PNG width over viewport width: 1.25 on the development machine). The comparison measures and does not judge. It reports the difference in CSS px of each shell landmark both pages expose and the pixel difference of the sidebar, the one region both designs fill with the same navigation. `--noise` takes a second capture of the same build.

### Measured tolerances and budgets (D2.8b baseline at `c951ed2`)

These come from two full captures of the unchanged renderer and the v0.0.1 reference at the same sizes. Accepted at `38d9655` for local renderer review. Pixel limits apply to same-build capture stability. Use paired evidence and the ledger for design differences.

| Quantity | Measured | Accepted limit |
| --- | --- | --- |
| Same-build pixel noise, full frame (416 cells) | mean difference median 0, p95 0.17, max 0.83 of 255. Share of pixels off by more than 16 levels: p95 0.2%, max 0.8% | Regression against a baseline: mean ≤ 1.5 and share ≤ 1.5% |
| Shell geometry against v0.0.1 (sidebar, top bar, main, view, 432 cells) | 0 CSS px in position and size in every cell. The composer differs by design (v0.0.1 hero) and is not limited | 2 CSS px |
| Sidebar pixels against v0.0.1 (108 cells per width) | mean difference median 10.4 to 10.6, 10% of pixels off by more than 16 | No limit yet. D2.9 reports the change from this baseline |
| Route draw, hash change to settled frame (37 routes, 2 runs) | median 10.2 and 10.6 ms, max 73.2 ms | 150 ms |
| Capture-cell draw (592 cells, 2 runs) | median 6 ms, p95 26 ms, max 47.4 ms | 150 ms |
| Large Explorer, search matching 1,444 files | 10.9 and 13.7 ms | 40 ms |
| DOM nodes in one cell | max 370 | 850 |

Route and Explorer times are measured in the page against in-page stand-ins, so they bound renderer work and say nothing about service latency. Real-service timing belongs to FD1.2 and D2.12. The report records the budget verdict (`within_budget`, `over_budget`) and names each value over its limit.

### Production window start and memory (D2.12, measured, no limit set)

`scripts/measure_window_start.ps1` stages the exact pair in a disposable bundle, starts `apollo.exe` on a fresh sibling `data/`, times the ready line and the first main window, then samples the working set and private bytes of the whole process tree after 8 s. It closes the window, then stops by id the runners left from its own bundles (the Desktop leaves its runner running by design) and reports how many. Evidence is a JSON file in ignored `state/reports/`. The local preview uses the dev profile, so these are dev-profile figures on one 125% display, not release figures.

| Quantity | Measured (3 fresh profiles) |
| --- | --- |
| Process start to the ready line (window ready, runner attached) | 9.2 to 9.3 s. A launch on an existing profile with the runner already running took 0.26 s, which is not a cold figure |
| Working set after settle, 10 processes (7 WebView2) | 472 to 486 MB |
| Private bytes after settle | 213 to 225 MB |
| Window close to process exit | 96 to 141 ms (including the second launch), exit code 0 |

The real pointer is covered by `a11y_real_pointer` in `native_a11y`: `SetCursorPos` and `SendInput` hover and click the visible sidebar destinations, with the same foreground guard as the keys.

Not measured: scroll smoothness of the windowed list. The Explorer exists only in fixtures until F1.3, so the production window has no list to scroll. The in-page search budget above is the only list measurement until then.

## Shared renderer handoff

Keep the shipping renderer and its CSP in the review host. Use the style object in `h()` for computed geometry through CSSOM. Keep the shared surface registry capability-gated and fixture data outside `apps/desktop/ui`. Run bundle exclusion for fixture sentinels, test paths and names. Check EN/VI keys and accessible names when changing common components. Record fixture, visual, interactive accessibility and service-backed results separately.
