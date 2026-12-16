# Shared Execution Contract (v1.1 Draft — X1.1)

Status: **Proposed candidate for X1.1 freeze** (pending coordinator and independent Opus review).

This contract defines one service-owned execution boundary for both installed CLI agents (`cli:codex`, `cli:agy`, `cli:claude`) and cloud API adapters (`cloud:openai`, `cloud:gemini`, `cloud:deepseek`), while preserving full backward compatibility with the frozen Core v1.0 deterministic workflow ([api-cli.md](api-cli.md), [runs.md](runs.md), [outcomes.md](outcomes.md)).

Draft wire schemas and positive/negative examples live in [execution.draft.schema.json](execution.draft.schema.json) and [execution.draft.examples.json](execution.draft.examples.json), verified independently by `scripts/verify_execution_contract.py` so the active Core v1.0 schema and Rust round-trips remain unchanged until C6.2 implementation.

## 1. Execution Model and Compatibility

### 1.1 Service Ownership and Adapter Boundaries

- `apollo-service` owns execution profiles, project destination approvals, private credential resolution, capability/sign-in probes, usage reservation and reconciliation, Windows process supervision, cloud HTTPS transport, independent comparison verification, and report publication.
- CLI and Desktop clients interact solely through the authenticated loopback API.
- Vendor-specific wire formats (OpenAI Responses JSON, Gemini `generateContent` JSON, DeepSeek Chat Completions JSON, Codex JSONL, Antigravity `stream-json`/ACP, Claude Code `stream-json`) remain strictly inside their adapter implementations. Neither `apollo-core` domain types nor the Apollo HTTP/SSE API expose raw vendor payloads.
- Protocol evolution is additive under `protocol_version: { "major": 1, "minor": 1 }`. Clients negotiating `1.0` continue to operate without sending `execution`.

### 1.2 Omitted-Selection Compatibility

- `Submit.execution` is **optional**.
- When `execution` is omitted, the service selects the built-in local `deterministic` adapter. Admission, idempotency, zero-decision two-source comparison, one-decision missing-source continuation, verification, publication, and all 32 frozen C0 examples behave identically to v1.0.
- Historical runs created before v1.1 reopen with `execution: null` and retain their exact historical snapshots, checks, reports, and evidence without migration loss.
- Explicit `execution: null` is rejected (`invalid_request`); callers omit the field for deterministic execution or supply an `ExecutionSelection` object.

### 1.3 Execution Profiles, Revisions, and Attempt Pinning

An **ExecutionProfile** is a durable, service-managed configuration record:

| Field | Semantics |
| --- | --- |
| `profile_id` | Opaque ASCII identifier (`^[A-Za-z0-9._:-]{1,128}$`). |
| `profile_revision` | Monotonic integer (`>= 1`), incremented on every change to adapter, destination, model, credential reference, tool policy, or caps. |
| `display_name` | Human-readable label for CLI and Desktop. |
| `role_label` | Informational label (`coder`, `researcher`, `reviewer`, `general`, etc.). In v1.0.0, role labels do **not** widen grants or alter the comparison workflow verifier. |
| `adapter_kind` | One of `cli:codex`, `cli:agy`, `cli:claude`, `cloud:openai`, `cloud:gemini`, `cloud:deepseek`. |
| `destination_id` | Canonical external vendor destination identifier (see Section 2.1). |
| `requested_model` | Optional model or pinned snapshot name. `null` requests the adapter's default (allowed for CLIs where permitted; cloud adapters require an explicit model). |
| `credential_ref` | Opaque private credential reference for cloud adapters (e.g., `wincred:Apollo/<profile_id>/<connection_id>`), or `null` for host-signed-in CLI adapters. Never contains secret material. |
| `tool_policy` | Must be `"disabled"` for the v1.0.0 comparison workflow. |
| `caps` | Bounded `timeout_ms`, `max_concurrency`, and optional token/cost/request caps (see Section 3.3). |
| `enabled` | Boolean administrative toggle. Disabled profiles reject new admissions. |

When submitting with selection, the caller passes:

```json
"execution": {
  "profile_id": "openai-compare",
  "profile_revision": 3
}
```

