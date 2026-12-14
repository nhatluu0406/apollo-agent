---
name: orchestrator
description: Design Apollo v1 workflow selection, Manager coordination, run guards, decisions, and verified outcomes.
---

# Apollo orchestrator

Read [the current implementation gate](../../../PLAN.md) and [Core architecture](../../../docs/core-architecture.md). Core runs one deterministic workflow. When the Manager is introduced, it proposes work within the scope validated and enforced by the runtime.

- Routine grants allow one submission and zero decisions. Ask once when an indispensable input or authority changes the outcome and persist the exact decision.
- Keep task, attempt and future child identity distinct. Explicit retry follows reconciliation. Stop preserves settled partial evidence.
- Verify outcomes independently of generated claims and keep the details linked to the exact attempt.
- Add delegation only after a qualified worker boundary. Bound concurrency, cost and deadline. Re-check grant and data destination before reassignment.
