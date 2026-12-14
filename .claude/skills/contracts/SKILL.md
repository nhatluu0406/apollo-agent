---
name: contracts
description: Specify and review Apollo v1 local API, CLI, event, and bridge contracts under contracts/v1, including compatibility and golden examples.
---

# Apollo contracts

Use [the Core architecture draft](../../../docs/core-architecture.md) before the freeze, then use the accepted schemas and examples in `contracts/v1/`. Keep wire vocabulary and generated types aligned with one owner.

- Define task and run identity, mutation replay and conflict, typed errors, terminal outcomes, exact evidence references, and per-run cursor/snapshot behavior.
- Separate submit and wait results in the CLI. Pin machine output and exit semantics.
- Make the allowed request fields explicit. Model required fields, unknown status handling, compatibility and any strict input rules in the generator and tests.
- Round-trip golden examples through Rust and the actual client boundary. Check drift in CI once generation exists.
