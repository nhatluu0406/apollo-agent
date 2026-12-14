---
name: core-module
description: Design or implement Apollo v1 Rust domain and service modules, including lifecycle, persistence, policy, local API, and CLI parity.
---

# Apollo Core module

Read [Core architecture](../../../docs/core-architecture.md) and [PLAN.md](../../../PLAN.md) for the current gate. Use `apollo-core` for domain use cases and `apollo-service` for persistence, transport, and Windows integration. Keep feature ownership in modules and migrations within the initial workspace.

- Bind admissions to an authenticated profile, canonical request and idempotency key. Give the original goal and each attempt distinct identities.
- Commit meaningful events with their state transitions. Design snapshot and cursor recovery before exposing a stream.
- Journal intent for effects that cross the database boundary. Reconcile ambiguous publication before authorizing retry.
- Resolve grants at the effect boundary. Keep typed errors, verified outcomes and evidence readable through the same API and CLI.
- Use Windows fixture tests for restart, concurrent admission, Stop, and publication failure at each owned transition.
