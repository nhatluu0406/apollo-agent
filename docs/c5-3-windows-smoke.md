# C5.3 OpenAI Windows smoke

Opt-in qualification against the production OpenAI Responses endpoint. Offline workspace gates stay replay-only.

## Owner gate (Section 7)

Before live execution, approve:

- Destination `https://api.openai.com/v1/responses` (OpenAI, LLC)
- Model `gpt-5.4-mini-2026-03-17`, standard tier
- Synthetic Markdown only from `tests/fixtures/c5_3_smoke/scope/`, `"store": false`
- Request and token caps enforced via budget scope `openai-scope` (defaults: 500000 tokens, 2 requests per period)

Set `APOLLO_C53_LIVE_APPROVED=1` only after that approval. Supply the API key through a local UTF-8 file; never argv, chat, or repo files.

## Harness

| Step | Command |
| --- | --- |
| Prepare disposable profile | `.\scripts\c5_3_openai_windows_smoke.ps1 -Mode Prepare [-ProfileRoot <path>] [-CredentialFile <path>]` |
| Offline verifier (CI-safe) | `.\scripts\c5_3_openai_windows_smoke.ps1 -Mode OfflineValidate` |
| Live (production `apollo.exe`) | `.\scripts\c5_3_openai_windows_smoke.ps1 -Mode Live -CredentialFile <path> [-ApolloExe artifacts\apollo-v1.0.0\apollo.exe]` |

Library bootstrap (`c53-smoke-setup provision`) owns budget scope `openai-scope`, connection `openai-main`, optional profile shell, fixture project/sources under the copied `synthetic-scope`, and DPAPI credential install. The release CLI runs after `serve`: `execution profile put`, destination approval, `probe`, then `submit`, `wait`, and `show`. Live mode refuses a non-fixture `-ScopeRoot` and any `-ProfileRoot` that already contains `state.sqlite`.

Live mode refuses to run when `APOLLO_OPENAI_QUALIFICATION_REPLAY_*` is set. Offline validation runs `cargo test -p apollo-cli --test c5_3_smoke_harness_offline` (TLS replay, synthetic key file).

## Evidence

Live runs write `state/reports/c53-live-evidence.json` (gitignored). Summarize redacted outcomes in `state/reports/cursor.md`. In-flight Stop on live requires a second approved request; otherwise cite offline Stop from C5.3a replay tests.

## Data controls

Record applicable [OpenAI API data controls](https://developers.openai.com/api/docs/guides/your-data) for the synthetic smoke. Adapter requests always send `store: false`.