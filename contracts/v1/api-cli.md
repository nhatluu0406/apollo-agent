# Core v1 API and CLI

The [bootstrap](runtime-bootstrap.md), [run lifecycle](runs.md) and [verified outcome](outcomes.md) contracts define Core v1.0 behavior. [JSON Schema](core.schema.json) defines active v1.0 JSON fragments and envelopes. [Golden examples](examples.json) bind each sample to a schema definition and expected validation result. C1 verifies Rust round-trips and D1 verifies the native bridge. The [accepted v1.1 execution contract](execution.md) defines the additive execution boundary for C6.2. Its [draft wire schema](execution.draft.schema.json) remains separate until implementation. The [workspace and document revision contract](documents.md) (FD1.1) defines the additive `features.workspace` and `features.documents` routes. FD1.2 serves them. The [profile backup contract](profile-backup.md) (R1.0a) defines the additive `features.profile_backup` routes and the offline `profile restore` command.

Run `python scripts/verify_core_contracts.py` with Python's `jsonschema` package installed. The verifier validates Draft 2020-12 examples, rejects duplicate JSON keys in fixtures, and verifies the exact bytes of the content response example. It also validates the [documents examples](documents.examples.json) and their semantic rules.

## Operations

Service lifecycle and the operations below ship on `apollo-runner.exe`. The Desktop ships as `apollo.exe` and does not expose runner subcommands such as `serve`.

