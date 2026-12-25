# Shared Execution Contract (v1.1 — X1.1)

Status: **Accepted for X1.1**. The X1.3a/X1.4a batch amends §4.1(4), adds §4.3 and dates §5, and the X1.2 Live batch applies §4.3.1 to `cli:codex` (§4.3.9), without changing a schema, reason code, CLI exit or the database schema. This specification is the implementation baseline for C6.2. C6.2 implements it through `apollo-runner serve`, the shared client and the CLI at protocol 1.1 (`features.execution_selection`, `features.execution_readiness`); omitted selection and 1.0 callers keep the deterministic path and v1.0 projection. The service database schema is 7.

This contract defines one service-owned execution boundary for installed CLI agents (`cli:codex`, `cli:agy`, `cli:claude`) and cloud API adapters (`cloud:openai`, `cloud:gemini`, `cloud:deepseek`), while preserving full backward compatibility with the frozen Core v1.0 deterministic workflow ([api-cli.md](api-cli.md), [runs.md](runs.md), [outcomes.md](outcomes.md)).

Draft wire schemas and positive/negative examples live in [execution.draft.schema.json](execution.draft.schema.json) and [execution.draft.examples.json](execution.draft.examples.json), verified independently by `scripts/verify_execution_contract.py` against both the strict v1.1 draft schema and v1.0 projections on frozen `contracts/v1/core.schema.json`. Active Core v1.0 schemas and Rust round-trips remain unchanged until C6.2 implementation.

## 1. Execution Model, Protocol Negotiation, and Identity

### 1.1 Service Ownership and Adapter Boundaries

- `apollo-service` owns execution profiles, cloud connections, budget scopes, project destination approvals, private credential resolution, readiness probes, usage reservation and reconciliation, Windows process supervision, cloud HTTPS transport, independent comparison verification, and report publication.
- CLI and Desktop clients call the same authenticated loopback API.
- Vendor-specific wire formats remain strictly inside their adapter implementations. Neither `apollo-core` domain types nor the Apollo HTTP/SSE wire expose raw vendor payloads.
- Protocol evolution is additive under `protocol_version: { "major": 1, "minor": 1 }`.

### 1.2 Protocol Version Negotiation (`1.0` vs `1.1`)

| Operation | Negotiated `1.0` Behavior | Negotiated `1.1` Behavior |
| --- | --- | --- |
| `GET /v1/capabilities` | Retains frozen v1.0 feature map (`status`, `capabilities`). | Adds `execution_selection: true` and `execution_readiness: true`. |
| `POST /v1/tasks` | Rejects `execution` (`400 invalid_request`). Omitted `execution` runs the deterministic workflow identically to C0–C5.2. | Accepts optional `execution: ExecutionSelection`. Omitted `execution` runs the deterministic workflow identically to v1.0. Explicit `execution: null` is rejected (`400 invalid_request`). |
| `GET /v1/runs/{run_id}` & `POST /v1/runs/{run_id}/stop` | Returns the **v1.0 projection** (exact frozen `core.schema.json#/$defs/Snapshot`, omitting v1.1-only `execution`) for both legacy and selected runs. | Returns `SnapshotV11` with **required** `execution: ExecutionReceipt \| null` (`null` for legacy or omitted-selection deterministic runs). `Outcome` remains unchanged (`core.schema.json#/$defs/Outcome`). |
| `GET /v1/runs/{run_id}/events?after=N` | **Unchanged durable vocabulary**: emits only the 6 frozen Core v1.0 `Event.type` values (`admitted`, `state_changed`, `cancel_requested`, `decision_requested`, `decision_resolved`, `settled`) with contiguous gapless `seq >= 1` through `settled`. | Same 6 durable `Event.type` values. Execution binding and reconciled usage are read from versioned `SnapshotV11`. |
| `POST /v1/runs/{run_id}/retry` | Allowed for legacy/deterministic runs. Rejects retry of a profile-selected run with `409 capability_unavailable` (requires `1.1`). | Allowed for both legacy and selected runs subject to Section 1.5 material-binding rules. |

### 1.3 Connections, Budget Scopes, Execution Profiles, and Revisions

Apollo separates **budget ownership**, **cloud connection identity**, and **profile configuration**:

1. **BudgetScope** (durable, service-owned): `{ budget_scope, revision, max_concurrency, period_token_cap, period_cost_micros_usd_cap, period_request_cap }`. Owns the authoritative shared period caps and shared concurrency limit across all profiles/revisions targeting that scope.
2. **Connection** (durable, operator-declared for `cloud:*`): `{ connection_id, destination_id, budget_scope, credential_revision, credential_configured }`.
   - `connection_id` is a stable operator-declared identity representing one vendor account/billing relationship and owning its `budget_scope`.
   - Private credential storage (`credential_binding_id`, secret payload) stays strictly service-private and is versioned under `credential_revision`.
   - **Key rotation vs account rebinding**: Rotating a credential within the same `connection_id` increments `credential_revision` while preserving `connection_id` and `budget_scope` (no budget reset; unpinned retry remains allowed). Rebinding a profile to a different `connection_id` is a material change (`409 execution_binding_changed` on retry) and binds to the new connection's `budget_scope`. Because Apollo cannot prove offline that two rotated keys belong to the same vendor account, account sameness across rotation is the operator's assertion; provider-side account verification is deferred to `C5.3a`, `C5.4`, and `C5.5`.
3. **ExecutionProfile** (durable, service-managed):

