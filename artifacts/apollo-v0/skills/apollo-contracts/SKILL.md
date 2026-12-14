---
name: apollo-contracts
description: Keep Apollo's API contracts in sync across Rust, the TypeScript workers and the React frontend — JSON Schema generation, TS type generation, versioning and compatibility checks. Use this whenever a request changes a request or response shape, an event payload, an error code or a JSON-RPC message between the core and a worker, or when types drift between Rust and TypeScript.
---

# Apollo contracts

One contract source: **Rust types**. Everything else is generated, so a field can never mean two things.

## Pipeline

1. Rust types derive `serde`, `schemars::JsonSchema` and `specta::Type`.
2. `cargo xtask contracts` writes:
   - `contracts/schemas/<module>/<Type>.json` (JSON Schema, versioned per module: `"$id": "apollo/v0/<module>/<Type>"`)
   - `contracts/ts/<module>.ts` for workers and the UI (via specta / tauri-specta)
   - `contracts/examples/<module>/*.json`, golden payloads used in tests
3. `cargo xtask contracts --check` fails CI when the generated output differs from what is committed.

## Compatibility rules (why: CLI, GUI and workers ship together but profiles outlive versions)

- Additive changes are fine: a new optional field, a new event type, a new error code.
- Breaking changes (rename, remove, type change, new required field) need a new module schema version (`v0` → `v1`), and the old one is kept for one release.
- Unknown fields are ignored on read (`#[serde(default)]`, TS `Partial` on input).
- Enums that clients switch on (`status`, `kind`) get an `unknown` fallback in TS.

## Worker JSON-RPC

- Messages: `{jsonrpc:"2.0", id, method, params}`. Methods are `<worker>.<verb>` (`agent.start`, `mcp.call`, `doc.preview`).
- Streams are notifications (`agent.event`) carrying `{run_id, seq, ...}`.
- Workers validate input against the schema and reply with `error.data.code` from the shared error list.

## Done when

The generated files are committed, `--check` passes, the golden examples round-trip in both Rust and TS tests, and API.md lists any new endpoint or error.