`profile_revision` in `Submit.execution` is optional:
- If supplied, admission requires the profile's current active revision to equal the requested `profile_revision`, failing with `profile_revision_mismatch` otherwise.
- If omitted, admission resolves the profile's current active `profile_revision` inside the admission transaction and pins it to the attempt.

### 1.4 Requested vs Resolved Identity

Each attempt (`run_id`) immutably pins two distinct identity structures inside its `ExecutionReceipt`:

1. **`requested`**: Captured atomically at admission from the resolved profile revision: `{ profile_id, profile_revision, adapter_kind, destination_id, model }`.
2. **`resolved`**: Captured from actual adapter execution evidence: `{ adapter_kind, adapter_version, destination_id, endpoint, model, model_version }`, plus `unknown_fields[]` listing any field the adapter did not confirm.

**No-fabrication rule**: The runtime MUST NOT copy `requested.model` into `resolved.model` or invent `model_version` / `adapter_version`. If a CLI or cloud response omits a field, `resolved.<field>` is `null` and the field name is listed in `unknown_fields`.

### 1.5 Idempotency, Retry, Restart, and Reconnect

- **Submit idempotency**: The canonical semantic payload for `POST /v1/tasks` is `(project_id, goal, source_ids[], execution)` where `execution` is canonicalized as `null` when omitted or `{ profile_id, profile_revision: <explicit integer or null> }`.
  - If a caller replays the same `Idempotency-Key` and identical semantic `Submit` payload **after** the profile has been edited to a newer revision, the service returns the original `Admission` receipt (`replayed: true`) referencing the original `task_id` and `run_id` (which stays pinned to its original `profile_revision`).
  - If a caller reuses an `Idempotency-Key` with a different `profile_id`, a different explicit `profile_revision`, or switches between omitted and explicit `execution`, the service returns `409 idempotency_conflict`.
- **Reconnect**: Always reopens the exact `run_id` and its immutable pinned `ExecutionReceipt`.
- **Restart**: Never creates a new attempt. In-flight runs settle against their already-pinned `ExecutionReceipt` and reconcile any active usage reservation (Section 3.3).
- **Retry (`POST /v1/runs/{run_id}/retry`)**:
  - Preserves the task's original execution selection (`null` for deterministic, or `profile_id` and optional explicit `profile_revision`).
  - If the original submission pinned an explicit `profile_revision`, retry requires that exact revision to still be active (otherwise `409 profile_revision_mismatch`).
  - If the original submission omitted `profile_revision`, retry resolves the current active revision of `profile_id`, re-runs all authority, destination, capability, sign-in, and cap checks, and pins the newly resolved revision to the new `run_id`.
  - Prior attempts always keep their own historical `profile_revision`, `ExecutionReceipt`, and evidence.

### 1.6 Shared Cloud Path and Provider-Specific Evidence

All cloud adapters share one service-owned HTTPS execution pipeline:
- Direct TLS 1.2+ (`rustls`), system proxies disabled, HTTP redirects disabled, automatic transport retries disabled.
- Run-scoped credential retrieval from the private credential store immediately before request construction; zero persistence to SQLite, discovery, events, artifacts, or logs.
- Bounded request body containing only the authorized goal and pinned source snapshots, bounded output token limit, wall-clock timeout, and immediate socket teardown on `Stop`.
- Fail-closed parsing: non-2xx status, tool-call items, safety refusals, malformed or duplicate-key JSON, schema violations, or failed independent comparison checks publish zero reports.

