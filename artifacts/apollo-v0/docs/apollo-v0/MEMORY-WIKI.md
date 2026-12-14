# Apollo v0 — memory and LLM Wiki

## 1. Three layers of memory

| Layer | Owner | Content | Size | Lifetime |
| --- | --- | --- | --- | --- |
| **Run context** | One run | Checkpoint, current evidence, scratch notes | Per run | Deleted after the run (evidence kept as artifacts) |
| **Agent memory** | One agent | Preferences, lessons, how-tos learned ("Codex: this repo uses pnpm") | Small. Capped at about 2 k tokens loaded per run. | Until edited or expired |
| **Project Wiki** | The project, maintained by the Manager | Shared facts with sources: decisions, glossary, entities, summaries, digests | Unbounded on disk. Only relevant excerpts are loaded. | Versioned forever |
| (User profile) | You | Language, tone, recurring preferences | Tiny | Editable in Settings |

Rules:

- **A fact goes into the Wiki when it has a source.** A habit or preference goes into agent memory.
- Agent memory is private to that agent unless the Manager promotes an item to the Wiki. The promotion leaves a receipt.
- Every item records where it came from: run, message or file revision.

## 2. Wiki format (readable without Apollo)

```
wiki/<project>/
  index.md            catalog: one line per topic, maintained by the Manager
  log.md              append-only change log (date, topic, revision, run)
  topics/<slug>.md    front matter: id, title, authored (managed|user), revision, sources[], updated
  sources/            pointers to immutable evidence snapshots (content hash)
```

Topics use Markdown with numbered citations `[n]` that resolve to `source@revision#line-range`.

## 3. The four Wiki operations

| Operation | Trigger | What happens |
| --- | --- | --- |
| **Ingest** | A run produces durable facts, or you attach a file and say "remember this", or a scheduled digest | The new source is snapshotted (hash). The Manager selects the affected topics (usually 1–5), stages changes with citations, and checks scope and revision. The single writer publishes a new revision and appends to `log.md` and `index.md`. A receipt appears in Chat. |
| **Query** | Any run | The retriever builds a pack within a token budget (default 3 k): catalog lines, BM25 hits (tantivy, accent-insensitive), optional embedding hits, sorted by relevance, freshness and authority. The run records the exact revisions it used. Good answers can be filed back as a new topic (ingest). |
| **Audit** (lint) | Weekly schedule, and on demand | Finds stale sources (source changed since cited), missing evidence, orphan topics, duplicates, contradictions between topics, broken links and oversized pages. Safe fixes are applied by the Manager as new revisions. Contradictions are kept as disagreements with both sources. An audit report shows what was fixed and what needs a decision. |
| **Restore** | You, or the Manager after a bad update | Creates a new revision that points back to the old one. Nothing is deleted. |

## 4. When you edit the Wiki yourself

- You can edit any topic in the Files/Knowledge editor (Markdown with live preview). Saving creates a revision authored by you. The topic becomes `authored: user` for the paragraphs you changed (tracked per section).
- **Notify Manager** is checked by default when you save. The Manager reviews your change against the sources, updates related topics, and tells you if something conflicts. It does not overwrite your text.
- **External edits** (VS Code, Obsidian…) are detected by a file watcher. They become user revisions and are queued for the next audit. If no audit runs within 24 h, the Manager reconciles them right away. So yes: periodic audits exist, and your edits are also picked up immediately.
- The Manager may edit user-authored paragraphs only through a T2 receipt within the project, and only for factual corrections with a source, keeping your wording where possible. Everything is restorable.

## 5. Multi-agent writes

- Child agents **propose** Wiki changes as part of their result. Only the Manager's aggregation step publishes them, through the single writer.
- Each topic has an optimistic revision check: a proposal based on revision r4 that meets r5 is rebased by the Manager or recorded as a disagreement.
- Wiki writes are cheap but not free. The Manager writes only durable facts, merges duplicates, and skips chatter. Audits keep the Wiki small and current.

## 6. Cost and performance

- The index is incremental and rebuildable from Markdown in seconds.
- Retrieval packs are cached per (task, revision set). Prompt prefixes are stable (instructions, catalog) so provider prompt caching can apply.
- Large files are summarized once per content hash. The summary is reused by every agent.

## 7. Scaling over years (100k+ topics, millions of sources)

