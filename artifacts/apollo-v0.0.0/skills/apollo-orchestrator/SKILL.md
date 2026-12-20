---
name: apollo-orchestrator
description: Work on Apollo's Manager and orchestrator — planning a goal into a DAG of steps, routing steps to agents by fit, cost and quota, parallel execution, reassignment with handoff packets, decisions (only outside-project or impossible cases), run guards (budget, loop detection, timeouts), verification and aggregation into one result with receipts. Use this whenever the request involves multi-agent coordination, the Manager's behaviour, routing or quota-aware scheduling, retries and reassignment, or "why did it ask me / why didn't it ask me".
---

# Apollo orchestrator

Read `docs/apollo-v0/ORCHESTRATION.md` §3–§6 and `docs/apollo-v0/SCENARIOS.md` §3–§8 first. They define the behaviour users rely on.

## The contract with the user

1. **One message is usually enough.** Plan only when it helps. A single-step task goes straight to one agent with no visible plan.
2. **The Manager decides inside the project** (T0–T2) and records each choice as a *receipt*. It asks only for T3 (outside the project, irreversible, over budget) or when no plan can succeed. Related questions are grouped into one decision.
3. **One verified result**, with artifacts, checks, cost, quota impact and receipts.

## Planning

- The Manager (an LLM agent) proposes a plan: `steps[{id, title, agent, deps, inputs, outputs, checks, estimate}]`.
- The orchestrator (Rust, deterministic) **validates and may adjust** the plan: grants, risk tier, budgets, quotas, concurrency, DAG depth ≤ 3, fan-out ≤ 4. The Manager cannot raise permissions; child permissions are the intersection of agent, project and task permissions.
- Routing score per candidate: `fit(role, skills, history) − w_cost·est_cost − quota_pressure(adapter) − queue_delay`. Quota pressure rises steeply above 80 % of a window. Use the calendar's quota-reset times when choosing between waiting and reassigning.

## Execution

- Each writing step gets its **own git worktree/branch** (non-git folders: file leases). The Manager merges in DAG order; on conflict, a resolution step goes to the Coder.
- **Guards:** per-task budget (estimate × 2), ≤ 3 replans, ≤ 40 tool calls per step, repeated identical calls ×3 → stop, wall-clock timeout per step. When a guard trips: stop with partial results and a clear reason. Silent runaway spend is the worst failure for a user on a $20/month budget.
- **Reassignment** (agent unavailable, out of quota, failing): build a handoff packet (goal, step, diff so far, test status, ~200-word summary) and continue in the same worktree. Always leave a receipt.
- **Follow-ups** continue the same task. Previous artifacts are inputs, and outputs become new revisions of the same artifacts.

## Verification before "succeeded"

Each step's checks run before the result is marked verified: tests in the lab for code, citation resolution for reports, schema validation for Office output, an optional second-agent review. Failed checks lead to a retry within the guards, or an honest failure. A text answer alone never counts as a verified effect.

## Decisions

- One record per question, shown in Chat, Inbox and later Telegram/Discord, with the same ID.
- It shows provenance (did the user or a document ask for this?), a recommended option, consequences, an expiry and an expiry default.
- Same answer replays; a different answer after resolution → `409 decision_resolved`.

## Testing

Use the deterministic fixture adapters and a fake clock. Every rule above has a scenario test: reassignment on `signin`, quota-limit mid-run handoff, a T3 push asks, an in-project write doesn't ask, loop detection trips, a merge conflict creates a resolution step.
