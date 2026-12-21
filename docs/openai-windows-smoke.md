# OpenAI Windows smoke

Opt-in qualification against the production OpenAI Responses endpoint. Offline workspace gates stay replay-only.

## Owner gate (Section 7)

Before live execution, approve:

- Destination `https://api.openai.com/v1/responses` (OpenAI, LLC)
- Model `gpt-5.4-mini-2026-03-17`, standard tier
- Synthetic Markdown only from `tests/fixtures/openai-smoke/`, `"store": false`
- **One request** per smoke attempt via budget scope `openai-scope` (`period_request_cap = 1`) and token cap **500000** by default
- Effective **`max_output_tokens = 4096`** from the adapter default applied by `openai-smoke-setup provision` (no separate CLI flag)

Set `APOLLO_OPENAI_SMOKE_LIVE_APPROVED=1` only after that approval. Supply the API key through a local UTF-8 file; never argv, chat, or repo files.

## Harness

| Step | Command |
| --- | --- |
| Offline verifier (CI-safe) | `.\scripts\openai_windows_smoke.ps1 -Mode OfflineValidate` |
| Negative gates only | `.\scripts\openai_windows_smoke.ps1 -Mode HarnessGates` |
| Offline orchestration only (test-only replay) | `$env:APOLLO_OPENAI_SMOKE_OFFLINE_ORCHESTRATE=1; .\scripts\openai_windows_smoke.ps1 -Mode OfflineOrchestrate` |
| Live (clean tree → release build only) | `.\scripts\openai_windows_smoke.ps1 -Mode Live -CredentialFile <path>` |

Live smoke **always** runs `cargo build --release -p apollo-cli --locked` on a **clean** git checkout and records that executable’s SHA-256 plus source SHA after Cargo succeeds (no HEAD stamp shortcut). Offline `HarnessGates` exercise path/digest rejection with synthetic executables and `Test-LiveReleaseProvenanceOffline` (tampered digest, dirty-tree block) without live credentials (see [windows-verification-latency.md](windows-verification-latency.md)). Alternate paths (debug, portable preview, arbitrary `-ApolloExe`) are rejected via the same authorization checks used in live mode. File digests in the PowerShell helpers use .NET `SHA256` directly so `-NoProfile` hosted runs do not depend on resolving the `Get-FileHash` cmdlet.

Developer bootstrap (`openai-smoke-setup provision` under `scripts/openai-smoke-setup/`) owns budget scope, connection, profile shell (including 4096 output default), fixture project/sources, and DPAPI credential install. The release CLI runs after `serve`: destination approval, `execution profile put`, `probe`, then **one** `submit`, `wait`, and reopen verification. Shared reopen checks fetch the report artifact and **both** pinned source evidence objects, validate digests and markers, and compare execution/report metadata after restart without resubmitting.

Live mode refuses a non-fixture `-ScopeRoot` and any `-ProfileRoot` that already contains service state. The portable preview at `artifacts/apollo-v1.0.0/apollo-runner.exe` is never used for live smoke.

## Evidence

| Artifact | Path |
| --- | --- |
| Offline orchestration | `state/reports/openai-smoke-offline-evidence.json` |
| Live attempt | `state/reports/openai-smoke-live-evidence.json` |

Failures use schema `openai-smoke-failure/v1` (phase, error class/code, summary only—no raw process output). Summarize redacted outcomes in `state/reports/cursor.md`. Live Stop remains pending until observed; cite offline Stop from C5.3a replay tests until then.

## Data controls

Record applicable [OpenAI API data controls](https://developers.openai.com/api/docs/guides/your-data) for the synthetic smoke. Adapter requests always send `store: false`.