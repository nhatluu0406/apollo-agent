---
name: apollo-scheduler
description: Build Apollo's scheduler and calendar backend — recurring policies (cron with IANA time zones), dated tasks with start and due times, occurrence idempotency keys, the heartbeat, the catch-up pass after the laptop was off or asleep (run_once / run_all / skip / ask with grace windows), overdue handling, quota-aware spreading, the "While you were away" summary and the optional Windows Task Scheduler wake entry. Use this whenever the request mentions schedules, cron, reminders, calendars, overdue tasks, missed runs, sleep/resume, or time zones/DST.
---

# Apollo scheduler

Behaviour spec: `docs/apollo-v0/ORCHESTRATION.md` §10–§11 and `docs/apollo-v0/SCENARIOS.md` §1.

## Data

- `schedules_policy {id, cron, tz, agent, project, catch_up, grace, overlap, budget, revision}`
- `schedules_item {id, kind: occurrence|dated, policy_id?, slot_key, starts_at_utc, due_at_utc?, status, run_id?}`
- `slot_key = policy_id + local_date + slot` is unique, so a backward clock jump can never duplicate an occurrence.
- `system_heartbeat` is written every 30 s.

## Catch-up pass (runs on start and on resume, before anything else)

1. `downtime = [last_heartbeat, now]`. Enumerate every slot whose `starts_at` falls inside it.
2. Apply the policy: `run_once` (coalesce into one run whose input covers the whole period), `run_all` (one run per slot, oldest first, each with its own date label), `skip` (record as missed), `ask` (queue for review).
3. Past the grace window (default 12 h daily, 3 days weekly), `run_once` becomes `skip` unless configured otherwise.
4. Dated tasks past `due_at` become **Overdue**. The Manager re-plans if still useful, otherwise asks.
5. Queue everything through the normal router with **catch-up concurrency 2**. Interrupted runs resume first.
6. Emit one `schedules.away_summary` event (ran, skipped, overdue, needs you). The Home card and, later, channels render it.

Why this shape: users accept that a sleeping laptop does nothing. What they don't accept is lost work, a burst of duplicate runs, or ten pop-ups.

## Time

- Store UTC + IANA zone. Use `chrono-tz`. A non-existent local time (DST gap) is skipped. An ambiguous hour runs once.
- Inject a `Clock` trait everywhere. Tests use a fake clock.

## Windows extras (optional, off by default)

- A "Wake to run" entry via Task Scheduler (`WakeToRun`, AC power only) for items marked critical.
- "Keep awake while running" via `SetThreadExecutionState` for long tasks, while the user setting is on.

## Tests (fake clock)

Weekend downtime with each policy, a grace-window cutoff, DST forward and back, a clock jump backwards, overlap = never, quota spreading, interrupted-run resume order, and the away-summary contents.
