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
| Files Overview stays a short landing page: project reports, recent changes, pinned locations and *Needs attention* audit items. It shows no document tree | `#/files` | F1.3 |
| Files Explorer: collapsible folder-only tree, breadcrumbs, the active folder as a sortable windowed list, scoped search (this folder or everything) and a preview pane that becomes a sheet below 1180 px. 1,444 fixture files; a 640-file folder renders about 24 rows | `#/files/<c>?dir=…&q=…&scope=…` | F1.3, FD1.1 |
| Managed-folder operations: new folder, rename, move, Trash and restore, with name-conflict suggestions and *Keep both*. Document IDs, revision links, citations and Files graph links survive rename and move, and an old link opens the moved document by ID. Exact revision links and tabs carry the document ID, so they keep their document when another document later takes the old path, while ordinary navigation opens the path's new occupant | Explorer, `#/files/trash` | F1.2, FD1.1 |
| Write authority comes from the managed workspace only. Project source folders show a one-line read-only cue and deny create, rename, move and delete with one alert naming the action and the reason, because a read grant never implies write. Fixed layout folders can't be renamed, moved or deleted | `#/files/<project>?dir=@source` | F1.2 |
| Workspace tab strip beside Chat: visible whenever the panel is open, with an empty state, a `+` file picker, independent document tabs, switch and close by mouse or keyboard, `+` kept outside the scrolling tab list, closing an inactive tab without leaving the current one, and citations opened at their exact revision. Chat keeps its draft, route and result in view | Chat panel, new chat | F1.3 |
| Navigation groups Work, Content and Team; palette separates *Files › Wiki*, *Project reports* and *Knowledge (shared)*, and never lists Agent Memory | Sidebar, Ctrl+K | D1 |

## Retained journeys

All nine v0.0.0 journeys remain, with the same routes and fixtures. The original browser verifier steps for journeys 1–3, the composer, editing, keyboard and offline behaviour run unchanged inside the revised `verify.html`. They pass in all 9 cells alongside the new steps. Journey 6 now starts from Files › project › brand-guide.md. Journey 8 adds the Files graph next to the Knowledge graph.

## States

`#/states` keeps every original card and adds two groups. *Workspace and documents (v0.0.1)* has 17 cards:

- workspace setup, denied folder, existing workspace and missing workspace;
- report, citation, Wiki and empty Wiki;
- ingestion, Files graph and Knowledge graph;
- hidden Knowledge and denied source file;
- Knowledge conflict and file conflict;
- Agent Memory and offline editing.

*Files Explorer and workspace tabs (v0.0.1)* has 10 cards: large windowed folder, deep folder search, read-only source folder, rename conflict, move, Trash and restore, moved link, empty panel, `+` picker, and two files plus a citation.

Empty, denied, offline and conflict states each have a card and a verifier route.

## Evidence

The comparison covers every width in PLAN (720, 1024, 1180 and 1280 CSS px), EN and VI, and Light and Dark themes.

| Check | v0.0.0 | v0.0.1 |
| --- | --- | --- |
| `node design/verify-node.js` (client, routes in EN and VI, i18n coverage) | 477/477 | 686/686, including path-reuse and inactive-tab-close regressions |
| `verify.html` in headless Edge, 9 cells, including Explorer, file operation, authority and tab-strip steps E1–E6 | 648/648 | 1547/1547 |
| Side-by-side captures: 24 scenes × 4 widths × 2 themes × 2 languages | — | 384 pairs, 0 with errors or overflow |
| Explorer and tab follow-up: the 14 changed or added scenes (Files Overview, citation, report, Wiki, large folder, deep search, read-only source, rename conflict, move, Trash, moved link, empty panel, picker, tabs) × 4 widths × 2 themes × 2 languages | — | 224 pairs, 0 with errors or overflow |
| Closeout re-capture of the 6 scenes changed by the identity, tab-strip and read-only fixes (read-only source, citation, moved link, empty panel, picker, tabs) × 4 widths × 2 themes × 2 languages | — | 96 pairs, 0 with errors or overflow |
| Rows in the DOM for a 640-file folder / for a search in a deep folder | — | about 24 of 640 / 9 matches, against 1,444 workspace files |
| English sentences left in the VI UI on 23 content routes (`compare/i18n-scan.mjs`) | fixture data only | the same fixture data only |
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
- The workspace tab strip is a `tablist`: Left/Right, Home/End move between tabs and Delete closes a document tab. `+` opens the picker, a combobox with arrow keys and Enter. Below 1280 px, *Back to Chat* and Escape close the panel and return focus to the element outside the panel that opened it, or to the panel toggle.
- The Explorer list is a `listbox` with `aria-setsize` and `aria-posinset` on each rendered row. Arrows, Home/End and PageUp/PageDown move the selection, Enter opens, F2 renames, Delete moves to Trash and Alt+Up (or Backspace) goes to the parent folder. Name and move dialogs return focus to their opener.

## Run

From this directory:

```text
node design/verify-node.js
node ../apollo-v0.0.0/design/verify-node.js
node compare/run-verify.mjs both [--json out.json]
node compare/journeys.mjs [--json out.json]
node compare/capture.mjs --out <dir> [--scenes a,b] [--widths 720,1024] [--themes light] [--langs vi]
node compare/i18n-scan.mjs both
node compare/check-refs.mjs
node compare/capture.mjs --serve      # then open the printed URL for the interactive side-by-side view
```

The tools need Microsoft Edge and Node 22 or later, with no packages. They serve `artifacts/` on 127.0.0.1 only and make no other network requests. Write full capture matrices to an ignored location such as `state/reports/`.

The [Personal Wiki fixtures](design/assets/fixtures-v001.js) are synthetic. Their structure (index page, per-source folders, source metadata, pins and section authorship) follows a read-only review of a local Markdown knowledge base. No content, scripts or credentials were copied.
