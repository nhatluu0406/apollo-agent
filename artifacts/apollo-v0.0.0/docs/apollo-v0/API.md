# Apollo v0 — API and CLI contract (proposal)

Local HTTP + WebSocket on loopback. Each request needs a per-profile token, which the Tauri app and the CLI read from Windows Credential Manager. Every feature has its own namespace and its own schema version, so one feature's API can change without touching the others. JSON Schemas are generated from the Rust types and published in `contracts/`.

## Conventions

- IDs: type-prefixed ULIDs (`task_01J…`, `run_…`, `agt_…`).
- Every mutating call accepts an `Idempotency-Key`. Replaying the same key returns the original result. The same key with a different body returns `409 idempotency_conflict`.
- Errors: `{ code, message, retryable, request_id, details }`.
- Lists: cursor pagination (`?cursor=&limit=`).
- Events: `GET /v0/events/ws?topics=task:…,usage,decisions&after=<seq>`. The envelope is `{ schema, topic, seq, at_utc, type, payload }`. On a gap, `GET /v0/<feature>/…/snapshot`.

## Endpoints by module

| Module | Main operations | CLI |
| --- | --- | --- |
| system | `GET /v0/system/status` · `GET /v0/system/capabilities` · `POST /v0/system/diagnostics` | `apollo status` · `apollo doctor` |
| projects | `GET/POST /v0/projects` · `GET /v0/projects/{id}` · `PUT /v0/projects/{id}/grant` · `POST …/grant/revoke` | `apollo project add/list/grant` |
| conversations | `POST /v0/conversations` · `POST /v0/conversations/{id}/messages` (text, `attachments[]`, `voice_id`, `mentions[]`, `skills[]`) · `GET …/messages?after=` | `apollo chat "…" [--agent codex] [--file x]` |
| tasks | `GET /v0/tasks/{id}` (incl. plan DAG) · `GET /v0/runs/{id}` · `POST /v0/runs/{id}/stop` · `POST …/retry {agent?, budget?}` · `POST …/resume` | `apollo task show/watch/stop/retry/resume` |
| orchestrator | `POST /v0/orchestrator/plan:preview` (dry run with cost estimate) · `GET /v0/tasks/{id}/receipts` | `apollo plan "…" --dry-run` |
| agents | `GET/POST /v0/agents` · `GET/PATCH /v0/agents/{id}` · `POST /v0/agents/{id}/test` · `GET /v0/adapters` (detection, sign-in state) | `apollo agent list/add/edit/test` |
| skills | `GET /v0/skills?source=native|registry` · `POST /v0/skills` (install = T3) · `PATCH /v0/agents/{id}/skills/{skill} {state}` · `GET /v0/skills/{id}/activations` | `apollo skill list/assign/block` |
| mcp | `GET/POST /v0/mcp/servers` · `POST …/{id}/verify` · `PATCH …/{id}/tools/{tool} {allowed, risk}` | `apollo mcp add/verify/list` |
| usage | `GET /v0/usage/summary` · `GET /v0/usage/ledger?agent=&from=` · `PUT /v0/usage/budgets/{agent}` · `POST /v0/usage/calibrate` | `apollo usage [--agent]` |
| decisions | `GET /v0/decisions?status=pending` · `POST /v0/decisions/{id}/answer {option, input?}` (same answer replays; a different one returns 409) | `apollo decision list/answer` |
| memory | `GET /v0/agents/{id}/memory` · `POST/PATCH/DELETE …/memory/{item}` · `POST …/promote` (→ Wiki) | `apollo memory list/edit` |
| wiki | `GET /v0/wiki/{project}/catalog` · `GET …/topics/{id}?rev=` · `PUT …/topics/{id}` (user edit, `notify_manager`) · `POST …/restore` · `GET /v0/wiki/{project}/audits` · `POST …/audits:run` · `GET …/search?q=` | `apollo wiki get/edit/audit/search` |
| files | `GET /v0/files/{project}/tree` · `GET …/content?path=&rev=` · `GET …/preview?path=` (HTML/PDF/image) · `PUT …/content` (text/Markdown, with base revision) · `POST …/onlyoffice/session` | `apollo files cat/edit/history` |
| labs | `GET/POST /v0/labs {source: project|git, image, limits, network}` · `POST …/{id}/stop` · `GET …/{id}/logs?follow` · `POST …/{id}/promote` (diff → project) | `apollo lab create/list/logs/stop/promote` |
| schedules | `GET/POST /v0/schedules` · `POST …/{id}/pause|resume|run-now` · `GET …/{id}/occurrences` | `apollo schedule …` |
| channels | `GET/POST /v0/channels` (Telegram/Discord binding) — **reserved, not implemented in v0** | — |
| voice | `POST /v0/voice/recordings` · `POST …/{id}/transcribe` — **UI only in v0** | — |

## Key event types

`task.created` · `plan.proposed` · `plan.accepted` · `step.assigned` · `step.reassigned` · `run.started` · `run.delta` · `run.tool_call` · `run.file_edit` · `run.usage` · `run.waiting {reason: decision|quota|dependency}` · `run.verifying` · `run.succeeded|failed|cancelled|interrupted` · `skill.enabled` · `decision.requested|answered` · `wiki.revision` · `wiki.audit.completed` · `usage.threshold {agent, window, pct}` · `lab.state` · `file.revision`.

## Error codes

`invalid_input` · `not_found` · `idempotency_conflict` · `runner_unavailable` (client-side) · `version_mismatch` · `adapter_unavailable` · `adapter_not_signed_in` · `quota_exhausted {reset_at}` · `budget_exceeded` · `permission_required {decision_id}` · `project_unavailable` · `lab_isolation_failed` · `conflict {current_rev}` · `decision_resolved` · `run_active` · `not_retryable`.

## CLI exit codes

`0` verified success · `2` needs decision · `3` failed · `4` cancelled · `5` interrupted · `6` quota or budget · `10` connection or version error. `--json` and `--jsonl` give machine output; logs go to stderr.
