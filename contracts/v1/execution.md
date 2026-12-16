# Shared Execution Contract (v1.1 Draft — X1.1)

Status: **Revised candidate for X1.1 freeze** (pending coordinator and independent Opus review).

This contract defines one service-owned execution boundary for installed CLI agents (`cli:codex`, `cli:agy`, `cli:claude`) and cloud API adapters (`cloud:openai`, `cloud:gemini`, `cloud:deepseek`), while preserving full backward compatibility with the frozen Core v1.0 deterministic workflow ([api-cli.md](api-cli.md), [runs.md](runs.md), [outcomes.md](outcomes.md)).

Draft wire schemas and positive/negative examples live in [execution.draft.schema.json](execution.draft.schema.json) and [execution.draft.examples.json](execution.draft.examples.json), verified independently by `scripts/verify_execution_contract.py` against both the draft schema and the frozen `contracts/v1/core.schema.json`. Active Core v1.0 schemas and Rust round-trips remain unchanged until C6.2 implementation.

## 1. Execution Model, Protocol Negotiation, and Compatibility

### 1.1 Service Ownership and Adapter Boundaries

- `apollo-service` owns execution profiles, project destination approvals, private credential resolution, readiness probes, usage reservation and reconciliation, Windows process supervision, cloud HTTPS transport, independent comparison verification, and report publication.
- CLI and Desktop clients call the same authenticated loopback API.
- Vendor-specific wire formats remain strictly inside their adapter implementations. Neither `apollo-core` domain types nor the Apollo HTTP/SSE wire expose raw vendor payloads.
- Protocol evolution is additive under `protocol_version: { "major": 1, "minor": 1 }`.

### 1.2 Protocol Version Negotiation (`1.0` vs `1.1`)

| Operation | Negotiated `1.0` Behavior | Negotiated `1.1` Behavior |
| --- | --- | --- |
| `GET /v1/capabilities` | Retains frozen v1.0 feature map (`status`, `capabilities`). | Adds `execution_selection: true` and `execution_readiness: true`. |
| `POST /v1/tasks` | Rejects `execution` (`400 invalid_request`). Omitted `execution` runs the deterministic workflow identically to C0–C5.2. | Accepts optional `execution: ExecutionSelection`. Omitted `execution` runs the deterministic workflow identically to v1.0. Explicit `execution: null` is rejected (`400 invalid_request`). |
| `GET /v1/runs/{run_id}` & `POST /v1/runs/{run_id}/stop` | Returns the exact frozen v1.0 `Snapshot` shape (omitting v1.1-only fields) for both legacy and selected runs, satisfying `core.schema.json#/$defs/Snapshot`. | Returns `SnapshotV11` with one authoritative `execution: ExecutionReceipt \| null` field (`null` for legacy/deterministic runs). `Outcome` remains unchanged (`core.schema.json#/$defs/Outcome`). |
| `GET /v1/runs/{run_id}/events?after=N` | **Unchanged durable vocabulary**: emits only the 6 frozen Core v1.0 `Event.type` values (`admitted`, `state_changed`, `cancel_requested`, `decision_requested`, `decision_resolved`, `settled`) with contiguous gapless `seq >= 1` through `settled`. | Same 6 durable `Event.type` values. No new durable event types are added in the initial v1.1 slice; execution binding and reconciled usage are read from versioned `SnapshotV11`. |
| `POST /v1/runs/{run_id}/retry` | Allowed for legacy/deterministic runs. Rejects retry of a profile-selected run with `409 capability_unavailable` (requires `1.1`). | Allowed for both legacy and selected runs subject to Section 1.5 material-binding rules. |

Keeping the durable `Event.type` vocabulary unchanged ensures a v1.0 `watch` stream on a selected run never encounters unknown event types, sequence holes, or broken resume/terminal cursors.

### 1.3 Execution Profiles, Revisions, and Attempt Pinning

An **ExecutionProfile** is a durable, service-managed configuration record:

