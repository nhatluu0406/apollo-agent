---
name: agent-adapter
description: Evaluate or implement an Apollo v1 provider adapter, including capability detection, normalized events, cancellation, and fixture qualification.
---

# Apollo provider adapter

Read [Core ownership](../../../docs/core-architecture.md) and use the adapter details in [Claude's orchestration proposal](../../../artifacts/apollo-v0.0.0/docs/apollo-v0/ORCHESTRATION.md#2-adapters) as design input. Start with one deterministic adapter and qualify one live provider separately.

- Normalize detection, capabilities, normalized events, usage estimates and outcomes. Record the exact adapter version and unknown capabilities.
- Keep configuration and credentials scoped to the run. Qualify which native tools the host can control and verify cancellation and process-tree cleanup on Windows.
- Treat authorization questions as durable decisions. A watchdog can report a stalled interaction.
- Start with replayable transcripts and synthetic inputs. C5 requires an approved structured-output provider with verifiably disabled native tools and skill activation. Any adapter requiring host tools waits for containment qualification. Add a sidecar when isolation or SDK needs justify the boundary.
