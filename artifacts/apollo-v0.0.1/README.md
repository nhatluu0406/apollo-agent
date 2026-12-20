# Apollo v0.0.1 — workspace and documents design revision

**Status: D2.1 candidate.** [v0.0.0](../apollo-v0.0.0/README.md), the original Claude handoff, remains the active design baseline until the owner accepts D2.1. This package forks its clickable HTML and keeps the accepted product scope. Behaviour still comes from the accepted contracts and [PLAN](../../PLAN.md) gates, not from this prototype.

- [design/](design/README.md): the clickable prototype and its fixture verifiers, with the retained and new journeys.
- [compare/](compare/): side-by-side tooling that loads both designs in headless Edge.
- [evidence/](evidence/): curated side-by-side captures (v0.0.0 on the left, v0.0.1 on the right).

## What changed and which gate owns it

| Change | Where in the prototype | Gate |
| --- | --- | --- |
| First-use workspace step: portable default `data/workspace/` or a chosen folder, write checks, layout preview, denied and existing-workspace states | `#/welcome` | FD1.1 |
| Missing-workspace recovery: Retry, Locate, Restore from backup and Start new, with nothing deleted | `#/welcome/recover`; Settings › Storage | FD1.1, R1.0a |
| Settings › Storage workspace card: location, backup, Relocate and Back up now | `#/settings/storage` | FD1.1, R1.0a |
| Files organised as Personal (Wiki, Digest) and Projects; Project reports first on the Files entry | `#/files`, `#/files/wiki`, `#/files/<project>` | K1.1, K1.2, F1.3 |
| Run reports filed under `files/projects/<p>/reports/` with revision and originating task | Chat result → report artifact; file view *From task* | F1.3 |
| Inline citations [n] and source chips open the exact revision as a tab beside Chat, highlight the cited span and offer *Open current* | `#/chat/<task>?tab=<collection>:<path>@<rev>` | F1.3 |
| Narrow-window return: the panel fills the window below 1024 px, with *Back to Chat* and Escape returning focus to the citation | Chat panel | F1.3 |
| External links open in the system browser; *Add to Wiki…* detects the source, shows the approved destination, pin and request limit, and saves only on confirmation | Any document; Files › Wiki | K1.1 (OD-4), K1.2 |
| Separate Files graph (documents and source files, no agent overlay) and Knowledge graph, cross-linked | `#/files?tab=graph`, `#/knowledge/<p>?tab=graph` | K1.4, W1.4 |
| Scope pills: Personal (Wiki), Shared (Knowledge, with eligible readers), Private (Agent Memory); topics hidden after a revoked grant | Files, Knowledge, Agents › Memory | W1.1, W1.3, AM1.1 |
| Private Agent Memory with item kind, revision and last-load receipt; *Promote to Knowledge…* requires a topic and a citation | `#/agents/<a>/memory` | AM1.1–AM1.3 |
| Inspectable audit items with one action each; Refresh stages a revision to Publish or Discard | `#/knowledge/<p>?tab=audit` | W1.3 |
| Optimistic conflict on save: Keep both, Use my version or Keep current, equal weight and no preselection | Files and Knowledge editors | FD1.1, FD1.2, W1.3 |
| Navigation groups Work, Content and Team; palette separates *Files › Wiki*, *Project reports* and *Knowledge (shared)*, and never lists Agent Memory | Sidebar, Ctrl+K | D1 |

## Retained journeys

All nine v0.0.0 journeys remain, with the same routes and fixtures. The original browser verifier steps for journeys 1–3, the composer, editing, keyboard and offline behaviour run unchanged inside the revised `verify.html`. They pass in all 9 cells alongside the new steps. Journey 6 now starts from Files › project › brand-guide.md. Journey 8 adds the Files graph next to the Knowledge graph.

## States

`#/states` keeps every original card and adds the *Workspace and documents (v0.0.1)* group, which has 17 cards:

- workspace setup, denied folder, existing workspace and missing workspace;
- report, citation, Wiki and empty Wiki;
- ingestion, Files graph and Knowledge graph;
- hidden Knowledge and denied source file;
- Knowledge conflict and file conflict;
- Agent Memory and offline editing.

Empty, denied, offline and conflict states each have a card and a verifier route.

## Evidence

The comparison covers every width in PLAN (720, 1024, 1180 and 1280 CSS px), EN and VI, and Light and Dark themes.

| Check | v0.0.0 | v0.0.1 |
| --- | --- | --- |
| `node design/verify-node.js` (client, routes in EN and VI, i18n coverage) | 477/477 | 631/631 |
| `verify.html` in headless Edge, 9 cells | 648/648 | 959/959 |
| Side-by-side captures: 24 scenes × 4 widths × 2 themes × 2 languages | — | 384 pairs, 0 with errors or overflow |
| English sentences left in the VI UI on 19 content routes (`compare/i18n-scan.mjs`) | fixture data only | the same fixture data only |
| Repository references (`compare/check-refs.mjs`) | — | 0 broken links, 0 references to the retired pre-archive handoff path |

### The three journeys this revision makes easier

These are measured by `compare/journeys.mjs` with real CDP input at 720, 1024 and 1280 px. The results are identical at each width unless noted.

| Journey | v0.0.0 | v0.0.1 |
| --- | --- | --- |
| **Find a report.** Reports visible on the Files entry | 1, from 1 project | 4, from 3 projects |
| Report opens with its originating task | no | yes |
| Palette results for "report" | 2 | 5, grouped by project |
| **Check a citation and return to Chat.** Inline citations in the result | 0 | 2 |
| Cited passage highlighted, deep link restores the tab | no | yes |
| Focus after Escape | 720/1024: `panel-toggle`; 1280: the opener | the citation that opened it, at every width |
| **Wiki versus Knowledge.** Personal Wiki destination | none | Files › Wiki |
| Scope shown on Knowledge, with eligible readers named | no | yes |
| Graphs | 1 | 2 (Files, Knowledge) |
| Palette groups | "Knowledge" | "Files › Wiki" and "Knowledge (shared) · project" |

### Keyboard and focus

- Tab order follows the grouped navigation: Home, Chat, Inbox, Schedules, Activity, then Files. Alt+1…9 keep the original shortcuts.
- Ctrl+K focuses the palette, and Escape returns focus to the search button, in both designs.
- The Add to Wiki dialog focuses the URL field and keeps focus inside the dialog over 12 Tabs. Escape returns focus to *Add to Wiki…*.
- The conflict block takes focus on its heading.
- Revision tabs are closable buttons. Escape inside the panel returns focus to the opener; below 1280 px it also closes the panel.

## Run

From this directory:

```text
node design/verify-node.js
node ../apollo-v0.0.0/design/apollo-v0/verify-node.js
node compare/run-verify.mjs both [--json out.json]
node compare/journeys.mjs [--json out.json]
node compare/capture.mjs --out <dir> [--scenes a,b] [--widths 720,1024] [--themes light] [--langs vi]
node compare/i18n-scan.mjs both
node compare/check-refs.mjs
node compare/capture.mjs --serve      # then open the printed URL for the interactive side-by-side view
```

The tools need Microsoft Edge and Node 22 or later, with no packages. They serve `artifacts/` on 127.0.0.1 only and make no other network requests. Write full capture matrices to an ignored location such as `state/reports/`.

The [Personal Wiki fixtures](design/assets/fixtures-v001.js) are synthetic. Their structure (index page, per-source folders, source metadata, pins and section authorship) follows a read-only review of a local Markdown knowledge base. No content, scripts or credentials were copied.
