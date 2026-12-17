# Apollo v1 design coverage

The [delivery plan](../PLAN.md) tracks implementation and release gates. This map traces the full [Claude handoff](../artifacts/apollo-v0/README.md), including its [screen map](../artifacts/apollo-v0/docs/apollo-v0/SCREENS.md), [nine frontend journeys](../artifacts/apollo-v0/design/apollo-v0/README.md#journeys-about-5-minutes), [scenarios](../artifacts/apollo-v0/docs/apollo-v0/SCENARIOS.md), [component map](../artifacts/apollo-v0/skills/apollo-frontend/references/components.md) and [implementation skills](../artifacts/apollo-v0/skills/README.md). The [architecture review](v0-architecture-review.md) and [UX review](v0-design-review.md) retain the detailed findings. The [v1 contracts](../contracts/v1/) govern implemented behavior.

## Release scope and sequence

- The first accepted workflow is the headless, scoped Markdown comparison. The portable release also requires Desktop Core and three runnable CLI profiles with a real Agents screen. X1 uses Codex CLI, Antigravity (`agy`) and Claude Code. Gemini CLI remains a distinct candidate.
- The shared worker contract comes before the first CLI adapter. Prove one real Codex run through service and CLI, then build the desktop shell around completed Core contracts. The deterministic Core can support Desktop Core if Codex is waiting on a live prerequisite. Qualify `agy` and Claude Code individually before enabling their profiles in the native client. The plan defines the sequence.
- C5 owns cloud connections and their service, CLI and native acceptance. The portable release targets OpenAI alongside the three CLI agents. Gemini and DeepSeek follow after v1.0.0. Claude proposed DeepSeek for Manager and Writer. M1 records the later Manager scope and binds its selected provider and destination. Provider fallback, parallel dispatch, automatic skill activation and remote publication each require further evidence.
- Basic Wiki and schedules retain their planned headless slices. Native Knowledge and Schedules, and the F1 path for editable project Files and artifact revisions, are follow-on work. The screen map records their dependencies.

## Screen and workflow map

Routes are names from the HTML reference. D1.0 and later screen contracts assign production routes, fields, error states and exact IDs. Add or extend shared reads in the service and CLI before wiring a native consumer.

| Claude surface | Delivery owner and required evidence |
| --- | --- |
| `#/welcome` and project selection | D1 covers runner attach, explicit portable root, project/source discovery and a grants summary. C6.1 qualifies opening a user-selected project folder and registering Markdown sources under an explicit read grant. D1.2 uses that path and R1 verifies a first result from a clean standard-user profile. Full grant administration and Docker setup have their own scope decisions. |
| `#/home` | D1.2 owns the goal-first composer, scoped Markdown picker, runner state and recent exact results. Use shared read contracts for running work and decisions. S1 supplies truthful catch-up, X1 supplies team availability and usage. |
| `#/chat`, `#/chat/:taskId` | D1 owns single-goal submission, current attempt, one necessary decision, staged/verified/partial outcomes and report workspace. X1 owns `!` direct selection and its adapter error states. D1 owns scoped `@` selection. Multi-turn follow-ups and document attachments need the conversation and file revision contract in F1. Manager planning and `/` skill, `#` workflow suggestions require their respective capabilities. |
| `#/tasks/:taskId` | D1 uses run snapshot, watch, Stop, retry and exact artefact/evidence operations, with typed missing and expired states. Show the outcome before details. M1 owns parent/child runs and routing receipts. A full DAG editor, estimated spend and reassignment controls are separate decisions. |
| `#/inbox`, `#/inbox/:id`, notifications | D1 uses one pending decision across Chat and Inbox, with a stable attempt/decision link, effective resource, action, destination and expiry. Verify answer conflicts and Focus/Back. The drawer can show qualified local events. Quiet hours, digests and Windows toasts are follow-ons. |
| `#/agents`, `#/agents/:id/:tab`, accounts | X1 defines profiles and adapter readiness, tested version, sign-in, usage and actual availability. Verify exact picks, scoped runs and independent evidence for Coder, Researcher and Reviewer. Build native cards and details after CLI gates. Profile authoring, arbitrary model parameters, Skills/MCP and editable agent memory use later contracts. |
| `#/usage` and usage badges | X1 owns admission limits, local reservation, reconciliation and actual vs estimated vs unknown usage. Verify cap, cancellation and missing telemetry in the service. X1.5 connects real values and reasons. DeepSeek prepaid balance and routing policies follow M1 and its provider choice. Calibration and forecasts remain follow-ons. |
| `#/skills`, `#/skills/:id` | X1 records effective native capability and run-scoped configuration. A separate Skills slice needs metadata, provenance, revision pins and tested Off/Auto/Always/Block semantics. Verify any install or activation through CLI/service and record its receipt before enabling the full registry and `/` picker. |
| `#/mcp`, `#/mcp/:id` | Separate MCP slice. Prove configured tool identity, effective data/destination policy, health and scoped invocation through service before enabling editable tool controls. |
| `#/files/:project/:path` and result workspace | D1 can read authorized pinned Markdown and exact report/evidence. F1 owns project browsing, text/Markdown editing, conflict detection, external revisions, checked writes and exact history. Verify that follow-up uses the selected revision and stages a new output version. Office/PDF render and export are per-format gates, including isolated preview, and OnlyOffice is a separate add-on decision. |
| `#/knowledge/:project/:topic` and audit/graph tabs | W1 owns scoped ingest/query/audit/restore, exact topic revisions and citations, conflict handling and user-authored edits. S1 can schedule audit after W1. Graph, large-scale indexes, embedding search, archives and agent-private memory have separate gates. A graph must derive from recorded Wiki revisions and retain a list alternative. |
| `#/labs`, `#/labs/:id` | Separate Labs slice after the X1 containment boundary. Qualify Docker availability, isolated execution and safe cleanup before terminal/tests/diff/preview. Qualify reviewed promotion separately from remote publication. |
| `#/schedules`, `#/schedules/:id`, Home catch-up | S1 owns standing grant, policy, occurrences, pause/resume, Run now, per-occurrence Stop, missed-run handling and exact links. Agenda is the first native view. Dated one-off tasks, month/week grids, drag-to-reschedule and quota overlays require additional contracts. Automatic Windows wake or sign-in start conflicts with the current portable baseline and would require a separate lifecycle decision. |
| `#/activity` | D1 owns durable History for every supported terminal state, including stopped/interrupted attempts and retained evidence. Provide keyboard links with exact run IDs, reconnect and pagination. Search works within the available scoped history. |
| `#/settings/:section` | D1 covers language, theme, local preferences, profile location, runner status and version diagnostics. X1 supplies CLI account readiness, C5 supplies cloud connections and R1 owns backup/restore and storage validation. Document plugins, voice, channels and retention/archive controls require their feature gates. |
| `#/states` | Prototype fixture harness. Retain scenario coverage in test data and the design reference. |

## Desktop acceptance

- Carry forward the shell, semantic Light/Dark tokens, status text with icons, compact keyboard interaction and the shared composer, decision, result and workspace components where the qualified workflow uses them. Use one layout across features. Keep the composer and outcome visible, with orchestration, logs and cost in expandable details. Review the bundled font and asset licenses before transfer.
- D1.0 maps route, field, operation, stable identifier, loading/empty/error state and fixture or live gate after R0.1 records navigation scope. D1.0a qualifies the remaining History and pending-decision reads through CLI and service. C6.1 qualifies scoped provisioning from a fresh profile. D1.2 verifies first project setup, a fresh goal, one necessary decision, exact report/evidence reopening, service disconnect and reconnect, Stop and explicit retry. History, stale decision, scoped source picker and denied transfer copy are first-class cases.
- Native acceptance covers EN/VI operational text, locale-aware time, WebView2 Telex/VNI, keyboard and target-specific focus return, accessible names, contrast, reduced motion and an NVDA reading pass. Test Light/Dark at 720/1024/1180/1280 CSS px with direct links, reload and Back. Keep right-pane overlay and focus behavior usable in the compact layout. Palette and shortcuts expose only available actions.
- The delivered verifiers passed 477/477 in Node and 648/648 in a fresh headless Edge profile on this review. The browser matrix covers eight English width/theme combinations and Vietnamese Light at 1024 px. Its IME assertion uses a synthetic key event. The existing UX review documents why exact-run links, schedule effects, Wiki restore and resume need independent tests against the service and native WebView2.

## Remaining product decisions

R0.1 accepted the following v1.0.0 scope after the pre-Desktop Windows gate at `157cc44`. The screen map above retains the full design inventory. The entries below govern release navigation.

| Area | v1.0.0 scope and gate |
| --- | --- |
| Desktop Core | Welcome and runner attachment, Home, Chat, Inbox, History, report and evidence views, and Settings. D1 qualifies these on the deterministic workflow. |
| Agents and usage | Codex CLI, Antigravity and Claude Code qualify individually on the scoped comparison. Agents, direct selection and usage follow X1.5. Dedicated role workflows are follow-on work. |
| Cloud | OpenAI is the first and only selected v1.0.0 cloud provider. Cloud connection settings depend on C5.3 and C5.6. Gemini and DeepSeek are follow-on work. |
| Wiki and schedules | W1.1–W1.2 and S1.1–S1.3 remain headless release requirements. Native Knowledge, Schedules and Home catch-up are follow-on work. |
| Manager and Files | Manager, editable Files and revision-aware follow-ups are follow-on work. Keep the Core source picker and exact verified result views. |
| Other surfaces | Advanced team configuration, Labs, Skills/MCP, voice and channels are follow-on work. Release navigation and the command palette expose qualified capabilities. |

The portable ZIP and accepted Core contracts govern D1. Keep later design decisions in their owning slices.
