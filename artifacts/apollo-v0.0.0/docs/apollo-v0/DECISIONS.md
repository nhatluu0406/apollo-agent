# Apollo v0 — decisions and open questions

## Decided (from the owner, 14 Dec 2026)

| # | Decision |
| --- | --- |
| D1 | **Hybrid backend:** one Rust core with per-feature modules, a separate API namespace and schema per feature, and supervised worker processes for risky or heavy work (CLI agents, MCP, Office, STT, labs). |
| D2 | **Stack:** Rust + Tauri for the core, CLI and shell. Official TypeScript SDKs in Bun-compiled sidecars for ACP/CLI adapters, LLM APIs, MCP, Office and future gateways. React + TypeScript for the production frontend. |
| D3 | **Agents in scope:** Codex CLI (ChatGPT Plus), Antigravity / Gemini CLI, Claude Code, DeepSeek API (prepaid). Subscriptions are around 20 USD/month, so quota tracking is required. |
| D4 | **CLI agents keep their native tools and skills.** Apollo adds only what is missing. Agents may self-enable skills from their auto pool under the risk-tier policy (ORCHESTRATION §4). |
| D5 | **Labs:** Docker Desktop on the WSL2 backend. |
| D6 | **Files like Cowork:** view files in the app. Text and Markdown are editable inline. Office files are previewed, edited by agents through libraries, and edited by hand with an optional OnlyOffice container. License: MIT or Apache-2.0. |
| D7 | **Wiki and memory are managed by agents.** You may edit anything and notify the Manager. A weekly audit runs as well. |
| D8 | **Voice:** local STT, accuracy matters. The UI and plan come now; implementation comes later. |
| D9 | **Data may leave the machine.** Each agent has its own money budget. Prepaid balances are spent until empty or until the agent's cap. |
| D10 | **The Manager decides inside the project.** It asks you only for outside-the-project or impossible cases. |
| D11 | **Manager default model:** DeepSeek API (planned). Antigravity plans today's implementation work. |
| D12 | **Channels:** desktop app now. Telegram/Discord are designed in the architecture but implemented later. |
| D13 | **UI language:** English by default, with a Vietnamese option. |

## Architecture decision records (short)

- **ADR-1 Single writer.** Only `apollo-core` writes state. Workers return results. *Why:* crash safety, simple consistency, no locking across processes.
- **ADR-2 SQLite with one schema per module.** Modules never join across schemas. They use service traits. *Why:* isolation without running several databases.
- **ADR-3 Events with gapless sequence per entity.** *Why:* reconnecting clients, CLI watch, audit trail.
- **ADR-4 Policy at effect time, not plan time only.** *Why:* revocation, prompt-injection defence.
- **ADR-5 Content-addressed artifacts.** *Why:* exact evidence, cheap caching of previews and summaries.
- **ADR-6 Run-scoped skill and MCP injection.** Nothing is written into global CLI configs. *Why:* reproducibility, no side effects on your own CLI use.
- **ADR-7 Labs through the Docker Engine API.** No host shell. *Why:* auditability, isolation checks.

## Open questions for later (not blocking the design)

1. **Exact quota numbers per subscription.** Vendors may not expose them. Start with local counting plus calibration, and replace with vendor data where available.
2. **ACP support per CLI.** Codex, Antigravity and Claude Code may need community adapters or the stdio JSON fallback. Qualify each before marking it Ready.
3. **Sign-in start and sleep/reboot behaviour of the runner** (Windows lifecycle gate).
4. **Lab network allow list defaults** (npm, PyPI, GitHub only?).
5. **Evidence retention** (how long raw snapshots are kept).
6. **Embedding search:** off by default (BM25 only). Turn it on when the Wiki has more than about 2 k topics?
7. **STT model choice** (whisper.cpp small vs medium for Vietnamese) after an accuracy test.
