---
name: scheduler
description: Design or implement Apollo v1 recurring policies, occurrence admission, missed runs, and Windows scheduler recovery.
---

# Apollo scheduler

Follow [the schedule stage](../../../PLAN.md) and the [schedule review](../../../docs/v0-architecture-review.md#findings-from-the-full-architecture). Persist the policy revision, standing grant and occurrence identity with a linked run.

- Use an injected clock, UTC instants and an IANA time zone. Define missed, coalesced, overlapping and skipped slots clearly.
- Atomically claim and record an occurrence. Derive a stable submit key for dispatch and reconcile from the durable occurrence ledger after restart, including which slots a coalesced run covers. An unexpected unattended decision should fail closed without indefinitely blocking the next slot.
- Revalidate the standing grant on dispatch. Pause affects future occurrences. Stop affects the selected attempt.
- Test replay, sleep, restart, DST, concurrent ticks, restore-paused and two distinct reports with GUI closed and runner active. Startup and wake behavior have their own Windows gate.
