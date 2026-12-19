# OpenAI provider qualification decision

Date: 2026-12-16
Stage: C5.1 (Provider qualification — decision and offline fixture)
Status: Accepted for offline adapter implementation. C5.3 still requires approval of the destination and synthetic smoke.

## 1. Decision Summary

Apollo selected the **OpenAI Responses API** (`POST https://api.openai.com/v1/responses`) with the pinned model snapshot **`gpt-5.4-mini-2026-03-17`** (standard API processing tier) for its first structured-output qualification. The comparison below records the original selection. Gemini and DeepSeek have their own qualification steps in the [cloud API plan](../PLAN.md#c5-cloud-api-qualification).

This choice satisfies the C5.1 eligibility criteria in [PLAN.md](../PLAN.md) and [docs/core-architecture.md](core-architecture.md):

1. **Pure structured-output HTTPS API**: `apollo-service` performs a stateless HTTPS request/response call with strict JSON Schema constrained decoding (`text.format.type = "json_schema"`, `strict = true`).
2. **Verifiably tool-off and skill-off**: No local host process, no shell or filesystem access, no ambient local CLI skills/extensions, and no provider-hosted tools (`tools: []`, `tool_choice: "none"`, `parallel_tool_calls: false`, `store: false`).
3. **Deterministic runtime verification preserved**: The provider produces structured comparison data only; `apollo-service` deterministically renders the canonical report bytes and runs the existing unmodified `apollo_core::comparison::verify_staged_comparison` independent verifier before any publication intent or receipt commit.
4. **Fail-closed contract**: Any tool-call output item, safety refusal, incomplete status, malformed JSON, extra field, or independent check failure rejects the output and publishes no report.

The current deterministic comparison workflow and independent verifier remain intact. No production adapter code or live network call is added in C5.1.

## 2. Verified Provider Specification

All protocol details below were verified against OpenAI's official API documentation (`platform.openai.com`) on 2026-12-16:

| Property | Selected Value | Official Documentation Basis |
| --- | --- | --- |
| Provider / Vendor | OpenAI | `https://platform.openai.com/docs/api-reference/responses` |
| Transport | Direct HTTPS (TLS 1.2+, `rustls` in `apollo-service`, proxies disabled, redirects disabled, automatic retries disabled) | Service-owned HTTP client boundary ([STACK.md](../STACK.md)) |
| Endpoint | `POST https://api.openai.com/v1/responses` | OpenAI Responses API v1 (`POST /v1/responses`) |
| API Version | REST path `/v1` (no separate version header required; behavioral pinning via dated model snapshot) | OpenAI API reference |
| Model & Pinned Snapshot | `gpt-5.4-mini-2026-03-17` (alias `gpt-5.4-mini`, released 2026-03-17) | Active on standard API; supports Responses API and Structured Outputs (`strict: true`) |
| Processing Tier | Standard (`service_tier: "default"`) | [Responses API request schema](https://developers.openai.com/api/reference/resources/responses/methods/create) |
| Authentication | `Authorization: Bearer <OPENAI_API_KEY>` (optional `OpenAI-Organization` and `OpenAI-Project` headers for non-project-scoped keys) | `https://platform.openai.com/docs/api-reference/authentication` |
| Structured Output Mode | `text.format` with `"type": "json_schema"`, `"name": "apollo_comparison_v1"`, `"strict": true`, and strict JSON Schema (`additionalProperties: false`, all properties in `required`) | `https://platform.openai.com/docs/guides/structured-outputs` |
| Tool / Skill Disablement | `"tools": []`, `"tool_choice": "none"`, `"parallel_tool_calls": false`, `"store": false`, no `previous_response_id`, no built-in/hosted tools | `https://platform.openai.com/docs/api-reference/responses/create` |
| Credential Handling | Run-scoped in `apollo-service` memory only; never persisted to SQLite, discovery, events, artifacts, or logs | [docs/core-architecture.md](core-architecture.md) |

### Excluded Model Snapshots and Alternatives

- **Excluded OpenAI snapshots**: `gpt-5-mini-2025-08-07` was shut down on 2026-12-11; `gpt-4.1-mini-2025-04-14` is deprecated with shutdown scheduled for 2027-01-14 (`https://platform.openai.com/docs/deprecations`). Neither is eligible for C5.
- **Excluded CLI adapters (`codex`, `claude-code`, `gemini`, `antigravity`)**: Execute local processes with native host tools (shell/filesystem) and ambient local skill/extension directories. Per [PLAN.md](../PLAN.md), adapters requiring host tools or whose native tool/skill activation cannot be verifiably disabled wait for `X1` containment.
- **Not selected — DeepSeek Chat Completions (`api.deepseek.com/chat/completions`)**: Native `response_format` supports `json_object` (prompt-instructed JSON) rather than strict constrained `json_schema` decoding, and `deepseek-chat` does not expose dated immutable snapshots.
- **Not selected — Google Gemini API (`generativelanguage.googleapis.com/v1beta/models/{model}:generateContent`)**: Supports `responseMimeType: "application/json"`, `responseJsonSchema`, and `toolConfig.functionCallingConfig.mode: "NONE"`, but exposes its REST endpoint under `/v1beta/` and documents routing generic stable aliases (`gemini-2.5-flash`) across underlying infrastructure rather than dated immutable snapshots.

## 3. Request and Response Contract Shape

### 3.1 Request Payload (`POST https://api.openai.com/v1/responses`)

Required headers:
- `Authorization: Bearer <OPENAI_API_KEY>` (redacted in all logs and diagnostics)
- `Content-Type: application/json`

Required JSON body invariants:
- `model`: `"gpt-5.4-mini-2026-03-17"`
- `instructions`: Fixed system prompt instructing the model to compare only the two pinned Markdown inputs and emit JSON conforming to `apollo_comparison_v1`.
- `input`: Single user message containing only the authorized task goal and two pinned source texts labeled with source IDs and SHA-256 digests. The runtime retains revision references and local paths. The provider cannot supply replacements for these bindings.
- `text.format`:
  - `type`: `"json_schema"`
  - `name`: `"apollo_comparison_v1"`
  - `strict`: `true`
  - `schema`: Strict JSON Schema object (`additionalProperties: false`, every property in `required`) containing:
    - `summary`: `{ shared_lines, removed_lines, added_lines }` (non-negative integers)
    - `removed`: ordered array of `{ line_number, text }` from the first pinned revision
    - `added`: ordered array of `{ line_number, text }` from the second pinned revision
    - `citations`: array of `{ source_id, line_number, excerpt }` covering both pinned revisions
- `tools`: `[]`
- `tool_choice`: `"none"`
- `parallel_tool_calls`: `false`
- `store`: `false`
- `service_tier`: `"default"`
- `max_output_tokens`: bounded integer (for example `4096`)
- `reasoning`: `{ "effort": "none" }` (subject to live verification in C5.3; see Section 6)

### 3.2 Response Payload and Fail-Closed Rules

A valid response must satisfy all of the following:
1. HTTP status `200 OK`, `object == "response"`, `status == "completed"`, and `model` matches the pinned snapshot.
2. `error` is `null` and `incomplete_details` is `null`.
3. `output` contains only `"type": "message"` items with `role == "assistant"` and `status == "completed"`. Any tool-call item (`function_call`, `web_search_call`, `file_search_call`, `code_interpreter_call`, `shell_call`, `mcp_call`, `computer_call`, or any unknown item type) fails closed immediately.
4. `output[].content` contains exactly one `"type": "output_text"` item with non-empty `text`. Any `"type": "refusal"` content item or unexpected content type fails closed immediately.
5. `text` parses as strict JSON (no duplicate object keys, no trailing bytes) and validates against `apollo_comparison_v1` (`strict: true`, `additionalProperties: false`).
6. The service deterministically renders the canonical `# Comparison Report` Markdown using the runtime's own authoritative `goal` and `PinnedSource` (`source_id`, `ref_id`, `sha256`) bindings, then passes the resulting `StagedComparison` to the existing unmodified `apollo_core::comparison::verify_staged_comparison`. Only if all five independent checks pass (`pinned_revisions_valid`, `staged_digest_matches`, `report_structure_valid`, `comparison_claims_valid`, `citation_resolves`) may publication proceed.

HTTP error responses follow OpenAI's documented envelope:
```json
{
  "error": {
    "message": "...",
    "type": "invalid_request_error",
    "param": "...",
    "code": "..."
  }
}
```
All non-2xx responses, timeouts, transport errors, and mid-flight `Stop` cancellations map to typed Apollo run failures/cancellations without publishing a report and without leaking authorization headers or raw secret material.

## 4. Tool-Off and Skill-Off Proof

Apollo requires a fail-closed guarantee that neither host tools nor native skills can activate during C5 execution:

1. **No host execution surface**: The OpenAI Responses API is a remote stateless JSON-over-HTTPS endpoint. Unlike CLI adapters, it spawns no local subprocess, cannot read or write the Windows filesystem, cannot execute shell commands, and cannot load local `AGENTS.md`, `SKILL.md`, or extension directories.
2. **No provider-side tools or skills enabled**: The request supplies an empty `tools` array, sets `tool_choice` to `none`, and disables parallel tool calls. Construct the request from a fixed field set and omit conversation and previous-response identifiers. See the [Responses API request schema](https://developers.openai.com/api/reference/resources/responses/methods/create).
3. **Fail-closed response enforcement**: Even if a misconfigured proxy or upstream regression emits any non-`message` output item (such as `function_call` or `shell_call`) or a `refusal`, Apollo's adapter rejects the response before report rendering or publication.

## 5. Synthetic Offline Request and Capability Fixture

The synthetic offline fixture and its automated verifier live at:
- Fixture: [`tests/fixtures/c5_provider/openai_responses_fixture.json`](../tests/fixtures/c5_provider/openai_responses_fixture.json)
- Verifier: [`crates/core/tests/provider_fixture.rs`](../crates/core/tests/provider_fixture.rs) (`cargo test -p apollo-core --test provider_fixture`)

What the offline fixture demonstrates:

| Fixture Scenario | Assertion Verified Offline |
| --- | --- |
| Capability declaration | Declares `adapter_id: "api:openai-responses"`, pinned model `gpt-5.4-mini-2026-03-17`, `structured_outputs: true`, `host_tools: false`, `provider_tools_disabled: true`, `native_skills_disabled: true`, `store_response: false`, and explicit `live_verification_required` items. |
| Request invariant check | Validates endpoint `https://api.openai.com/v1/responses`, required `Authorization: Bearer <redacted>` header template, `tools: []`, `tool_choice: "none"`, `parallel_tool_calls: false`, `store: false`, `text.format.type == "json_schema"`, `strict == true`, and that only the two synthetic pinned inputs appear in `input`. |
| Valid structured-output response | Extracts `output[0].content[0].text`, validates it against the embedded `apollo_comparison_v1` JSON Schema via `jsonschema`, renders canonical report bytes, and confirms the existing unmodified `apollo_core::comparison::verify_staged_comparison` passes all 5 checks (`passed == true`). |
| Fail-closed tool-call rejection | Confirms a synthetic response containing an unexpected `function_call` item in `output[]` is rejected before rendering or verification. |
| Fail-closed refusal and envelope rejection | Confirms a synthetic refusal, wrong snapshot, invalid message role, incomplete status or details, and empty output text are rejected before rendering or verification. |
| Fail-closed hallucinated claims rejection | Confirms a schema-valid JSON response with fabricated diff counts/lines is caught and rejected (`passed == false`) by the existing unmodified `verify_staged_comparison` (`comparison_claims_valid` fails). |
| Fail-closed unsafe request rejection | Confirms request validation rejects any request fixture that adds a tool to `tools[]`, sets `tool_choice != "none"`, sets `store != false`, or omits `strict: true`. |

## 6. Capabilities Requiring Live Verification (C5.3)

Offline documentation and fixtures cannot prove runtime behavior of the remote service. The following capabilities are explicitly recorded as **unverified offline** and require live verification during the opt-in C5.3 Windows smoke:

1. **Endpoint reachability and TLS/auth acceptance**: `rustls` handshake to `https://api.openai.com/v1/responses` on Windows and acceptance of the `Authorization: Bearer` credential.
2. **Pinned snapshot availability**: Confirmation that `gpt-5.4-mini-2026-03-17` is active and accepted on the owner's OpenAI account/organization at smoke time, and that the returned `model` field matches the pinned snapshot.
3. **Combined parameter acceptance**: Confirmation that `gpt-5.4-mini-2026-03-17` accepts `tools: []`, `tool_choice: "none"`, `parallel_tool_calls: false`, `store: false`, `reasoning: { "effort": "none" }`, and `text.format` (`type: "json_schema"`, `strict: true`) together without a `400 invalid_request_error` (if `reasoning` or `parallel_tool_calls` requires adjustment on this snapshot, record the exact live adjustment in C5.3).
4. **Live structured-output quality**: Confirmation that real model output on the synthetic two-file Markdown fixture passes `apollo_core::comparison::verify_staged_comparison` end to end.
5. **Cancellation, timeout, and usage reporting**: Confirmation that `Stop` aborts an in-flight HTTPS request cleanly without publishing a report, and that `usage` token counts are populated and redacted diagnostics contain no bearer token.

## 7. Destination Approval Gate Before C5.3

Per [PLAN.md](../PLAN.md) and [docs/core-architecture.md](core-architecture.md), sending provider inputs to an external destination requires explicit owner approval of that destination.

Before C5.3 opt-in smoke may run, the owner must approve:

- **Destination**: `https://api.openai.com/v1/responses` (OpenAI, LLC)
- **Model**: `gpt-5.4-mini-2026-03-17` (standard tier)
- **Data scope**: Synthetic Markdown comparison fixture inputs only (no real project files, no credentials, no local profile paths), sent with `"store": false`
- **Execution boundary**: Opt-in Windows smoke command only; the default workspace test gate remains 100% offline.

`store: false` disables stored Responses application state for this request. OpenAI documents abuse-monitoring retention separately. Record the project's applicable data controls for the synthetic smoke. Any later use of real project data requires its own authorization. See [OpenAI API data controls](https://developers.openai.com/api/docs/guides/your-data).

## 8. Next Steps

- **C5.2**: Implement the service-owned OpenAI Responses adapter behind a narrow internal boundary, qualified with replayable local HTTP responses covering authorized pinned input only, unavailability, timeouts, malformed/tool-call/refusal output, redaction, and `Stop` during the call.
- **C5.3a**: Add the live HTTPS transport and run-scoped credential handling, with offline transport tests.
- **C5.3**: After owner approval of the destination in Section 7, run one opt-in Windows smoke with synthetic inputs and record exact report, evidence, checks, and redacted diagnostics. Operator steps: [openai-windows-smoke.md](openai-windows-smoke.md).

## 9. C5.3a Transport and Credential Decision

Date: 2026-12-17. Applies to the `cloud:openai` execution adapter selected through a profile. The wire contract is unchanged. The unselected C5.2 replay adapter remains as-is.

### 9.1 Credential source

- **Store**: one Windows DPAPI blob per connection credential at `<data_root>\credentials\<credential_binding_id>.dpapi`. It is protected for the current Windows user (`CryptProtectData`, UI forbidden). The optional entropy binds the blob to its `connection_id` and `credential_binding_id`, so a blob copied to another connection does not decrypt.
- **SQLite** holds only the private `credential_binding_id`, `credential_revision` and `credential_configured`. The secret never enters SQLite, discovery, API or CLI output, events, evidence, artifacts or logs. The binding ID and the blob path stay service-private.
- **Install and rotate**: `apollo_service::credentials::install_connection_credential` runs while the caller owns the profile. It writes the new blob, then atomically assigns a fresh binding ID, increments `credential_revision` and sets `credential_configured`, then deletes the old blob. The connection ID and budget scope stay the same. `remove_connection_credential` clears the flag and deletes the blob. C5.3a adds no loopback route. Fixtures and the C5.3 smoke harness install through this library call and read the key only inside the harness process, never from argv.
- **Resolution**: after `may_dispatch` commits and the adapter's dispatch gate passes, the executor decrypts the credential for the attempt's pinned `connection_id`. This happens before any per-run input is written or any socket is opened. The plaintext lives in a zeroizing buffer for that attempt only and is sent as one `Authorization: Bearer` header, which is marked sensitive.

### 9.2 Missing or unusable credential

- If the flag is clear or the blob is absent, the probe reports `sign_in_state: not_signed_in`. Admission then rejects with `409 not_signed_in` (CLI exit `4`) without any side effects. The probe checks presence only and never decrypts.
- If the blob is deleted, unreadable or fails to decrypt after admission, the executor commits `dispatch_aborted` at resolution and settles `failed: not_signed_in`. The reservation is `released`, and there are zero per-run files and zero outbound connections.

### 9.3 Portable profile lifecycle

The data root carries the connection, its revision and ledger, and the encrypted blob. DPAPI decrypts only for the same Windows user on the same machine, or for a roaming profile. On another machine or account, the probe still sees a configured credential, but dispatch fails closed with `not_signed_in` as in Section 9.2. The operator reinstalls the key, which is a rotation and preserves the budget. Backups and exports (R1.0) treat `credentials\` as machine-bound secret material.

### 9.4 Destination enforcement and transport

- Fixed destination `api.openai.com:443`, `POST /v1/responses`, model `gpt-5.4-mini-2026-03-17`. The profile must name `openai.api.responses` and the pinned model. The project approval is re-read inside the `may_dispatch` transaction. A drift in readiness configuration (endpoint, model or rates) fails the dispatch gate with `readiness_stale`.
- Apollo opens its own TCP connection to the system-DNS addresses of the fixed host. It never reads `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` or `NO_PROXY`. Connection uses `rustls` with TLS 1.2 or 1.3, ALPN `http/1.1`, and SNI and certificate name verification for `api.openai.com`. Trust comes from the compiled Mozilla root set (`webpki-roots`), not the Windows store, so TLS-intercepting proxies are rejected.
- Each attempt makes one request with no redirects (`3xx` maps to `provider_error`), retries or replay. Connect and handshake are bounded by 10 s, capped by the profile timeout. The whole exchange is bounded by `bounds.timeout_ms` and responses by 256 KiB. Stop drops the TLS connection.
- For `cloud:openai` profiles, an explicit `bounds.max_output_tokens` must be at least **16** (the OpenAI Responses API minimum). Values below that are rejected at profile write and cannot admit or dispatch, even when readiness is otherwise fresh. Apollo never raises the per-attempt limit to satisfy the provider.
- Failures before any request byte is written, such as DNS, connect, TLS identity or handshake timeout, commit `dispatch_aborted` and release usage. After the request starts, the outcome reasons are: `provider_error` for non-2xx or transport failure, `execution_timeout`, `tool_call_rejected`, `output_invalid` for malformed, refused, wrong-model or oversized output, and `check_failed`. Diagnostics carry category codes only, never bodies or headers.

### 9.5 Usage

OpenAI reports tokens but not billed cost. The receipt records input, output, cached, reasoning and total tokens and the response ID. If the operator sets `APOLLO_OPENAI_COST_RATES=<input>:<output>` (micro-USD per million tokens) for the service, the probe declares those rates as admission estimates and settlement charges reported tokens at the same rates. Without rates, cost stays `null`, settlement charges the reserved cost, and a scope with a cost cap rejects admission with `usage_cap_reached`.

### 9.6 Test-only replay

Only builds with the `qualification-fixture` feature, which is enabled through dev-dependencies, read `APOLLO_OPENAI_QUALIFICATION_REPLAY_ADDR` (loopback `ip:port` only) and `APOLLO_OPENAI_QUALIFICATION_REPLAY_CA` (PEM path). Together they replace the connect address and the trust roots. The TLS name stays `api.openai.com`. A non-loopback replay address makes the adapter unavailable. Release binaries contain neither name.
