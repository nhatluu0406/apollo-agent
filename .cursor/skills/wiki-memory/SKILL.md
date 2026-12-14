---
name: wiki-memory
description: Design or implement Apollo v1 scoped Markdown Wiki, evidence-linked revisions, authored content, and memory retrieval.
---

# Apollo Wiki and memory

Use [the Wiki stage](../../../PLAN.md) and the reviewed [Claude Wiki proposal](../../../docs/v0-architecture-review.md#findings-from-the-full-architecture). Keep curated facts separate from task checkpoints and exact evidence.

- Publish through one writer using an expected base revision, on-disk identity/content check and complete source references. Reject cross-project access. Preserve user-authored content unless a specific decision permits its change.
- Link both sides of a receipt to immutable revisions. Restore a complete record as a new revision, including its source references and authorship.
- Retrieve relevant scoped revisions within a budget and record the exact revisions used. Qualify stale and missing evidence, disagreements and external edits before native integration.
- Choose authoritative storage and recovery before adding Git, graph, archival tiers or embeddings.