| Adapter | Endpoint & Auth | Structured Output & Tool-Off Controls | Provider-Specific Evidence & Caveats |
| --- | --- | --- | --- |
| `cloud:openai` | `POST https://api.openai.com/v1/responses`<br>`Authorization: Bearer <key>` | `text.format: { type: "json_schema", strict: true }`, `tools: []`, `tool_choice: "none"`, `parallel_tool_calls: false`, `store: false`. | Dated immutable snapshot pinning (e.g. `gpt-5.4-mini-2026-03-17`). Evidence: `response.id`, `response.model`, `usage.{input_tokens, output_tokens, total_tokens, cached_tokens, reasoning_tokens}`. |
| `cloud:gemini` | `POST https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent`<br>`x-goog-api-key: <key>` (header only, never query string) | `generationConfig.responseMimeType: "application/json"`, `responseJsonSchema`, `toolConfig.functionCallingConfig.mode: "NONE"`, empty `tools`. | Distinct from `agy` CLI and `gemini` CLI. Uses `/v1beta/` and rolling model aliases; adapter MUST record returned `modelVersion` (or mark `model_version` unknown). Evidence: `usageMetadata.{promptTokenCount, candidatesTokenCount, totalTokenCount, cachedContentTokenCount, thoughtsTokenCount}`. |
| `cloud:deepseek` | `POST https://api.deepseek.com/chat/completions`<br>`Authorization: Bearer <key>` | `response_format: { type: "json_object" }`, empty/omitted `tools`. | Prompt-guided JSON only (no strict server-side JSON Schema decoding); adapter MUST reject whitespace-only fallback content and validate strict local JSON Schema. No dated immutable snapshot guarantee; record returned `id`, `model`, `system_fingerprint`, and `usage.{prompt_tokens, completion_tokens, total_tokens, prompt_cache_hit_tokens, prompt_cache_miss_tokens}`. |

## 2. Authority, Destinations, Credentials, and Rejections

### 2.1 Project Grants and Approved Destinations

- Both cloud APIs and CLI agents transmit prompt and pinned source bytes to external vendor infrastructure. Therefore, **every** non-deterministic adapter requires an explicit per-project destination approval `(project_id, destination_id)`.
- Canonical v1.1 `destination_id` values:
  - `local.deterministic` (built-in, no external approval required)
  - `openai.api.responses` (`cloud:openai`)
  - `openai.codex.cloud` (`cli:codex`)
  - `google.antigravity.cloudcode` (`cli:agy`)
  - `google.gemini.api` (`cloud:gemini`)
  - `anthropic.claude.code` (`cli:claude`)
  - `deepseek.api.chat` (`cloud:deepseek`)
- Destination approval records carry `{ project_id, destination_id, approved, approved_revision, updated_at, data_controls_note }`. Revoking a destination approval blocks new admissions and retries immediately and is rechecked before dispatch.

### 2.2 Private Credential References

- Cloud profiles reference credentials exclusively by opaque `credential_ref` (default Windows target: `wincred:Apollo/<profile_id>/<connection_id>` stored in Windows Credential Manager).
- Secrets MUST NOT be stored in SQLite, `data/`, discovery files, environment dumps, logs, or API responses.
- CLI profiles set `credential_ref: null`. Apollo never stores or reads CLI OAuth tokens or account files; it relies solely on read-only CLI sign-in probes.

### 2.3 Capability and Sign-In States

Service-reported profile readiness (`ProfileStatus`, exposed via additive read endpoints in C6.2) separates binary/capability readiness from authentication:

- `capability_state`: `ready | degraded | not_installed | unsupported_version | capability_unknown`
- `sign_in_state`: `signed_in | not_signed_in | auth_unknown | not_applicable`
- `required_controls`: map of `{ non_interactive, structured_output, tool_disable_verified, skill_disable_verified, process_tree_kill_verified, sign_in_probe_readonly }` where each value is `"verified" | "unverified" | "unsupported" | "not_applicable"`.
- **Fail-closed gate**: If any required control for the selected workflow is `"unverified"` or `"unsupported"`, live execution is blocked with `control_unverified` / `capability_unavailable`.

### 2.4 Admission Ordering and Zero-Effect Invariant

For a new `Idempotency-Key`, the service validates prerequisites in strict order before creating any execution side effects:
1. Loopback authentication, Host/Origin, and protocol version.
2. Strict JSON parsing (no duplicate/unknown keys) and idempotency lookup (matching replay short-circuits per `runs.md`).
3. Active project and source read grants.
4. Execution profile lookup, `enabled == true`, and `profile_revision` match (if pinned).
5. Project destination approval for `(project_id, destination_id)`.
6. Adapter capability readiness and required control verification.
7. Sign-in / credential availability check.
8. Concurrency and durable usage reservation check.

**Zero-effect invariant**: Failure at any step 1–8 MUST result in **0 subprocess spawns**, **0 per-run working directory or prompt-file writes**, **0 input byte handoffs**, **0 outbound network requests**, and **0 usage charges**.

### 2.5 Typed Rejection Mapping

