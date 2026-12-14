---
name: labs-docker
description: Review or implement later Apollo v1 Windows Lab isolation, supervised execution, staged promotion, and qualification.
---

# Apollo Labs

Use [the optional execution stage](../../../PLAN.md) and the [runtime review](../../../docs/v0-architecture-review.md#runtime-and-integration-review). Add Labs only as a qualified capability.

- Decide input ownership and choose which files the Lab can read or write. Qualify host adapter restrictions and container containment independently.
- Keep credentials outside the Lab unless an explicit integration grants scoped access. Use non-privileged containers with scoped networking and no host container-engine socket. Require resource bounds and test cleanup of Apollo-owned processes, volumes and containers after Windows restart.
- Return selected outputs as evidence with provenance. Stage reviewed diffs and check the target identity and current grant before promotion.
- Test containment, cancellation, restart and recovery using synthetic content within the authorized Lab configuration.
