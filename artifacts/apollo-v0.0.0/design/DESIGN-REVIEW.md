# Apollo v0 — frontend review against a premium commercial bar

Reviewed as a daily user, screen by screen, at 720/1024/1180/1280 px in Light, Dark and Vietnamese. **Score** = how close the clickable design is to a shipping premium product (Linear, Raycast, Claude Cowork class). The design is the reference for the production React app. The production app must still pass real WebView2, IME and screen-reader checks.

| Area | Score | What is premium already | What was fixed in this round | Remaining for production |
| --- | --- | --- | --- | --- |
| Visual system | 8.5/10 | Semantic tokens for Light and Dark, one type family with full Vietnamese, restrained colour with per-agent identity, 8 px rhythm | Settings link style, file-type icons, meter overflow | Motion spec (150–200 ms ease-out), illustration set for empty states |
| Information architecture | 8/10 | Chat-first, sidebar with labels, Configure group, Ctrl+K palette, one record per decision | Calendar inside Schedules; graph inside Knowledge; "While you were away" on Home | Usability test with 5 users; possibly merge Activity into Chat history |
| Composer | 8.5/10 | `!` `@` `/` `#` triggers with keyboard, attach, drag and drop, voice state, Enter/Shift+Enter, IME-safe | Task composer no longer shows an agent picker | Real file picker, paste image, transcript review sheet |
| Chat + side panel (Cowork parity) | 8/10 | Plan block, receipts, decisions inline, verified result with checks, cost and quota, artifacts open in panel | Crumbs no longer wrap; panel width 400/440 | Inline diff between artifact revisions, follow-up replans (designed in SCENARIOS §2) |
| Agents / Skills / MCP | 8/10 | Clear Off/Auto/Always/Block model, native skills reused and deduplicated, risk tiers explained in place | Card overflow on narrow widths | Bulk edit, skill install flow with T3 decision |
| Usage & quotas | 8/10 | Windows, prepaid balance, routing policy, per-agent budgets, ledger | Responsive card grid | Forecast line ("Codex runs out at 15:10 at this pace") |
| Schedules | 8.5/10 (new) | Week/Month/Agenda calendar, agent colour lanes and filters, quota-reset markers, now line, overdue and needs-reassignment states, event drawer with catch-up policy, new dated task | — | Drag to reschedule (dnd-kit), real date navigation |
| Downtime recovery | 9/10 (new) | One summary card with single actions, consistent count in the hero | Hero now counts catch-up items | Same summary to Telegram/Discord later |
| Knowledge graph | 8.5/10 (new) | Cluster halos and glow, importance sizing, hover neighbourhood, focus by hops, time-lapse replay, evidence lens with pulse, agent overlay, pan/zoom/keyboard, accessible list alternative | — | WebGL renderer (cosmos.gl) for 100k nodes, semantic cluster labels, path finding |
| Files and documents | 7.5/10 | Viewers for md/code/docx/xlsx/pptx/pdf, Markdown edit with live preview and Notify Manager, version history | File icon sizing | Real renderers (pdf.js, mammoth), OnlyOffice session, side-by-side revision diff |
| Accessibility | 8/10 | Visible focus, skip link, labelled controls (checked automatically), Esc returns focus, list alternative for the graph, reduced motion | Back buttons labelled | Screen-reader pass (NVDA), contrast audit of chart colours, real Tab-order run |
| Simplicity | 8/10 | Progressive disclosure, Manager decides inside projects | **Simple mode** (Settings › General) hides runs, events, ledgers and tiers | Default Simple mode on for new users? (product decision) |

**Verdict:** the design is at premium level for layout, visual system and core flows. The open items are mostly real integrations (renderers, WebGL, drag and drop) and validation (usability test, NVDA, WebView2), not redesign.
