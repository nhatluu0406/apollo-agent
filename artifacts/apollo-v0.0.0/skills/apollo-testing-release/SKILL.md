---
name: apollo-testing-release
description: Test and ship Apollo — deterministic fixture adapters and fake clock, contract tests, chaos tests (kill workers/core mid-run, reconnect, fill quotas), Playwright on the clickable design and the app, WebView2/IME checks, GitHub Actions on Windows runners, cargo-deny, Tauri build with signing and updater, export/import and nightly backups. Use this whenever the request is about tests, CI, flaky behaviour, packaging, installers, releases, or "is this ready to ship".
---

# Apollo testing and release

## Test pyramid

1. **Unit** (Rust `cargo nextest`, TS `bun test`).
2. **Contract**: every module API against golden examples; `cargo xtask contracts --check`.
3. **Scenario**: fixture adapters + fake clock, one test per rule in ORCHESTRATION and SCENARIOS (reassign, handoff, T3 asks, guards, catch-up policies, DST).
4. **Chaos**: kill `agent-host` mid-stream, kill the core during an effect, drop the client WebSocket, exhaust a quota window, stop Docker. Assert no duplicate effects (effect journal) and correct resume.
5. **UI**: Playwright against `design/apollo-v0/verify.html` patterns: four widths × two themes, no horizontal overflow, accessible names, journeys, focus return. Run the same suite against the production app.
6. **Manual gates per release**: real WebView2, Telex/VNI IME in the composer and editors, NVDA screen-reader pass, a clean Windows profile install.

No test may call a real model, CLI or vendor. Use recorded fixtures. Real-adapter smoke tests are opt-in (`APOLLO_LIVE=1`) and run on a developer machine.

## CI (GitHub Actions, `windows-latest`)

- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo nextest run`, `cargo deny check`.
- `bun install --frozen-lockfile`, `bun test`, `bun run typecheck`.
- `cargo xtask contracts --check`.
- Playwright (UI) with artifacts uploaded on failure.
- On tags: `tauri build` with code signing, the updater manifest, and `release-please` notes.

## Data safety in releases

Migrations are forward-only and tested on a copy of a real (synthetic) profile. Nightly `VACUUM INTO` backup kept 7 days. `apollo export` / `import` round-trip test. After import, schedules start paused.

## Done when

CI is green on Windows, the chaos suite passes three times in a row (no flakes), the manual gates are recorded in the release notes, and the installer upgrades over the previous version without data loss.
