# Apollo implementation skills

Agent Skills (`SKILL.md` + optional `references/`) for building Apollo with coding agents (Claude Code, Codex, Gemini CLI/Antigravity). Each skill is a focused working guide. The architecture docs in `docs/apollo-v0/` remain the source of truth.

| Skill | Use it for |
| --- | --- |
| [apollo-core-module](apollo-core-module/SKILL.md) | Rust feature modules: API namespace, schema, events, policy, CLI |
| [apollo-contracts](apollo-contracts/SKILL.md) | Rust → JSON Schema → TypeScript, versioning, compatibility |
| [apollo-agent-adapter](apollo-agent-adapter/SKILL.md) | Codex / Gemini / Antigravity / Claude Code / DeepSeek adapters |
| [apollo-orchestrator](apollo-orchestrator/SKILL.md) | Manager planning, routing, handoff, guards, decisions, verification |
| [apollo-wiki-memory](apollo-wiki-memory/SKILL.md) | Memory layers, Wiki single writer, retrieval at scale, audit, graph edges |
| [apollo-scheduler](apollo-scheduler/SKILL.md) | Cron, dated tasks, catch-up after downtime, overdue, DST |
| [apollo-labs-docker](apollo-labs-docker/SKILL.md) | Docker labs, worktrees, `lab.exec`, isolation qualification |
| [apollo-frontend](apollo-frontend/SKILL.md) | React/Tauri app ported from `design/apollo-v0` |
| [apollo-testing-release](apollo-testing-release/SKILL.md) | Fixtures, chaos tests, Playwright, Windows CI, signing |

## Using them with each agent

- **Claude Code:** copy or symlink this folder to `.claude/skills/` in the repo.
- **Codex CLI / Gemini CLI / Antigravity:** `AGENTS.md` at the repo root indexes these skills. Agents read the skill that matches the task before starting.
- **Apollo itself (later):** these files are valid Apollo registry skills (front matter `name`, `description`), so Apollo's agents can self-enable them when working on Apollo.

The skills were drafted from the architecture without an evaluation run yet. Before relying on them heavily, run 2–3 real implementation tasks per skill and refine them (the skill-creator eval loop).
