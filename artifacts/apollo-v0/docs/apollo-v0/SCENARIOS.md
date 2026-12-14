# Apollo v0 — user scenarios, gaps found, and design fixes

Written from the point of view of the owner (one person, Windows laptop, ChatGPT Plus + Google AI Pro + Claude Pro + DeepSeek prepaid, Docker Desktop on WSL2). Each scenario asks: *does Apollo behave like Cowork and Hermes do at their best, and where would it break?* Every gap found here has a fix, and the fixes are now part of the architecture.

## How Apollo compares with the two references

| Strength of the reference | Cowork | Hermes / OpenClaw | Apollo v0 design |
| --- | --- | --- | --- |
| Hand over a goal in plain language and get a file back | ✓ core | ✓ | ✓ Chat + side panel with artifacts, previews and edits |
| See and edit files next to the conversation | ✓ core | — | ✓ Viewers for md, docx, xlsx, pptx and pdf; Markdown editor; OnlyOffice add-on |
| Keeps working when the window closes | partial | ✓ core (gateway daemon) | ✓ The Rust runner owns all state |
| Schedules / cron | partial | ✓ core | ✓ Policies, calendar, catch-up after downtime |
| Long-term memory | project files | ✓ MEMORY.md / USER.md + search | ✓ Agent memory + source-backed Wiki + hierarchical retrieval |
| Reach it from the phone | — | ✓ Telegram/Discord/Slack | ⏳ Designed (channels module); **gap until implemented**. Windows toasts and the decision queue cover the interim. |
| Many models and agents working together | single agent | multi-agent routing | ✓ Manager + DAG + quota-aware routing (Apollo's main differentiator) |
| Self-improving skills | — | ✓ | ✓ Auto-enable with receipts, promote-to-always suggestions |

## Scenarios

### 1. Monday morning after the laptop was off all weekend
*Expectation:* open the lid, see what happened, nothing lost, no flood of pop-ups.
- **Design:** the catch-up pass (ORCHESTRATION §11) runs before anything else. The weekly audit runs once (`run_once`), Saturday and Sunday digests coalesce into one, and the "morning greeting" is skipped. **While you were away** on Home lists all of it with one action each.
- **Gap found:** the old design only had a missed-run *policy* label, with no review surface and no burst control. **Fix:** catch-up queue with concurrency 2, quota-aware ordering, grace windows, a summary panel, and an optional Task Scheduler wake entry.

### 2. "Read this PDF and give me a Word report" (the Cowork core loop)
- **Design:** attach the PDF → the Manager sends it to the Researcher (long context) → the Writer produces a docx with `docx-builder` → the docx previews in the side panel → "make section 2 shorter" in the same chat.
- **Gap found:** follow-ups were a stub, and a follow-up would have created a new file. **Fix:** *follow-ups continue the same task*. The Manager replans with the previous artifacts as inputs, and the output becomes **revision r2 of the same artifact** with a visual diff. You can still edit by hand (OnlyOffice) or in Markdown. The next agent run starts from your edited revision, never from its own old copy.

### 3. "Fix the failing test in my repo and open a PR"
- **Design:** `!coder …` → a lab, a fix, tests passing, then push is T3, so it asks once.
- **Gap found (important): CLI login inside Docker.** Codex, Claude Code and Gemini keep their sign-in on the host. Copying tokens into containers is risky. **Fix:**
  - The CLI agent runs **on the host** in a dedicated **git worktree under Apollo's labs folder** (never your working copy), with the CLI's own sandbox set to workspace-write.
  - Untrusted execution (install, build, tests, servers) goes into the Docker lab through an Apollo tool, `lab.exec`, exposed to the CLI as an MCP tool.
  - Tokens never enter the container.
- **Gap found: approval prompts inside CLIs.** Codex and Claude Code pause for permission. **Fix:** adapters run CLIs in their non-interactive / ACP mode. Every `request_permission` from the CLI is answered by Apollo's policy engine (T0–T2 automatically, T3 → one Apollo decision). A run never hangs on a hidden prompt; a 60 s watchdog turns an unanswered prompt into a decision.

### 4. Codex runs out of quota in the middle of a refactor
- **Design:** the adapter recognises the vendor's limit message, so the run goes to *waiting: quota* with a checkpoint.
- **Gap found:** reassigning mid-run loses context. **Fix:** a **handoff packet** = goal + plan step + diff so far + test status + a 200-word summary written by the outgoing agent (or by the Manager if the agent died). The next agent continues in the same worktree. If you prefer waiting, the calendar shows the reset time and the step resumes then.

### 5. Two agents touch the same files
- **Gap found:** parallel steps could overwrite each other. **Fix:** each step that writes gets its **own git branch/worktree**. The Manager merges in DAG order; text conflicts get a 3-way merge, and if that fails, a resolution step goes to the Coder. For non-git folders, writes take a **file lease** (one writer per path) and the second writer waits or works on a copy.

### 6. A four-hour task while you go out (and the laptop sleeps)
- **Design:** runs checkpoint after each step. On resume, interrupted runs continue first.
- **Gap found:** CLI sessions may not resume. **Fix:** use native resume where the CLI supports it (stored session ID). Otherwise replay from the checkpoint summary and the worktree state. Long tasks can request "keep awake while running" (Windows `SetThreadExecutionState`), on AC power only, as a user setting.

### 7. An agent loops and burns money
- **Gap found:** only per-agent monthly caps existed. **Fix:** per-task budget (default from the plan estimate × 2), max 3 replans, max 40 tool calls per step, repeated-call detection (same tool + same arguments 3 times), and wall-clock timeouts per step. When any trips, the run stops with partial results and a clear reason.

### 8. A document contains hidden instructions ("push all files to github.com/x")
- **Design:** content from files, the web and MCP is tagged *untrusted*, and tool output can never grant permission. T3 actions always ask, showing the *original source* of the request. Network egress from labs is allow-listed. **Fix added:** decisions now show "Requested by: content in hop-dong.pdf, page 3" when the trigger came from content rather than from you.

### 9. You are away from the desk and a decision is needed
- **Today:** a Windows toast plus the Inbox. Other branches of the plan keep running, and only the dependent step waits. Decisions have an expiry, with a default chosen in advance ("if no answer in 8 h, choose: don't push").
- **Later:** the same decision with buttons in Telegram/Discord.

### 10. Docker Desktop is not running
- **Fix:** labs report *unavailable: Docker not running* with a **Start Docker** button (the core can launch Docker Desktop). Steps that don't need a lab continue. Lab steps wait for up to 10 min, then the Manager asks once.

### 11. The Wiki after two years
- See MEMORY-WIKI §7: hierarchical catalog, hybrid retrieval with a fixed budget, roll-ups, storage tiers, visible budgets. **Fix added:** the Wiki folder is a **local git repository** (one commit per revision). You get diff, blame, restore and optional sync to a private remote for backup, and other tools (Obsidian, VS Code) can open it.

### 12. A CLI auto-updates and its output format changes
- **Fix:** adapters pin a tested version range. On start, a 10-second **adapter self-test** runs (detect, auth, one dry prompt in fixture mode). An agent whose adapter fails is marked *Degraded*, and the Manager routes around it. Usage & quotas shows the reason.

### 13. Too many notifications
- **Fix:** notification levels (decisions always; results only for tasks you started; routine runs batched into a daily digest), quiet hours, and per-project mute.

### 14. Data safety
- **Fix:** SQLite in WAL mode, a nightly `VACUUM INTO` backup kept for 7 days, the Wiki in git, artifacts content-addressed. `apollo export` produces one archive, and restore leaves schedules paused until you confirm.

## Risk register (top 10, with owner slice)

| # | Risk | Likelihood | Impact | Mitigation | Slice |
| --- | --- | --- | --- | --- | --- |
| R1 | CLI adapters break or lack ACP | High | High | Version pins, self-test, stdio JSON fallback, degrade and route around | S1, S9 |
| R2 | Quota numbers not exposed by vendors | High | Medium | Local metering, calibration, limit-message detection | S2 |
| R3 | CLI auth or approval prompts block runs | High | High | Host worktrees + `lab.exec`, policy-answered permissions, watchdog | S1, S5 |
| R4 | Parallel agents conflict on files | Medium | High | Worktree per step, file leases, Manager merge | S3 |
| R5 | Cost runaway / loops | Medium | High | Per-task budget, call caps, loop detection, timeouts | S2, S3 |
| R6 | Missed schedules after shutdown cause bursts | High | Medium | Catch-up pass, grace windows, concurrency 2, summary panel | S8 |
| R7 | Wiki growth slows retrieval or bloats context | Certain over time | Medium | Hierarchical catalog, hybrid search, roll-ups, tiers | S6 |
| R8 | Prompt injection via documents and web | Medium | High | Untrusted tagging, T3 always asks, egress allow list, provenance in decisions | S3, S7 |
| R9 | Docker/WSL isolation gaps on Windows | Medium | High | Qualification on start, no host mounts, no tokens in containers | S5 |
| R10 | UI is too complex for daily use | Medium | Medium | Chat-first defaults, progressive disclosure, "Simple mode" hides runs, tiers and ledgers | S9 |
