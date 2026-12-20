# Apollo v0 — agents, orchestration, skills and spend

## 1. Agent profiles

An **agent** is a named profile. It is not a vendor. Several agents can share one adapter: for example, a "Coder" and a "Test fixer" profile can both run on Codex CLI.

| Field | Meaning |
| --- | --- |
| `name`, `role`, `avatar`, `instructions` | Who the agent is and how it should work. Instructions are kept short and versioned. |
| `adapter` | `cli:codex` · `cli:gemini` · `cli:antigravity` · `cli:claude-code` · `api:deepseek` · `api:openai-compatible` |
| `model`, `params` | Model name, reasoning effort, temperature, context limit. Default = the adapter's default. |
| `skills` | native (discovered from the CLI) · assigned (pinned) · auto pool (may self-enable) · blocked |
| `mcp` | MCP servers this agent may use, with a per-tool allow list |
| `memory` | This agent's own memory scope (see [MEMORY-WIKI.md](MEMORY-WIKI.md)) |
| `budget` | Money per month (API agents) and/or a share of a subscription quota (CLI agents) |
| `permissions` | Highest risk tier it may use without asking, and allowed projects and labs |
| `concurrency` | Maximum parallel runs (default 1 for subscription CLIs) |

**Default team (fixtures in the design)**

| Agent | Adapter | Role | Why |
| --- | --- | --- | --- |
| **Manager** | `api:deepseek` (planned default). Antigravity is used today. | Plan, split, route, decide, check, summarise | Many short calls. Pay-as-you-go keeps subscription quotas free for heavy work. |
| **Coder** | `cli:codex` (ChatGPT Plus) | Code, tests and refactors in labs | Strong coding agent. Quota window metered. |
| **Researcher** | `cli:antigravity` / `cli:gemini` | Reading, research, long-context analysis | Large context. Separate quota. |
| **Reviewer** | `cli:claude-code` | Code and document review | Optional. Shown as "Not signed in" until connected. |
| **Writer** | `api:deepseek` | Reports, Vietnamese and English writing | Cheap. Stops at its own budget. |

## 2. Adapters

The `agent-host` worker (TypeScript) implements one interface per adapter:

```ts
interface Adapter {
  id: string;                                  // "cli:codex"
  detect(): Promise<Detection>;                // installed? signed in? version
  capabilities(): Capabilities;                // tools, skills dir, streaming, ACP, images, max context
  nativeSkills(): Promise<SkillRef[]>;         // what the CLI already brings
  start(run: RunSpec): AsyncIterable<AgentEvent>; // stream events: delta, tool_call, file_edit, usage, done
  cancel(runId: string): Promise<void>;
  usage(): Promise<UsageSnapshot>;             // quota windows or balance, if the vendor exposes it
}
```

- **CLI agents** run with their working directory inside a lab volume or a project worktree. They don't run in your real folder unless the grant allows it. Prefer ACP (Agent Client Protocol) where the CLI supports it. Fall back to the CLI's non-interactive JSON mode over stdio. Each CLI's support must be checked ("qualified") before its adapter is marked Ready.
- **API agents** use the provider SDK. Apollo runs the tool loop itself, so the policy engine sees every tool call.
- The adapter reports usage after every turn: tokens, requests and cost if known. When a vendor doesn't expose quota, Apollo counts locally and lets you calibrate it in Usage.

## 3. How the Manager coordinates

```mermaid
sequenceDiagram
  participant U as You
  participant M as Manager
  participant O as Orchestrator (core)
  participant A as Agents
  U->>M: Goal + attachments (+ voice note)
  M->>O: Proposed plan (DAG, agent per step, estimates)
  O->>O: Validate: grants, risk tier, budgets, quotas, concurrency
  O-->>M: Accepted / adjusted (e.g. Reviewer unavailable → reassign)
  par Parallel steps
    O->>A: Step 1 (Researcher)
    O->>A: Step 2 (Coder in Lab)
  end
  A-->>O: Events, artifacts, usage
  O->>M: Step results
  M->>O: Verify (tests, citations, checks) → aggregate
  O-->>U: One verified result + receipts
```

**Rules**

