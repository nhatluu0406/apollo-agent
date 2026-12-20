# Apollo v0 — system architecture

Status: **design baseline for a new project.** Nothing here is implemented yet. The clickable design lives in [design/apollo-v0](../../design/apollo-v0/index.html). Decisions and open questions are in [DECISIONS.md](DECISIONS.md).

## 1. What Apollo is

Apollo is a local-first, multi-agent work system for one person on Windows. It combines two ideas:

- **Claude Cowork:** you hand over a goal by chat, voice or file. Results, files and documents open next to the conversation, where you can read and edit them.
- **Hermes / OpenClaw:** a daemon that keeps running when the window closes. It owns state, runs schedules, keeps memory, and can be reached from the console and later from Telegram or Discord.

You talk to a **Manager agent** or address a specific agent directly. The Manager plans, splits the work across agents (Codex CLI, Antigravity/Gemini CLI, Claude Code, DeepSeek API…), runs code in isolated Docker labs, checks the results, updates the project Wiki and returns one verified result. It decides on its own inside the project and asks you only when something is outside the project or impossible.

**Design goals, in order**

1. Few user actions: one message is usually enough.
2. Work never depends on the GUI: close the window and runs keep going.
3. Spend control: subscription quotas and prepaid balances are tracked, and the Manager routes work to stay inside them.
4. Exact evidence: every result links to the sources, files, diffs and tests it used.
5. Performance: low idle cost, fast UI, streaming progress.
6. Clean boundaries: each feature has its own API and data, so changing one feature doesn't break another.

## 2. Process topology

```mermaid
flowchart LR
  subgraph Clients
    UI["Tauri app (React + TS)"]
    CLI["apollo CLI"]
    GW["Channel gateway (Telegram / Discord) — later"]
  end
  subgraph Core["apollo-core (Rust, one process)"]
    API["Local API: HTTP + WebSocket\n/v0/<feature>/…"]
    BUS["Event bus + run state machine"]
    MODS["Feature modules"]
    DB[("SQLite (WAL)\none schema per module")]
    SUP["Process supervisor"]
  end
  subgraph Workers["Supervised workers (stateless)"]
    AH["agent-host (TS/Bun)\nCLI agents via ACP/stdio, LLM API SDKs"]
    MH["mcp-host (TS/Bun)\nMCP servers via official SDK"]
    DH["doc-host (TS/Bun)\nOffice read/write, previews"]
    STT["stt-host — later\nwhisper.cpp"]
  end
  subgraph Ext["External"]
    CLIs["codex · gemini/agy · claude"]
    APIs["DeepSeek / OpenAI-compatible APIs"]
    DOCKER["Docker Desktop (WSL2)"]
    OO["OnlyOffice add-on (container, optional)"]
  end
  UI -- typed IPC --> API
  CLI --> API
  GW -.-> API
  API --> MODS --> DB
  MODS --> BUS
  SUP --> AH & MH & DH & STT
  AH --> CLIs & APIs
  MODS -- Docker Engine API --> DOCKER
  DH -.-> OO
```

| Process | Language | Lifetime | Holds state? | Why separate |
| --- | --- | --- | --- | --- |
| `apollo-core` | Rust (Tokio, axum, rusqlite, tantivy, bollard) | Always on while the runner runs. Starts from the console, the tray, or later at sign-in. | **Yes.** It is the only writer. | Reliability and low RAM. Owns the policy and every state transition. |
| Tauri app | Rust shell + React/TS | Optional. It can close at any time. | No (UI cache only) | A client like any other |
| `apollo` CLI | Rust | Per command | No | Scripts, CI and power use. Same API as the app. |
| `agent-host` | TypeScript, compiled with Bun | Started on demand, pooled per adapter | No | Official ACP and LLM SDKs. A crash stays in this process. |
| `mcp-host` | TypeScript | One per active MCP server set | No | Official MCP SDK. MCP servers are third-party code. |
| `doc-host` | TypeScript | On demand, idle timeout 2 min | No (caches by content hash) | docx/xlsx/pptx libraries, HTML/PDF previews |
| Lab containers | Any (Docker) | Per lab | Only their own volume | Isolation for running code |
| Channel gateway | TypeScript | Later | No | Messaging SDKs. It calls the API like the CLI does. |

