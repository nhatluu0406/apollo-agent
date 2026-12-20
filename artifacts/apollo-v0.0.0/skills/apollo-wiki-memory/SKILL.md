---
name: apollo-wiki-memory
description: Build Apollo's memory and LLM Wiki — agent memory, the source-backed Markdown Wiki as a local git repo, the single writer, revisions and receipts, hierarchical catalog, hybrid retrieval with a fixed token budget (tantivy BM25 + optional sqlite-vec), roll-ups and storage tiers for long-term scale, weekly audit (lint), external-edit detection, and the knowledge-graph edge table. Use this whenever the request touches remembering things, the Wiki, search over knowledge, citations, the knowledge graph, or "the Wiki is getting big/slow".
---

# Apollo Wiki and memory

Source of truth: `docs/apollo-v0/MEMORY-WIKI.md`. §7 (scale) and §8 (graph) matter most for design choices.

## Layers (keep them separate, because mixing them is how memory systems rot)

- **Run context:** checkpoint + evidence for one run. Deleted after the run.
- **Agent memory:** small, private preferences and lessons (≤ ~2 k tokens loaded). Markdown with front matter in `memory/<agent>/`.
- **Project Wiki:** shared facts *with sources*. `wiki/<project>/` is a **git repo**: one commit per revision, `index.md` tree, `log.md`, `topics/**.md`.

## Writing

- Only the core's Wiki writer commits. Agents *propose* changes in their results, and the Manager's aggregation step publishes them.
- Every revision: front matter `{id, title, authored: managed|user, revision, sources[], updated}`. Citations `[n]` resolve to `source@revision#Lx-Ly`.
- Optimistic revision check: a proposal based on r4 that meets r5 is rebased or recorded as a disagreement. Never overwrite a disagreement silently.
- User edits (in-app or external, detected by `notify`) become `authored: user` sections. The Manager may only make sourced factual corrections to them, with a receipt.
- Each write also updates `wiki_edges` (links, citations, contradicts, supersedes, updated-by) for the graph.

## Retrieval with a fixed budget (why: context must not grow with the Wiki)

1. Walk the hierarchical catalog top-down (≤ ~60 lines per level).
2. BM25 in tantivy with a Vietnamese accent-folding filter → ~200 chunks.
3. Optional vectors (sqlite-vec + local embeddings, auto-enabled above ~2 k topics).
4. One-hop graph expansion.
5. Re-rank, then cut at the budget (default 3 k tokens).

Record the exact revisions used in the run. Cache packs per (task, revision set).

## Scale and upkeep

- Split an area's `index.md` when it passes ~150 entries.
- Roll up recurring material weekly → monthly → quarterly. The originals stay searchable but out of context.
- Storage tiers: hot (≤ 90 days + current), warm (diffs), cold (zstd packs, optional external folder). Archive before delete, always.
- The weekly audit finds and fixes stale sources, missing evidence, orphans, duplicates, broken links and oversized pages, and keeps contradictions as disagreements. It reports growth.
- Targets at 100 k topics: search p95 ≤ 80 ms, pack ≤ 300 ms, full reindex ≤ 15 min in the background.

## Done when

Single-writer tests (concurrent proposals), restore-as-new-revision, an external-edit round trip, the audit report, retrieval staying within budget on a 100 k-topic synthetic corpus, and the graph edges matching the Markdown links.