| Condition | Phase | HTTP / Run Mapping | Decision Created? | Effects Permitted Before Rejection |
| --- | --- | --- | --- | --- |
| Unknown field / `execution: null` / bad ID | Pre-admission | `400 invalid_request` | No | None |
| Same key, changed `execution` or inputs | Pre-admission | `409 idempotency_conflict` | No | None |
| Project or source read grant missing/revoked | Pre-admission / Pre-dispatch | `403 grant_revoked` (or `failed: grant_revoked` if revoked mid-run) | No | None before admission; no publication after revocation |
| Profile does not exist | Pre-admission | `404 profile_not_found` | No | None |
| Profile administratively disabled | Pre-admission | `409 profile_disabled` | No | None |
| Requested `profile_revision` != active revision | Pre-admission | `409 profile_revision_mismatch` | No | None |
| `(project_id, destination_id)` not approved | Pre-admission / Pre-dispatch | `403 destination_not_approved` (or `failed: destination_not_approved`) | No | **Zero**: 0 spawns, 0 temp files, 0 HTTP calls |
| Adapter missing, incompatible, or degraded | Pre-admission | `409 capability_unavailable` | No | **Zero** |
| Required safety control unproven/unsupported | Pre-admission | `409 control_unverified` | No | **Zero** |
| CLI signed out or cloud credential missing | Pre-admission | `409 not_signed_in` | No | **Zero** |
| CLI sign-in status could not be determined | Pre-admission | `409 auth_status_unknown` | No | **Zero** |
| Period or per-run usage cap exceeded | Pre-admission / Pre-dispatch | `409 usage_cap_reached` | No | **Zero** (reservation not committed) |
| Adapter concurrency limit reached | Pre-admission | `409 concurrency_limit_reached` | No | **Zero** |
| Wall-clock execution timeout exceeded | Post-admission | Run `failed`, `reason: "execution_timeout"` | No | Process tree / socket torn down; 0 reports published |
| Caller `Stop` wins before receipt commit | Post-admission | Run `cancelled`, `reason: "stop_requested"` | No | Process tree / socket torn down; 0 reports published |
| Unexpected tool call / refusal / schema error | Post-admission | Run `failed`, `reason: "tool_call_rejected"` or `"output_invalid"` | No | 0 reports published; redacted failure evidence retained |
| Upstream HTTP/CLI transport or vendor error | Post-admission | Run `failed`, `reason: "provider_error"` | No | 0 reports published; redacted error code retained |
| Independent comparison check failed | Post-admission | Run `failed`, `reason: "check_failed"` | No | 0 reports published; exact check evidence retained |
| Service crashed mid-run / ambiguous effect | Recovery | Run `interrupted`, `reason: "service_restarted"` or `"reconciliation_required"` | No | Orphan check; usage settled conservatively; 0 reports published |

### 2.6 Client Visibility and Redaction

- **Observable by CLI and Desktop**: `profile_id`, `profile_revision`, `display_name`, `role_label`, `adapter_kind`, `adapter_version`, `destination_id`, `requested` and `resolved` identity (including `unknown_fields`), `credential_configured` (boolean) and opaque `credential_ref`, `capability_state`, `sign_in_state`, `required_controls`, normalized `Event` stream, `UsageReceipt`, `Check` outcomes, `ArtifactRef`, `EvidenceRef`, and redacted diagnostic codes.
- **Strictly redacted (never exposed on API, SSE, SQLite, or logs)**: API keys, OAuth tokens, bearer credentials, cookies, `Authorization` / `x-goog-api-key` headers, Windows Credential Manager secrets, raw environment dumps, host paths outside authorized project scope, and global CLI config file contents.

## 3. Normalized Events, Receipts, Evidence, and Usage Accounting

### 3.1 Normalized Events

- Preserves all six Core v1.0 durable `Event.type` values (`admitted`, `state_changed`, `cancel_requested`, `decision_requested`, `decision_resolved`, `settled`) with gapless per-run `seq >= 1`.
- Adds two optional v1.1 durable event types:
  - `execution_bound`: committed when the adapter, pinned inputs, controls, and usage reservation are bound to the attempt.
  - `usage_reconciled`: committed when the attempt's usage reservation is finalized (`reconciled`, `reconciled_estimated`, `reconciled_unknown`, or `released`).