**Rule:** workers never write Apollo state. They return results and events to the core over JSON-RPC (stdio). The core validates, records and applies them. When a worker crashes, the core restarts it and resumes the run from its last checkpoint.

## 3. Feature modules (one API and one schema each)

Each module is a Rust crate with its own API namespace, its own SQLite schema (table prefix), its own events and its own tests. Modules talk to each other only through typed service traits and domain events, never through each other's tables.

| Module | API namespace | Owns | Depends on |
| --- | --- | --- | --- |
| `system` | `/v0/system` | runner status, version, capabilities, health, diagnostics | — |
| `projects` | `/v0/projects` | registered folders, project grants, path validation | system |
| `conversations` | `/v0/conversations` | threads, messages, attachments, voice notes | projects, files |
| `tasks` | `/v0/tasks` | tasks, plans (DAG), runs, steps, attempts, checkpoints, effect journal | agents, policy |
| `orchestrator` | `/v0/orchestrator` | Manager planning, delegation, routing decisions, aggregation | tasks, agents, usage |
| `agents` | `/v0/agents` | agent profiles, adapters, model settings, assigned skills and MCP, budgets | skills, mcp, usage |
| `skills` | `/v0/skills` | skill registry, native-skill discovery, auto-enable policy, activation receipts | — |
| `mcp` | `/v0/mcp` | MCP server registry, tool catalog, risk tier per tool, health | — |
| `usage` | `/v0/usage` | quota windows, prepaid balances, cost ledger, forecasts, routing hints | agents |
| `decisions` | `/v0/decisions` | out-of-project and impossible-case questions, answers, expiry | tasks |
| `memory` | `/v0/memory` | agent memory items (per agent), user preferences | agents |
| `wiki` | `/v0/wiki` | Markdown Wiki per project, revisions, receipts, conflicts, audits, search index | files, memory |
| `files` | `/v0/files` | file tree, versions, previews, edits, locks, OnlyOffice sessions | projects |
| `labs` | `/v0/labs` | sandboxes (Docker), images, mounts, network policy, logs, test results | projects, tasks |
| `schedules` | `/v0/schedules` | recurring jobs, occurrences, missed-run policy | tasks |
| `channels` | `/v0/channels` | Telegram/Discord bindings (**architecture only in v0**) | conversations |
| `voice` | `/v0/voice` | recordings, local STT jobs (**UI only in v0; STT later**) | conversations |
| `settings` | `/v0/settings` | appearance, language, storage, security | — |

**Kernel services every module shares:** the event bus (per-entity monotonic sequence), the clock, IDs (ULID with a type prefix: `task_…`, `run_…`), the policy engine, the process supervisor, the secret store (Windows Credential Manager) and structured logging.

Separate APIs give you the isolation you asked for (one feature can change without breaking another). Sharing one process keeps idle RAM and latency low.

## 4. Core domain model

```mermaid
erDiagram
  PROJECT ||--o{ TASK : contains
  CONVERSATION ||--o{ MESSAGE : has
  MESSAGE ||--o{ ATTACHMENT : carries
  CONVERSATION ||--o{ TASK : starts
  TASK ||--|| PLAN : has
  PLAN ||--o{ STEP : "DAG of"
  STEP ||--o{ RUN : "attempts"
  RUN }o--|| AGENT : "executed by"
  AGENT }o--o{ SKILL : "native / assigned / auto"
  AGENT }o--o{ MCP_SERVER : uses
  AGENT ||--o{ MEMORY_ITEM : remembers
  AGENT }o--|| ADAPTER : "runs on"
  ADAPTER ||--o{ QUOTA_WINDOW : "metered by"
  RUN ||--o{ EVENT : emits
  RUN ||--o{ ARTIFACT : produces
  RUN }o--o| LAB : "runs in"
  RUN ||--o{ DECISION : "may raise"
  PROJECT ||--o{ WIKI_TOPIC : "knows"
  WIKI_TOPIC ||--o{ REVISION : versions
```