1. **Plan only when it helps.** A one-step task goes straight to the best agent.
2. **Direct address wins.** `!codex fix the failing test` skips planning and runs on that agent. The Manager still verifies and records the result.
3. **The Manager cannot raise permissions.** The orchestrator validates every plan. Child runs get the intersection of permissions.
4. **Bounded fan-out.** At most 4 parallel steps by default. Each adapter respects its own concurrency limit. The DAG is limited to 3 levels.
5. **Routing score** for each step candidate:
   ```
   score = fit(role, skills, past success) − cost_weight × est_cost − quota_pressure(adapter) − queue_delay
   ```
   Quota pressure rises sharply above 80 % of a window. When every candidate is blocked, the step waits for the earliest reset (status *waiting: quota*), or is reassigned if your policy allows a fallback.
6. **Self-decision.** The Manager resolves routine choices itself: reassign, retry, pick a lab image, use a cheaper model. It records each choice as a receipt that shows in the task timeline ("Reviewer not signed in → review given to Writer").
7. **Ask the user** only for T3 (outside the project, irreversible, over budget) or when no plan can succeed. The Manager groups related questions into one decision.
8. **Verification before success.** Runs pass the checks for their kind: tests in the lab for code, citation resolution for reports, schema validation for Office output, and a diff review by a second agent when the plan includes one.
9. **One result.** You see one answer with artifacts, checks, cost and receipts. Per-agent detail is one click away (Task › Plan).

## 4. Skills: reuse what a CLI already has, add only what is missing

**Sources**

- **Native:** discovered from each CLI (for example Claude Code skills folders, Codex `AGENTS.md`/prompts, Gemini extensions). They are listed read-only and never duplicated.
- **Apollo registry:** bundled, user and project skills (Markdown `SKILL.md` with front matter: `name`, `description`, `capabilities[]`, `risk`, `requires_mcp[]`).
- **MCP tools** appear in the same catalog, tagged with their server.

**Per-agent states:** `native` · `assigned` (always on) · `auto` (in the pool; may self-enable) · `blocked`.

**What "self-enable" means (proposal)**

1. **Compact index.** At planning time the orchestrator gives the agent (or the Manager, for planning) a short index of its auto-pool skills: name, one-line description, capability tags, risk tier. Each entry is about 30 tokens. Skills whose capabilities a native skill already covers are left out (deduplicated by capability tag).
2. **Agent chooses.** The agent asks for a skill by name (`enable_skill("excel-cleanup", reason)`).
3. **Policy check.** T0/T1 skills turn on immediately. T2 needs the agent's profile to allow T2. T3, or anything that needs a new install, becomes a decision for you.
4. **Inject only for this run.** API agents get the skill body in context. CLI agents get it written into a run-scoped skills or context folder inside the lab or worktree. Nothing is written into your global CLI config.
5. **Receipt and learning.** The timeline shows "Enabled *excel-cleanup* for run … because …". Usage and success are counted. After 3 successful uses, the skill is suggested as *assigned*. After 10 runs without use, or repeated failure, it is suggested for removal. You confirm with one click on the Skills screen.

This keeps context small (progressive disclosure), reuses what each CLI already does well, and never silently widens permissions.

## 5. MCP

- Servers are registered once (stdio command or remote URL) and run inside `mcp-host`. Tools are classified on registration: read or write, and a risk tier (overridable).
- Agents get MCP tools only through the assignment on their profile. API agents receive them as tool definitions. CLI agents get a run-scoped MCP config pointing at an Apollo proxy, so Apollo still sees, checks and records every call.
- Each server has a health status, version, last verification time and per-tool call counts.

## 6. Usage, quotas and money

| Meter type | Example | What Apollo tracks |
| --- | --- | --- |
| Rolling window quota | Codex (ChatGPT Plus): 5-hour window + weekly | Used % per window, reset time, runs in progress, forecast to exhaustion |
| Daily or request quota | Gemini/Antigravity, Claude Pro | Requests or tokens per window, reset time |
| Prepaid balance | DeepSeek | Balance, spend per agent, monthly cap per agent; hard stop at the cap |
| Monthly money budget | Any API agent | Cap in USD, alert at 80 %, stop at 100 % (or ask, per your policy) |

- **Ledger:** every run writes usage rows (adapter, agent, tokens in/out, requests, cost, window). Totals are derived from these rows and never edited.
- **Pre-flight estimate:** before a plan is accepted, the Manager estimates the cost per step. Plans over budget are trimmed or reassigned automatically. Only a plan that cannot fit becomes a question for you.
- **Exact numbers vs estimates:** many subscriptions don't expose exact quota numbers. Apollo marks those numbers as *estimated* and lets you calibrate them ("Codex said limit reached at 14:20").

## 7. Labs (sandboxes)

