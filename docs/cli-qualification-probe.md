# CLI qualification probe harness (offline)

Batch A (X1.2 Live, X1.3c, X1.4c) needs real-build evidence that the adapter fixtures cannot collect. The fixtures prove Apollo's gating, parsing and teardown ([F] evidence in the [execution contract](../contracts/v1/execution.md#43-antigravity-and-claude-code-boundaries-x13a-x14a)); they say nothing about a vendor build. The harness in `crates/service/tests/qual_probe/` is the wrapper a separately approved live probe would run through. Today it can start only the synthetic `apollo-qual-fake` CLI. It changes no production dispatch, readiness or provider gate.

## What it adds to the existing fixture tests

| Gap | Harness behavior | Test |
| --- | --- | --- |
| No record of what the owner approved | An `Approval` names the image SHA-256, each exact command, the model, the turn count, the deadline and the byte bounds | `stage_one_needs_a_pinned_model_proven_billing_and_a_stage_zero_without_turns` |
| Unapproved executable | The digest must match the approval. Offline mode also requires the digest to be a known fixture, so approving a real binary's digest still refuses it. The approved bytes are copied into the disposable folder and the copy is re-hashed before every call | `an_unapproved_executable_never_starts` |
| Real account input | Refuses a credential-like or provider environment variable that is not approved, an approved one that points outside the disposable folder, input without the synthetic marker or with an account, token or real-profile path, and a command that names the real profile | `real_account_input_is_refused_before_a_process_exists` |
| Count and quota ceiling | Turns are counted in a ledger written and flushed before the process starts, so a failed call consumes its slot and a new probe over the same folder sees the count. Deadline, output bytes and input bytes are enforced. Token counts are recorded as observations only | `a_failed_turn_uses_its_slot_and_the_count_survives_a_new_probe`, `the_deadline_the_output_bound_and_a_descendant_are_enforced` |
| Paid-credit fallback | A Stage 1 approval is refused unless every model turn pins the approved model and carries a provider settings overlay with each key that turns the fallback off. A provider with no documented switch (Codex) is blocked as `BillingUnproven` | same as the first row |
| Teardown | One Job Object per call, with a proof that no process remains. A descendant started by the CLI is gone after a timeout | `the_deadline_...` |
| Preserved set | The disposable home is snapshotted with `preservation`: content hashes, credential metadata only | `a_write_into_the_disposable_home_is_a_preservation_finding` |
| Raw vendor output in handoffs | The evidence record holds digests, counts, timings and enumerated results, no provider text, and is refused if anything secret-shaped or the real profile path appears | `nothing_the_provider_prints_reaches_the_evidence` |

## Limits that a live stage must handle some other way

- Tokens and provider quota cannot be capped from outside the CLI. The enforceable limits are the number of turns, the deadline, the bytes in and out, and the provider's own cap flags named in the approved command (for example `--max-budget-usd`).
- The harness cannot confine the network of a real CLI. The offline fake never connects. A live stage relies on the approved destination and on recording the process tree's connections.
- The live mode needs a `LiveAuthorization` value that nothing in the crate can construct. Adding it, and a launcher for a real build, is a separate change that needs its own review and the owner's per-provider approval.

Run: `cargo test --locked -p apollo-service --test qualification_probe_offline`.