- **Task:** what you asked for. It has one **Plan**, a DAG of **Steps**. Each step is assigned to an agent. A simple task is a plan with one step and no visible planning.
- **Run:** one attempt at one step by one agent. Retry, resume and reassignment create new runs. A completed effect recorded in the effect journal is never repeated.
- **Agent:** a profile (name, role, instructions), an **adapter** (`cli:codex`, `cli:gemini`, `cli:antigravity`, `cli:claude-code`, `api:deepseek`, `api:openai-compatible`), model settings, skills, MCP servers, memory, budget and permissions.
- **Artifact:** a versioned output (file, report, diff, test log, preview) with content hash and provenance (run, agent, sources).

## 5. Run lifecycle and streaming

```
queued → planning → running ⇄ waiting (decision | quota | dependency) → verifying → succeeded
                                └→ failed | cancelled | interrupted (resume from checkpoint)
```

- Each event carries `{schema, entity, seq, at_utc, type, payload}`. Sequence numbers are gapless per run and per task. Clients subscribe over WebSocket with `?after=<seq>`. On a gap they fetch a snapshot, then resume.
- Tokens stream as coalesced `delta` events, flushed every 100 ms or 2 KB. Only meaningful transitions are persisted at full fidelity. Raw token streams are kept in a ring buffer and dropped after the run unless debug retention is on.
- **Stop run**, **pause schedule** and **stop runner** have different meanings, and each has its own button.

## 6. Policy and permissions

Effective permission for one tool call:

```
allowed = agent.permissions ∩ project.grant ∩ task.scope ∩ tool.risk_policy
```

| Risk tier | Examples | Who decides |
| --- | --- | --- |
| T0 — instructions only | Skill text, reading Wiki | Automatic |
| T1 — read inside project | Reading files, read-only MCP tools, web reads | Automatic, logged |
| T2 — write inside project or lab | Writing files, running code in a lab, Wiki updates, git commit in a lab | **Manager decides**, logged with a receipt |
| T3 — outside project or irreversible | Paths outside the project, pushing to a remote, sending messages, spending above budget, installing a new skill or MCP server from the internet | **Ask you** (one decision record) |

- A tool result, a document or model output **never** grants permission (defence against prompt injection). The policy engine checks again before every effect, so revoking a grant stops the next action.
- Secrets live in Windows Credential Manager and are passed to workers only as scoped environment variables at spawn time. They never reach the renderer, logs or Wiki.

## 7. Performance budgets

| Area | Budget | How |
| --- | --- | --- |
| Core idle | ≤ 40 MB RAM, ~0 % CPU | Tokio, no polling. Workers start on demand. |
| Worker pool | ≤ 3 hot sidecars by default | Idle timeout 2 min. One `agent-host` process can serve several adapters. |
| App cold start | ≤ 1.5 s to an interactive Home | Tauri + code-split React. Snapshot from the core on connect. |
| First progress after Send | ≤ 300 ms (accepted), ≤ 2 s (first agent event) | Optimistic UI, accept-then-plan |
| Event fan-out | ≥ 2 000 events/s | Broadcast channel, coalesced deltas |
| Search (Wiki + files) | ≤ 50 ms p95 on 10k pages | tantivy, incremental indexing, rebuildable |
| UI lists | 60 fps with 10k rows | Virtualized lists, windowed timelines |
| Lab start | ≤ 3 s warm, ≤ 20 s cold | Pre-pulled images, warm pool of 1, layer cache |
| Office preview | ≤ 1 s cached, ≤ 4 s first | Render by content hash, cached in the artifact store |

## 8. Storage layout

