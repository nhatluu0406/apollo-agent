# Tasks, runs and event recovery

## Identity and admission

A task identifies one submitted goal and its original inputs. The service assigns the task a UUID and creates the first run in the same transaction. A run UUID identifies one attempt. Each run records a one-based attempt number and the immediately preceding run ID for retries. There is at most one nonterminal run per task. A retry keeps the original goal and input references, re-resolves authorized sources and creates a fresh run and snapshot set. Prior attempts remain addressable by exact run ID.

`submit` and `retry` require an idempotency key of 1–128 ASCII characters from `[A-Za-z0-9._:-]`, with no trimming. The durable key is scoped by profile and logical command. After checking authentication and profile-history access, compare the versioned, decoded semantic payload stored with the receipt. For submit compare project ID, exact goal string, ordered source IDs, and canonical execution selection when present (see [execution.md](execution.md#15-idempotency-retry-restart-and-reconnect); omitted selection remains equivalent to the v1.0 deterministic workflow). For retry compare the target run UUID value. JSON object order and escaping have no effect. Expand equivalent omitted defaults and reject unknown or duplicate fields before comparison. Exclude session headers, timestamps and the key itself. A repeated key and equivalent payload returns the original admission receipt. A changed payload returns `idempotency_conflict`. Keep the receipt and its semantic payload for the Core lifetime of the task.

On a new key, authorize current grants and validate retry eligibility inside the state owner's serialization boundary. Commit the receipt, task or run, and initial event together. Equivalent concurrent requests admit one run. A matching replay after grant revocation returns only the original IDs and replay marker to an authenticated caller with profile-history access. It creates no work and exposes no source or report content. New work and evidence access use their respective current authorization rules.

## Lifecycle and Stop

| State | Allowed destinations |
| --- | --- |
| queued | running, cancelled, failed |
| running | waiting_for_input, verifying, cancelled, failed, interrupted |
| waiting_for_input | running, cancelled, failed |
| verifying | succeeded, cancelled, failed, interrupted |
| succeeded, failed, cancelled, interrupted | Terminal |

Stop is idempotent by target run and remains available to the authenticated profile after a source grant is revoked. On an eligible run, persist cancellation once and append its event in the same transaction. A repeated Stop adds no event. A terminal run returns `already_terminal` and its snapshot. A queued or waiting run can settle immediately. An active run remains active until work is quiescent or recovered. The verified publication receipt and Stop share a single commit cutoff. If the receipt wins, the report remains available subject to read authorization. If Stop wins, the run cannot succeed or expose a report. An ambiguous prior effect still requires reconciliation even when Stop was requested.

On startup, recover queued and waiting runs before accepting mutations. Check pending decision expiry and persisted cancellation. For running and verifying attempts, settle the original run using the [effect recovery rules](outcomes.md#publication-and-recovery), including current grant, Stop and ownership checks. Restarts never create attempts.

An explicit retry targets the latest failed, cancelled or interrupted run. It requires active authorization, no active attempt and no unresolved prior effect for the task. An earlier target returns `stale_attempt`. A retry of a succeeded run returns `already_terminal` with that attempt's [versioned snapshot](api-cli.md) and creates no attempt. A fresh key creates a new attempt. Replaying the original successful retry with its original key returns the original receipt even after task state has changed.

## Snapshot, watch and reconnect

Commit every durable event in the transaction that changes state. Assign contiguous sequence numbers from 1 per run. Keepalive and transient progress do not use that sequence. Read the run snapshot and its cursor together in one SQLite read transaction.

Watch uses Server-Sent Events over the native client's authenticated HTTPS connection. The server uses durable rows to catch up and to fill each notification or poll cycle, querying strictly after its last emitted sequence. Send ordered events and close after the terminal event and all prior durable events are delivered. The client reconnects using its last applied sequence and ignores duplicate deliveries by run ID and sequence. A cursor ahead of current state returns `invalid_cursor`. A cursor older than the retained prefix returns `cursor_expired`, prompting a fresh snapshot. If retention invalidates an already-open stream, close it so the next watch request receives the typed error. Core retains durable events by default.

Transport loss during mutation yields `transport_interrupted`. Rediscovery does not resend mutations. Explicit caller replay uses the same key and payload for submit or retry, or repeats the same target for Stop. Reads reopen the same attempt. See the [bootstrap contract](runtime-bootstrap.md#bounded-reconnect-rediscovery).

## Acceptance

- Concurrent equivalent admission creates one task, one run and one initial event. Changed input on the same key fails. Verify replay of both submit and retry after commit with a lost response, and verify revoked replay returns only the original receipt.
- Verify exact historical run lookup through multiple retries. Reject stale targets, duplicate active attempts and any retry with an unresolved effect. Verify a terminal Stop and repeated in-flight Stop leave the event history consistent.
- Insert an event after the snapshot but before watch opens. Resume after a forced disconnect, check ordered application through the terminal event and exercise ahead-of-state and expired cursors.
- Crash around the Stop and receipt boundary. Assert the winning terminal outcome, effect visibility, and explicit retry behavior. See [publication acceptance](outcomes.md#acceptance).
