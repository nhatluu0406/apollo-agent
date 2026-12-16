# Core v1 API and CLI

The [bootstrap](runtime-bootstrap.md), [run lifecycle](runs.md) and [verified outcome](outcomes.md) contracts define Core v1.0 behavior. [JSON Schema](core.schema.json) defines active v1.0 JSON fragments and envelopes. [Golden examples](examples.json) bind each sample to a schema definition and expected validation result. C1 verifies Rust round-trips and D1 verifies the native bridge. The proposed additive v1.1 execution selection, destination approval, usage accounting and CLI/cloud adapter boundary is specified in [execution.md](execution.md) (draft schema in [execution.draft.schema.json](execution.draft.schema.json)).

Run `python scripts/verify_core_contracts.py` with Python's `jsonschema` package installed. The verifier validates Draft 2020-12 examples, rejects duplicate JSON keys in fixtures, and verifies the exact bytes of the content response example.

## Operations

| HTTP operation | CLI operation | Successful data schema |
| --- | --- | --- |
| Service lifecycle is local to the service process | `apollo serve --data-dir PATH` | — |
| `GET /v1/status` | `apollo status` | Status |
| `GET /v1/capabilities` | `apollo capabilities` | Capabilities |
| `POST /v1/tasks` | `apollo submit --project ID --goal TEXT [--source ID]... --key KEY` | Admission |
| `GET /v1/runs/{run_id}` | `apollo show RUN`; `apollo wait RUN` also uses watch | Snapshot |
| `GET /v1/runs/{run_id}/events?after=N` | `apollo watch RUN [--after N]` | Event (SSE data) |
| `POST /v1/runs/{run_id}/stop` | `apollo stop RUN` | Snapshot |
| `POST /v1/runs/{run_id}/retry` | `apollo retry RUN --key KEY` | Admission |
| `POST /v1/runs/{run_id}/decisions/{decision_id}` | `apollo decide RUN DECISION (--option ID | --deny)` | DecisionReceipt |
| `GET /v1/runs/{run_id}/artifacts/{ref_id}` | `apollo artifact RUN REF` | Content |
| `GET /v1/runs/{run_id}/evidence/{ref_id}` | `apollo evidence RUN REF` | Content |

All CLI operations accept the same explicit absolute `--data-dir PATH`. The service startup and CLI failures follow the bootstrap contract. The CLI emits one JSON envelope to stdout per request or one line per applied event during watch. `serve` runs in the foreground and sends diagnostics to stderr. Diagnostics redact credentials. CLI `wait` reads the snapshot and watches from its cursor, then returns the terminal snapshot or the waiting snapshot when a decision requires input. A caller may invoke it again after deciding. CLI reads never submit a replacement task.

Bootstrapping uses the authenticated status endpoint to negotiate a version, then the capability endpoint for that version. Versioned operations send `X-Apollo-Protocol-Version`. Submit and retry use `Idempotency-Key`. Stop and retry take no JSON body. Submit accepts `Submit` and decision response accepts `DecisionResponse`. Explicit two-source inputs retain order. With one source, it is the first input and the decision fills the second. JSON request objects reject unknown and duplicate keys. Route IDs and cursors are validated before routing.

Successful JSON responses use `{"data":...}` and HTTP 200, including durable admission and equivalent replay. Error responses use `{"error":{"code":"...","message":"...","details":{...}}}`. Consumers branch on `code`. Stop on a terminal run returns `already_terminal` with the terminal snapshot in `details`. SSE sends each `Event` as JSON in `data`, with its sequence in `id` and event type in `event`. Watch admission failures use the normal JSON error envelope before the stream starts. The native client restores a valid stream using the run contract.

## HTTP errors

| HTTP | Error codes |
| --- | --- |
| 400 | invalid_request, invalid_cursor, protocol_major_incompatible, protocol_minor_unsupported |
| 401 | invalid_credential, instance_mismatch (include the Bearer challenge) |
| 403 | invalid_host, origin_not_allowed, grant_revoked |
| 404 | not_found |
| 409 | idempotency_conflict, capability_unavailable, stale_attempt, run_already_active, already_terminal, reconciliation_required, decision_conflict, decision_closed |
| 410 | cursor_expired, evidence_unavailable |
| 500 | internal_error |
| 503 | service_draining, service_unavailable |

`cursor_expired` includes the current cursor and retained floor. A protocol error includes the supported range. Transport interruption and path or lock failures occurring before HTTP are represented only by the CLI and Rust client error surface.

## CLI exits

| Exit | Outcome |
| --- | --- |
| 0 | Successful operation. `wait` returns zero for a succeeded run. A successful `show` may describe any state. |
| 2 | Invalid usage or request |
| 3 | Service unavailable, profile startup/lock failure or interrupted transport |
| 4 | Authentication/authorization or protocol rejection |
| 5 | Lookup, stale or conflicting operation |
| 6 | `wait` requires a decision |
| 7 | `wait` observes failed |
| 8 | `wait` observes cancelled |
| 9 | `wait` observes interrupted |
| 10 | Other internal error |

Core profiles use synthetic registered projects and sources. The fixture supplies their IDs. Grant/provisioning commands and external publication stay outside this API.