| Field | Wire Visibility | Semantics |
| --- | --- | --- |
| `profile_id` | Public | Opaque ASCII identifier (`^[A-Za-z0-9._:-]{1,128}$`). |
| `profile_revision` | Public | Monotonic integer (`>= 1`), incremented on every profile mutation. |
| `display_name` | Public | Human-readable label for CLI and Desktop (non-material). |
| `role_label` | Public | Informational label (`coder`, `researcher`, `reviewer`, `general`; non-material). Does not widen grants or alter the comparison verifier in v1.0.0. |
| `adapter_kind` | Public (Material) | One of `cli:codex`, `cli:agy`, `cli:claude`, `cloud:openai`, `cloud:gemini`, `cloud:deepseek`. |
| `destination_id` | Public (Material) | Canonical external vendor destination identifier (Section 2.1). |
| `connection_id` | Public (Material) | Required stable `OpaqueId` for `cloud:*`; `null` for `cli:*`. |
| `requested_model` | Public (Material) | Explicit model/snapshot for cloud adapters; nullable for CLI default. |
| `credential_configured` | Public | Boolean indicating whether the private credential for `connection_id` is present (`false` for host-signed-in CLIs). |
| `budget_scope` | Public | Reference to the owning `BudgetScope` (`connection_id`'s scope for cloud; `cli:<adapter_kind>` for CLI). |
| `tool_policy` | Public (Material) | Must be `"disabled"` for the v1.0.0 comparison workflow. |
| `bounds` | Public | Per-attempt bounds (`timeout_ms`, optional `max_output_tokens`) and optional **tightening-only** profile `sub_caps` (`max_concurrency`, `period_token_cap`, `period_cost_micros_usd_cap`, `period_request_cap`). Profile sub-caps can only tighten, never widen, the owning `BudgetScope`. |
| `enabled` | Public | Administrative toggle; disabled profiles reject new admissions and pre-dispatch commits. |

When submitting with selection under `1.1`, the caller passes:

```json
"execution": {
  "profile_id": "openai-compare",
  "profile_revision": 3
}
```

- If `profile_revision` is supplied, admission requires the profile's current active revision to equal it (`409 profile_revision_mismatch` otherwise).
- If `profile_revision` is omitted, admission resolves the profile's current active revision inside the admission transaction and pins it to the attempt.

### 1.4 Attempt Receipt, Requested vs Resolved Identity, and CLI Account Identity

Each selected attempt (`run_id`) immutably pins one authoritative, strict (`additionalProperties: false`) `ExecutionReceipt` at `SnapshotV11.execution`:

- **Top-level receipt fields**: `profile_id`, `profile_revision`, `budget_scope`, `account_identity`, `requested`, `resolved`, `pinned_inputs[]`, `controls`, `usage`, `provider_request_id`.
- **`requested`**: Captured atomically at admission from the resolved profile revision: `{ adapter_kind, destination_id, connection_id, model }`.
- **`resolved`**: Captured from actual adapter execution evidence: `{ adapter_kind, adapter_version, destination_id, endpoint, model, model_version, unknown_fields[] }`.
- **`account_identity`**: `{ status: "verified" | "unknown", fingerprint: string | null }` (for `verified`, `fingerprint` is a non-null opaque non-secret hash; for `unknown`, `fingerprint` is `null`).
  - For CLI adapters, populated from the `ReadinessRecord` at admission and rechecked at dispatch and retry.
  - For cloud adapters, `status: "unknown"` until a provider gate qualifies verified account identity (cloud continuity relies on operator-declared `connection_id`).
  - **Account continuity rule**: If an attempt's pinned `account_identity.status == "verified"`, both the `may_dispatch` commit and `retry` MUST fail closed with `execution_binding_changed` on a `fingerprint` mismatch **or** on a drop from `"verified"` to `"unknown"` (loss of a previously verified binding). When `status == "unknown"`, the receipt records it as unknown; an unknown identity does **not** establish account continuity. Actual read-only CLI account-fingerprint probes are deferred to `X1.2–X1.4`.

**No-fabrication rule**: The runtime MUST NOT copy `requested.model` into `resolved.model` or invent `model_version`, `adapter_version`, or `account_identity.fingerprint`. Unreported fields MUST be `null` and listed in `unknown_fields` (or `status: "unknown"` for account identity).

### 1.5 Idempotency, Retry, Restart, and Reconnect

- **Submit idempotency**: Canonical semantic payload for `POST /v1/tasks` is `(project_id, goal, source_ids[], execution)` where `execution` is canonicalized as `null` when omitted or `{ profile_id, profile_revision: <explicit integer or null> }`.
  - Replaying the same `Idempotency-Key` with an equivalent semantic payload **after** a profile edit returns the original `Admission` receipt (`replayed: true`) pointing to the original `task_id` and `run_id` (which stays pinned to its original `profile_revision`).
  - Reusing an `Idempotency-Key` with a different `profile_id`, a different explicit `profile_revision`, or switching between omitted and explicit `execution` returns `409 idempotency_conflict`.
- **Reconnect**: Always reopens the exact `run_id` and its immutable pinned `ExecutionReceipt` (or the v1.0 projection when negotiated at `1.0`).
- **Retry (`POST /v1/runs/{run_id}/retry`)**:
  - Preserves the task's original execution binding; a profile edit or CLI account switch MUST NOT silently retarget a retry.
  - **Material binding**: `(adapter_kind, destination_id, connection_id, requested_model, tool_policy)` plus verified `account_identity.fingerprint` when previously `"verified"`.
  - Routine key rotation within the same `connection_id` (incrementing `credential_revision`) does **not** alter the material binding.
  - If the original submit pinned an explicit `profile_revision`, retry requires `active_revision == pinned_revision` (else `409 profile_revision_mismatch`).
  - If the original submit omitted `profile_revision`, retry checks material binding equality against the prior attempt:
    - If materially equivalent (e.g., only `display_name`, `role_label`, `bounds`, or `credential_revision` within the same `connection_id` changed): retry rechecks current grants, destination approval, readiness, account identity, and budget-scope/sub-cap headroom, and pins the active `profile_revision` to the new attempt.
    - If ANY material field changed (including `connection_id` rebinding, CLI `account_identity` mismatch, or loss of a previously verified CLI account identity): retry fails closed with `409 execution_binding_changed` and requires a new explicit `submit`.
  - Idempotent replay of an already-committed `retry` with its original `Idempotency-Key` returns the original `Admission` receipt (`replayed: true`) per [runs.md](runs.md#identity-and-admission).

### 1.6 Shared Cloud Behavior and Provider-Specific Evidence

All cloud adapters share one service-owned HTTPS execution pipeline: direct TLS 1.2+ with proxies, redirects, and automatic transport retries disabled; run-scoped credential lookup immediately before send with zero secret persistence; bounded payload containing only the authorized goal and pinned source snapshots; bounded output limit and wall-clock timeout; immediate local socket teardown on `Stop`; and fail-closed parsing (non-2xx, tool calls, refusals, malformed or duplicate-key JSON, schema violations, or failed independent checks publish zero reports).

Exact request/response transport payloads, credential-store integration, rate-table versioning, and provider account verification are owned by `C5.3a`, `C5.4`, and `C5.5`. The OpenAI decision for credential source, missing-key behavior, portable profile lifecycle, and destination enforcement is recorded in `docs/openai-provider-decision.md` §9. Provider evidence requirements:
- **`cloud:openai`** (`openai.api.responses`): Dated immutable snapshot pinning, strict JSON Schema output, provider tools disabled; record response ID, confirmed model snapshot, and token usage breakdown.
- **`cloud:gemini`** (`google.gemini.api`): Distinct from `agy` CLI and `gemini` CLI; API-key header auth (never URL query string); record returned `modelVersion` (or mark `model_version` unknown for rolling aliases) and `usageMetadata` token counts.
- **`cloud:deepseek`** (`deepseek.api.chat`): Prompt-guided JSON mode requires strict local JSON Schema validation and rejection of whitespace-only fallback responses; record response ID, returned `model`, optional `system_fingerprint`, and prompt/completion/cache token counts.

### 1.3a Profile List

`GET /v1/execution/profiles` (1.1) returns `{data: ProfileList}`: `items` holds the active revision of each profile as `{profile: ExecutionProfile, readiness_state}`, ordered by `profile_id`, at most 256. The CLI form is `apollo-runner execution profile list`, which prints the same envelope. `readiness_state` is the stored freshness of the current revision (`fresh`, `stale` or `unknown`), as a probe would report it, without probing. Fresh does not mean usable: the optional `blocked` names the code admission would return for the stored probe observation (`capability_unavailable`, `control_unverified`, `not_signed_in` or `auth_status_unknown`) and is absent when the observation shows no blocker. The list carries no account identity, credential or quota and changes nothing. A client uses it to offer profiles; admission still checks the profile, its revision, its readiness and its destination when a run is submitted. Under 1.0 the route is `capability_unavailable`.

## 2. Authority, Readiness, Dispatch Linearization, and Rejections

### 2.1 Project Grants and Approved Destinations

- Both cloud APIs and CLI agents transmit prompt and pinned source bytes to external vendor infrastructure. Every non-deterministic adapter requires an explicit per-project destination approval `(project_id, destination_id)`.
- Canonical `destination_id` values: `local.deterministic`, `openai.api.responses`, `openai.codex.cloud`, `google.antigravity.cloudcode`, `google.gemini.api`, `anthropic.claude.code`, `deepseek.api.chat`.
- Destination approval records carry `{ project_id, destination_id, approved, approved_revision, updated_at, data_controls_note }`. Revoking an approval blocks new admissions, retries, and pre-`may_dispatch` dispatches immediately.

### 2.2 Readiness Probing, Admission, and Single-Transaction Dispatch Linearization

Apollo enforces three strictly separated boundaries:

1. **Authorized Readiness Refresh (Explicit Probe)**:
   - Triggered separately from run submission (`POST /v1/execution/profiles/{profile_id}/probe` / `apollo-runner execution probe PROFILE`).
   - Takes **zero** project IDs, **zero** source IDs, and **zero** user inputs.
   - Records a durable `ReadinessRecord` bound to `{ profile_id, executable_path_hash, executable_version, config_fingerprint, account_identity, capability_state, sign_in_state, required_controls, checked_at, expires_at }`. Cloud probes check local private credential presence only (zero live provider calls).
2. **Admission (`POST /v1/tasks` / `POST /v1/runs/{run_id}/retry`)**:
   - **Never spawns a CLI process and never opens an outbound network connection.**
   - Consumes the service's current local `ReadinessRecord`. Cold (`readiness_unknown`) or expired/drifted (`readiness_stale`) readiness fails closed with zero side effects.
   - Validates in strict order: (1) loopback auth & protocol version, (2) strict JSON & idempotency lookup, (3) active project & source read grants, (4) profile existence, `enabled == true`, and revision/material-binding check, (5) project destination approval, (6) local `ReadinessRecord` freshness, capability readiness, required control verification, and sign-in state, (7) `BudgetScope` (and optional profile `sub_caps`) concurrency and usage reservation.
3. **Single-Transaction Pre-Dispatch Linearization (`may_dispatch`)**:
   - Grant revocation, destination revocation, Stop, profile disablement, and readiness invalidation are all serialized SQLite writer transactions.
   - The pre-dispatch authority check and the durable `may_dispatch` journal marker MUST commit in **one single SQLite writer transaction**. Inside that transaction, re-read: `cancel_requested` (Stop flag), active project & source read grants, active `(project_id, destination_id)` approval, profile `enabled == true`, and `ReadinessRecord` validity (fresh, same executable fingerprint, ready capability, verified required controls, eligible sign-in or credential state, and matching `account_identity` if previously verified).
   - Validate readiness against the attempt's pinned material binding. A profile edit cannot redirect queued work: if the current material binding no longer matches, settle with `execution_binding_changed`. Resolve cloud credentials only for the pinned `connection_id`. Routine key rotation within that connection remains eligible subject to current readiness.
   - That transaction commits **exactly one** of two mutually exclusive outcomes:
     - **Authorize dispatch**: write `may_dispatch`, transition to `running`, and keep the usage reservation `reserved`; OR
     - **Deny before dispatch**: settle the run immediately as `cancelled` (`stop_requested`) or `failed` with the applicable pre-dispatch reason in Section 2.3 and mark the reservation `released`.
   - **Before `may_dispatch` commits**: strict zero-effect guarantee — **0** subprocess spawns, **0** outbound network requests, **0** per-run working directory or prompt-file writes, and **0** usage charges.
   - **After `may_dispatch` commits**:
     - Per-run inputs are materialized **only after** `may_dispatch` commits, strictly from the already-pinned immutable `source_snapshot` bytes (requiring no further source grant read). Any partial per-run working directory is removed on the failure path and on startup recovery.
     - Dispatch is authorized and an external effect may already have occurred. A subsequent `Stop` requests process-tree or local socket teardown and settles `cancelled` (`stop_requested`). A subsequent grant or destination revocation also requests teardown and settles `failed` (`grant_revoked` or `destination_not_approved`). Local teardown cannot undo input bytes or spend already transmitted to a vendor.
     - If the worker observes Stop or revocation before starting the external effect, skip the spawn or send and settle through the corresponding cancellation or failure path.
     - **Dispatch gate**: before any per-run input is materialized and before any child starts, the adapter opens the configured executable, keeps that image locked against replacement through process creation, and compares its fingerprint and the current config fingerprint with the pinned readiness. Any mismatch commits `dispatch_aborted` and settles `failed: readiness_stale` with **0** spawns (no dispatch-time `--version` or other diagnostic child) and **0** per-run files. The child is launched from the final path of the verified handle, so retargeting a link or a parent reparse point after the gate cannot change the launched image.
     - **No automatic repeat**: once `may_dispatch` is persisted for a `run_id`, Apollo MUST NEVER automatically spawn or send a second time.
     - **Optional `dispatch_aborted` refinement**: if the worker positively observes that no external effect started (e.g., pending cancel observed before process creation, definitive process-creation failure, or missing cloud credential before socket connect), it may commit `dispatch_aborted`, clean up any partial per-run files, and release the reservation (`released`). Without `dispatch_aborted`, recovery treats the attempt conservatively (Section 3.2).
     - **Publication cutoff remains separate**: Core's verified report publication cutoff (`outcomes.md#publication-and-recovery`) independently governs final report visibility.

### 2.3 Typed Rejection Mapping (HTTP, Run Outcome, and CLI Exit Codes)

Active Core v1.0 error codes and CLI exits ([api-cli.md](api-cli.md#cli-exits)) remain unchanged. C6.2 MUST map every new v1.1 code explicitly in `apps/cli/src/main.rs::map_client_error` so policy denials never fall through to exit `3`:

| Condition | Phase | HTTP Status & Code (or Run Outcome) | CLI Exit | Decision? | Effects Permitted |
| --- | --- | --- | --- | --- | --- |
| Unknown field / `execution: null` / bad ID | Pre-admission | `400 invalid_request` | `2` | No | None |
| Same key, changed `execution` or inputs | Pre-admission | `409 idempotency_conflict` | `5` | No | None |
| Project/source grant missing or revoked | Pre-admission / `may_dispatch` | `403 grant_revoked` (or `failed: grant_revoked`) | `4` (or `7` on `wait`) | No | Zero before `may_dispatch`; teardown after; no publication |
| `(project_id, destination_id)` not approved | Pre-admission / `may_dispatch` | `403 destination_not_approved` (or `failed: destination_not_approved`) | `4` (or `7` on `wait`) | No | Zero before `may_dispatch`; teardown after |
| CLI signed out or cloud credential missing | Pre-admission / `may_dispatch` | `409 not_signed_in` (or `failed: not_signed_in`) | `4` (or `7` on `wait`) | No | Zero |
| CLI sign-in status unknown | Pre-admission / `may_dispatch` | `409 auth_status_unknown` (or `failed: auth_status_unknown`) | `4` (or `7` on `wait`) | No | Zero |
| Profile does not exist | Pre-admission | `404 profile_not_found` | `5` | No | Zero |
| Profile disabled | Pre-admission / `may_dispatch` | `409 profile_disabled` (or `failed: profile_disabled`) | `5` (or `7` on `wait`) | No | Zero |
| Pinned `profile_revision` mismatch | Pre-admission | `409 profile_revision_mismatch` | `5` | No | Zero |
| Material binding or CLI account changed | Pre-admission / `may_dispatch` | `409 execution_binding_changed` (or `failed: execution_binding_changed`) | `5` (or `7` on `wait`) | No | Zero |
| Readiness never probed | Pre-admission | `409 readiness_unknown` | `5` | No | Zero |
| Readiness expired or binary/config drifted | Pre-admission / `may_dispatch` / dispatch gate | `409 readiness_stale` (or `failed: readiness_stale`) | `5` (or `7` on `wait`) | No | Zero; the dispatch gate compares the locked image and config before any input or child |
| Adapter missing, incompatible, or degraded | Pre-admission / `may_dispatch` | `409 capability_unavailable` (or `failed: capability_unavailable`) | `5` (or `7` on `wait`) | No | Zero before `may_dispatch` |
| Required safety control unproven/unsupported | Pre-admission / `may_dispatch` | `409 control_unverified` (or `failed: control_unverified`) | `5` (or `7` on `wait`) | No | Zero before `may_dispatch` |
| Local budget-scope or sub-cap exceeded, including a cost cap whose reservation has no known estimate | Pre-admission | `409 usage_cap_reached` | `5` | No | Zero |
| Budget-scope or sub-cap concurrency reached | Pre-admission | `409 concurrency_limit_reached` | `5` | No | Zero |
| Wall-clock execution timeout exceeded | Post-dispatch | Run `failed`, `reason: "execution_timeout"` | `7` (`wait`) | No | Tree/socket torn down; 0 reports |
| Caller `Stop` wins before receipt commit | Post-admission | Run `cancelled`, `reason: "stop_requested"` | `8` (`wait`) | No | Tree/socket torn down; 0 reports |
| Tool call / refusal / malformed output | Post-dispatch | Run `failed`, `reason: "tool_call_rejected"` or `"output_invalid"` | `7` (`wait`) | No | 0 reports; redacted failure evidence |
| Upstream provider/transport error | Post-dispatch | Run `failed`, `reason: "provider_error"` | `7` (`wait`) | No | 0 reports; redacted error code |
| Independent comparison check failed, or post-run CLI boundary check failed after confirmed process-tree exit (§4.3.2) | Verifying | Run `failed`, `reason: "check_failed"` | `7` (`wait`) | No | 0 reports; exact check evidence (redacted for boundary checks); a boundary failure also invalidates readiness |
| Crash after `may_dispatch` (effect resolved) | Recovery | Run `interrupted`, `reason: "service_restarted"`, `reconciliation_required: false` | `9` (`wait`) | No | Process/socket absent; slot freed; retry allowed |
| Post-dispatch teardown (Stop, timeout, or failure) cannot prove whole-tree exit | Post-dispatch | Run `interrupted`, `reason: "reconciliation_required"`, `reconciliation_required: true` | `9` (`wait`) | No | 0 reports; slot held; retry blocked (`409 reconciliation_required`) until the service still holding the run's job proves absence or the operator resolves the effect; a restart alone proves nothing |
| Crash after `may_dispatch` (effect unresolved) | Recovery | Run `interrupted`, `reason: "service_restarted"`, `reconciliation_required: true` | `9` (`wait`) | No | Slot held; retry blocked (`409 reconciliation_required`); a known-unresolved effect is never resolved by job-name absence alone |

### 2.4 Client Visibility and Redaction

- **Observable by CLI and Desktop**: `profile_id`, `profile_revision`, `display_name`, `role_label`, `adapter_kind`, `adapter_version`, `destination_id`, `connection_id`, `budget_scope`, `account_identity` (non-secret status/fingerprint), `requested` and `resolved` identity (with `unknown_fields`), `credential_configured` (boolean only), `capability_state`, `sign_in_state`, `required_controls`, readiness freshness timestamps, `UsageReceipt`, `Check` outcomes, `ArtifactRef`, `EvidenceRef`, and redacted diagnostic codes.
- **Strictly private / redacted (never exposed on API, SSE, SQLite logs, or diagnostics)**: private credential store identifiers/paths (`credential_binding_id`), API keys, OAuth tokens, bearer credentials, cookies, auth headers, raw environment dumps, host paths outside authorized project scope, and global CLI config file contents.

## 3. Receipts, Recovery, and Usage Accounting

### 3.1 Single Authoritative Strict Receipt

- `SnapshotV11.execution` is **required** on v1.1 snapshots (`null` when no profile was selected) and is the **sole authoritative** location for `ExecutionReceipt` (never duplicated on `Outcome`).
- Both `ExecutionReceipt` and `UsageReceipt` enforce `additionalProperties: false` so internal or undeclared fields (such as `credential_binding_id`) cannot leak into public receipts.

### 3.2 Restart Recovery, Durable Usage Observations, and Unresolved Effects

On startup, before accepting mutations, recovery reconciles **usage** and **run state** cleanly without overriding Core's Stop/publication cutoff ([runs.md](runs.md#lifecycle-and-stop), [outcomes.md](outcomes.md#publication-and-recovery)):

1. **Usage settlement rule (independent of run state)**:
   - If a durable usage observation exists for `(run_id, reservation_id)`, settle the ledger from that observation (`reconciled` or `reconciled_estimated`, charging the actual measured amount once) regardless of whether the run settles `running -> interrupted`, `verifying`, `cancelled`, or `succeeded`.
   - If `dispatch_aborted` was committed (or `may_dispatch` was never committed and the run terminates before dispatch), mark the reservation `released` (0 charge).
   - Otherwise (post-`may_dispatch` with no durable usage observation), settle as `reconciled_unknown` retaining the conservative reservation.
2. **Run and concurrency-slot settlement by durable boundary**:

| Durable Boundary at Crash | Process / Socket Classification | Run & Concurrency-Slot Settlement |
| --- | --- | --- |
| `queued` or `waiting_for_input` (no `may_dispatch`) | No external effect | Preserved and recovered per `runs.md` (check decision expiry and Stop; never blindly marked `interrupted`). Partial per-run dir does not exist. |
| `running` before `may_dispatch` (or with `dispatch_aborted`) | Guaranteed zero external effect | Clean up any partial per-run dir; free concurrency slot; settle `cancelled` (Stop), `failed` (authority), or `interrupted (service_restarted, reconciliation_required: false)`. |
| `running` at/after `may_dispatch`, **effect resolved** | CLI process absence positively confirmed; OR cloud local socket closed by crash/teardown (note: local socket closure does not prove remote provider did not complete, so usage stays conservative if unobserved) | Clean up partial per-run dir; **free concurrency slot**; forbid automatic repeat; settle `cancelled` (Stop) or `interrupted` (`reason: "service_restarted"`, `reconciliation_required: false`). Explicit `retry` is **allowed** with a fresh reservation. Recorded pre-`verifying` output stays evidence and is never published or re-dispatched automatically. |
| `running` at/after `may_dispatch`, **effect unresolved** | CLI process absence **cannot** be confirmed (e.g., cleanup failure or escaped grandchild) | **Keep the `BudgetScope` concurrency slot**; settle `interrupted` (`reason: "service_restarted"`, `reconciliation_required: true`); **block retry** (`409 reconciliation_required`) until the operator resolves the effect or the service instance that still holds the run's job handle proves process absence (at retry or startup reconciliation). Job-name absence after that handle is lost is not proof. |
| `verifying` / publication intent persisted | Follow `outcomes.md#publication-and-recovery` verbatim | Proven owned verified report + active grants + no winning Stop → **`succeeded`**; ambiguous publication ownership → `interrupted` (`reconciliation_required: true`, retry blocked); Stop won → `cancelled`. External accounting never overrides Core's publication/Stop cutoff. |

### 3.3 Durable Usage Reservation, Budget Ownership, Caps, and Reconciliation

Apollo separates **cloud metering** (`tokens_usd`) from **CLI subscription metering** (`cli_requests`). Caps are **local admission-control estimates** that bound only usage originating from Apollo; they are not a provider billing limit, and other clients sharing the same API key or subscription are invisible to Apollo's ledger.

- **Authoritative scope owner**: Shared period caps (`period_token_cap`, `period_cost_micros_usd_cap`, `period_request_cap`) and shared `max_concurrency` live on the durable `BudgetScope` record (`connection_id`'s scope for cloud; `cli:<adapter_kind>` for CLI). Profile `sub_caps` may only tighten, never widen, the owning `BudgetScope`. Lowering a cap affects only subsequent admissions and never revokes existing reservations.
- **Period pinning & rollover**: `period_key` (UTC `YYYY-MM`) is pinned at reservation commit time. An in-flight attempt crossing a UTC period rollover always reconciles against its pinned `period_key`.
- **Serialized admission check**: Inside the single SQLite writer transaction, admission checks BOTH:
  1. `BudgetScope` active reservations + settled charges + new reservation <= scope cap (and active scope slots < scope `max_concurrency`); and
  2. If profile `sub_caps` are set, that profile's own active reservations + settled charges + new reservation within the same `(budget_scope, period_key)` <= profile sub-cap (and active profile slots < profile `max_concurrency`).
- **Cost estimates**: A token-metered reservation carries a deterministic USD estimate only when the adapter's readiness record declares estimate rates (micro-USD per million input/output tokens); Apollo embeds no live provider prices. If an applicable scope or sub-cap `period_cost_micros_usd_cap` exists and the estimate is unknown, admission fails closed with `409 usage_cap_reached`; unknown cost is never treated as zero. Settlement charges an authoritative actual cost exactly once (above or below the estimate). An unreported actual cost stays `null` in the receipt and charges the reserved cost; a partial observation charges the higher of its known cost and the reservation.
- **Actual > estimate**: When a provider reports actual usage exceeding the reservation, Apollo charges the actual measurement once. The next admission uses the updated balance and returns `409 usage_cap_reached` if its reservation would exceed an applicable cap.
- **Strict receipt invariants**:
  - `status == "reconciled"` or `measurement_status == "reported"` MUST carry a non-null `actual` object with non-null `total_tokens` (`tokens_usd`) or non-null `requests` (`cli_requests`).
  - `status == "reserved"` or `status == "released"` MUST have `actual: null`.
- **Missing, partial, duplicate, or conflicting observations**: Missing/partial cloud usage settles as `reconciled_estimated` retaining the conservative reservation; CLI unknown token/quota settles `requests: 1` with `measurement_status: "unknown"` without blocking. Observations are keyed by `(run_id, reservation_id)`: identical repeats are idempotent, and late or conflicting observations after settlement are logged in an audit trail without double-counting or mutating settled totals.

## 4. Observable Windows CLI Supervision and Offline Acceptance Plan

### 4.1 Observable Isolation, Cleanup, and Boundary Honesty

Exact Windows APIs, Job Object flags, and grace/kill timing constants are owned by `X1.2–X1.4`. This contract freezes the **observable behavioral requirements** every Windows CLI adapter MUST prove before live qualification:

1. **Per-run isolated working directory**: Fresh, empty, owner-only directory beneath `<data_root>\tmp\`, created only after `may_dispatch` commits and cleaned up on failure/recovery. Never use the project folder, repo root, or `<data_root>` as `cwd`.
2. **Scoped pinned inputs**: Pass only the goal and immutable pinned source bytes via stdin or read-only files in the per-run working directory. Never pass original project host paths.
3. **Minimal environment**: Cleared environment with only minimal OS variables and adapter-documented read-only auth-home variables. Zero `APOLLO_*`, bearer tokens, TLS material, or foreign provider keys.
4. **Host state preservation**: For every probe and every run, project roots and each adapter's *preserved set* MUST be unchanged before and after, including file presence. The preserved set covers user and project CLI settings, rules, instructions, memory and knowledge files, skills, commands, agents, plugins and extensions, MCP configuration, permission rules, history and stored credentials. A CLI that rewrites a user's settings fails this item; there is no normalization exception.
   - **Content hashes versus metadata.** Non-credential preserved files are compared by SHA-256 content hash. Stored credentials (credential files, keyrings, Credential Manager entries) are compared by metadata only: presence, volume serial, file ID, size and last-write time, or target names and count. Credential contents are never opened, read, copied or hashed.
   - **Runtime allowances.** An adapter MAY declare them in §4.3: named provider-owned paths, the permitted change for each, and evidence that the change carries no prompt, goal or source content. Transcripts, conversation records, prompt history and source history are never allowed, in the host home or in a relocated home. A provider-managed credential refresh is allowed only with separately accepted evidence that uses credential metadata and account observations.
   - **Scope.** Checks apply separately to probes and runs and cover both preserved and allowed files. When an adapter relocates its CLI home, observations outside it are limited to named provider locations and to effects attributable to the run's process tree; unrelated user files are not scanned.
   - A canary scan corroborates but does not establish that no input was retained or transformed. `cli:codex` declares no allowances: its project roots and non-credential global CLI config stay byte-identical and its credentials unchanged by metadata, as accepted for X1.2.
5. **Whole-process-tree cleanup**: Graceful `Stop`, timeout escalation, and abrupt service termination MUST terminate the entire CLI process tree (including signal-ignoring grandchildren) leaving zero surviving child PIDs.
6. **Enforcement boundary honesty**: Locally probed CLI `--help` / `--version` outputs are **capability hints**, not proven OS enforcement boundaries. Dispatch never re-runs them. A self-reported qualification surface is trusted only in a test-only build with an independently pinned image hash; production builds never self-qualify. Any unproven required control marks that adapter **blocked for live qualification** (`control_unverified`).

### 4.2 Offline Acceptance Matrix (Schema-Executable Now vs Runtime Gates)

#### Executable Now (X1.1 Schema & Compatibility Verifiers)

| Case ID | Verifier & Scope | Observable Pass Condition |
| --- | --- | --- |
| `EX-01a` | `scripts/verify_core_contracts.py` & `cargo test -p apollo-core --test contract_examples` | All 23 valid and 9 rejected frozen Core v1.0 examples pass and Rust round-trips remain intact. |
| `EX-01b` | `scripts/verify_execution_contract.py` (draft schema & negative fixtures) | All positive v1.1 fixtures pass (`SubmitV11`, `BudgetScope`, `ExecutionProfile`, `DestinationApproval`, `ProfileStatus`, `SnapshotV11`, `Event`, `ErrorEnvelopeV11`); all negative fixtures fail (missing `execution` on `SnapshotV11`, undeclared internal `credential_binding_id` in `ExecutionReceipt` or `UsageReceipt`, `credential_ref` on `ExecutionProfile`, `reported` with `actual: null`, `verified` account without `fingerprint`, unknown SSE event type). |
| `EX-01c` | `scripts/verify_execution_contract.py` (bidirectional v1.0/v1.1 projection) | Frozen v1.0 examples validate against v1.1 (`SubmitV11`, `SnapshotV11` with `execution: null`, `Event`), AND v1.0 projections of selected `SnapshotV11` (omitting `execution`), watch `Event`, and `ErrorEnvelopeV11` validate against frozen `core.schema.json`. |

#### Runtime Acceptance Cases (Fake-Adapter C6.2 / C5.3a and Windows Supervision X1.2–X1.4)

| Case ID | Scenario | Observable Pass Condition | Target Gate |
| --- | --- | --- | --- |
| `EX-02` | Versioned negotiation (`1.0` vs `1.1`) & SSE continuity | `1.0` submit rejects `execution`; `1.1` omitted `execution` runs deterministic; `1.0` show returns v1.0 projection; `1.0` watch on selected run emits only the 6 v1.0 event types with contiguous `seq` through `settled` and reconnects cleanly from every boundary. | **C6.2** |
| `EX-03` | Stop or revoke on both sides of `may_dispatch` (B1) | Fake adapter barriers at (a) pre-commit, (b) post-commit before input write, (c) post-materialization before spawn, injecting revoke-grant, revoke-destination, and Stop: (a) yields 0 spawns, 0 HTTP calls, 0 per-run files, `released` usage; (b)/(c) yield teardown, `cancelled`/`failed`, partial dir cleanup, 0 reports, and 0 re-dispatches on restart. | **C6.2** |
| `EX-04` | Crash after durably recorded usage before `verifying` (B2) | Fake cloud adapter records `actual > reserved`, crashes while `running` before `verifying` (both with and without Stop): restart settles `interrupted` (or `cancelled`), 0 re-sends, ledger charges `actual` once. The next admission rejects with `usage_cap_reached` when the resulting balance cannot cover its reservation and succeeds when it can. | **C6.2 / C5.3a** |
| `EX-05` | Resolved vs unresolved post-dispatch process & `verifying` recovery (B3) | Simulated unknown process absence settles `interrupted` with `reconciliation_required: true`, holds `BudgetScope` concurrency slot, blocks retry (`409 reconciliation_required`); confirmed absence settles `reconciliation_required: false`, frees slot, allows retry. Crash in `verifying` with owned verified report settles `succeeded` per `outcomes.md` without overriding Stop cutoff. | **C6.2 / X1.2** |
| `EX-06` | Shared `BudgetScope` aliases, sub-caps, concurrency & rollover (B4) | Profiles A (sub-cap 1M) and B (sub-cap 10M) share scope S (cap 2M, `max_concurrency: 1`); filling S to 2M via B blocks newly added alias C (sub-cap 50M) with `usage_cap_reached` (0 effects); concurrent admissions on S serialize; UTC rollover reconciles against pinned `period_key`; late/conflicting usage is audited without double-counting. | **C6.2 / C5.3a** |
| `EX-07` | Cloud key rotation vs connection rebinding (B5) | Rotating credential within `connection_id` (`credential_revision` +1) preserves `budget_scope` ledger and allows unpinned retry; rebinding profile to a new `connection_id` fails retry with `409 execution_binding_changed`. | **C6.2 / C5.3a** |
| `EX-08` | CLI `account_identity` mismatch & loss of verified binding (B6) | Fake CLI readiness reports verified fingerprint `X` at admission and `Y` (or `unknown`) at `may_dispatch` or `retry`: fails closed (`execution_binding_changed`), 0 spawns, `released` usage. Unverified CLI adapter records `account_identity: { status: "unknown", fingerprint: null }` without claiming continuity. | **C6.2 / X1.2–X1.4** |
| `EX-09` | Cold/stale readiness, unapproved destination & CLI exit codes | Cold/stale readiness (`409`, exit `5`), unapproved destination (`403`, exit `4`), missing sign-in (`409`, exit `4`), and unverified control (`409`, exit `5`) execute 0 spawns/HTTP/files; explicit probe refreshes readiness with 0 project inputs. | **C6.2 / X1.2–X1.4 / C5.3a** |
| `EX-10` | Windows process-tree cleanup, minimal env, config preservation & fail-closed output | Timeout escalates to whole-tree kill (`failed: execution_timeout`); Stop kills signal-ignoring grandchild (`cancelled: stop_requested`); hard kill of `apollo-service` kills entire CLI tree (0 surviving PIDs on restart); fixture CLI sees per-run temp cwd and 0 `APOLLO_*`/foreign keys; project & global CLI config SHA-256 unchanged; tool-call/malformed output publishes 0 reports. | **X1.2–X1.4 / C5.3a** |

### 4.3 Antigravity and Claude Code Boundaries (X1.3a, X1.4a)

This section governs `cli:agy` and `cli:claude`. §4.3.1, §4.3.8 and §4.3.9 also govern `cli:codex`; its other X1.2 requirements are unchanged.

Evidence classes: **[O]** vendor documentation; **[L]** local observation of one build, a capability hint only (§4.1(6)); **[F]** an offline fixture result, which proves Apollo's gating, parsing and teardown and nothing about a vendor build; **[Q]** real qualification of one exact vendor build on a named host class and account class.

#### 4.3.1 Qualified-build rule

- A production build dispatches `cli:agy` or `cli:claude` only for a locked image that matches an entry in its compiled-in qualified-build table `{ adapter_kind, version, image_sha256, boundary_revision, host_class, account_class, evidence_record }`. `boundary_revision` names the exact flag bundle, settings overlay, environment allowlist and runtime allowances. The production table is empty until an accepted plan commit adds an entry after independently reviewed [Q] evidence; this contract revision leaves the `cli:agy`, `cli:claude` and `cli:codex` production tables empty. Configuration, environment variables, registry values, user settings and self-reports cannot add, widen or extend an entry.
- Admission and the dispatch gate compare the locked image SHA-256 and version with the table. No match → `control_unverified`, zero spawns. A version below the adapter minimum → `capability_unavailable`.
- An entry stops applying when image SHA-256 (also under an unchanged version string), version, `boundary_revision`, host class (Windows build family, install kind), account class (sign-in mode, consumer or organization) or managed-policy state (§4.3.4) differs. An accepted commit withdraws an entry when vendor documentation removes a relied-on guarantee or a qualified run shows a control failing. Withdrawal never re-enables anything else.
- [F] qualification enables no vendor build. A test-only build MAY carry a table entry for a pinned fixture image (§4.1(6)) so that gates after the control check can be exercised.
- Both CLIs update often, so an entry may go stale within days. The adapter is then blocked until requalified.

#### 4.3.2 Runtime allowances

Anything not listed is in the preserved set (§4.1(4)).

| Adapter | Location | Permitted change | Evidence before acceptance |
| --- | --- | --- | --- |
| `cli:agy`, host home | `~/.gemini/antigravity-cli/last_check.timestamp` | Update-check timestamp rewrite | [Q] content is a timestamp only |
| `cli:agy`, host home | `~/.gemini/antigravity-cli/updater/` | Update metadata; no executable replaced during a run | [Q] content class; image hash unchanged across the run |
| `cli:agy`, host home | Everything else, including `settings.json`, `history.jsonl`, `conversations/`, `conversation_summaries.db`, `brain/`, `knowledge/`, `implicit/`, `mcp/`, `plugin_data/`, `daemon/`, `log/`, `cli.log`, `cache/` | None | A run that writes there is not qualifiable; the only route is a relocated home |
| `cli:agy`, relocated home | Apollo-owned per-run tree under `<data_root>` | Scratch files of named classes only (runtime state, locks, update checks, the run's `--log-file`), pinned from [Q] evidence. No transcript, conversation record, conversation summary, prompt history or source history may be written or retained; per-run deletion does not cure one. Never reused across runs | [Q] file-class list on the exact build; host home and named outside-home locations unchanged |
| `cli:claude` | `~/.claude.json` | Changes to a pinned set of non-content top-level keys | [Q] key-level diff on the exact build. A change under `projects`, any history key or a key outside the pinned set fails |
| `cli:claude` | `~/.claude/remote-settings.json` | None as a neutral write | A change is a managed-policy observation (§4.3.4) |
| `cli:claude` | Any other path under `~/.claude/` | None until a named path is pinned | [Q] path list and content class on the exact build |

Named provider locations observed outside a relocated home, for probes and runs: `%LOCALAPPDATA%\agy\`, `%USERPROFILE%\.gemini\` (including the IDE's `antigravity/`), `%USERPROFILE%\.claude\`, `%USERPROFILE%\.claude.json`, provider-named folders under `%APPDATA%`, `%LOCALAPPDATA%` and `%TEMP%` once named from [Q] evidence, the per-user Credential Manager target names and count (metadata only), and project roots. Other effects count only when attributable to the run's process tree, for example file creation or writes by a process in the run's Job Object recorded during qualification. Credential refresh evidence (§4.1(4)), metadata only: for `cli:claude`, a `.credentials.json` metadata change with unchanged account observations and a later `loginExpiresAt`; for `cli:agy`, unchanged Credential Manager target names and count. Until accepted, any credential metadata change fails preservation. Preservation is measured without a concurrent session of the same CLI or its IDE for that Windows user; a dedicated Windows test account is one option, not a prerequisite.

**What each check establishes.**

- **Fixture and qualification snapshots** establish preservation. [F] uses a fake home; [Q] uses the exact build. Both take content-hash snapshots of non-credential preserved and allowed files, credential metadata, and named outside-home locations, before and after each probe and run. A passing [Q] snapshot is evidence for one qualified-build entry only.
- **Live production checks** observe only a fixed set of *boundary observations*. They never re-establish preservation and never scan user content. The set:
  - credential metadata;
  - managed-policy source presence and hashes (§4.3.4) and policy cache metadata;
  - for `cli:agy`, host `useG1Credits` and the presence of the relocated home's forbidden file classes.

  The service records them at the probe, compares them at the dispatch gate, and compares them again post-run.
- **Post-run boundary check.** It runs only after process-tree exit is confirmed, in `verifying` before publication. A difference from the dispatch-gate values settles `failed: check_failed` with redacted evidence and 0 reports, and invalidates readiness so later admissions return `readiness_stale`. Higher-priority outcomes keep their v1.1 behaviour, and the boundary check never replaces them:
  - a winning Stop → `cancelled: stop_requested`;
  - grant or destination revocation → `failed: grant_revoked` or `destination_not_approved`;
  - teardown that cannot prove whole-tree exit → `interrupted`, `reconciliation_required: true`, with the check not run.

  A boundary observation that changes in any of these paths still invalidates readiness.

#### 4.3.3 Antigravity (`cli:agy`)

| | Content |
| --- | --- |
| Documented [O] | `agy -p` headless mode with `stream-json` input and output and `--json-schema`; `--settings` overlay is never saved to disk; tools needing approval are soft-denied and the run can exit `0`; `init.tools` lists names regardless of deny rules; the host home persists conversations and the CLI normalizes `settings.json` at startup; `agy login --status` exit `0` signed in, `1` signed out; `historySize: 0` clears host history. Not documented: `--no-server`, home relocation for `-p`, `--print-timeout` expiry semantics, quota-exhaustion behaviour |
| Observed [L] | §5 |
| Required for qualification | Proofs A1–A4 below, on one exact build, before any real goal or source byte is sent |

| Proof | Must show | State |
| --- | --- | --- |
| A1 Host state | §4.1(4) for probes and runs through a relocated home | Unproven: no documented `-p` home relocation |
| A2 Authentication mode | Google account sign-in and nothing else at spawn, made a property of Apollo-controlled inputs (relocated home and cleared environment) | Unproven |
| A3 Tool and extension prevention | Tools, MCP, plugins, subagents, hooks, rules and knowledge cannot act; detection after the fact is not prevention | Unproven |
| A4 Process ownership | All work inside Apollo's per-run Job Object; no attach to, start of or residue in a shared server or daemon | Unproven: `--no-server` is help-only |

- **Boundary after A1–A4.** Print mode only: `-p --input-format stream-json --output-format stream-json --json-schema <run file> --no-server --disable-slash-commands --settings <run overlay> --log-file <run file> --print-timeout <below profile timeout> [--model <m>]`, goal and sources on stdin. Forbidden: `-c`/`--continue`, `--conversation`/`-r`/`--resume`, `--server`, `--dangerously-skip-permissions`, `--mode auto|accept-edits`, `--add-dir`, `--prompt-interactive`, and `--sandbox` as a substitute for denial. Overlay: `agentMode: "plan"`, `toolPermission: "strict"`, `useG1Credits: false`, `disableSlashCommands: true`, deny `*` on every permission namespace; never `historySize`. No API key, ADC or SSO variable in the child environment.
- **Sign-in and identity.** `login --status`: exit `0` signed in, `1` → `not_signed_in`, anything else or timeout → `auth_status_unknown`; the status text is a mode hint only, and a non-OAuth hint → `capability_unavailable`. A recent probe, an exit code or a known flag does not establish the mode or account at dispatch; the readiness TTL bounds staleness of the record, not what the vendor process does at spawn. `account_identity` is `{ status: "unknown", fingerprint: null }`.
- **Paid credits.** Host `useG1Credits: true` → `control_unverified` until [Q] proves the overlay wins in headless mode. Credit consumption is unobservable; usage is `cli_requests` with `measurement_status: "unknown"`. `agy usage --json` is advisory (X1.5) and proves neither no writes nor no billed credits.
- **Output.** Exit `0` with exactly one `result`, `status: "SUCCESS"`, valid `structured_output` and no tool or soft-deny evidence goes to the comparison check. `ERROR`, `INVALID` or a non-zero exit → `provider_error`. Other statuses and framing or schema faults → `output_invalid`. Tool, subagent or soft-deny evidence, also with exit `0` → `tool_call_rejected`.

#### 4.3.4 Claude Code (`cli:claude`)

| | Content |
| --- | --- |
| Documented [O] | `claude -p` headless mode with `stream-json` output and `--json-schema`; `claude auth status --json`; `--setting-sources` does not exclude managed settings, and neither user settings nor `--settings` override a managed key; `is_error: true` can carry `subtype: "success"`; background self-update unless disabled. Not documented: `-p` behaviour at an exhausted usage limit |
| Observed [L] | §5 |
| Required for qualification | Accepted runtime allowances (§4.3.2), absent effective managed policy, an accepted probe-to-spawn account and policy binding (below), the boundary below honoured on the exact build, and process-tree teardown with no escaped helper or updater |

- **Boundary.** `-p --input-format text --output-format stream-json --verbose --json-schema <schema> --safe-mode --setting-sources "" --strict-mcp-config --tools "" --disallowedTools "mcp__*" --disable-slash-commands --no-chrome --no-session-persistence --permission-mode dontAsk --permission-prompts none --settings <run overlay> [--model <m>]`, overlay `{ "autoContinueAtUsageLimit": false }`. The environment allowlist adds `CLAUDE_CODE_MAX_RETRIES=0`, `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`, a small `CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS`, `CLAUDE_CODE_SKIP_PROMPT_HISTORY=1`, `DISABLE_UPDATES=1` and `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, and always strips `ANTHROPIC_*`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_RETRY_WATCHDOG*`, `CLAUDE_CODE_RESUME_INTERRUPTED_TURN`, `CLAUDE_CODE_MAX_TURNS`, `CLAUDE_CODE_SIMPLE` and `APOLLO_*`. Relocating `CLAUDE_CONFIG_DIR` would move the credentials, and copying credentials is forbidden, so claude.ai sign-in has no relocated-home route.
- **Readiness.** The probe runs under the run's allowlist, `USERPROFILE` and `CLAUDE_CONFIG_DIR`, in an empty scratch directory, bounded to 10 s and 64 KiB. Exit `0` with `loggedIn: true` and `authMethod: "claude.ai"` → signed in. Exit `1` or `loggedIn: false` → `not_signed_in`. Another `authMethod` → `capability_unavailable`. Anything else, including a `configDirectory` other than the one the adapter resolved → `auth_status_unknown`. `authMethod`, `configDirectory`, `orgId`, `email`, `subscriptionType` and `loginExpiresAt` describe the probed process only.
- **Account identity.** Fingerprint = SHA-256 of (`"apollo:cli:claude:v1"`, `authMethod`, `orgId`, `email`), `verified` only when all are non-empty, else `unknown`. Raw values are never stored or logged. Section 1.4 continuity applies at `may_dispatch` and retry.
- **Credential metadata can only invalidate.** The dispatch-gate config fingerprint includes volume serial, file ID, size and last-write time of the resolved `.credentials.json`, read through an attribute-only handle that never opens contents. A change → `readiness_stale`, zero spawns.
- **Probe-to-spawn binding is an unresolved production gate.** Neither the readiness TTL nor unchanged credential metadata proves that the spawned process uses the probed, approved account or the probed effective policy: an account switch through another credential path, a server-side change, or a re-login that leaves metadata unchanged is invisible to both. Until exact-build [Q] evidence establishes a mechanism that binds the spawned process to the approved account and policy, and an accepted qualified-build entry records it, production `cli:claude` is `control_unverified` at admission and `may_dispatch` with zero spawns. This is not an accepted residual risk.
- **Managed policy.** Observed sources, highest first: server-managed delivery and its cache `~/.claude/remote-settings.json` (cache presence and metadata only); `HKLM\SOFTWARE\Policies\ClaudeCode` value `Settings`; `C:\Program Files\ClaudeCode\managed-settings.json`, `managed-settings.d\` and `managed-mcp.json`; `HKCU\SOFTWARE\Policies\ClaudeCode` value `Settings` (presence and hash for registry and file sources). The vendor documents server-managed settings as available for "Claude for Teams and Claude for Enterprise customers" [O] server-managed-settings; the page does not state that other accounts never receive them, and `subscriptionType` is a probe observation, not proof of plan. The documented effective-policy checks (`/status`, `claude doctor` "Managed settings (remote)") are not qualified headless probes. Effective policy is **absent** only when no registry, file, directory or MCP source exists and no cache exists at the probe and again at the dispatch gate, **and** server-managed delivery is excluded for the account by evidence accepted in the qualified-build entry. Otherwise it is uncertain → `control_unverified`. Any change in these observations → `readiness_stale`. Until account-level exclusion is established, `cli:claude` stays `control_unverified`.
- **Output.** `is_error: true` with any `subtype`, including `"success"`, → `provider_error`, never published, even with valid-looking `structured_output`. A non-zero exit wins over `result`. An unknown subtype with `is_error: false`, framing faults, duplicate keys, overflow or missing `structured_output` → `output_invalid`. `tool_use`, `permission_denied`, non-empty `mcp_servers` or `plugins`, or an `init` tool set other than the pinned one → `tool_call_rejected`.

#### 4.3.5 Deadline, quota and independent gates (both adapters)

- **Apollo's deadline** bounds every attempt regardless of vendor behaviour: profile timeout, then Job Object termination within the teardown and reap deadlines, then `failed: execution_timeout`, or `interrupted` with `reconciliation_required: true` when whole-tree exit is unproven. `--print-timeout` is defence only. Stop settles `cancelled: stop_requested`. This is [F] evidence and satisfies the X1.4a runner-deadline requirement for Apollo's side.
- **Vendor quota-exhaustion behaviour** (exit, wait or retry, exit code, `is_error`/`subtype`, quota or paid usage consumed, effect of `autoContinueAtUsageLimit`) is [Q] evidence for a table entry, not a property Apollo guarantees. Apollo never resubmits after a quota failure. Quota observations are advisory (X1.5) and never change readiness, admission or dispatch.
- **Independent gates.** Destination approval, budget scope and paid-credit gates are independent of readiness; readiness implies none of them. Admission order (§2.2) checks destination approval before readiness, so `destination_not_approved` is returned even for a blocked adapter. Budget scopes are `cli:agy` and `cli:claude`: a period cap or sub-cap → `usage_cap_reached`; scope or profile concurrency → `concurrency_limit_reached`.

#### 4.3.6 Outcome mapping (existing v1.1 codes only)

| Situation | Code |
| --- | --- |
| Build not in the table, required control or proof A1–A4 unproven, uncertain managed policy, claude probe-to-spawn account and policy binding not established, host `useG1Credits: true` | `control_unverified` (admission or `may_dispatch` only), 0 spawns |
| Version below minimum, unsupported sign-in mode | `capability_unavailable` |
| Never probed | `readiness_unknown` |
| Record expired; image, config, overlay, boundary revision, managed-policy or credential metadata changed since the probe; later admissions after a post-run boundary observation (§4.3.2) | `readiness_stale` |
| Signed out | `not_signed_in` |
| Status unparseable, inconsistent or timed out; `configDirectory` mismatch | `auth_status_unknown` |
| Verified fingerprint X → Y or → `unknown` at `may_dispatch` or retry | `execution_binding_changed` |
| Destination not approved or revoked | `destination_not_approved` |
| Budget scope or sub-cap reached | `usage_cap_reached` |
| Budget scope or sub-cap concurrency reached | `concurrency_limit_reached` |
| Post-run boundary observation differs from the dispatch gate, after confirmed process-tree exit, in `verifying` (Stop, revocation and unresolved teardown take precedence) | `failed: check_failed`, redacted evidence, 0 reports, readiness invalidated |
| `is_error: true`, agy `ERROR`/`INVALID`, non-zero exit | `provider_error` |
| Framing, schema, missing `structured_output`, unknown status or subtype | `output_invalid` |
| Tool, MCP, plugin, subagent, permission-denied or soft-deny evidence | `tool_call_rejected` |
| Deadline reached | `execution_timeout` |
| Stop | `cancelled: stop_requested` |
| Uncertain teardown | `interrupted`, `reconciliation_required: true` |

#### 4.3.7 Offline fixture matrix (X1.3b, X1.4b)

One integration test binary per adapter, each case a fixture image or recorded stream. Every case is [F] and enables no vendor build. "0 spawns" means no CLI child and no diagnostic child; "0 effects" adds 0 per-run files, 0 outbound requests and a `released` or absent reservation.

| ID | Case | Expected |
| --- | --- | --- |
| XF-01 | Revoked grant or destination, Stop, disabled profile before `may_dispatch` | Typed code, 0 effects |
| XF-02 | Never probed; expired record; image replaced; host settings, overlay or boundary revision changed after the probe | `readiness_unknown`; `readiness_stale` for the rest; 0 spawns |
| XF-03 | Image not in the table; entry with another hash, version or boundary revision | `control_unverified`, 0 spawns |
| XF-04 | claude: (a) fingerprint X → Y or → `unknown` at `may_dispatch` or retry; (b) credential metadata changed at the gate; (c) metadata unchanged, fresh readiness, but no accepted probe-to-spawn binding in the table entry (also with a fixture account switch) | (a) `execution_binding_changed`; (b) `readiness_stale`; (c) `control_unverified`; each 0 spawns, 0 effects; (c) is never treated as continuity |
| XF-05 | claude managed policy: each source present, cache present, change between probe and gate | `control_unverified`; `readiness_stale` |
| XF-06 | agy status exit `2`, timeout, unparseable text, non-OAuth hint; host `useG1Credits: true` | `auth_status_unknown`; `capability_unavailable`; `control_unverified` |
| XF-07 | Fixture ignores its own timeout | `execution_timeout` within timeout plus teardown; tree gone |
| XF-08 | Stop with a signal-ignoring grandchild | `cancelled: stop_requested`; 0 surviving PIDs |
| XF-09 | Uncertain teardown | `interrupted`, `reconciliation_required: true`, slot held |
| XF-10 | Missing telemetry | Not failed; `measurement_status: "unknown"` |
| XF-11 | No or two `result`, trailing events, non-JSON, duplicate keys, overflow, missing or invalid `structured_output` | `output_invalid`, 0 reports |
| XF-12 | claude `is_error: true` + `subtype: "success"` + valid-looking output; non-zero exit + clean `result`; unknown subtype | `provider_error`; `provider_error`; `output_invalid` |
| XF-13 | agy tool step or soft-deny with exit `0`; claude `tool_use`, `permission_denied`, non-empty `mcp_servers` or `plugins` | `tool_call_rejected` |
| XF-14 | Child environment and argv | Exactly the allowlist and bundle; prompt not on argv |
| XF-15 | Fake home: (a) preserved-file write; (b) allowed file changed as permitted; (c) allowed file changed outside its permission (claude `projects` key); (d) agy relocated home holds only named scratch classes; (e) relocated home holds a transcript, conversation record, summary, prompt-history or source-history file, also when deleted by cleanup afterwards; (f) relocated home holds an unnamed file class; (g) write to a named provider location outside the relocated home, or one attributed to the run's process tree; (h) unrelated user file changed by a non-run process; (i) credential file metadata changed without accepted refresh evidence; (j) canary only in an allowed file; (k) canary-free run with a preserved-file write | Fail; pass; fail; pass; fail; fail; fail; not attributed, ignored; fail; fail; fail. The harness never opens or hashes credential contents |
| XF-16 | Ancestor customization sentinels above the per-run directory | Not passed or loaded |
| XF-17 | Per adapter, three independent cases with a test-only table entry and fresh readiness: (a) destination unapproved, also repeated with the adapter blocked; (b) scope cap or sub-cap reached; (c) scope or profile concurrency reached | (a) `destination_not_approved`; (b) `usage_cap_reached`; (c) `concurrency_limit_reached`; each 0 spawns, 0 effects, readiness unchanged |
| XF-18 | Boundary observation (claude policy cache or source, credential metadata; agy host `useG1Credits` or a forbidden relocated-home class) changes during the fixture run: (a) confirmed tree exit; (b) Stop wins; (c) grant or destination revoked; (d) teardown cannot prove whole-tree exit | (a) `failed: check_failed` in `verifying`, redacted evidence; (b) `cancelled: stop_requested`; (c) `failed: grant_revoked` / `destination_not_approved`; (d) `interrupted`, `reconciliation_required: true`, check not run; all 0 reports; next admission `readiness_stale` |

#### 4.3.8 Real qualification and open evidence

Each [Q] check is a separate owner decision per provider naming the account, synthetic inputs, destination and any spend. Checks without a model turn still read sign-in state and may refresh tokens. An unavailable account holds only its own provider's gate.

| ID | Turn | Establishes |
| --- | --- | --- |
| AG-Q1 | No | `login --status` under a relocated home; host and outside-home snapshots; Credential Manager names unchanged (A1, A2) |
| AG-Q2 | No | `--no-server` against a deliberately started shared server: no attach, no residue (A4) |
| AG-Q3 | Yes | Adversarial prevention under the overlay; seeded MCP, plugin, rule and knowledge not loaded (A3) |
| AG-Q4 | Yes | Synthetic comparison under the relocated home: host state, overlay over host `useG1Credits: true`, output and usage provenance |
| AG-Q5 | Yes | Behaviour on an already exhausted account |
| CC-Q1 | No | `auth status` under the allowlist; credential metadata on re-login and refresh; whether a non-interactive policy observation exists that establishes server-managed exclusion for the account; whether any mechanism binds the spawned process to the approved account and effective policy |
| CC-Q2 | Yes | Pinned `init` tool set; overlay honoured under `--safe-mode --setting-sources ""`; structured output with `--tools ""` |
| CC-Q3 | Yes | Host state with a key-level `~/.claude.json` diff and a `~/.claude/` path list, which becomes the pinned allowance for that exact build |
| CC-Q4 | Yes | Job Object teardown with no escaped helper or updater |
| CC-Q5 | Yes | Behaviour on an already exhausted account with `autoContinueAtUsageLimit` true in user settings and false in the overlay |
| CX-Q0 | No | `--version`, `login status` (sign-in mode `chatgpt`) and captured `exec --help` on the exact image, which pin the flag bundle and `boundary_revision`; the local managed-policy sources of §4.3.9 absent; `CODEX_HOME` byte-identical apart from credential metadata |
| CX-Q1 | Yes | One synthetic comparison under the bundle with the pinned model: structured output, tool and skill prevention, `--ephemeral` with no session residue in a `CODEX_HOME` diff, Job Object teardown with no escaped child; plus whatever establishes the account class, server-managed exclusion and the probe-to-spawn binding (§4.3.9), or a record that none exists |

Open items that keep both adapters blocked: agy home relocation (A1), mode pinning (A2), prevention rather than soft denial (A3; if impossible, `cli:agy` cannot meet `tool_policy: "disabled"` in v1.0.0 and the release scope needs an owner decision), `--no-server` ownership (A4), overlay precedence for `useG1Credits`; claude quota behaviour, account-level server-managed exclusion, the exact-build `~/.claude.json` key set and `~/.claude/` paths (a `projects` entry for the per-run directory needs a coordinator decision), `--settings` under `--safe-mode`, and a mechanism that binds the spawned process to the approved account and effective policy (an unresolved production gate, not a residual risk). For `cli:codex`, §4.3.9a settles those three items under the personal-use profile; the CX-Q0 and CX-Q1 evidence remains open.

#### 4.3.9 Codex (`cli:codex`)

| | Content |
| --- | --- |
| Observed [L] | `codex-cli 0.172.0` (§5.2). Its binary names `%ProgramData%\OpenAI\Codex\requirements.toml`, the registry key `SOFTWARE\Policies\OpenAI\Codex`, a legacy `CODEX_HOME\managed_config.toml` that it reports as ignored on Windows, and enterprise-managed requirements delivered for a signed-in account. A capability hint only (§4.1(6)) |
| Required for qualification | A qualified-build entry (§4.3.1) whose evidence establishes the account class, server-managed exclusion and the probe-to-spawn binding below, absent local managed policy at the probe and at the gate, and CX-Q0 and CX-Q1 on the exact build |

- **Key.** `version` is the semantic version of a `codex-cli x.y.z` line, `image_sha256` the locked image, `boundary_revision` names the `exec` flag bundle, `ALLOWED_ENV_KEYS`, the `CODEX_HOME` and `USERPROFILE` policy and the managed-policy sources below, `host_class` §4.3.1, `account_class` the sign-in mode. Any change to the bundle changes `boundary_revision`.
- **Model.** A profile's `requested_model` is passed as exactly one `-m <model>` before the stdin marker; without one, no `-m` is passed and the CLI's configured default applies, which a qualification must not rely on (a reviewed entry admits only its own model, §4.3.9a Entry). A model that is empty, longer than 128 bytes, starts with anything but an ASCII letter or digit, or holds anything but ASCII letters, digits, `.`, `_`, `-` and `:` → `provider_error` before any child or per-run input. The exact model is part of the [Q] evidence; the CLI reports the effective model only in a turn.
- **Account class.** `login status` establishes only the sign-in mode: exit `0` reporting a ChatGPT sign-in → `chatgpt`; an API-key sign-in → `api_key`, which never matches an entry because it bills outside subscription quota; anything else → `unknown`, which never matches. A ChatGPT sign-in does not establish consumer or organization membership, or whether enterprise-managed requirements apply. Those, and a mechanism that binds the spawned process to the probed account and effective policy, need evidence accepted in the entry. A production entry cannot record that evidence in this revision, so a production entry alone never sets a control `verified`; unknown evidence stays blocked.
- **Managed policy.** Observed sources: `%ProgramData%\OpenAI\Codex\` (directory listing and content hashes, including `requirements.toml`), `CODEX_HOME\managed_config.toml` (content hash), and `HKLM` and `HKCU` `SOFTWARE\Policies\OpenAI\Codex` (key presence, value and subkey counts, last-write time). Local policy is **absent** only when every source is absent at the probe and at the dispatch gate; any present or unreadable source → `control_unverified`. Enterprise-managed delivery is not locally observable and counts as uncertain unless the entry's evidence excludes it.
- **Probe and gate.** Only a matching entry with that evidence and absent local policy sets `non_interactive`, `structured_output`, `tool_disable_verified`, `skill_disable_verified` and `sign_in_probe_readonly` to `verified`; `process_tree_kill_verified` still comes from the host. Otherwise the probe adds `qualified_build` to `unknown_fields` and nothing else changes. The dispatch gate repeats the lookup with the locked image, the boundary, the account class observed by the readiness probe that produced the pinned binding, and a fresh policy observation. No match → `control_unverified`, zero spawns. The config fingerprint covers `config.toml` content, `auth.json` metadata through an attribute-only handle (never contents) and every policy observation, so a change between probe and gate, or between gate and spawn → `readiness_stale`, zero spawns. Dispatch runs no vendor diagnostic.
- **No widening.** Configuration, environment variables, registry values, a CLI self-report and the test-only fixture pin cannot add, widen or extend an entry. A synthetic entry applies only to an image that trusted test wiring pins and that attests the fixture identity at the probe and again at the gate.
- **Qualification launcher.** Real-build evidence is collected by a separate test-only launcher that production code cannot construct or call. Its output is evidence for review, never a table entry.

#### 4.3.9a Personal-use profile (`cli:codex`)

Apollo v1 is a single-owner product on the owner's personal desktop (PLAN binding decisions). For `cli:codex` this revision replaces the open account and policy items of §4.3.9 with a proportionate personal-use rule. It changes no schema, reason code or CLI exit.

| Item | Rule |
| --- | --- |
| Account class | Sign-in mode `chatgpt` from `login status`, observed by the readiness probe that produced the pinned binding. The owner's recorded personal-use decision stands in for consumer-versus-organization evidence. `api_key` and `unknown` never match |
| Managed policy | Every local source of §4.3.9 absent at the probe and at the gate. Enterprise-managed delivery to a personal sign-in is outside the personal-use profile; a turn that reports managed requirements, a changed effective model or any tool event fails the step |
| Probe-to-spawn binding | The config fingerprint (credential metadata, `config.toml`, policy observations) and the locked image unchanged from probe to gate to spawn. A sign-in change between them → `readiness_stale` |
| Spend | Subscription quota only. The owner keeps automatic credit reload disabled outside Apollo. Apollo neither reads nor records plan, pricing, organization or credit state, never treats a quota reading as proof of zero spend, and never retries, changes model or falls back to an API key |
| Quota | Displayed from X1.5a observations only. Unknown stays unknown and never gates or enables dispatch |
| Entry | A production entry still needs CX-Q0 and CX-Q1 on the exact image and a reviewed commit; its `evidence_record` names the accepted evidence digest. An entry with an empty `evidence_record` never matches. Its `model` is the pinned model CX-Q1 ran; a profile qualifies under it only with exactly that `requested_model`, so an unpinned profile (the CLI default) or another model → `control_unverified`, zero spawns. Changing a profile's adapter, connection or `requested_model` expires its readiness, so admission returns `readiness_stale` until a new probe. Only a synthetic fixture entry may leave `model` empty. Unproven flags or an unavailable model keep the adapter blocked |
| Evidence order | 1. CX-Q0 through the launcher: zero turns. 2. CX-Q1 through the launcher: one synthetic comparison with the pinned model. 3. An independent review of both records, then the reviewed commit that adds the entry. 4. WF1.2e: one Writer and one Reviewer turn through production. No step starts before the one above it is accepted, and no turn is retried |
| Turn checks | The production event reader reads every event, item metadata included, by key only: string values such as an agent message are model output and never matched. A turn reports managed requirements when a key containing `requirement` or `managed` has a value other than `null`, `false`, `0`, `""`, `[]` or `{}`. It reports a model through any key that ends in `model`, in any case and at any depth, arrays included. With a pinned `-m` value, any other reported model is a change. Without one, the CLI default applies and only two different models in one turn are a change. Either check fails the step with `control_unverified` before the output is read |

The [Q] turns are counted in the approval that authorizes them. The test-only launcher of §4.3.9 ([Codex launcher](../../docs/cli-qualification-probe.md#codex-launcher-option-a)) collects CX-Q0 and CX-Q1 and never writes the table.

## 5. Read-Only CLI Capability Hints

### 5.1 Observed 2026-12-20

Hints only, zero prompts and zero account access beyond the listed status commands. Required controls are in §4.3.

| Adapter | Observed binary and version | Hints | Support claim |
| --- | --- | --- | --- |
| `cli:agy` | `%LOCALAPPDATA%\agy\bin\agy.exe` `1.6.1` | Help lists `--no-server`, `--settings` (never saved), `--log-file`, `--print-timeout`; no `--tools`; no persistence switch; `login --status` is plain text | None qualified; blocked on A1–A4 |
| `cli:claude` | `%USERPROFILE%\.local\bin\claude.exe` `2.1.348` (native) | `auth status --json` with `configDirectory` and `loginExpiresAt`; help lists `--safe-mode`, `--tools ""`, `--permission-prompts none`, `--no-session-persistence` | None qualified; proposed minimum `2.1.318`; blocked on managed-policy exclusion, allowances and real qualification |
| `cli:codex` | Unchanged from 2026-12-16 | — | As accepted for X1.2 offline |

### 5.2 Observed 2026-12-16 (history)

Locally probed `--version` / `--help` surfaces provide **capability hints only** (zero prompts, zero account access; full logs in `state/reports/gemini.md`). Every required control and read-only account-identity probe must still be qualified in `X1.2–X1.4`:

| Adapter | Observed Binary & Version | Non-Interactive & Structured Output Hints | Tool/Config/Sandbox Hints | Read-Only Sign-In / Usage Hints | Blocking Unknowns for Live Qualification |
| --- | --- | --- | --- | --- | --- |
| `cli:codex` | `codex.exe` (`codex-cli 0.172.0`) | `codex exec --json --output-schema <FILE> -o <FILE>` | `-s read-only`, `-a never`, `--ephemeral`, `--ignore-user-config`, `--ignore-rules`, `--skip-git-repo-check`, `-C <DIR>` | `codex login status`, `codex doctor --json` | Exact JSONL schema/usage; full MCP/plugin/skill/network disablement on Windows; `--no-daemon` in `exec`; read-only account fingerprint. |
| `cli:agy` | `agy.exe` (`1.5.31`); distinct from `gemini` CLI (not installed) and Gemini Cloud API | `agy -p --input-format stream-json --output-format stream-json --json-schema <SCHEMA> --print-timeout <DUR>` or `agy acp --stdio` | `--sandbox`, `--mode plan`, `--disable-slash-commands`, `--settings <JSON>` | `agy login --status`, `agy usage --json` | **No `--tools ""` or `--no-session-persistence` flag observed**; must prove tool disablement, config non-mutation, and account fingerprint. |
| `cli:claude` | `claude.cmd` (`2.0.75 (Claude Code)`) | `claude -p --input-format stream-json --output-format stream-json --json-schema <SCHEMA>` | `--tools ""`, `--strict-mcp-config`, `--disable-slash-commands`, `--no-session-persistence`, `--setting-sources`, `--no-chrome`, `--max-budget-usd` | **No read-only `auth status` / `login status` subcommand observed in `2.0.75`** | Read-only sign-in & account-fingerprint probe without API call/credential read; `stream-json` usage/cost semantics; `cmd.exe`/`node.exe` tree cleanup. |

## 6. Read-Only Quota Observations (X1.5a)

`GET /v1/execution/profiles/{profile_id}/quota` (1.1) runs one advisory read for the profile's adapter and returns `{data: QuotaObservation}`. The CLI form is `apollo-runner execution quota PROFILE`, which prints the same envelope and exits 0 for any observation. An unknown profile is `profile_not_found` (exit 5). The read persists nothing and never changes readiness, admission, dispatch, grants or budgets.

`QuotaObservation`: `{adapter_kind, cli_version, observed_at, source, status, groups[], reasons[]}`.

- `status` is one of `ready`, `limited` (some groups exhausted), `blocked` (every group exhausted), `signed_out`, `api_key`, `unsupported_version`, `unknown` or `error`.
- Each group is `{group, status, blocked_until, buckets[]}`, where `status` is `ready`, `blocked` or `unknown`. Each bucket is `{window, remaining_pct, resets_at, reset_kind}`: `window` is `5h`, `weekly` or `other`; `reset_kind` is `fixed`, `projected` (a full 5-hour window's moving estimate) or `unknown`. A bucket at or below 0.5% remaining counts as exhausted.
- `reasons` holds stable codes only. Provider text, raw output, account names and e-mail addresses never appear. A group label that is long or looks like an address becomes `group_<n>`.

Per adapter:

| Adapter | Read | Status today |
| --- | --- | --- |
| `cli:agy` | `--version`, then `usage --json`, each under the probe supervisor (Job Object, 10 s deadline, 64 KiB output cap) in an empty scratch home. Builds before `1.5.22` end at `unsupported_version` | Runs only on an image the synthetic-fixture wiring pins. A production image is `unknown` with `host_effects_unproven`, and starts no child, until an approved read shows the host home unchanged. Any other image is `unknown` with `qualified_build` |
| `cli:codex` | App Server `account/rateLimits/read` | `unknown` with `codex_read_unqualified` until its auth and distribution model is qualified |
| `cli:claude`, cloud adapters | None | `unknown` with `no_quota_read` |

X1.5a reproduces every O1.4 fixture case. The O1.4 developer helper and its verifier were retired after this parity. Their last run passed 10 of 10 cases, and they remain in Git at `19465e6`.

| O1.4 case | X1.5a verifier |
| --- | --- |
| `agy_independent_windows_and_redaction` | core `independent_windows_are_limited_and_redacted`; service `x15_quota_read_is_bounded_redacted_and_changes_nothing` |
| `agy_all_groups_blocked` | core `every_group_blocked_is_blocked` |
| `agy_untouched_and_extra_unknown_keys` | core `untouched_windows_are_ready_and_extra_keys_are_dropped` |
| `agy_missing_fields` (`missing_quota_groups`) | core `missing_fields_are_unknown` |
| `agy_api_key_unavailable` | core `api_key_sign_in_has_no_quota_and_leaks_nothing`; service `x15_quota_read_…` |
| `agy_signed_out_and_unknown_auth_shape` | core `signed_out_is_distinct_from_an_unknown_failure`; service `x15_quota_read_…` |
| `agy_unsupported_version` | core `old_and_unparseable_versions_end_the_read`; service `x15_quota_read_…` |
| `agy_non_json_stdout` | core `non_json_output_is_an_error_without_its_bytes`; service `x15_quota_read_…` |
| `agy_subprocess_zero_model_calls_and_bounded_timeout` | service `x15_quota_read_…`: only `--version` and `usage --json` run, no model turn, `usage_timeout` within the deadline, and an unrelated process survives the teardown |
| `codex_deferred_and_claude_unsupported` | service `ex09_readiness_approval_sign_in_and_control_rejections_spawn_nothing` (`codex_read_unqualified`, no child) and `a_quota_read_leaves_readiness_admission_and_dispatch_unchanged` (`no_quota_read`) |

X1.5a also covers a nonzero exit that still prints JSON (`usage_exit_nonzero`, core `a_failed_read_with_json_is_not_normalized`) and a build without provenance (`qualified_build`, service `x15_quota_is_unknown_without_provenance`). A read admits no task and changes no readiness or capability. After a read, the next submit dispatches exactly once, as before. An observation is never stored: `observed_at` lets a consumer tell a stale observation from a fresh one, and the X1.5b views own that display.