| Field | Wire Visibility | Semantics |
| --- | --- | --- |
| `profile_id` | Public | Opaque ASCII identifier (`^[A-Za-z0-9._:-]{1,128}$`). |
| `profile_revision` | Public | Monotonic integer (`>= 1`), incremented on every profile mutation. |
| `display_name` | Public | Human-readable label for CLI and Desktop (non-material). |
| `role_label` | Public | Informational label (`coder`, `researcher`, `reviewer`, `general`; non-material). Does not widen grants or alter the comparison verifier in v1.0.0. |
| `adapter_kind` | Public (Material) | One of `cli:codex`, `cli:agy`, `cli:claude`, `cloud:openai`, `cloud:gemini`, `cloud:deepseek`. |
| `destination_id` | Public (Material) | Canonical external vendor destination identifier (Section 2.1). |
| `requested_model` | Public (Material) | Explicit model/snapshot for cloud adapters; nullable for CLI default. |
| `credential_configured` | Public | Boolean indicating whether the service's private credential binding is present (always `false` for host-signed-in CLIs). |
| `credential_binding_id` | **Service-private** | Internal opaque reference/hash to the secret store target. Never exposed on HTTP/SSE, CLI JSON, SQLite logs, or snapshots. |
| `tool_policy` | Public (Material) | Must be `"disabled"` for the v1.0.0 comparison workflow. |
| `budget_scope` | Public | Immutable budget owner key shared across profiles/revisions targeting the same paid connection or CLI subscription (Section 3.3). |
| `caps` | Public | Local admission bounds (`timeout_ms`, `max_concurrency`, optional token/cost/request caps). |
| `enabled` | Public | Administrative toggle; disabled profiles reject new admissions. |

When submitting with selection under `1.1`, the caller passes:

```json
"execution": {
  "profile_id": "openai-compare",
  "profile_revision": 3
}
```

- If `profile_revision` is supplied, admission requires the profile's current active revision to equal it (`409 profile_revision_mismatch` otherwise).
- If `profile_revision` is omitted, admission resolves the profile's current active revision inside the admission transaction and pins it to the attempt.

### 1.4 Requested vs Resolved Identity

Each selected attempt (`run_id`) immutably pins one authoritative `ExecutionReceipt` on `SnapshotV11.execution`:

1. **`requested`**: Captured atomically at admission from the resolved profile revision: `{ profile_id, profile_revision, adapter_kind, destination_id, model }`.
2. **`resolved`**: Captured from actual adapter execution evidence: `{ adapter_kind, adapter_version, destination_id, endpoint, model, model_version, unknown_fields[] }`.

**No-fabrication rule**: The runtime MUST NOT copy `requested.model` into `resolved.model` or invent `model_version` / `adapter_version`. Any unreported field MUST be `null` with its field name recorded in `unknown_fields`.

### 1.5 Idempotency, Retry, Restart, and Reconnect

- **Submit idempotency**: Canonical semantic payload for `POST /v1/tasks` is `(project_id, goal, source_ids[], execution)` where `execution` is canonicalized as `null` when omitted or `{ profile_id, profile_revision: <explicit integer or null> }`.
  - Replaying the same `Idempotency-Key` with an equivalent semantic payload **after** a profile edit returns the original `Admission` receipt (`replayed: true`) pointing to the original `task_id` and `run_id` (which stays pinned to its original `profile_revision`).
  - Reusing an `Idempotency-Key` with a different `profile_id`, a different explicit `profile_revision`, or switching between omitted and explicit `execution` returns `409 idempotency_conflict`.
