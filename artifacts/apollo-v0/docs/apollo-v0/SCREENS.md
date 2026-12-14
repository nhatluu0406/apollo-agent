# Apollo v0 — screens and routes

Clickable design: [design/apollo-v0/index.html](../../design/apollo-v0/index.html). Every route opens directly and works with reload and browser Back.

| Route | Screen | Purpose | API modules |
| --- | --- | --- | --- |
| `#/welcome` | First run | Runner, agent detection, DeepSeek key, Docker check, first project | system, agents, labs, projects |
| `#/home` | Home | "While you were away" catch-up summary, composer, journeys, Needs you, Running, Recent results, Team status, Usage | conversations, tasks, decisions, agents, usage |
| `#/chat`, `#/chat/:taskId` | Chat | Conversation with the Manager or one agent. Plan block, receipts, decisions, verified result. Workspace panel with Plan, Files and Lab tabs (Cowork-style) | conversations, tasks, orchestrator, files, labs |
| `#/tasks/:taskId` | Plan & runs | Plan DAG, steps per agent, Manager receipts, spend, events | tasks, orchestrator, usage |
| `#/inbox`, `#/inbox/:id` | Inbox | Only outside-project or impossible decisions. Same record as in Chat. | decisions |
| `#/agents`, `#/agents/:id/:tab` | Agents | Profile, adapter and model, skills (native, assigned, auto, blocked), MCP, memory, budget and quota, activity | agents, skills, mcp, memory, usage |
| `#/skills`, `#/skills/:id` | Skills | Apollo registry and native CLI skills, risk tier, usage, auto-enable suggestions | skills |
| `#/mcp`, `#/mcp/:id` | MCP servers | Server health, tools with read/write and risk tier, agent access | mcp |
| `#/usage` | Usage & quotas | Subscription windows, prepaid balance, spend chart, routing policy, per-agent budgets, ledger | usage |
| `#/files/:project/:path` | Files | Tree, viewers (Markdown, code, docx, xlsx, pptx, pdf), Markdown/text editor with Notify Manager, version history, OnlyOffice add-on | files |
| `#/knowledge/:project/:topic`, `?tab=audit`, `?tab=graph` | Knowledge | Wiki topics with citations, revisions and restore, user edit with Notify Manager, weekly audit report, knowledge graph (clusters, focus, time, evidence lens) | wiki |
| `#/labs`, `#/labs/:id?tab=` | Labs | Docker sandboxes: terminal, tests, changes (diff), preview, config, promote diff | labs |
| `#/schedules?view=calendar|list`, `#/schedules/:id` | Schedules | Calendar (Month/Week/Agenda) of recurring occurrences and dated tasks per agent, quota-reset bands, overdue markers; list of policies; Pause/Resume/Run now; catch-up policy | schedules, tasks, usage |
| `#/activity` | Activity | History of tasks and runs, accent-insensitive search | tasks |
| `#/settings/:section` | Settings | General (language, theme, density), Agents & accounts, Runner, Documents (OnlyOffice), Channels (planned), Voice (planned), Storage & privacy, About | settings, system, channels, voice |
| `#/states` | Design states | Journeys, states and viewers, set up with fixture data | prototype only |

**Global UI:**
- Command palette (Ctrl+K)
- Notifications drawer (F8)
- Language toggle (EN/VI)
- Theme menu
- Sidebar collapse (Ctrl+B)
- Side panel toggle (Ctrl+.)
- Composer triggers: `!` agent, `@` file, `/` skill, `#` workflow. The composer also has attachments, drag and drop, and voice (push to talk, local STT planned).