| HTTP operation | CLI operation | Successful data schema |
| --- | --- | --- |
| Service lifecycle is local to the service process | `apollo-runner serve --data-dir PATH` | — |
| `GET /v1/status` | `apollo-runner status` | Status |
| `GET /v1/capabilities` | `apollo-runner capabilities` | Capabilities |
| `POST /v1/service/shutdown` | `apollo-runner shutdown [--timeout-secs N]` | ShutdownAck |
| `POST /v1/tasks` | `apollo-runner submit --project ID --goal TEXT [--source ID]... --key KEY [--profile ID [--profile-revision N]]`; with [`workflow`](workflows.md) (1.1): `[--workflow comparison]` or `--workflow reviewed_report --writer ID [--writer-revision N] --reviewer ID [--reviewer-revision N] --report-path PATH [--report-slug SLUG] [--max-requests N] [--max-total-tokens N] [--max-cost-micros-usd N]`. Report options without `--workflow reviewed_report`, and `--profile` with it, exit 2; `--max-requests` must be 2 | Admission |
| `PUT /v1/execution/profiles/{profile_id}` (1.1) | `apollo-runner execution profile put PROFILE --adapter KIND [--display-name TEXT] [--role TEXT] [--connection ID] [--model ID] [--budget-scope ID] [--timeout-ms N] [--disabled]` | ExecutionProfile |
| `POST /v1/execution/profiles/{profile_id}/probe` (1.1) | `apollo-runner execution probe PROFILE` | ProfileStatus |
| `GET /v1/execution/profiles` (1.1) | `apollo-runner execution profile list` | [ProfileList](execution.md#13a-profile-list) |
| `GET /v1/execution/profiles/{profile_id}/quota` (1.1) | `apollo-runner execution quota PROFILE` | [QuotaObservation](execution.md#6-read-only-quota-observations-x15a) |
| `PUT /v1/projects/{project_id}/destinations/{destination_id}` (1.1) | `apollo-runner execution destination set --project ID --destination ID (--approve \| --revoke) [--note TEXT]` | DestinationApproval |
| `GET /v1/runs/{run_id}` | `apollo-runner show RUN`; `apollo-runner wait RUN` also uses watch | Snapshot |
| `GET /v1/run-summaries` | `apollo-runner run list [--state STATE]... [--task-id UUID] [--pending-decisions] [--terminal-only] [--limit N] [--cursor CURSOR]` | RunSummaryPage |
| `GET /v1/run-summaries/{run_id}` | `apollo-runner run summary RUN` | RunSummary |
| `GET /v1/runs/{run_id}/steps/{step}` (1.1, `features.reviewed_report`) | `apollo-runner run step RUN (write \| review)` | ExecutionReceipt |
| `GET /v1/runs/{run_id}/events?after=N` | `apollo-runner watch RUN [--after N]` | Event (SSE data) |
| `POST /v1/runs/{run_id}/stop` | `apollo-runner stop RUN` | Snapshot |
| `POST /v1/runs/{run_id}/retry` | `apollo-runner retry RUN --key KEY` | Admission |
| `POST /v1/runs/{run_id}/decisions/{decision_id}` | `apollo-runner decide RUN DECISION (--option ID | --deny)` | DecisionReceipt |
| `GET /v1/runs/{run_id}/artifacts/{ref_id}` | `apollo-runner artifact RUN REF` | Content |
| `GET /v1/runs/{run_id}/evidence/{ref_id}` | `apollo-runner evidence RUN REF` | Content |
| `POST /v1/projects` | `apollo-runner project register --project ID --scope-root PATH --grant-read --key KEY` | ProjectRegistration |
| `GET /v1/projects` | `apollo-runner project list` | ProjectList |
| `GET /v1/projects/{project_id}` | `apollo-runner project show PROJECT` | ProjectRecord |
| `POST /v1/projects/{project_id}/revoke` | `apollo-runner project revoke PROJECT` | GrantRevocation |
| `POST /v1/projects/{project_id}/sources` | `apollo-runner source register --project ID --source ID --path PATH --grant-read --key KEY` | SourceRegistration |
| `GET /v1/projects/{project_id}/sources` | `apollo-runner source list --project ID` | SourceList |
| `GET /v1/projects/{project_id}/sources/{source_id}` | `apollo-runner source show --project ID SOURCE` | SourceRecord |
| `POST /v1/projects/{project_id}/sources/{source_id}/revoke` | `apollo-runner source revoke --project ID SOURCE` | GrantRevocation |

All CLI operations accept the same explicit absolute `--data-dir PATH`. The service startup and CLI failures follow the bootstrap contract. The CLI emits one JSON envelope to stdout per request or one line per applied event during watch. `serve` runs in the foreground and sends diagnostics to stderr. Diagnostics redact credentials. A failed CLI operation writes one stderr line `<code>: <fixed message>`, where the code is the typed error code and the message comes from a fixed table; it never includes paths, raw error text or request content (O1.3). Stdout envelopes and exit codes are unchanged. CLI `wait` reads the snapshot and watches from its cursor, then returns the terminal snapshot or the waiting snapshot when a decision requires input. A caller may invoke it again after deciding. CLI reads never submit a replacement task.

Bootstrapping uses the authenticated status endpoint to negotiate a version, then the capability endpoint for that version. Versioned operations send `X-Apollo-Protocol-Version`. Project and source provisioning is additive under Core `1.0` and advertised by `features.projects: true` in `GET /v1/capabilities`, leaving existing v1.0 deterministic clients compatible and v1.1 execution selection to C6.2. Paged run summaries are additive under Core `1.0` and advertised by `features.run_summaries: true`. Authenticated runner shutdown is additive under Core `1.0` and advertised by `features.shutdown: true`. `POST /v1/service/shutdown` takes no body and no `Idempotency-Key`, is instance-bound, exempt from the `service_draining` mutation gate, and returns `ShutdownAck` before the existing clean shutdown order completes. List and exact lookup share one projection. List order is `runs.updated_at DESC`, then `runs.run_id DESC`. Default `limit` is 20 (max 100). The opaque `cursor` encodes the prior page's `(updated_at, run_id)` sort position; an invalid cursor returns `400 invalid_cursor`. Each list response is built from one consistent store read for that page, but successive pages are not a single cross-request snapshot: rows may appear, move, or disappear between requests. Filters: optional `state` (repeat or comma-separated; empty tokens are rejected), `task_id`, `pending_decisions=true` (waiting runs whose `pending_decision` is visible to the caller after the same grant projection as list items; revoked grants do not occupy page slots), and `terminal_only=true`. Malformed list query parameters return `400 invalid_request` after authentication and protocol negotiation. When required grants are revoked, summaries omit `goal`, `project_id`, `submitted_source_ids`, and `pending_decision` while retaining identity, state, checks, and immutable ref metadata. Absolute source paths and source bytes never appear in summaries. **Run progress** (additive, WF1.2b): a summary of a workflow run carries `progress` (`RunProgress`: `step`, `state`, `profile_id`), projected from the durable step records in the same read. It names the running step, else the next pending step of a live run, else the last step whose dispatch marker committed. A run without workflow steps, or a settled run that dispatched none, omits it. `progress` names no project content, so it stays when grants are revoked. Submit, retry, project registration and source registration use `Idempotency-Key`. Stop, retry and grant revocation take no JSON body. Submit accepts `Submit`, decision response accepts `DecisionResponse`, project registration accepts `RegisterProject` (requiring `grant_read: true`), and source registration accepts `RegisterSource` (requiring `grant_read: true`). Explicit two-source inputs retain order. With one source, it is the first input and the decision fills the second. The two 1.1 operator `PUT` routes take no `Idempotency-Key` and are idempotent by value. A profile `PUT` accepts `adapter_kind` plus optional `display_name`, `role_label`, `connection_id`, `requested_model`, `budget_scope`, `bounds` and `enabled`; omitted fields take service defaults, the destination follows `adapter_kind`, and settings identical to the active revision return that revision unchanged. A destination `PUT` accepts `approved` and an optional `data_controls_note` for an existing project. JSON request objects reject unknown and duplicate keys. Route IDs and cursors are validated before routing.

Successful JSON responses use `{"data":...}` and HTTP 200, including durable admission and equivalent replay. Error responses use `{"error":{"code":"...","message":"...","details":{...}}}`. Consumers branch on `code`. Stop on a terminal run, and Retry of a succeeded run, return `already_terminal` with the terminal snapshot in `details`, projected for the request's protocol version exactly as `GET /v1/runs/{run_id}` projects it: `1.0` omits `execution`; `1.1` requires it, as the attempt's receipt or an explicit `null`. SSE sends each `Event` as JSON in `data`, with its sequence in `id` and event type in `event`. Watch admission failures use the normal JSON error envelope before the stream starts. The native client restores a valid stream using the run contract.

## HTTP errors

| HTTP | Error codes |
| --- | --- |
| 400 | invalid_request, invalid_cursor, protocol_major_incompatible, protocol_minor_unsupported |
| 401 | invalid_credential, instance_mismatch (include the Bearer challenge) |
| 403 | invalid_host, origin_not_allowed, grant_revoked, scope_escape |
| 404 | not_found |
| 409 | idempotency_conflict, already_exists, capability_unavailable, stale_attempt, run_already_active, already_terminal, reconciliation_required, decision_conflict, decision_closed |
| 410 | cursor_expired, evidence_unavailable |
| 500 | internal_error |
| 503 | service_draining, service_unavailable |

`cursor_expired` includes the current cursor and retained floor. A protocol error includes the supported range. Transport interruption and path or lock failures occurring before HTTP are represented only by the CLI and Rust client error surface.

## CLI exits

| Exit | Outcome |
| --- | --- |
| 0 | Successful operation. `wait` returns zero for a succeeded run. A successful `show` may describe any state. `shutdown` returns zero when the ack matches and the confirmed runner exits zero. |
| 2 | Invalid usage or request |
| 3 | Service unavailable, profile startup/lock failure, interrupted transport, or `shutdown_unconfirmed` when the ack matched but the runner did not exit within `--timeout-secs` |
| 4 | Authentication/authorization or protocol rejection |
| 5 | Lookup, stale or conflicting operation |
| 6 | `wait` requires a decision |
| 7 | `wait` observes failed |
| 8 | `wait` observes cancelled |
| 9 | `wait` observes interrupted |
| 10 | Other internal error, or `shutdown_failed` when the ack matched and the confirmed runner exited nonzero |

## Project and source provisioning

The authenticated owner explicitly registers a local folder (`RegisterProject`) and Markdown sources inside that folder (`RegisterSource`) with `grant_read: true` and an `Idempotency-Key`. Provisioned `project_id` and `source_id` values must match `OpaqueId` (`1..=128` ASCII `[A-Za-z0-9._:-]`, excluding URL dot-segments `.` and `..`; normal dotted IDs such as `policy.v1` remain valid). The service enforces the Windows local-drive boundary before any directory open or path expansion (accepting standard local fixed-drive paths including an explicitly authorized whole-drive root such as `C:\`, while rejecting remote/UNC/network drives and unsupported device/NT/verbatim namespaces), validates that the target directory/file and every ancestor are regular non-reparse paths on that local drive, and enforces component-boundary strict containment inside `scope_root` and bounded UTF-8 Markdown before persisting or exposing metadata. Once FD1.2 serves `features.workspace`, registration also rejects a scope root or source path that equals, contains or sits inside the bound, a previous or an operation-target workspace root. The rejection is `400 invalid_request` with `details.reason: "overlaps_workspace"` ([documents](documents.md#26-provisioning-against-the-workspace)). Replaying the same `Idempotency-Key` with an equivalent semantic payload returns the original registration receipt with `replayed: true` without mutating grants or restoring a revoked grant. Reusing a key with a changed payload returns `409 idempotency_conflict`. Registering an existing `project_id` or `source_id` under a new key returns `409 already_exists`.

Scoped metadata reads enforce active authority before returning metadata: `GET /v1/projects` lists only active project grants, `GET /v1/projects/{project_id}` returns `403 grant_revoked` (CLI exit 4) for a revoked project, `GET /v1/projects/{project_id}/sources` lists only active source grants under an active project (returning `403 grant_revoked` if the project grant is revoked), and `GET /v1/projects/{project_id}/sources/{source_id}` returns `403 grant_revoked` for revoked project/source grants or cross-project source IDs. Neither list nor show exposes revoked paths. Unknown IDs return `404 not_found` (CLI exit 5). Grant revocation (`POST .../revoke`) is idempotent: revoking an already-revoked grant succeeds with `already_revoked: true` without incrementing `registration_rev`. External publication remains outside this API.