- **Reconnect**: Always reopens the exact `run_id` and its immutable pinned `ExecutionReceipt` (or v1.0 `Snapshot` when negotiated at `1.0`).
- **Retry (`POST /v1/runs/{run_id}/retry`)**:
  - Preserves the task's original execution binding; a profile edit MUST NOT silently retarget a retry to a different vendor, destination, credential binding, model, or tool policy.
  - **Material binding fields**: `(adapter_kind, destination_id, requested_model, credential_binding_id, tool_policy)`.
  - If the original submit pinned an explicit `profile_revision`, retry requires `active_revision == pinned_revision` (else `409 profile_revision_mismatch`).
  - If the original submit omitted `profile_revision`, retry compares the profile's current active revision against the prior attempt's pinned material binding:
    - If materially equivalent (e.g., only `display_name`, `role_label`, or `caps` changed): retry rechecks current grants, destination approval, readiness, and caps, and pins the active `profile_revision` to the new attempt.
    - If ANY material field changed: retry fails closed with `409 execution_binding_changed`, requiring a new explicit `submit`.
  - Idempotent replay of an already-committed `retry` with its original `Idempotency-Key` returns the original `Admission` receipt (`replayed: true`) per [runs.md](runs.md#identity-and-admission).

### 1.6 Shared Cloud Behavior and Provider-Specific Evidence

All cloud adapters share one service-owned HTTPS execution pipeline:
- Direct TLS 1.2+ with proxies, redirects, and automatic transport retries disabled.
- Run-scoped credential lookup immediately before request send; zero persistence to SQLite, discovery, events, artifacts, or logs.
- Bounded request payload containing only the authorized goal and pinned source snapshots, bounded output limit, wall-clock timeout, and immediate transport teardown on `Stop`.
- Fail-closed parsing: non-2xx responses, tool calls, refusals, malformed or duplicate-key JSON, schema violations, or failed independent comparison checks publish zero reports.

Exact request/response transport payloads, credential store integration, and live smoke tuning are owned by their implementation gates (`C5.3a`, `C5.4`, `C5.5`). Each cloud adapter MUST record its provider-specific evidence:

| Adapter | Canonical Destination | Required Evidence & Caveats |
| --- | --- | --- |
| `cloud:openai` | `openai.api.responses` | Dated immutable snapshot pinning (e.g. `gpt-5.4-mini-2026-03-17`); strict JSON Schema output and provider tools disabled; record response ID, confirmed model snapshot, and token usage breakdown. |
| `cloud:gemini` | `google.gemini.api` | Distinct from `agy` CLI and `gemini` CLI. Uses API-key header auth (never URL query string); record returned `modelVersion` (or mark `model_version` unknown for rolling aliases) and `usageMetadata` token counts. |
| `cloud:deepseek` | `deepseek.api.chat` | Prompt-guided JSON mode requires strict local JSON Schema validation and rejection of whitespace-only fallback responses; record response ID, returned `model`, optional `system_fingerprint`, and prompt/completion/cache token counts. |

## 2. Authority, Readiness, Destinations, and Rejections

### 2.1 Project Grants and Approved Destinations

- Both cloud APIs and CLI agents transmit prompt and pinned source bytes to external vendor infrastructure. Every non-deterministic adapter requires an explicit per-project destination approval `(project_id, destination_id)`.
- Canonical `destination_id` values: `local.deterministic`, `openai.api.responses`, `openai.codex.cloud`, `google.antigravity.cloudcode`, `google.gemini.api`, `anthropic.claude.code`, `deepseek.api.chat`.
- Destination approval records carry `{ project_id, destination_id, approved, approved_revision, updated_at, data_controls_note }`. Revoking an approval blocks new admissions, retries, and queued dispatches immediately.

### 2.2 Readiness Probing vs Admission and Dispatch Boundaries

Apollo separates **readiness probing**, **admission**, and **execution dispatch** into three strict boundaries:

1. **Authorized Readiness Refresh (Explicit Probe)**:
   - Triggered separately from run submission (e.g. `POST /v1/execution/profiles/{profile_id}/probe` / `apollo execution probe PROFILE`).
   - Receives **zero** project IDs, **zero** source IDs, and **zero** user inputs.
   - For CLIs, runs read-only version/capability/sign-in probes against the verified executable and records a durable **ReadinessRecord** bound to `{ profile_id, executable_path_hash, executable_version, config_fingerprint, capability_state, sign_in_state, required_controls, checked_at, expires_at }`.
   - For cloud profiles, checks local private credential presence without making a live provider prompt or network call.
2. **Admission (`POST /v1/tasks` / `POST /v1/runs/{run_id}/retry`)**:
   - **Never spawns a CLI process and never opens an outbound network connection**, even for sign-in or capability checks.
   - Consumes the service's current local `ReadinessRecord`. If missing (`readiness_unknown`) or expired / executable fingerprint drifted (`readiness_stale`), admission fails closed immediately with zero side effects.
   - Validates in strict order: (1) loopback auth & protocol version, (2) strict JSON & idempotency lookup, (3) active project & source read grants, (4) profile existence, enabled state, and revision/material-binding check, (5) project destination approval, (6) local `ReadinessRecord` freshness, capability readiness, required control verification, and sign-in state, (7) local concurrency & durable usage reservation.
3. **Dispatch (Worker Transition from `queued` to External Effect)**:
   - Immediately before materializing per-run inputs or persisting `may_dispatch`, the service rechecks: active project/source grants, active `(project_id, destination_id)` approval, and current `ReadinessRecord` validity (still fresh, executable fingerprint unchanged).
   - If any check fails before `may_dispatch`, the run settles as `failed` (`grant_revoked`, `destination_not_approved`, `readiness_stale`, or `not_signed_in`), releases its usage reservation (`status: "released"`), and executes **zero** spawns, **zero** temp-dir/input handoffs, and **zero** outbound requests.

**Zero-effect invariant**: Any rejection at admission (steps 1–7) or pre-dispatch MUST execute **0 execution subprocess spawns**, **0 per-run working directory or prompt-file writes**, **0 source byte handoffs**, **0 outbound network requests**, and **0 usage charges**.

### 2.3 Typed Rejection Mapping (HTTP, Run Outcome, and CLI Exit Codes)

Active Core v1.0 error codes and CLI exits ([api-cli.md](api-cli.md#cli-exits)) remain unchanged. C6.2 MUST map all new v1.1 codes explicitly in the CLI so policy denials never fall through to exit `3` (transport/service unavailable):

| Condition | Phase | HTTP Status & Code (or Run Outcome) | CLI Exit | Decision? | Effects Permitted |
| --- | --- | --- | --- | --- | --- |
| Unknown field / `execution: null` / bad ID | Pre-admission | `400 invalid_request` | `2` | No | None |
| Same key, changed `execution` or inputs | Pre-admission | `409 idempotency_conflict` | `5` | No | None |
| Project/source grant missing or revoked | Pre-admission / Pre-dispatch | `403 grant_revoked` (or `failed: grant_revoked`) | `4` (or `7` on `wait`) | No | None before admission; no publication after revocation |
| `(project_id, destination_id)` not approved | Pre-admission / Pre-dispatch | `403 destination_not_approved` (or `failed: destination_not_approved`) | `4` (or `7` on `wait`) | No | **Zero** |
| CLI signed out or cloud credential missing | Pre-admission / Pre-dispatch | `409 not_signed_in` (or `failed: not_signed_in`) | `4` (or `7` on `wait`) | No | **Zero** |
| CLI sign-in status unknown | Pre-admission | `409 auth_status_unknown` | `4` | No | **Zero** |
| Profile does not exist | Pre-admission | `404 profile_not_found` | `5` | No | **Zero** |
| Profile disabled | Pre-admission | `409 profile_disabled` | `5` | No | **Zero** |
| Pinned `profile_revision` mismatch | Pre-admission | `409 profile_revision_mismatch` | `5` | No | **Zero** |
| Retry profile material binding changed | Pre-admission | `409 execution_binding_changed` | `5` | No | **Zero** |
| Readiness never probed | Pre-admission | `409 readiness_unknown` | `5` | No | **Zero** |
| Readiness expired or binary/config drifted | Pre-admission / Pre-dispatch | `409 readiness_stale` (or `failed: readiness_stale`) | `5` (or `7` on `wait`) | No | **Zero** |
| Adapter missing, incompatible, or degraded | Pre-admission | `409 capability_unavailable` | `5` | No | **Zero** |
| Required safety control unproven/unsupported | Pre-admission | `409 control_unverified` | `5` | No | **Zero** |
| Local usage cap exceeded | Pre-admission | `409 usage_cap_reached` | `5` | No | **Zero** |
| Concurrency limit reached | Pre-admission | `409 concurrency_limit_reached` | `5` | No | **Zero** |
| Wall-clock execution timeout exceeded | Post-dispatch | Run `failed`, `reason: "execution_timeout"` | `7` (`wait`) | No | Tree/socket torn down; 0 reports |
| Caller `Stop` wins before receipt commit | Post-admission | Run `cancelled`, `reason: "stop_requested"` | `8` (`wait`) | No | Tree/socket torn down; 0 reports |
| Tool call / refusal / malformed output | Post-dispatch | Run `failed`, `reason: "tool_call_rejected"` or `"output_invalid"` | `7` (`wait`) | No | 0 reports; redacted failure evidence |
| Upstream provider/transport error | Post-dispatch | Run `failed`, `reason: "provider_error"` | `7` (`wait`) | No | 0 reports; redacted error code |
| Independent comparison check failed | Verifying | Run `failed`, `reason: "check_failed"` | `7` (`wait`) | No | 0 reports; exact check evidence |
| Crash after `may_dispatch` or ambiguous effect | Recovery | Run `interrupted`, `reason: "service_restarted"` or `"reconciliation_required"` | `9` (`wait`) | No | Orphan check; conservative usage; 0 reports |

### 2.4 Client Visibility and Redaction

- **Observable by CLI and Desktop**: `profile_id`, `profile_revision`, `display_name`, `role_label`, `adapter_kind`, `adapter_version`, `destination_id`, `budget_scope`, `requested` and `resolved` identity (with `unknown_fields`), `credential_configured` (boolean only), `capability_state`, `sign_in_state`, `required_controls`, readiness freshness timestamps, `UsageReceipt`, `Check` outcomes, `ArtifactRef`, `EvidenceRef`, and redacted diagnostic codes.
- **Strictly private / redacted (never exposed on API, SSE, SQLite logs, or diagnostics)**: private credential store identifiers/paths (`credential_binding_id`), API keys, OAuth tokens, bearer credentials, cookies, auth headers, raw environment dumps, host paths outside authorized project scope, and global CLI config file contents.

## 3. Receipts, Dispatch Recovery, and Usage Accounting

### 3.1 Single Authoritative Attempt Receipt

- `SnapshotV11.execution` is the **sole authoritative** location for `ExecutionReceipt` (never duplicated inside `Outcome`).
- `ExecutionReceipt` binds `profile_id`, `profile_revision`, `budget_scope`, `requested`, `resolved` (with `unknown_fields[]`), `pinned_inputs[]` (matching the immutable `source_snapshot` `EvidenceRef`s), `controls`, `usage` (`UsageReceipt`), and nullable `provider_request_id`.
- Verified reports (`ArtifactRef`) and evidence (`EvidenceRef`) remain immutable, content-addressed by SHA-256, and gated by `verify_staged_comparison` before publication.

### 3.2 Dispatch Boundary and Restart Recovery (Aligned with Core Settlement)

External execution adds a durable **`may_dispatch`** journal marker committed in SQLite **immediately before** the first possible external effect (CLI process spawn or cloud socket send). Once `may_dispatch` is persisted for a `run_id`, restart recovery **MUST NEVER** automatically re-spawn the CLI or re-send the cloud request.

On startup, before accepting mutations, recovery classifies each nonterminal run by its durable boundary without overriding Core's Stop/publication cutoff ([runs.md](runs.md#lifecycle-and-stop), [outcomes.md](outcomes.md#publication-and-recovery)):

| Durable Boundary at Crash | Run Settlement | Usage Ledger Settlement |
| --- | --- | --- |
| `queued` or `waiting_for_input` (no `may_dispatch`) | Preserved and recovered per `runs.md` (check decision expiry and persisted Stop; never blindly marked `interrupted`). | Reservation stays `reserved` if run continues; transitions to `released` if Stop/expiry settles the run before dispatch. |
| `running` **before** `may_dispatch` | Guaranteed zero external effect. Settle as `cancelled` (if Stop won), `failed` (if authority gone), or `interrupted (service_restarted)`. | `released` (0 usage charged; concurrency slot freed). |
| `running` **at/after** `may_dispatch`, before verified output | Confirm zero surviving CLI processes; forbid automatic repeat. Settle as `cancelled` (if Stop won) or `interrupted (service_restarted)`. | `reconciled_unknown` (conservative reservation retained; concurrency slot freed once process absence is confirmed). |
| `verifying` / publication intent persisted | Follow `outcomes.md#publication-and-recovery` verbatim: if owned verified report bytes and passed checks are proven, grants hold, and Stop did not win → settle **`succeeded`** with the verified report; if ownership is ambiguous → `interrupted` (`reconciliation_required: true`); if Stop won → `cancelled`. | Reconcile from recorded adapter output (`reconciled` or `reconciled_estimated`), or `reconciled_unknown` if output usage was missing. External accounting NEVER overrides Core's publication/Stop cutoff. |

### 3.3 Durable Usage Reservation, Budget Ownership, Caps, and Reconciliation

Apollo separates **cloud metering** (`tokens_usd`) from **CLI subscription metering** (`cli_requests`) and defines usage caps as **local admission-control estimates**, not hard vendor-side enforcement guarantees:

| Accounting Dimension | Cloud APIs (`cloud:*`) | CLI Agents (`cli:*`) |
| --- | --- | --- |
| Budget owner (`budget_scope`) | Immutable key bound to `(destination_id, credential_binding_hash)` (or explicit shared `budget_id`), shared across profile revisions and aliases using the same paid account. | Immutable key `cli:<adapter_kind>` representing the host CLI subscription. |
| Metered units | `tokens` (`input`, `output`, `cached`, `reasoning`, `total`) + `cost_micros_usd` (local rate table or provider-reported). | `requests` (`1` per attempt) + optional `tokens` / `quota_window_percent` when reported. |
| Period pinning & rollover | `period_key` (UTC `YYYY-MM`) is pinned at reservation commit time. An in-flight attempt crossing UTC midnight/month rollover always reconciles against its pinned `period_key`. | Same: pinned `period_key` at reservation commit time. |
| Pre-flight reservation | Conservative estimate (input token floor + `max_output_tokens`, and estimated `cost_micros_usd`). | `reserved.requests: 1` + 1 concurrency slot. |

**Ledger invariants** (serialized inside the single SQLite writer):
1. **Reserve**: Prior to admission/dispatch, verify `sum(active_reservations) + sum(settled_charges) + new_reservation <= cap` for `(budget_scope, period_key)`. Two concurrent attempts serialize in SQLite; the second sees the first's reservation and fails closed with `409 usage_cap_reached` or `409 concurrency_limit_reached`.
2. **Actual measurement exceeds estimate**: When a cloud provider reports actual usage exceeding the conservative reservation, Apollo charges the **actual** reported measurement once (driving remaining headroom `<= 0`) and blocks all subsequent admissions for that `(budget_scope, period_key)` with `409 usage_cap_reached`.
3. **Strict receipt invariants** (enforced in schema and runtime):
   - `status == "reconciled"` or `measurement_status == "reported"` MUST carry a non-null `actual` object with non-null `total_tokens` (for `tokens_usd`) or non-null `requests` (for `cli_requests`).
   - `status == "reserved"` or `status == "released"` MUST have `actual: null`.
4. **Missing or partial usage**: Never treated as zero for cloud calls; settles as `reconciled_estimated` retaining the conservative reserved amount (`measurement_status: "missing" | "partial"`). For CLIs that omit token/quota data, settles `requests: 1` with `measurement_status: "unknown"` without blocking completion.
5. **Duplicate or conflicting usage observations**: Keyed by `(run_id, reservation_id)`. Identical repeats are idempotent. Late or conflicting observations after settlement are appended to an audit log without double-counting or mutating the settled ledger total.

## 4. Observable Windows CLI Supervision and Offline Acceptance Plan

### 4.1 Observable Isolation, Cleanup, and Boundary Honesty

Exact Windows APIs, Job Object flags, and grace/kill timing constants are owned by `X1.2–X1.4` implementation gates. This contract freezes the **observable behavioral requirements** every Windows CLI adapter MUST prove before live qualification:

1. **Per-run isolated working directory**: Each CLI attempt runs in a fresh, empty, owner-only per-run directory beneath `<data_root>\tmp\`. Never use the real project folder, repository root, or `<data_root>` as `cwd`.
2. **Scoped pinned inputs**: Pass only the goal and immutable pinned source bytes via stdin or read-only files in the per-run working directory. Never pass original project host paths.
3. **Minimal environment**: Clear inherited environment and pass only the minimal OS variables required for execution plus any adapter-documented read-only auth-home variable. Never expose `APOLLO_*`, bearer tokens, TLS material, or foreign provider keys.
4. **Global configuration preservation**: Before/after SHA-256 tree snapshots of project roots and global CLI config directories (`~/.codex`, `~/.claude`, `~/.gemini`, Antigravity config dir) MUST be identical.
5. **Whole-process-tree cleanup**: Graceful `Stop`, execution timeout escalation, and **abrupt service termination** (hard kill of `apollo-service`) MUST terminate the entire CLI process tree — including signal-ignoring grandchildren spawned via shells or Node wrappers — leaving zero surviving child PIDs and preventing orphaned processes on restart.
6. **Enforcement boundary honesty**: Locally observed CLI `--help` / `--version` flags are **capability hints**, not proven OS enforcement boundaries. On Windows as a standard user, a CLI process holds the user's token unless externally sandboxed. Each CLI adapter MUST demonstrate tool/skill/MCP disablement and non-mutation in `X1.2–X1.4`; any unproven required control marks that adapter **blocked for live qualification** (`control_unverified`).

### 4.2 Offline Acceptance Matrix and Implementation Staging

| Case ID | Scenario | Observable Pass Condition | Stage |
| --- | --- | --- | --- |
| `EX-01` | Bidirectional draft & v1.0 schema compatibility | Draft positive examples pass, draft negative examples fail (including `reported` with `actual: null`), frozen v1.0 examples validate against v1.1, AND v1.0 projected reads/events of selected runs validate against frozen `core.schema.json`. | **Now (X1.1)** via `verify_execution_contract.py` + `verify_core_contracts.py` + `contract_examples` |
| `EX-02` | Versioned negotiation (`1.0` vs `1.1`) & SSE continuity | `1.0` submit rejects `execution`; `1.1` omitted `execution` runs deterministic; `1.0` watch on a selected run emits only v1.0 event types with contiguous `seq` through `settled` and reconnects cleanly from every boundary. | **C6.2** |
| `EX-03` | Profile revision pin, idempotency & retry binding | Editing a non-material label allows unpinned retry; editing destination, model, or credential binding rejects retry with `409 execution_binding_changed`; pinned-revision retry after any edit returns `409 profile_revision_mismatch`; idempotent replay of prior `submit` or `retry` returns original receipt (`replayed: true`). | **C6.2** |
| `EX-04` | Cold/stale readiness & zero-spawn admission | Cold or expired readiness returns `409 readiness_unknown` / `readiness_stale` (CLI exit `5`) with 0 spawns and 0 network calls; explicit probe refreshes readiness with 0 project inputs. | **C6.2 / X1.2** |
| `EX-05` | Unapproved destination & mid-queue revocation | Unapproved destination at admission returns `403 destination_not_approved` (CLI exit `4`), 0 spawns, 0 temp files, 0 HTTP calls; revoking destination or grant while `queued` fails before `may_dispatch` with 0 spawns/HTTP and `released` usage. | **C6.2 / X1.2 / C5.3a** |
| `EX-06` | Missing login / missing credential / unverified control | Returns `409 not_signed_in` (exit `4`) or `409 control_unverified` (exit `5`) with 0 spawns, 0 HTTP calls, and 0 secret material in API/logs/SQLite. | **C6.2 / X1.2–X1.4 / C5.3a** |
| `EX-07` | Budget owner, cap race, rollover & late usage | Editing profile revision or adding alias on same `budget_scope` cannot bypass cap; concurrent admissions serialize (`usage_cap_reached`); in-flight rollover reconciles to pinned `period_key`; actual > estimate charges actual once and blocks next admission; duplicate/late usage is audited without double-counting. | **C6.2 / C5.3a** |
| `EX-08` | Crash recovery at all four dispatch boundaries | Restart preserves `queued`/`waiting_for_input`; releases usage before `may_dispatch`; never repeats after `may_dispatch` and settles `interrupted` + `reconciled_unknown`; recovers owned verified report in `verifying` as `succeeded` per `outcomes.md` without overriding Stop cutoff. | **C6.2 / X1.2 / C5.3a** |
| `EX-09` | Timeout, Stop & abrupt service termination (Windows) | Timeout escalates to whole-tree kill (`failed: execution_timeout`); Stop kills signal-ignoring grandchild (`cancelled: stop_requested`); hard kill of `apollo-service` kills entire CLI tree and restart finds 0 surviving PIDs. | **X1.2–X1.4** |
| `EX-10` | Minimal env, temp cwd, config preservation & fail-closed output | Fixture CLI sees per-run temp cwd and 0 `APOLLO_*`/foreign keys; project root & global CLI config SHA-256 unchanged; tool-call or malformed output settles `failed` with 0 published reports and exact evidence on reconnect. | **X1.2–X1.4 / C5.3a** |

## 5. Read-Only CLI Capability Hints (Observed 2026-12-16)

Locally probed `--version` / `--help` surfaces provide **capability hints only** (zero prompts, zero account access; full command logs in `state/reports/gemini.md`). Every required control must still be qualified behaviorally in `X1.2–X1.4`:

| Adapter | Observed Binary & Version | Non-Interactive & Structured Output Hints | Tool/Config/Sandbox Hints | Read-Only Sign-In / Usage Hints | Blocking Unknowns for Live Qualification |
| --- | --- | --- | --- | --- | --- |
| `cli:codex` | `codex.exe` (`codex-cli 0.172.0`) | `codex exec --json --output-schema <FILE> -o <FILE>` | `-s read-only`, `-a never`, `--ephemeral`, `--ignore-user-config`, `--ignore-rules`, `--skip-git-repo-check`, `-C <DIR>` | `codex login status`, `codex doctor --json` | Exact JSONL schema/usage; whether flags disable all MCP/plugins/skills/network; `--no-daemon` in `exec`. |
| `cli:agy` | `agy.exe` (`1.5.31`); distinct from `gemini` CLI (not installed) and Gemini Cloud API | `agy -p --input-format stream-json --output-format stream-json --json-schema <SCHEMA> --print-timeout <DUR>` or `agy acp --stdio` | `--sandbox`, `--mode plan`, `--disable-slash-commands`, `--settings <JSON>` | `agy login --status`, `agy usage --json` | **No `--tools ""` or `--no-session-persistence` flag observed**; must prove tool disablement & config non-mutation. |
| `cli:claude` | `claude.cmd` (`2.0.75 (Claude Code)`) | `claude -p --input-format stream-json --output-format stream-json --json-schema <SCHEMA>` | `--tools ""`, `--strict-mcp-config`, `--disable-slash-commands`, `--no-session-persistence`, `--setting-sources`, `--no-chrome`, `--max-budget-usd` | **No read-only `auth status` / `login status` subcommand observed in `2.0.75`** | Read-only sign-in probe without API call/credential read; `stream-json` usage/cost semantics; `cmd.exe`/`node.exe` tree cleanup. |
