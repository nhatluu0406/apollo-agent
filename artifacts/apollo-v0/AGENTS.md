# AGENTS.md — Apollo

Instructions for coding agents (Codex, Gemini CLI, Antigravity, Claude Code) working in this repository.

## Read first

- Architecture: `docs/apollo-v0/README.md` (start with ARCHITECTURE, ORCHESTRATION, MEMORY-WIKI, SCENARIOS).
- Visual and behavioural spec: `design/apollo-v0/index.html` (open `#/states`).
- Plan: `docs/apollo-v0/ROADMAP.md` (slices S0–S9). Work one slice at a time.

## Pick the matching skill before you start

| Task touches… | Read |
| --- | --- |
| Rust core, API, SQLite, events, CLI | `skills/apollo-core-module/SKILL.md` |
| Request/response/event shapes, Rust↔TS types | `skills/apollo-contracts/SKILL.md` |
| A CLI or API agent, quotas, permission prompts | `skills/apollo-agent-adapter/SKILL.md` |
| Manager, routing, multi-agent, decisions | `skills/apollo-orchestrator/SKILL.md` |
| Memory, Wiki, search, knowledge graph | `skills/apollo-wiki-memory/SKILL.md` |
| Schedules, calendar, overdue, sleep/resume | `skills/apollo-scheduler/SKILL.md` |
| Docker labs, running code, GitHub repos | `skills/apollo-labs-docker/SKILL.md` |
| UI, React, Tauri, i18n, accessibility | `skills/apollo-frontend/SKILL.md` |
| Tests, CI, packaging, release | `skills/apollo-testing-release/SKILL.md` |

## Non-negotiables

1. Only `apollo-core` writes state; workers are stateless.
2. One API namespace and one schema per feature module; no cross-module table access.
3. Check policy at effect time. T3 actions always ask the user.
4. No test calls a real model, CLI or vendor; use fixtures.
5. Never write to the user's global CLI configs (`~/.codex`, `~/.claude`, `~/.gemini`); inject per run.
6. Synthetic data only in fixtures; no secrets in code, logs or the Wiki.

## Commands (once S0 exists)

```
cargo nextest run          # Rust tests
bun test                   # worker tests
cargo xtask contracts --check
node design/apollo-v0/verify-node.js
```
