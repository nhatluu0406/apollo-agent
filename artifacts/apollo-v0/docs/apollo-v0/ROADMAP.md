# Apollo v0 — delivery roadmap (vertical slices)

Each slice ends with a working CLI path, a working app screen, and contract tests. The slices are ordered so that each one builds on the last. This file is written to be planned from directly (for example by the Antigravity planner).

| # | Slice | Builds | Done when |
| --- | --- | --- | --- |
| S0 | **Skeleton** | Cargo workspace (`core`, `cli`, `tauri`, module crates), Bun workspace (`agent-host`, `mcp-host`, `doc-host`), JSON-RPC worker protocol, schema generation, event bus, SQLite migrations, `apollo serve` / `status` | The app connects and shows runner status. Killing a worker restarts it. Contract tests run in CI on Windows. |
| S1 | **One agent, one task** | `conversations`, `tasks`, `agents` (one profile), `cli:codex` adapter via stdio JSON, streaming, Stop, effect journal, idempotent submit | `apollo chat "…" --agent codex` and the app both stream one task to a verified answer with the same IDs. The GUI closes and reopens mid-run without losing it. |
| S2 | **Usage and spend** | `usage` ledger, quota windows (local count + calibration), DeepSeek balance and budget caps, Usage screen | A run updates the ledger. A capped agent stops at its cap. A quota-exhausted adapter shows its reset time. |
| S3 | **Manager and delegation** | `orchestrator`: plan DAG, routing score, parallel steps, reassignment receipts, verification, aggregation; DeepSeek and Antigravity adapters | One goal splits across 2–3 agents, survives one agent being unavailable, and returns one result with receipts. Plan preview shows estimated cost. |
| S4 | **Files and documents** | `files` tree, versions, Markdown/text editor, `doc-host` previews (docx/xlsx/pptx/pdf), attachments in chat | Attach a docx → the agent reads it → the output docx previews in the side panel. A Markdown edit creates a revision. |
| S5 | **Labs** | `labs` with Docker Engine API, isolation qualification, git clone, logs, test report, promote diff | `!codex fix failing test` in a GitHub repo runs in a lab and returns a passing test report and a diff. Promote applies the diff. |
| S6 | **Wiki and memory** | `wiki` single writer, ingest/query/audit/restore, tantivy search, agent memory, file watcher for external edits | A run updates a topic with a receipt. A weekly audit report runs. A user edit notifies the Manager. |
| S7 | **Skills and MCP** | native skill discovery, registry, auto-enable with risk tiers, `mcp-host`, Apollo MCP proxy for CLI agents | An agent self-enables a T1 skill with a receipt. A T3 install asks you. MCP calls are recorded. |
| S8 | **Decisions and schedules** | out-of-project decisions, grouped questions, schedules with missed-run policy | Outside-the-project access asks once. A weekly job runs with the GUI closed. |
| S9 | **Claude Code, Gemini, OnlyOffice, polish** | remaining adapters, OnlyOffice container add-on, i18n, accessibility, installer, updates | Clean install on a fresh Windows profile passes the end-to-end journeys. |
| Later | Voice STT · Telegram/Discord gateway · embeddings · sign-in start | — | Separate acceptance |

**Order rationale:** S1 and S2 prove the runtime and protect your quota before anything multi-agent spends it. S3 is the core value. S4 and S5 give the Cowork and lab experience. S6 and S7 make it smarter over time.
