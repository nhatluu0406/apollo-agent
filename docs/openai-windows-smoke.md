# OpenAI Windows smoke

Opt-in qualification against the production OpenAI Responses endpoint. Offline workspace gates stay replay-only.

## Owner gate (Section 7)

Before live execution, approve:

- Destination `https://api.openai.com/v1/responses` (OpenAI, LLC)
- Model `gpt-5.4-mini-2026-03-17`, standard tier
- Synthetic Markdown only from `tests/fixtures/openai-smoke/`, `"store": false`
- Request and token caps enforced via budget scope `openai-scope` (defaults: 500000 tokens, 2 requests per period)

Set `APOLLO_OPENAI_SMOKE_LIVE_APPROVED=1` only after that approval. Supply the API key through a local UTF-8 file; never argv, chat, or repo files.

## Harness

| Step | Command |
| --- | --- |
| Offline verifier (CI-safe) | `.\scripts\openai_windows_smoke.ps1 -Mode OfflineValidate` |
| Offline orchestration only (test-only replay) | `$env:APOLLO_OPENAI_SMOKE_OFFLINE_ORCHESTRATE=1; .\scripts\openai_windows_smoke.ps1 -Mode OfflineOrchestrate` |
| Live (release `apollo.exe` from this checkout) | `.\scripts\openai_windows_smoke.ps1 -Mode Live -CredentialFile <path> [-ApolloExe target\release\apollo.exe]` |

Developer bootstrap (`openai-smoke-setup provision` under `scripts/openai-smoke-setup/`) owns budget scope `openai-scope`, connection `openai-main`, profile shell, fixture project/sources under the copied `synthetic-scope`, and DPAPI credential install. The release CLI runs after `serve`: destination approval, `execution profile put`, `probe`, then `submit`, `wait`, and `show`. Live mode refuses a non-fixture `-ScopeRoot` and any `-ProfileRoot` that already contains service state. The portable preview at `artifacts/apollo-v1.0.0/apollo.exe` is not used as the smoke default.

Live mode refuses to run when `APOLLO_OPENAI_QUALIFICATION_REPLAY_*` is set. Offline validation runs `cargo test -p apollo-cli --test openai_smoke_harness_offline`, helper tests under `openai-smoke-setup`, and PowerShell `OfflineOrchestrate` with `openai-smoke-replay` (TLS replay, synthetic key file).

Release smoke builds: `cargo build --release -p apollo-cli --locked` (no `qualification-fixture`). Offline orchestration builds `apollo-cli` with `--features qualification-fixture` for replay overrides only.

## Evidence

| Artifact | Path |
| --- | --- |
| Offline orchestration | `state/reports/openai-smoke-offline-evidence.json` |
| Live attempt | `state/reports/openai-smoke-live-evidence.json` |

Summarize redacted outcomes in `state/reports/cursor.md`. Live Stop remains pending until observed on a dedicated attempt; cite offline Stop from C5.3a replay tests until then. Evidence records executable SHA-256 and the checkout SHA used to build or select the binary.

## Data controls

Record applicable [OpenAI API data controls](https://developers.openai.com/api/docs/guides/your-data) for the synthetic smoke. Adapter requests always send `store: false`.