- Transient streaming output and keepalives MUST NOT consume durable `seq` numbers.

### 3.2 Exact Attempt Receipts and Immutable Evidence

- `Snapshot.execution` and `Outcome.execution` carry `ExecutionReceipt` for selected runs (or `null` for legacy v1.0 / omitted-selection runs where v1.0 shape is preserved).
- `ExecutionReceipt` binds:
  - `profile_id`, `profile_revision`
  - `requested` and `resolved` identity (with explicit `unknown_fields[]`)
  - `pinned_inputs[]`: ordered `{ source_id, ref_id, sha256 }` matching the run's immutable `source_snapshot` `EvidenceRef`s
  - `controls`: declared runtime isolation/disablement status per control
  - `usage`: `UsageReceipt`
  - `provider_request_id`: nullable opaque vendor trace ID
- Verified reports (`ArtifactRef`) and evidence (`EvidenceRef`) remain immutable and content-addressed by SHA-256. The independent `verify_staged_comparison` verifier remains mandatory before publication regardless of adapter.

### 3.3 Durable Usage Reservation, Caps, Reconciliation, and Recovery

Apollo separates **cloud metering** from **CLI subscription metering** so units are never conflated:

| Accounting Dimension | Cloud APIs (`cloud:*`) | CLI Agents (`cli:*`) |
| --- | --- | --- |
| Primary metered unit | `tokens` (`input`, `output`, `cached`, `reasoning`, `total`) + `cost_micros_usd` | `requests` (1 per attempt) + optional `tokens` / `quota_window_percent` if CLI reports them |
| Pre-flight reservation | Conservative worst-case input tokens + `max_output_tokens`, plus worst-case `cost_micros_usd` (if rate table configured) | `reserved_requests: 1` + 1 concurrency slot |
| Missing/unreported usage | Never treated as zero; retains conservative reservation with `measurement_status: "missing"` or `"partial"` | Recorded explicitly as `measurement_status: "unknown"` (tokens/cost `null`) without blocking completion |
| Cap enforcement | Enforced on `tokens` and/or `cost_micros_usd` per run and per rolling/monthly period | Enforced on `requests` per period and `max_concurrency` (default 1) |

**Durable Reserve → Reconcile rules** (serialized inside the single SQLite writer):
1. **Reserve**: Inside the state owner's transaction prior to dispatch/spawn, verify `sum(active_reservations) + sum(settled_usage_in_period) + new_reservation <= cap`. Insert durable `usage_ledger` row with `status = "reserved"` keyed by `(run_id, reservation_id)`.
2. **Concurrency**: Two concurrent admissions serialize through the SQLite writer; the second observes the first's reservation and fails closed with `usage_cap_reached` or `concurrency_limit_reached` if bounds are exceeded.
3. **Normal reconciliation**: On completion, update the row to `status = "reconciled"` with actual reported usage, releasing unused reserved headroom.
4. **Duplicate reports**: Keyed by `(run_id, reservation_id)`; repeated usage payloads from the same attempt are idempotent and never double-count.
5. **Missing or partial usage**: If a cloud response omits usage or reports partial fields, settle as `status = "reconciled_estimated"` retaining the conservative reserved amount (or local floor if higher) and `measurement_status: "missing" | "partial"`.
6. **Pre-dispatch vs in-flight Stop/Timeout**:
   - Cancelled/failed **before** spawn or socket send: `status = "released"` (0 usage charged).
   - Cancelled/timed-out **after** spawn or socket send: `status = "reconciled_unknown"` (conservative reservation retained unless vendor confirms zero charge; concurrency slot released once teardown completes).
7. **Crash / Restart recovery**: On startup, before accepting new mutations, reconcile all `status = "reserved"` rows for nonterminal runs: `released` if no dispatch was journaled; `reconciled_unknown` if dispatch was journaled and the run settles as `interrupted`, after confirming no orphan process remains.

## 4. Windows CLI Supervision and Offline Acceptance Plan

### 4.1 Isolation, Environment, and Tool Control Requirements

