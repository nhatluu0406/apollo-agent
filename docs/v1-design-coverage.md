# Apollo v1 design coverage

The [delivery plan](../PLAN.md) tracks implementation and release gates. This map traces the full [Claude handoff](../artifacts/apollo-v0.0.0/README.md), including its [screen map](../artifacts/apollo-v0.0.0/docs/apollo-v0/SCREENS.md), [nine frontend journeys](../artifacts/apollo-v0.0.0/design/README.md#journeys-about-5-minutes), [scenarios](../artifacts/apollo-v0.0.0/docs/apollo-v0/SCENARIOS.md), [component map](../artifacts/apollo-v0.0.0/skills/apollo-frontend/references/components.md) and [implementation skills](../artifacts/apollo-v0.0.0/skills/README.md). The [architecture review](v0-architecture-review.md) and [UX review](v0-design-review.md) retain the detailed findings. The [v1 contracts](../contracts/v1/) govern implemented behavior.

## Release scope and sequence

- The first accepted workflow is the headless, scoped Markdown comparison. The R1 preview requires Desktop Core and WF1, an independently checked report filed in Files after Writer and Reviewer steps on at least one qualified live adapter. The stable release requires all accepted profiles and provider capabilities. X1 uses Codex CLI, Antigravity (`agy`) and Claude Code. Gemini CLI remains a distinct candidate.
- The shared worker contract comes before the first CLI adapter. Prove one real Codex run through service and CLI, then build the desktop shell around completed Core contracts. The deterministic Core can support Desktop Core if Codex is waiting on a live prerequisite. Qualify `agy` and Claude Code individually before enabling their profiles in the native client. The plan defines the sequence.
- C5 owns cloud connections and their service, CLI and native acceptance. Each adapter enables after its own gate. OpenAI is the first cloud target. Gemini and DeepSeek are assigned to R6 for their own qualification. M1 records the Manager scope and binds its selected provider and destination. Provider fallback, parallel dispatch, automatic skill activation and remote publication each require further evidence.
- R2 delivers editable project Files and follow-ups beyond WF1 report filing. R3 delivers headless and native Knowledge, R4 delivers personal Files, and R5 delivers headless and native Schedules and notifications.
- The [binding product decisions](../PLAN.md#binding-product-decisions) define Files, shared Knowledge and private Agent Memory. The [release milestones](../PLAN.md#release-milestones) assign delivery increments before the [v1.0.0 stable gate](../PLAN.md#v100-stable-release-gate).

## Whole-product UX baseline

Accepted against `03fee94`. The reference verifier passed 477 checks and the reviewed synthetic layouts passed 208 cells across four widths, both themes and both languages. These checks establish layout and fixture evidence. Native Windows interaction, permissions and actual effects are qualified in the owning slices.

- Group qualified navigation under Work, Content and Team, with Settings in the footer. Use stable IDs in routes. Expose each route and its palette command when the corresponding capability passes. Use “Lịch chạy” for Schedules and review Vietnamese permission copy in D1.3b.
- Lead with the goal, verified outcome and next action. Place identifiers, digests and raw check codes in Details. Show one decision when judgment or authority is needed. Identify access scope, destination, material cost and effect separately. Name the requesting source when content triggers a decision. No permission option is preselected.
- Keep draft text on disconnect or an ambiguous reply. Mutations resume only through an explicit action under the applicable custody rules. A denied read clears protected content. Registering a new grant does not reopen content tied to a revoked grant.
- Keep Files and Knowledge in distinct search groups, with separate graphs using the same renderer and equivalent list views. Agent Memory is reachable under its own agent profile and excluded from global search and the palette.
- Reuse the responsive tokens and focus-return rules. At 720 CSS px, the sidebar is an icon rail, panels overlay and schedule events remain accessible through Agenda. Use a status label with its indicator. Confirm native focus, contrast and assistive technology behavior in each owning slice.

| Delivery boundary | Acceptance focus |
| --- | --- |
| D1.3, X1.5, C5.6, R1.0a | Exact results and revoked Activity, observed versus unknown readiness and usage, native credential entry, transfer approval, and restored schedules paused |
| F1, CV1 and FD1 | Conflict preserves both versions. Follow-up cites the user's exact revision. Read and write permissions are distinct. Draft remains available after runner loss |
| W1 and K1 | Keep a disputed revision unpublished. Hide topics with revoked evidence from new runs. Keep personal and project paths separate. Require fetch approval and skip unchanged input without a new revision or model call |
| S1, N1 and M1 | Keep Pause and Stop occurrence distinct. Return focus from the F8 drawer. Record expiry defaults without external effects. Present quota wait and handoff state only under qualified policy, with no duplicate effect |
| TC1, AM1, SK1 and MCP1 | Preserve private memory isolation. Require citations on promotion. Preserve recorded actual usage. Explain denied tool access and preserve global CLI configuration |
| L1, F1.4 and ST1 | Explain missing prerequisites and per-file promotion conflicts. Distinguish preview failures and preserve originals. Name restore effects and verify third-party notices |

The milestone owners resolve any missing service behavior before their native integration. The synthetic preview size is illustrative. Measure real format limits in F1.4. ST1.3 owns the density preference. Separate Simple mode and text-size controls remain open product options.

X1.5 and C5.6 qualify the redacted reads used by Agents and Cloud Settings. The first slice that needs a new decision kind must qualify the shared decision envelope and its older-client projection before the UI depends on it. N1.3 verifies that an answer or default is visible in the authorized receipt with its recorded time. M1.3 and L1 coordinate any durable waiting state with the run contract before introducing new user-visible states.

## Screen and workflow map

Routes are names from the HTML reference. The [desktop screen contract](desktop-screen-contract.md) assigns the v1.0.0 Desktop Core routes, fields, error states and exact IDs. Later screen contracts do the same for follow-on routes. Add or extend shared reads in the service and CLI before wiring a native consumer.

| Claude surface | Delivery owner and required evidence |
| --- | --- |
| `#/welcome` and project selection | D1 covers runner attach, explicit portable root, project/source discovery and a grants summary. C6.1 qualifies opening a user-selected project folder and registering Markdown sources under an explicit read grant. D1.2 uses that path and R1 verifies a first result from a clean standard-user profile. Full grant administration and Docker setup have their own scope decisions. |
| `#/home` | D1.2 owns the goal-first composer, scoped Markdown picker, runner state and recent exact results. Use shared read contracts for running work and decisions. S1 supplies truthful catch-up, X1 supplies team availability and usage. |
| `#/chat`, `#/chat/:taskId` | D1 owns single-goal submission, current attempt, one necessary decision, staged/verified/partial outcomes and report workspace. X1 owns `!` direct selection and its adapter error states. D1 owns scoped `@` selection. CV1 owns multi-turn follow-ups, attachments and the `#` workflow picker. M1 owns Manager planning and SK1 owns the `/` skill picker. |
| `#/tasks/:taskId` | D1 uses run snapshot, watch, Stop, retry and exact artefact/evidence operations, with typed missing and expired states. Show the outcome before details. M1 owns parent/child runs and routing receipts. A full DAG editor, estimated spend and reassignment controls are separate decisions. |
| `#/inbox`, `#/inbox/:id`, notifications | D1 uses one pending decision across Chat and Inbox, with a stable attempt/decision link, effective resource, action, destination and expiry. Verify answer conflicts and Focus/Back. N1 owns the drawer, quiet hours, digests and decision timing. Windows toasts depend on the portable compatibility decision. |
| `#/agents`, `#/agents/:id/:tab`, accounts | X1 defines profiles and adapter readiness, tested version, sign-in, usage and actual availability. Verify exact picks, scoped runs and independent evidence for Coder, Researcher and Reviewer. Build native cards and details after CLI gates. TC1 owns profile authoring and supported model parameters. SK1 and MCP1 own skill and tool configuration. AM1 owns private Agent Memory under Agents. |
| `#/usage` and usage badges | X1 owns admission limits, local reservation, reconciliation and actual vs estimated vs unknown usage. Verify cap, cancellation and missing telemetry in the service. X1.5 connects real values and reasons. DeepSeek prepaid balance and routing policies follow M1 and its provider choice. TC1.3 owns quota calibration and the full ledger UI. Forecasts require separate qualification. |
| `#/skills`, `#/skills/:id` | X1 records effective native capability and run-scoped configuration. SK1 defines metadata, provenance, revision pins and tested Off/Auto/Always/Block semantics. Verify any install or activation through CLI/service and record its receipt before enabling the full registry and `/` picker. |
| `#/mcp`, `#/mcp/:id` | MCP1 proves configured tool identity, effective data/destination policy, health and scoped invocation through service before enabling editable tool controls. |
| `#/files/:project/:path` and result workspace | D1 can read authorized pinned Markdown and exact report/evidence. F1 uses FD1 for project browsing, text/Markdown editing, conflict detection, external revisions, checked writes and exact history. Verify that follow-up uses the selected revision and stages a new output version. F1.4 covers Office/PDF per-format gates and optional OnlyOffice. K1 adds the personal collection, native document graph and agent-curated updates triggered by new evidence. |
| `#/knowledge/:project/:topic` and audit/graph tabs | W1 owns Knowledge, the shared LLM Wiki, using FD1 for scoped revisions, citations, conflict handling and restore. A run needs effective read grants for the topic and its cited source revisions. S1 can schedule audit after W1. W1.4 qualifies the Knowledge graph separately from the Files graph. Each graph retains a list alternative. AM1 owns Agent Memory separately. |
| `#/labs`, `#/labs/:id` | L1 follows the X1 containment and MCP1 tool-authority gates. Qualify Docker first for separate run or project environments, scoped execution, evaluation reports and safe cleanup before terminal/tests/diff/preview. Enable an alternative sandbox only after equivalent qualification. Qualify reviewed promotion separately from remote publication. |
| `#/schedules`, `#/schedules/:id`, Home catch-up | S1 owns standing grant, policy, occurrences, pause/resume, Run now, per-occurrence Stop, missed-run handling and exact links. Agenda is the first native view. S1.5 qualifies Month/Week views, dated tasks and supported quota observations. Confirm the exact interactions in its screen contract. Automatic Windows wake or sign-in start conflicts with the current portable baseline and would require a separate lifecycle decision. |
| `#/activity` | D1 owns durable Activity for every supported terminal state, including stopped/interrupted attempts and retained evidence. Provide keyboard links with exact run IDs, reconnect and pagination. Search works within the available scoped history. |
| `#/settings/:section` | D1 covers language, theme, local preferences, profile location, runner status and version diagnostics. X1 supplies CLI account readiness, C5 supplies cloud connections and R1 owns backup/restore and storage validation. ST1 owns Storage & privacy, retention, density and About notices. F1.4 owns Documents and the optional OnlyOffice add-on. Voice and channels remain open options. |
| `#/states` | Prototype fixture harness. Retain scenario coverage in test data and the design reference. |

## Desktop acceptance

- Carry forward the shell, semantic Light/Dark tokens, status text with icons, compact keyboard interaction and the shared composer, decision, result and workspace components where the qualified workflow uses them. Use one layout across features. Keep the composer and outcome visible, with orchestration, logs and cost in expandable details. Review the bundled font and asset licenses before transfer.
- D1.0 maps route, field, operation, stable identifier, loading/empty/error state and fixture or live gate after R0.1 records navigation scope. D1.0a qualifies the remaining Activity and pending-decision reads through CLI and service. C6.1 qualifies scoped provisioning from a fresh profile. D1.2 verifies first project setup, a fresh goal, one necessary decision, exact report/evidence reopening, service disconnect and reconnect, Stop and explicit retry. Activity, stale decision, scoped source picker and denied transfer copy are first-class cases.
- Native acceptance covers EN/VI operational text, locale-aware time, WebView2 Telex/VNI, keyboard and target-specific focus return, accessible names, contrast, reduced motion and an NVDA reading pass. Test Light/Dark at 720/1024/1180/1280 CSS px with direct links, reload and Back. Keep right-pane overlay and focus behavior usable in the compact layout. Palette and shortcuts expose only available actions. Each native milestone applies these criteria to its routes and the stable gate repeats them across all shipped routes.
- At D1.3, walk each in-scope journey in the Claude reference and the actual Desktop. Record user steps, approval prompts, exact reopen targets and recovery behavior. Require zero approvals after setup for the two-note path and one necessary decision for the one-note path. Explain any extra step by the authority or outcome it changes. Verify that focus, visual hierarchy and the next action remain clear in both themes. Any remaining regression in an in-scope journey needs a fix or explicit scope approval before Desktop acceptance.
- The delivered verifiers passed 477/477 in Node and 648/648 in a fresh headless Edge profile on this review. The browser matrix covers eight English width/theme combinations and Vietnamese Light at 1024 px. Its IME assertion uses a synthetic key event. The existing UX review documents why exact-run links, schedule effects, Wiki restore and resume need independent tests against the service and native WebView2.

## D2.1 workspace design baseline

[PLAN D2.1](../PLAN.md#d2-workspace-and-document-experience-design) accepts [v0.0.1](../artifacts/apollo-v0.0.1/README.md) as the active design baseline. The [original v0.0.0 handoff](../artifacts/apollo-v0.0.0/README.md) remains available as an archive. The revision carries forward the nine original journeys and adds the surfaces below. The design README maps them to their delivery gates and records the verification evidence.

| Revised surface | Gate |
| --- | --- |
| First-use workspace selection, missing-workspace recovery, Settings relocation and backup | FD1.1, R1.0a |
| Files > Wiki and Digest, project reports and documents, report origin | K1.1, K1.2, F1.3 |
| Exact-revision tabs beside Chat, citation highlight and return to Chat | F1.3 |
| URL opening in the system browser versus approved ingestion | K1.1 (OD-4), K1.2 |
| Separate Files and Knowledge graphs | K1.4, W1.4 |
| Knowledge scope and readers, private Agent Memory, cited promotion | W1.1, W1.3, AM1.1–AM1.3 |
| Inspectable audit, staged refresh and optimistic conflict recovery | FD1.1, FD1.2, W1.3 |
| Files Overview landing and Explorer (folder tree, breadcrumbs, sortable windowed list, scoped search, preview) over 1,000+ files | F1.3, FD1.1 |
| Managed-folder create, rename, move, Trash and restore with stable document IDs and revision links; read-only project sources | F1.2, FD1.1 |
| Workspace tab strip beside Chat with empty state, `+` picker, exact-revision citations and narrow-window return | F1.3 |

## WF1.2 reviewed report design additions

v0.0.1 has no screen for choosing the Writer and Reviewer. WF1.2 offline adds these deliberate extensions of the Home composer and the attempt view. The fixture scenes `fixture_report_*` and the native journey `wf12_reviewed_report_journey_through_home` verify them.

| Addition | Decision |
| --- | --- |
| Workflow choice | A two-button group, **Compare notes** (default) and **Reviewed report**, under the project field. The choice, both profiles and the report name stay in the draft across navigation and refusals |
| Writer and Reviewer | Two labelled native selects fed by `profiles_list`. Each option shows the name, adapter and readiness. An ineligible profile stays listed, disabled, with its reason: turned off, tools allowed, a cost limit needed (cloud), check first, or already the Writer |
| Report name | A text field for the new document in the project's Reports, checked as it is typed. A used name is cleared after an accepted send |
| Unavailable | Without `features.reviewed_report`, the choice shows why and offers **Use Compare notes**. Nothing is sent |
| Profiles | Send reads the list again before it creates the intent. Window focus also reads it again. A failed read offers **Read again**. An empty list names the CLI commands that add and check a profile |
| Attempt | A **Writer and Reviewer** card lists both steps with their states, the verdict and the saved revision, with **Open in Files** when Files is enabled. The report name is hidden with the goal after revocation. The Reviewer's verdict opens as JSON evidence lines |
| Cloud profiles | The composer sets no cost limit, so token-metered cloud profiles stay CLI-only until a spend control is designed |

## Remaining product decisions

R0.1 accepted the following Core and navigation baseline after the pre-Desktop Windows gate at `157cc44`. The entries below govern the R1 preview. The stable release gate follows R11 and qualifies v1.0.0 against the full accepted product scope.

| Area | R1 preview scope and gate |
| --- | --- |
| Desktop Core | Welcome and runner attachment, Home, Chat, Inbox, Activity, report and evidence views, and Settings. D1 qualifies these on the deterministic workflow. |
| Agents and usage | Require at least one live adapter for WF1. Codex CLI, Antigravity and Claude Code qualify individually. Agents, direct selection and usage follow X1.5. |
| Cloud | OpenAI is the first cloud option and its connection settings depend on C5.3 and C5.6. Gemini and DeepSeek have separate qualification in R6. |
| Wiki and schedules | Headless and native Knowledge land in R3. Schedules and Home catch-up land in R5. |
| Manager and Files | WF1 files a checked report as r1. Manager planning, editable Files and revision-aware follow-ups arrive in later increments. |
| Other surfaces | Advanced team configuration, Labs, Skills/MCP, voice and channels are follow-on work. Release navigation and the command palette expose qualified capabilities. |

The portable ZIP and accepted Core contracts govern D1. The [open options and superseded design](../PLAN.md#open-options-and-superseded-design) records remaining decisions and behavior replaced by the portable and run contracts.