```
%LOCALAPPDATA%\Apollo\profiles\<profile>\
  apollo.db                 SQLite (WAL): all module schemas
  artifacts\<sha256>        content-addressed artifacts and evidence snapshots
  wiki\<project>\           Markdown Wiki (index.md, log.md, topics\*.md), readable without Apollo
  memory\<agent>\           agent memory (Markdown + front matter)
  labs\<lab>\               lab volumes (outside project folders)
  index\                    search index (rebuildable)
  logs\                     structured logs (rotated, redacted)
```

Project folders stay where you keep them. Apollo writes into a project only within its grant, and every write is versioned in `files` so it can be restored.

## 9. Packaging, updates and operations

- One Windows installer (Tauri bundler): app, `apollo-core.exe`, `apollo.exe` (CLI), and the Bun-compiled worker exes as Tauri sidecars. Signed builds with an update channel.
- `apollo serve` runs the core in the foreground. `apollo service install` registers a per-user background task (later gate). The tray icon shows runner status and running work.
- `apollo doctor` exports redacted diagnostics. `apollo export` and `apollo import` move a profile.
- Open source under MIT or Apache-2.0. OnlyOffice runs as an optional separate container (AGPL stays in its own process). Fonts are under OFL.

## 10. Testing strategy

- Contract tests per module API. JSON Schemas are generated from the Rust types and shared with the TS workers and the frontend.
- Deterministic fixture adapters: a scripted CLI agent, a scripted LLM and a fake clock, so the Manager, delegation, quota routing and schedules can be tested without spending quota.
- Chaos tests: kill workers mid-run, kill the core mid-effect, reconnect clients, and fill a quota window.
- Lab isolation qualification on every release: filesystem boundary, network policy and resource limits.
- UI: component tests, the clickable design as the visual reference, and WebView2 checks for IME (Telex/VNI), focus and high contrast.

## 11. Hardening decisions (from user scenarios)

These were added after walking through daily use in [SCENARIOS.md](SCENARIOS.md):

1. **Scheduler heartbeat and catch-up pass.** The core writes a heartbeat every 30 s. On start or resume it computes the missed occurrences and overdue dated tasks, and applies per-item catch-up policies (`run_once`, `run_all`, `skip`, `ask`) with grace windows and concurrency 2. It then shows one "While you were away" summary. An optional Windows Task Scheduler entry can wake the PC for critical items. See ORCHESTRATION §10–11.
2. **CLI agents run on the host, code runs in Docker.** Each writing step gets its own git worktree under the labs folder. Untrusted execution goes through the `lab.exec` MCP tool into the container. CLI tokens never enter containers.
3. **Permission prompts are brokered.** CLI permission requests (ACP `request_permission`, or the stdio equivalent) are answered by the policy engine. A 60 s watchdog turns a hanging prompt into a decision.
4. **Handoff packets** for reassignment mid-run: goal, step, diff, test status, summary.
5. **Run guards:** per-task budget, replan cap, tool-call cap, loop detection, wall-clock timeouts.
6. **Provenance on decisions:** a decision shows whether you or content asked for it.
7. **Wiki as a local git repo**, plus a hierarchical catalog, hybrid retrieval, roll-ups and storage tiers. See MEMORY-WIKI §7–8.
8. **Adapter self-test and Degraded state** after CLI updates.
9. **Follow-ups continue the same task**, and artifacts get new revisions.
10. **Nightly SQLite backup** (`VACUUM INTO`, 7 days), export/import, restore with schedules paused.

## 12. Development stack

Reusable GitHub projects, CI and repository layout are listed in [DEV-STACK.md](DEV-STACK.md). Implementation skills for coding agents live in [`skills/`](../../skills/README.md) and are indexed by [`AGENTS.md`](../../AGENTS.md).

See [ORCHESTRATION.md](ORCHESTRATION.md), [MEMORY-WIKI.md](MEMORY-WIKI.md), [API.md](API.md), [SCREENS.md](SCREENS.md) and [ROADMAP.md](ROADMAP.md).
