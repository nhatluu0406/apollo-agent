---
name: apollo-core-module
description: Build or change a feature module in the Apollo Rust core (apollo-core) — a crate with its own API namespace (/v0/feature-name), its own SQLite schema, events, service trait and tests. Use this whenever work touches crates/, the local API, SQLite migrations, the event bus, the policy engine or the process supervisor. This includes adding endpoints, new tables, new event types and new CLI commands, even if the request only says "add an API for X" or "store Y in the database".
---

# Apollo core module

Apollo's backend is **one Rust process** (`apollo-core`) made of feature modules. Each module owns its API, data and events, so changing one never breaks another. Read `docs/apollo-v0/ARCHITECTURE.md` §2–§8 once before your first change. It is the source of truth; this skill is the working checklist.

## Invariants (why they matter)

- **Single writer.** Only the core writes state. Workers (TypeScript sidecars) return results over JSON-RPC and the core applies them. This keeps crash recovery simple, so never let a worker open the database.
- **One schema per module.** Tables are prefixed with the module name (`wiki_topics`, `usage_ledger`). No cross-module joins. Call the other module's service trait instead. This is what makes modules independently changeable.
- **Events with a gapless sequence per entity.** Every meaningful state change emits `{schema, topic, seq, at_utc, type, payload}`. Clients reconnect with `?after=<seq>`. A missing event is a bug, because UI and CLI would diverge.
- **Policy at effect time.** Before any effect (file write, tool call, network, spend), call `policy.check(effect, ctx)`. Plan-time checks alone don't survive revocation or prompt injection.
- **Idempotency.** Mutating endpoints accept `Idempotency-Key`. The same key and body replays; the same key with a different body returns `409 idempotency_conflict`.
- **UTC + IANA time zone** stored separately. Never store local times.

## Module layout

```
crates/apollo-<feature>/
  src/lib.rs          // pub trait <Feature>Service + struct impl
  src/api.rs          // axum Router mounted at /v0/<feature>
  src/model.rs        // types: #[derive(Serialize, Deserialize, JsonSchema, specta::Type)]
  src/store.rs        // rusqlite queries, only this module's tables
  src/events.rs       // event enum + emit helpers
  migrations/NNNN_<name>.sql
  tests/contract.rs   // HTTP-level tests against a temp profile
```

## Steps for a new capability

1. **Contract first.** Add or extend types in `model.rs` and regenerate schemas (see the `apollo-contracts` skill). Name errors from the shared list in `docs/apollo-v0/API.md`.
2. **Migration.** Write an additive SQL migration. Never edit a released migration; add a new one.
3. **Service trait method.** Put the business logic here, not in the handler. Other modules depend on the trait.
4. **Handler.** Keep it thin: validate, call the service, map errors. Require the auth token middleware.
5. **Events.** Emit after the transaction commits, in the same order as the state changes.
6. **CLI.** Add `apollo <feature> <verb>` with `--json` output and the documented exit codes.
7. **Tests.** Contract test (happy path, idempotent replay, error codes), plus a restart test if the feature has state that must survive a crash.

## Performance habits

- Keep everything async on Tokio, and don't block on a hot path. Use `spawn_blocking` for SQLite writes, batched per transaction.
- Don't poll. Use channels and events, and coalesce progress deltas (100 ms or 2 KB).
- Idle target: core ≤ 40 MB RAM. Start workers on demand through the supervisor, never at boot.

## Done when

- `cargo clippy -D warnings`, `cargo nextest run` and the contract compatibility check pass.
- The CLI and the API return the same IDs and statuses for the same action.
- The matching screen in `design/apollo-v0` can be driven by the new endpoint without UI changes, other than swapping the mock client call.