A flat `index.md` and "load the catalog into the prompt" stop working once the Wiki holds a few thousand topics. The design therefore keeps **what the model sees** constant in size while **what is stored** grows.

| Layer | Grows with data? | Kept bounded by |
| --- | --- | --- |
| Prompt context per run | **No.** It stays under a fixed budget (default 3 k tokens Wiki + 2 k agent memory). | Hierarchical retrieval, re-ranking, budget cut-off |
| Catalog the model reads | **No.** Only the top two levels are loaded. | A tree of `index.md` files: project → area → cluster |
| Topics on disk | Yes (Markdown) | Audits merge duplicates and roll up old digests |
| Revisions | Yes | Delta storage, plus cold archive after N months |
| Raw evidence | Yes (largest) | Content-addressed dedupe, retention tiers, optional external archive |
| Search indexes | Yes, but rebuildable | tantivy segments, sqlite-vec vectors, both regenerable from Markdown |

**1. Hierarchical catalog instead of one index.** `wiki/<project>/index.md` lists *areas* (e.g. Menu, Finance, Branches, Decisions). Each area has its own `index.md` listing *clusters*, and each cluster lists topics. The Manager navigates top-down like a table of contents, loading at most ~60 lines per level. The audit splits an area automatically when it passes about 150 entries.

**2. Hybrid retrieval with a fixed budget.**
1. BM25 (tantivy, accent-insensitive Vietnamese folding) narrows candidates to about 200 chunks.
2. Optional vector search (sqlite-vec with a local embedding model, enabled automatically above about 2 k topics) adds semantic matches.
3. Graph expansion adds one hop of linked topics.
4. A cheap re-rank keeps the best chunks until the budget is reached.

Each run records the exact topic revisions it used, so answers stay reproducible.

**3. Roll-ups and time decay.** Recurring material (daily digests, meeting notes) is rolled up weekly → monthly → quarterly into summary topics with citations to the originals. The originals stay on disk and searchable, but stop competing for context. Freshness and authority (user-authored > verified > inferred) weight the ranking.

**4. Storage tiers.**
- *Hot:* the last 90 days and every current revision (SSD).
- *Warm:* older revisions stored as diffs.
- *Cold:* evidence snapshots older than the retention rule move to a compressed archive (zstd pack files, optionally a folder you choose, e.g. a NAS).

A "missing evidence" state already exists for archived or unavailable items.

**5. Budgets you can see.** Settings › Storage shows the Wiki size, evidence size, index size, and growth per month. You choose the retention period (default: keep revisions forever, keep raw snapshots 1 year, keep digests forever as roll-ups). The weekly audit reports growth and proposes cleanups. Cleanups are never deleted silently: they are archived first.

**6. Performance targets at scale** (reference profile: 100 k topics, 2 M chunks, 50 GB evidence):
- search p95 ≤ 80 ms;
- retrieval pack build ≤ 300 ms;
- full index rebuild ≤ 15 min in the background with the old index still serving;
- Wiki writes stay single-writer and append-only, so throughput does not degrade.

**7. Large inputs.** Files over about 20 MB, or more than 200 pages, are chunked and summarized hierarchically once (map-reduce). Agents read the summary tree first and open exact pages on demand.

## 8. Knowledge graph

The graph is a **view** over the Wiki, never a separate source of truth.

- **Nodes:** topics, sources, agents, decisions. **Edges:** `[[links]]`, citations, "updated by", "contradicts", "supersedes".
- **Stored** as an adjacency table in SQLite (`wiki_edges`), maintained by the single writer on every revision, so no rescan is needed.
- **Rendering:** WebGL (cosmos.gl, GPU force layout, handles hundreds of thousands of nodes) for the global view. Sigma.js/graphology is a fallback for older GPUs. Clusters are coloured by area, node size reflects importance (inbound links × freshness), and edges glow on hover.
- **Beyond Obsidian:**
  - semantic clusters labelled by the Manager;
  - a time slider that replays how knowledge grew;
  - an "evidence lens" that shows stale or disputed nodes in amber and red;
  - a focus mode with n-hop neighbourhood and path finding ("how is A related to B?");
  - agent overlays (what each agent touched);
  - click-through to the exact revision and citation.
- At scale the client never loads the whole graph. It loads the current area plus the top N nodes by importance and streams neighbours on demand (level of detail).