- Docker Desktop with the WSL2 backend. The core talks to the Docker Engine API (bollard) and never runs a raw shell on the host.
- A lab is created from a project folder (copied in, or a git worktree) or from a GitHub repo (cloned inside the container). Default policy: **no host mounts except the lab volume**, CPU/RAM limits, no network except package registries and the git remote (allow list), and a time limit.
- Agents run their commands inside the lab. Results (diff, test report, logs, preview URL on a random local port) come back as artifacts.
- **Promote** copies a lab diff back into the project as a reviewed file change (T2, Manager decides). Pushing to a remote is T3 and asks you.
- An isolation qualification runs on first use and after Docker updates. If it fails, labs are disabled with the reason shown. The seed prototype recorded exactly such a failure, so this check matters.

## 8. Channels (architecture only in v0)

The `channels` module binds a Telegram chat or Discord channel to your profile through a gateway worker that calls the same conversations API. Inbound messages, files and voice become messages. Outbound messages carry results, decisions (with buttons) and notifications. The gateway needs pairing, an allow list of sender IDs, rate limits, and T3 actions confirmed in the app or with a one-time code. Implementation is out of scope for v0.

## 9. Voice (UI in v0, local STT later)

The composer has push-to-talk and a recording state. The recording is stored as an attachment. A `stt-host` worker (whisper.cpp, Vietnamese and English models) will produce a transcript. You review the transcript before it is sent, and accuracy is measured per language. In the v0 design the transcript is a fixture.

## 10. Schedules, calendar and assigned tasks

Two kinds of timed work share one calendar:

- **Recurring schedules** (Hermes-style cron): one approved policy, many occurrences. Examples: weekly Wiki audit, morning digest.
- **Dated tasks:** a one-off task with a due time or a start time ("Friday 17:00, Writer drafts the weekly report"). You can create one from Chat ("remind the Writer on Friday…"), from the calendar (click a slot), or by dragging an existing task onto a day.

Every occurrence and dated task has: `agent` (or Manager), `project`, `starts_at` (UTC + time zone), `due_at` (optional), `estimate` (minutes, cost, quota %), `status`, `policy` (catch-up, overlap, deadline). The calendar has Month, Week and Agenda views. Each agent has a colour lane, and quota windows are shown as shaded bands, so you can see "Codex resets at 14:30" next to the work planned for it. The Manager uses the same data to spread heavy work across quota windows ("load balancing by calendar").

## 11. When the laptop was off: overdue and missed work

The runner can only execute while it is running. Apollo makes that limit explicit and recovers predictably.

**While off:** nothing runs and nothing is lost. Optional (Settings › Runner): register a Windows Task Scheduler entry *"Wake to run Apollo schedules"* for critical items (uses `WakeToRun`). It is off by default and needs AC power.

**On start (or resume from sleep), the scheduler runs a catch-up pass before anything else:**

1. It computes every occurrence and dated task whose `starts_at` passed while the runner was down (using the last-heartbeat time stored every 30 s).
2. It applies each item's **catch-up policy**:

| Policy | Behaviour | Default for |
| --- | --- | --- |
| `run_once` | Run one coalesced occurrence now, covering the whole missed period (e.g. one digest for 3 missed days) | Digests, audits, reports |
| `run_all` | Replay each missed occurrence in order, with its own date label | Per-day records that must exist (e.g. daily price log) |
| `skip` | Record as *missed*, run at the next normal time | Time-sensitive items (e.g. "morning greeting") |
| `ask` | Put it in the Catch-up review | Items with T3 effects or high cost |

3. **Grace window** per item (default 12 h for daily, 3 days for weekly). Past the window, `run_once` becomes `skip` unless you set otherwise.
4. **Deadlines:** a dated task past its `due_at` is marked **Overdue**. The Manager re-plans it immediately if it can still help (e.g. the report is late but still useful), or asks you if the result would be pointless or costly.
5. **Quota and order:** catch-up work is queued through the normal router. It never bursts: at most 2 catch-up runs at once, and expensive items spread across quota windows. Interrupted runs from before shutdown resume from their checkpoints first.
6. **One summary, not ten pop-ups:** a "While you were away" panel opens on Home. It lists what ran automatically, what was skipped and why, what is overdue, and anything that needs you. Each item has a single action (Run now, Skip, Reschedule). The same summary goes to Telegram/Discord later.

**Clock and time-zone safety:** times are stored in UTC with the schedule's IANA time zone. DST gaps and overlaps follow the documented rule (skip a non-existent local time, run once in an ambiguous hour). A wall clock that jumps backwards never duplicates an occurrence, because each occurrence has an idempotency key (`schedule_id + local_date + slot`).
