# Prototype → React component map

| Prototype (design/apollo-v0) | React component | Notes |
| --- | --- | --- |
| `side()` in ui.js | `<Sidebar>` | Labeled nav, Recent tasks, Configure group, mini mode (Ctrl+B) |
| `topbar()` | `<TopBar>` | Breadcrumbs, palette trigger, lab pill, usage pill, runner status, EN/VI, theme, notifications (F8) |
| `renderLayer()` palette | `<CommandPalette>` (cmdk) | Ctrl+K, grouped results |
| `composer()` | `<Composer>` | Attachments, voice recorder, agent and project pickers, trigger popover |
| `planBlock()` / `dag()` | `<PlanBlock>`, `<PlanGraph>` | Live step states, reassignment tag, lab tag |
| `decisionBlock()` | `<DecisionCard>` | Same component in Chat, Inbox and notifications |
| `resultBlock()` | `<ResultCard>` | Checks (details), artifacts, cost/quota footer |
| `workPanel()` | `<WorkspacePanel>` | Tabs: Plan, Files, Lab; docked ≥1280, overlay below |
| `viewer()` | `<FileViewer type>` | md (react-markdown), code (CodeMirror read-only), docx (mammoth HTML), xlsx (grid), pptx (thumbnails), pdf (pdf.js), html (sandboxed iframe) |
| Markdown edit (`md-edit`) | `<MarkdownEditor>` | CodeMirror 6 + live preview + "Notify Manager" |
| `meter()` | `<Meter>` | Thresholds 80 % warn / 100 % error |
| `st()` / `dot()` | `<StatusPill>`, `<StatusDot>` | Icon + colour + text, never colour alone |
| `av()` / `achip()` | `<AgentAvatar>`, `<AgentChip>` | Agent colour tokens `--a-*` |
| `awayPanel()` | `<AwaySummary>` | From the `schedules.away_summary` event |
| `vSchedulesCal()` | `<Calendar view="week|month|agenda">` | Agent lanes, quota marks, now line, drag to reschedule |
| `vGraph()` / `KG` | `<KnowledgeGraph>` | cosmos.gl, filters, focus hops, time slider, evidence lens, list fallback |
| Toasts | `<Toaster>` | `role=status`, 5 s |
