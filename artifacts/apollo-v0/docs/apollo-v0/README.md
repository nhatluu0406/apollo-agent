# Apollo v0 — new project design package

Apollo is a local-first, multi-agent work system for Windows. It combines the Claude Cowork experience (chat, voice, files and results side by side) with a Hermes/OpenClaw-style runtime (a daemon that owns state, schedules, memory and channels).

| Document | What it covers |
| --- | --- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Process topology (Rust core + TypeScript workers + Tauri), feature modules with separate APIs and schemas, domain model, lifecycle, policy tiers, performance budgets, storage, packaging, testing |
| [ORCHESTRATION.md](ORCHESTRATION.md) | Agent profiles, adapters (Codex, Antigravity/Gemini, Claude Code, DeepSeek), how the Manager plans, routes, reassigns and verifies, skill self-enable design, MCP, quotas and money, labs, channels, voice |
| [MEMORY-WIKI.md](MEMORY-WIKI.md) | Three memory layers, Wiki format, ingest/query/audit/restore, user edits and Notify Manager, multi-agent writes |
| [API.md](API.md) | Per-module endpoints, events, error codes and CLI mapping |
| [SCREENS.md](SCREENS.md) | Route map of the clickable design |
| [ROADMAP.md](ROADMAP.md) | Vertical slices S0–S9 for planning the implementation |
| [SCENARIOS.md](SCENARIOS.md) | Daily-use walkthroughs versus Cowork and Hermes, gaps found, fixes, risk register |
| [DEV-STACK.md](DEV-STACK.md) | GitHub repositories to reuse, CI and repo tooling |
| [DECISIONS.md](DECISIONS.md) | Owner decisions, ADRs, open questions |

**Clickable design:** [design/apollo-v0](../../design/apollo-v0/README.md). It is offline HTML with fixtures, in English and Vietnamese, Light and Dark.
