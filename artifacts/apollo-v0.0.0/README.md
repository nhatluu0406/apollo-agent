# Apollo

Local-first, multi-agent work system for Windows: Claude Cowork–style chat, files and results, combined with a Hermes/OpenClaw-style runtime (daemon, schedules, memory, channels). A Manager agent splits work across Codex CLI, Antigravity/Gemini CLI, Claude Code and DeepSeek, runs code in Docker labs, and keeps a source-backed Wiki.

**Status:** design and architecture only. No runtime code yet.

| Folder | Contents |
| --- | --- |
| `docs/apollo-v0/` | Architecture, orchestration, memory/Wiki, API, screens, scenarios and risks, dev stack (GitHub repos), roadmap S0–S9, decisions |
| `design/apollo-v0/` | Clickable offline HTML design (EN/VI, Light/Dark). Open `index.html`; `#/states` lists every state |
| `skills/` | Implementation skills for coding agents (backend → frontend) |
| `AGENTS.md` | Entry point for Codex / Gemini / Claude Code: what to read, which skill to use, non-negotiables |

**Start here (for Codex):** read `AGENTS.md`, then `docs/apollo-v0/ROADMAP.md`, and begin with slice S0 (skeleton) and S1 (one agent, one task).

```
node design/apollo-v0/verify-node.js      # design checks (no browser needed)
```