- **Per-run working directory**: Create an empty, owner-only directory `<data_root>\tmp\runs\<run_id>\work\`. Never spawn a CLI with `cwd` inside a project folder, the repository, or `<data_root>` itself.
- **Scoped pinned inputs**: Supply only the goal and pinned immutable source bytes via stdin or read-only files materialized inside the per-run working directory. Never pass original project host paths.
- **Minimal environment**: Start from a cleared environment (`env_clear`) and allowlist only minimal OS runtime variables (`SYSTEMROOT`, `COMSPEC`, `PATHEXT`, `WINDIR`, minimal `PATH`, `TEMP`/`TMP` pointing to the per-run temp directory, and only the exact user-profile variables proven necessary for that CLI's read-only auth store). **Never** expose `APOLLO_*`, bearer tokens, TLS material, or foreign provider keys.
- **Global configuration preservation**: CLI execution MUST NOT modify `~/.codex`, `~/.claude`, `~/.gemini`, or Antigravity's global settings/history directories. Use ephemeral/isolated flags where available (`--ephemeral`, `--ignore-user-config`, `--no-session-persistence`, `--strict-mcp-config`, `--settings`) and assert zero SHA-256 drift of global config trees.
- **Enforcement boundary honesty**: A working directory or a documented CLI flag alone does **not** establish an OS security boundary on Windows when running as a standard user. Each CLI adapter MUST explicitly classify its controls and **demonstrate** tool/skill/MCP disablement and non-modification before live qualification. Any unproven required control marks that CLI adapter **blocked for live qualification** (`control_unverified`).

### 4.2 Windows Process-Tree Supervision (Job Objects)

1. Spawn every CLI process **suspended** (`CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`).
2. Create a per-run Windows **Job Object** with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` set and `JOB_OBJECT_LIMIT_BREAKAWAY_OK` **unset**.
3. Assign the suspended process to the Job Object, persist `{ pid, process_creation_time_100ns }` in the dispatch journal, and call `ResumeThread`.
4. **Graceful Stop**: Close stdin and send cooperative termination (`CTRL_BREAK_EVENT` or ACP cancel). Wait up to `grace_ms` (default 3000 ms). If any process in the Job remains active, call `TerminateJobObject` and close the Job handle; verify zero surviving processes within `hard_kill_ms` (default 5000 ms).
5. **Timeout escalation**: Apply the exact same two-phase graceful → `TerminateJobObject` teardown when `timeout_ms` expires, settling as `failed (execution_timeout)`.
6. **Abrupt service termination**: When `apollo-service` crashes or is killed (`TerminateProcess`), the Windows kernel closes the Job handle and terminates the entire process tree (including signal-ignoring grandchildren spawned via `cmd.exe` or `node.exe`). On restart, the service verifies no process matching `(pid, process_creation_time_100ns)` survives before settling `interrupted` and releasing concurrency slots.

### 4.3 Offline Acceptance Matrix and Implementation Staging

