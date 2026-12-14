# Apollo v0 — clickable design

Open `index.html` in Edge or Chrome. It runs offline with a local font and no network calls. Everything is a deterministic fixture: no model, CLI, Docker or file system is touched. The orange **Preview** tag next to the logo marks this.

- **Language:** EN/VI button in the top bar (English default). **Theme:** sun/moon menu. **Search and commands:** Ctrl+K.
- **Design states:** `#/states` (also in the palette). Each card sets fixture data and opens a route.
- **Architecture and contracts:** [docs/apollo-v0](../../docs/apollo-v0/README.md).

## Journeys (about 5 minutes)

1. **Manager splits work.** Home → *Landing page from menu.docx…* → Send. Watch the plan run across Researcher, Coder (lab), Reviewer → reassigned to Writer, then a Wiki receipt and one verified result. Open outputs in the side panel (Ctrl+.). *Plan & runs* shows the DAG, receipts and spend.
2. **Direct to an agent + one T3 decision.** *!coder Fix the failing test…* → the push to GitHub asks you. Answer it in Chat or Inbox; both show the same record.
3. **Quota.** *Add dark mode* → Codex is out of quota, so the Manager reassigns to Antigravity. Check Usage & quotas.
4. **Outside the project.** *Compare revenue with a tax file…* → one question, read-only, this task only.
5. **Composer.** Type `!`, `@`, `/` or `#` for agents, files, skills and workflows. Use 📎 to attach. The mic button shows the recording state and a fixture transcript (local STT is planned).
6. **You edit, Manager is notified.** Files › brand-guide.md or Knowledge › any topic → Edit → Save with *Notify Manager*.
7. **Calendar and downtime.** Home opens with *While you were away* (the laptop was off over the weekend). Schedules shows Week/Month/Agenda with agent lanes, quota-reset markers and overdue items; click an item to change its catch-up policy.
8. **Knowledge graph.** Knowledge › Knowledge graph: filter areas, replay growth, Evidence lens, Agent overlay, focus by hops, List view.
9. **Configure the team.** Agents › Coder › Skills (Off / Auto / Always / Block, native CLI skills reused), MCP, Memory, Budget. Skills and MCP servers have their own screens.

## Files

`index.html` · `assets/tokens.css` (design tokens, Light/Dark) · `assets/app.css` (components and layout) · `assets/i18n.js` (EN keys, VI dictionary) · `assets/fixtures.js` · `assets/fixtures2.js` (calendar, catch-up, graph) · `assets/client.js` (mock API boundary) · `assets/ui.js` (shell, router, composer, viewers, overlays) · `assets/views-work.js` · `assets/views-team.js` · `assets/views-space.js` · `assets/views-time.js` (calendar, catch-up) · `assets/graph.js` (knowledge graph) · `assets/events.js` · `assets/fonts/` (Be Vietnam Pro, OFL).

## Verify

```text
node design/apollo-v0/verify-node.js                         # client journeys, every route in EN and VI, i18n coverage
cd design/apollo-v0 && python -m http.server 8000             # then open http://localhost:8000/verify.html
```

`verify.html` (latest run 648/648) runs 9 cells: 720, 1024, 1180 and 1280 px in Light and Dark, plus Vietnamese at 1024. It checks routes for overflow and accessible names, journeys 1–3, the composer, editing, keyboard and offline behaviour. Scaled visual captures are in `screenshots/`. Premium-bar review: [DESIGN-REVIEW.md](DESIGN-REVIEW.md).
