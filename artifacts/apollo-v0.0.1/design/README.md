# Apollo v0.0.1 — clickable design

Open `index.html` in Edge or Chrome. It runs offline with a local font and no network calls. Everything is a deterministic fixture: no model, CLI, Docker or file system is touched. The orange **Preview** tag next to the logo marks this. This revision forks [v0.0.0](../../apollo-v0.0.0/design/README.md); see the [package README](../README.md) for status, the change-to-gate map and evidence.

- **Language:** EN/VI button in the top bar (English default). **Theme:** sun/moon menu. **Search and commands:** Ctrl+K.
- **Design states:** `#/states` (also in the palette). Each card sets fixture data and opens a route. The *Workspace and documents (v0.0.1)* and *Files Explorer and workspace tabs (v0.0.1)* groups cover the new states.
- **Architecture and contracts:** [docs/apollo-v0](../../apollo-v0.0.0/docs/apollo-v0/README.md) in the original handoff; [PLAN](../../../PLAN.md) gates govern the revision.

## Retained journeys (about 5 minutes)

1. **Manager splits work.** Home → *Landing page from menu.docx…* → Send. Watch the plan run across Researcher, Coder (lab), Reviewer → reassigned to Writer, then a Wiki receipt and one verified result. The result now cites its sources inline as [1] and [2] and files its report under the project. Open outputs in the side panel (Ctrl+.). *Plan & runs* shows the DAG, receipts and spend.
2. **Direct to an agent + one T3 decision.** *!coder Fix the failing test…* → the push to GitHub asks you. Answer it in Chat or Inbox; both show the same record.
3. **Quota.** *Add dark mode* → Codex is out of quota, so the Manager reassigns to Antigravity. Check Usage & quotas.
4. **Outside the project.** *Compare revenue with a tax file…* → one question, read-only, this task only.
5. **Composer.** Type `!`, `@`, `/` or `#` for agents, files, skills and workflows. Use 📎 to attach. The mic button shows the recording state and a fixture transcript (local STT is planned).
6. **You edit, Manager is notified.** Files › Cà phê Lá Me › brand-guide.md or Knowledge › any topic → Edit → Save with *Notify Manager*.
7. **Calendar and downtime.** Home opens with *While you were away*. Schedules shows Week/Month/Agenda with agent lanes, quota-reset markers and overdue items; click an item to change its catch-up policy.
8. **Knowledge graph.** Knowledge › Knowledge graph: filter areas, replay growth, Evidence lens, Agent overlay, focus by hops, List view.
9. **Configure the team.** Agents › Coder › Skills (Off / Auto / Always / Block), MCP, Memory, Budget.

## New journeys

- **10. Choose the workspace.** `#/welcome` → Workspace step: keep the portable default or pick a folder, see the layout it creates, then Use. `#/welcome/recover` (or Settings › Storage › *Simulate missing workspace*) offers Retry, Locate, Restore from backup and Start new.
- **11. Find a report.** Files opens on *Project reports* first; each row shows project, revision and the originating task. The palette groups *Project reports · project*.
- **12. Check a citation and return to Chat.** After journey 1, click [1] or a source chip: the exact revision opens as a tab beside Chat with the cited span highlighted. *Open current* appears when a newer revision exists. Below 1024 px the panel fills the window and *Back to Chat* (or Escape) returns focus to the citation.
- **13. Wiki versus Knowledge.** Files › Wiki holds personal pages (Personal pill, source and pin). Knowledge holds shared project topics (Shared pill with the eligible agents). Each has its own graph: Files › Files graph and Knowledge › Knowledge graph.
- **14. Open versus save a URL.** A link in any document opens in your browser. Files › Wiki › *Add to Wiki…* detects the source, shows the approved destination and pin, and saves only on explicit confirmation. Unsupported sources say why.
- **15. Private Agent Memory.** Agents › Manager › Memory is private to that agent and shows the last load receipt. *Promote to Knowledge…* requires a topic and a citation.
- **16. Audit and conflict.** Knowledge › Audit expands each item with one action. Refresh stages a revision to Publish or Discard. Saving over a newer revision offers Keep both, Use my version or Keep current with no preselection.
- **17. Browse a large workspace.** Files › Overview → a pinned location, or Wiki › clippings in the tree. The list holds 640 files but renders only the visible rows. Sort by name, date or size; search this folder, or switch to everything. Select a row to preview it; Enter opens it. Digest › archive › 2025 › 11 shows search scoped to a deep folder.
- **18. Organise managed files.** In a Wiki folder, use New folder, Rename (F2), Move or Trash (Delete). Reusing a taken name shows an inline error with a suggestion; moving onto a taken name offers *Keep both*. Files › Trash restores to the original location. The preview keeps the same document ID, and an old link opens the moved document with a notice. A project's Source folder is read-only: actions explain that a read grant does not allow changes.
- **19. Tabs beside Chat.** Open the panel on a new chat to see the empty state, then `+` to pick files from the whole workspace. After journey 1, open two files and a citation: each tab keeps its document ID and exact revision, even if another file later takes the old path. With several tabs open, `+` stays visible beside the strip, and closing an inactive tab keeps the current tab and its highlighted citation. Switching or closing tabs leaves the conversation as it was. Below 1280 px, *Back to Chat* or Escape returns focus to the opener.

## Files

`index.html` · `assets/tokens.css` · `assets/app.css` (v0.0.1 block at the end) · `assets/i18n.js` (EN keys, VI dictionary, v0.0.1 block) · `assets/fixtures.js` · `assets/fixtures2.js` · `assets/fixtures-v001.js` (workspace, collections, reports, Wiki, citations, Files graph) · `assets/client.js` (mock API boundary with revisions, conflicts, ingestion, promotion and workspace actions) · `assets/ui.js` · `assets/views-work.js` (Chat and revision tabs) · `assets/views-content.js` (Files Overview and file view, Knowledge, Welcome, dialogs) · `assets/explorer.js` (Files Explorer, Trash, file operation dialogs, `+` picker and workspace tab strip) · `assets/views-team.js` · `assets/views-space.js` · `assets/views-time.js` · `assets/graph.js` (Files and Knowledge graphs) · `assets/events.js` · `assets/fonts/` (Be Vietnam Pro, OFL).

## Verify

```text
node design/verify-node.js                   # from artifacts/apollo-v0.0.1: client, routes in EN and VI, i18n coverage
node compare/run-verify.mjs both             # verify.html for v0.0.0 and v0.0.1 in headless Edge
```

`verify.html` runs the original 9 cells (720, 1024, 1180 and 1280 px in Light and Dark, plus Vietnamese at 1024) and adds report, citation, scope, conflict, ingestion, workspace, promotion, Explorer, file operation, authority and tab-strip steps.