| Case ID | Scenario | Observable Pass Condition | Executable Stage |
| --- | --- | --- | --- |
| `EX-01` | Draft schema & legacy compatibility | All positive draft examples pass, all negative draft examples fail, and all 32 frozen C0 examples validate unchanged. | **Now (X1.1)** via `verify_execution_contract.py` + `verify_core_contracts.py` + `contract_examples` |
| `EX-02` | Omitted selection runtime compatibility | `POST /v1/tasks` without `execution` runs deterministic comparison with identical snapshot/outcome and zero usage/destination checks. | **C6.2** |
| `EX-03` | Profile selection, revision pin & idempotency | Selected run pins `profile_revision`; editing profile and replaying same key returns original receipt (`replayed: true`); changing `profile_id` on same key returns `409 idempotency_conflict`; pinned-revision retry after edit returns `409 profile_revision_mismatch`. | **C6.2** |
| `EX-04` | Unapproved destination (CLI & cloud) | Returns `403 destination_not_approved`; spawn counter == 0, temp dir not created, HTTP request counter == 0. | **C6.2 / X1.2 / C5.3a** |
| `EX-05` | Missing login / missing credential | Returns `409 not_signed_in` (or `auth_status_unknown`); spawn counter == 0, HTTP request counter == 0; zero secret material in logs/SQLite. | **C6.2 / X1.2–X1.4 / C5.3a** |
| `EX-06` | Unknown capability / unverified control | Profile with `"unverified"` required control returns `409 control_unverified`; spawn counter == 0. | **C6.2 / X1.2–X1.4** |
| `EX-07` | Usage cap & concurrent reservation race | Single run over cap returns `409 usage_cap_reached` (0 spawns/HTTP); two concurrent runs sharing remaining budget admit at most one. | **C6.2 / C5.3a** |
| `EX-08` | Usage reconciliation (reported, missing, duplicate, unknown) | Cloud reported usage releases surplus; missing usage retains conservative charge (`reconciled_estimated`); duplicate usage is idempotent; CLI unknown usage settles `measurement_status: "unknown"` without blocking. | **C6.2 / C5.3a / X1.2** |
| `EX-09` | Execution timeout escalation | Fixture CLI hangs past `timeout_ms`; service escalates graceful → `TerminateJobObject`; run settles `failed (execution_timeout)`, 0 surviving PIDs, 0 reports. | **X1.2–X1.4 / C5.3a** |
| `EX-10` | Graceful Stop with signal-ignoring grandchild | Fixture CLI spawns grandchild ignoring `CTRL_BREAK`; `apollo stop` kills entire tree within 5s; run settles `cancelled (stop_requested)`, 0 surviving PIDs, 0 reports. | **X1.2–X1.4** |
| `EX-11` | Abrupt service termination & restart recovery | `TerminateProcess` kills `apollo-service` mid-run; Windows Job Object kills CLI tree; restarted service finds 0 surviving PIDs, settles `interrupted`, reconciles usage conservatively, and allows explicit retry. | **X1.2–X1.4** |
| `EX-12` | Minimal env, temp cwd & config preservation | Fixture CLI dumps env and cwd: cwd is per-run temp dir, 0 `APOLLO_*`/foreign keys present; SHA-256 of project root and global CLI config dirs unchanged before/after run. | **X1.2–X1.4** |
| `EX-13` | Malformed / tool-call output fail-closed | Adapter emits tool-call or invalid JSON; run settles `failed (tool_call_rejected|output_invalid)`, 0 reports published, exact evidence reopens after reconnect. | **X1.2–X1.4 / C5.3a** |

## 5. Read-Only CLI Capability Baseline (Observed 2026-12-16)

Summary of locally probed CLI surfaces (version/help only; zero prompts, zero account access; full command logs in `state/reports/gemini.md`):

| Adapter | Observed Binary & Version | Non-Interactive & Structured Output | Observed Tool/Config/Sandbox Flags | Read-Only Sign-In / Usage Surface | Blocking Unknowns Before Live Qualification |
| --- | --- | --- | --- | --- | --- |
| `cli:codex` | `codex.exe` (`codex-cli 0.172.0`) | `codex exec --json --output-schema <FILE> -o <FILE>` | `-s read-only`, `-a never`, `--ephemeral`, `--ignore-user-config`, `--ignore-rules`, `--skip-git-repo-check`, `-C <DIR>` | `codex login status`, `codex doctor --json` (help-only observed) | Exact JSONL event/usage schema; whether `--ignore-user-config` + `-s read-only` disables all MCP/plugins/skills/network; `--no-daemon` availability in `exec`. |
| `cli:agy` | `agy.exe` (`1.5.31`); distinct from `gemini` CLI (not installed) and Gemini Cloud API | `agy -p --input-format stream-json --output-format stream-json --json-schema <SCHEMA> --print-timeout <DUR>` or `agy acp --stdio` | `--sandbox`, `--mode plan`, `--disable-slash-commands`, `--settings <JSON>` | `agy login --status`, `agy usage --json` (help-only observed) | **No explicit `--tools ""` or `--no-session-persistence` flag observed in `agy --help`**; must prove tool disablement & global config non-mutation before live qualification. |
| `cli:claude` | `claude.cmd` (`2.0.75 (Claude Code)`) | `claude -p --input-format stream-json --output-format stream-json --json-schema <SCHEMA>` | `--tools ""`, `--strict-mcp-config`, `--disable-slash-commands`, `--no-session-persistence`, `--setting-sources`, `--no-chrome`, `--max-budget-usd` | **No read-only `auth status` / `login status` subcommand observed in `2.0.75 --help`** | Read-only sign-in probe without API call/credential read; exact `stream-json` usage/cost fields under subscription vs API key; Windows `cmd.exe`/`node.exe` process-tree cleanup. |
