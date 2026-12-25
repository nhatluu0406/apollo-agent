# Desktop screen contract (D1.0)

Status: accepted for the deterministic Desktop Core slice defined by [R0.1](v1-design-coverage.md#remaining-product-decisions). This contract covers runner attachment and the first grant on Home, Chat, Inbox, Activity, report and evidence views, and Settings. It maps each route to fields, operations, ownership, states and journeys. The [gap register](#gap-register) assigns the remaining service and bridge contracts.

Sources: [PLAN D1](../PLAN.md#d1-desktop-core), [STACK](../STACK.md), the [design coverage map](v1-design-coverage.md#screen-and-workflow-map), the [API/CLI](../contracts/v1/api-cli.md), [run](../contracts/v1/runs.md), [outcome](../contracts/v1/outcomes.md) and [bootstrap](../contracts/v1/runtime-bootstrap.md) contracts, the [execution contract](../contracts/v1/execution.md) where it affects visibility, the [Claude handoff](../artifacts/apollo-v0.0.0/docs/apollo-v0/SCREENS.md) and the [UX review](v0-design-review.md).

Out of scope: Desktop code, service or CLI additions, bridge command names, native verification and live provider qualification. D1.0a, D1.1, D1.2 and D1.3 own those.

## 1. Ownership and rules

| Concern | Owner | Rule |
| --- | --- | --- |
| Presentation state: route, selection, draft text, open panels, scroll, theme, language, focus | Renderer | Lives in the URL when it identifies a resource, otherwise in memory. Preferences persist in WebView2 storage beneath the profile `webview/` root. No policy or evidence lives here. |
| Discovery, TLS pinning, bearer, rediscovery, idempotency-key custody for in-flight intents, native dialogs, launcher and runner lifecycle, the Tauri capability allowlist | Rust bridge (D1.1) | The WebView never sees the bearer token, certificate, discovery file or absolute data path beyond what Settings displays. The bridge replays nothing automatically. It exposes typed, schema-validated results from the [shared client](../crates/client/src). |
| Grants, admission, run state, decisions, Stop/retry eligibility, outcome, reports, evidence, retention | Service | Authoritative. The renderer never derives permission or outcome. It shows the service answer and its typed error code. |
| Policy text shown to the user | Renderer catalog | Keyed by contract codes. For an unknown reason, show the authoritative state and its code. |

Every operation below names its contract row. Operation names are the HTTP/CLI names in [api-cli.md](../contracts/v1/api-cli.md#operations). Bridge command names belong to D1.1.

### Identifiers

| ID | Source | Use |
| --- | --- | --- |
| `project_id`, `source_id` | `OpaqueId`, owner-chosen at registration | Picker values and grant summary. Not shown as the primary label. Use folder and file names with the ID in a details line. |
| `task_id` | Admission | Groups attempts. Displayed in details and copied with the run link. Never a route key, because the service reads by run. |
| `run_id` | Admission | Route key for Chat, run details, report and evidence. One attempt. |
| `attempt_number`, `parent_run_id` | Snapshot | "Attempt 2 of this goal, retry of attempt 1" and the attempt chain. |
| `decision_id` | Snapshot decision | Inbox key together with `run_id`. |
| `ref_id`, `sha256` | Outcome refs | Report and evidence links. Show the short digest (first 12 hex) with copy. |
| `cursor_seq` | Snapshot, events | Bridge-owned resume cursor. Never user-visible. |

### Route and link grammar

Hash routes keep reload, direct entry and Back independent of the WebView2 file origin. Every link below opens from a cold start after attach and resolves from the URL plus service reads alone.

| Route | Resolves | Notes |
| --- | --- | --- |
| `#/welcome` | Attach, profile and first project | Shown when attach fails or the profile has no active project. Never shown over valid state. |
| `#/home` | Composer, needs-you, running, recent | Default route. |
| `#/chat` | New goal view, composer only | Same composer as Home. |
| `#/chat/:runId` | One attempt | Replaces the prototype `#/chat/:taskId` because the service addresses attempts by run ID. |
| `#/runs/:runId` | Exact attempt details | Replaces the prototype `#/tasks/:taskId` for v1. The Manager DAG remains follow-on. |
| `#/runs/:runId/report/:refId` | One report | Immutable view. |
| `#/runs/:runId/evidence/:refId?line=N` | One evidence snapshot or check input | `line` highlights a citation line. |
| `#/inbox` | Pending decisions | |
| `#/inbox/:runId/:decisionId` | One decision | Replaces the prototype `#/inbox/:id` because the answer operation is run-scoped. |
| `#/activity` | Activity: all attempts | Uses the v0.0.1 name, pulse icon and route. `state` filters by group and `q` searches the loaded rows. The surface id on the bridge stays `history`. Schedule and decision activity join at their integration gates |
| `#/settings/:section` | `general`, `runner`, `projects`, `about` | `agents` and `cloud` sections are hidden until their gates open. |

An unknown route or ID shows a typed "Not found" with Home and Activity links. A malformed ID is `invalid_request` from the service, shown the same way. A valid-looking ID the service does not know is `not_found`. Neither reveals whether the object exists in another profile.

## 2. Navigation

Visible navigation and the command palette expose only entries whose gate has passed. A hidden entry is absent from both and from the Settings sections, not disabled.

| Entry | Route | Visible in Desktop Core | Gate |
| --- | --- | --- | --- |
| Home | `#/home` | Yes | D1.2 |
| Chat | `#/chat` (opens the latest active attempt when one exists) | Yes | D1.2 |
| Inbox, with pending count badge | `#/inbox` | Yes | D1.0a, D1.2 |
| Activity | `#/activity` | Yes | D1.0a, D1.2 |
| Settings | `#/settings/general` | Yes | D1.2 |
| Welcome | `#/welcome` (retired in D2.4a: opens Home) | No | D1.1, D2.4a |
| Agents, direct `!` selection, usage badges and Usage | `#/agents`, `#/usage` | No | X1.5 |
| Settings, Agents and accounts, and Cloud connection | `#/settings/agents`, `#/settings/cloud` | No | X1.5, C5.3 and C5.6 |
| Plan DAG, Manager receipts, `/` skills, `#` workflows | none | No | M1 and its slices |
| Files and editable revisions, `@` file attachments beyond the source picker | none | No | F1 |
| Knowledge, Schedules, catch-up, quiet hours, toasts | none | No | W1, S1 follow-on |
| Skills, MCP, Labs | none | No | Separate slices |
| `#/states` fixture harness | none | No | Test data only |

Sidebar layout (D2.3): the New goal button, the **Work** group with the visible entries above except Settings, the **Recent** group, and Settings in the footer. Recent lists up to six attempts from the authorized Home summaries (Needs you, Running, Recent results), newest admitted first, each linking to `#/chat/:runId`. It has no query of its own, shows the hidden-goal sentence for a revoked label, is absent when empty and is hidden in the icon rail. A running attempt count marks Chat. The top bar carries the sidebar toggle, the runner state, a search field that opens the palette (an icon button named "Search or run a command" below 1180 CSS px), language and theme.

Keys: Alt+1…9 open the visible numbered destinations in sidebar order (Home, Chat, Inbox, Activity today). A key beyond the last visible entry does nothing, and Settings has no number. Ctrl+N focuses the composer on `#/chat` and keeps the draft. Ctrl+B toggles the sidebar and Ctrl+K the palette. None of them act while the palette or a dialog is open, while IME composition is active, or on Welcome. Ctrl+N does not act inside a text field.

Command palette (Ctrl+K) lists navigation entries above, "New goal", "Stop current run" and "Retry last attempt" when eligible, language, theme, and "Copy link to this run". Each action is present only when the service state permits it. The palette also searches Activity rows loaded in memory. Notification drawer (F8) is not built. Inbox badge and the Home needs-you section carry the count.

## 3. Shared states

One vocabulary applies to every route. Each state has a stable `data-state` value used by tests.

| State | Trigger | Presentation | Recovery |
| --- | --- | --- | --- |
| `loading` | Read in flight beyond 150 ms | Skeleton of the final layout. Composer stays enabled when it can be used. | None needed. |
| `empty` | Valid read with no rows | Plain statement and the one next action. | The action. |
| `disconnected` | TCP failure, TLS pin failure, `service_unavailable`, `service_draining`, `instance_mismatch`, transport interruption | Top banner "Apollo runner is not responding." Last-known data stays visible and marked as last seen at the time shown. Mutations are disabled. In-flight mutation shows "Unknown whether this was sent." | Bridge performs one bounded rediscovery per failure. Then "Reconnect" and "Open Settings, Runner". No automatic resend. |
| `incompatible` | `protocol_major_incompatible`, `protocol_minor_unsupported`, newer `schema_version`, profile ID mismatch | Blocking panel with desktop, runner and protocol versions. No mutation, no stale data. | "Start the matching runner" when launcher-managed, "Copy diagnostics". |
| `denied` | `403 grant_revoked`, `scope_escape`, `destination_not_approved` (1.1) | Names the missing authority using currently authorized metadata. Clear affected cached content on denial. | Link to Settings, Projects to review grants. A new grant is a new owner action. |
| `stale` | `stale_attempt`, `decision_conflict`, `decision_closed`, `cursor_expired`, `invalid_cursor`, newer attempt exists, `already_terminal` | Shows the recorded truth (current attempt, recorded answer, terminal snapshot). The attempted action is explained, not repeated. | Snapshot refetch and watch from the new cursor. |
| `recovering` | Reconnect in progress, watch resume | Inline "Catching up" with the last applied step. Not shown as success. | Clears when snapshot and cursor are consistent. |
| `profile_error` | `profile_locked`, `profile_acl_unsafe`, `profile_path_reparse_point`, `profile_owner_mismatch`, `profile_identity_missing`, invalid explicit root | Blocking panel with the typed code and one safe next step. The desktop never selects a different profile on its own. | Owner fixes the cause and retries attach. |

Error code to state mapping uses [HTTP errors](../contracts/v1/api-cli.md#http-errors) and [the execution rejection table](../contracts/v1/execution.md#23-typed-rejection-mapping-http-run-outcome-and-cli-exit-codes). `evidence_unavailable` (410) is its own stable state, `unavailable`: "Metadata is retained but the bytes are not available." It offers copy of the digest and no fallback to current source bytes.

`401 invalid_credential` is a runner attachment failure. Follow the shared client's bounded rediscovery rules and show Reconnect if authentication still fails. Reserve project grant copy for a project or source authorization failure.

### Run state and outcome vocabulary

Every run shows state text with an icon, never colour alone.

| Service state or outcome | Headline | Next action |
| --- | --- | --- |
| `queued`, `running` | Working | Stop |
| `waiting_for_input` | Needs your decision | Answer, Stop |
| `verifying` | Checking the result | Stop |
| `succeeded` | Verified report, N of N checks passed | Open report, Open evidence |
| `failed` | Failed, with reason copy | Retry when eligible |
| `cancelled` | Stopped | Retry when eligible |
| `interrupted` | Interrupted, partial evidence kept | Retry when eligible. When `reconciliation_required` is true: "Apollo cannot yet prove what this attempt changed. Retry is blocked." |
| `cancel_requested` while active | Stopping | None. Stop is idempotent. |

The green "Verified" wording requires `outcome.state = succeeded` with a report ref and zero failed checks. Failed, cancelled and interrupted outcomes never show a verified headline or a report.

Reason copy is keyed by `outcome.reason`. D1.2 derives the EN/VI catalog from codes emitted by the accepted deterministic workflow and covers its terminal paths. The wire vocabulary stays open. Check codes for that workflow are `pinned_revisions_valid`, `citation_resolves`, `report_structure_valid`, `comparison_claims_valid` and `staged_digest_matches`. Use the service's state and actual check result with the raw code as the fallback.

## 4. Routes

Each table lists data, the owner of the read or operation, and the contract. Fields marked G are blocked by a [gap](#gap-register).

### 4.1 First launch, runner attachment and the first grant (D2.4a)

The runner and the first grant have no setup route. A first launch opens Home, with or without a project, unless the runner offers document folders and the profile is new. Then the one confirmation in [4.8](#48-document-folder-first-use-recovery-and-storage-d24b) comes first. Attach states and the Start runner action appear on the runner banner at the top of every route, and Settings, Runner has the details. `#/welcome` and `#/` open Home.

Purpose: let the owner write a first goal before anything is granted, then ask for exactly the folder and notes that goal needs. Returning profiles are never asked. A profile whose projects have at least one readable note shows the normal composer.

| Step | Fields | Operation | Owner | Contract |
| --- | --- | --- | --- | --- |
| Attach | Runner state, versions, profile ID | Discover, validate path and ACL, pinned TLS, [`GET /v1/status`](../contracts/v1/api-cli.md#operations), [`GET /v1/capabilities`](../contracts/v1/api-cli.md#operations), version negotiation | Bridge | [Bootstrap](../contracts/v1/runtime-bootstrap.md#bootstrap-status-and-protocol-negotiation) |
| Start runner | "Start Apollo runner" on the banner when discovery is absent or stopped | Launcher passes the absolute sibling `data/` path and starts `apollo-runner serve` | Bridge, launcher (D1.1) | [STACK](../STACK.md#windows-data-location) |
| Ask | The goal field with Send enabled once there is a goal. Send does not submit while no note is readable. It opens the two steps below and moves focus to the first | none | Renderer | |
| Choose folder | Folder name and path, "Apollo can read Markdown files in this folder. It cannot change them." | Native folder dialog, then `POST /v1/projects` with `grant_read: true` and a bridge-held key | Bridge dialog, service | [Provisioning](../contracts/v1/api-cli.md#project-and-source-provisioning) |
| Choose notes | List of files chosen by native file dialog inside the folder | `POST /v1/projects/{id}/sources` once per file | Bridge dialog, service | Same |

One readable note completes the grant. The composer returns in place with the goal intact, the chosen notes selected and focus in the goal field, and Send then submits. A project that exists without notes resumes at the notes step. Provider, lab, Docker and repository setup are not part of this flow.

`project_id` and `source_id` are opaque IDs. `already_exists` means the ID is already in use. Only a matching registration replay with the same key returns the original receipt with `replayed: true`.

States: `loading` while attaching. Home `data-state` is `empty` until a note is readable. `disconnected` and `stopped` show the banner with Start and Reconnect, a failed Start shows its typed error on the banner, and the grant buttons stay disabled. `incompatible` and `profile_error` use the panels in section 3. A cancelled dialog changes nothing and returns focus to its button. `denied`: `scope_escape` shows "That file is outside the chosen folder." Windows boundary failures (network drive, reparse point, non-UTF-8 or oversized Markdown) are `invalid_request` details and display the service message. Registration is never retried silently. An unsettled registration keeps its Send again and Discard notice until the owner decides.

Show the owner-selected folder's authorized path in the local grant view. Use the bridge's display field for the profile root. Support copies exclude both paths under the [diagnostics policy](development-diagnostics.md#o10-review-decisions).

Safe copy for the deterministic workflow: "Apollo reads the notes selected for this attempt. Reports stay inside Apollo's data folder on this PC."

### 4.2 Home (`#/home`)

Layout: composer first, then Needs you, Running, Recent results. No catch-up card, plan or cost before the composer.

| Section | Fields | Read | Owner |
| --- | --- | --- | --- |
| Runner strip | Ready, draining, disconnected, versions | Status, capabilities | Bridge |
| Composer | Goal text, project (default: last used), two sources in order, Send | Projects and sources lists, `POST /v1/tasks` | Service |
| Needs you | Waiting attempts: goal, option summary, expiry | G1 | D1.0a |
| Running | Active attempts: goal, state, Stop. A reviewed report also names its step, agent and step state from the summary's `progress` (api-cli "Run progress"), with "Draft written" once review has begun | G1 | D1.0a, WF1.2b |
| Recent results | Last 5 terminal attempts: goal, outcome headline, report link | G1 | D1.0a |

Composer rules:
- Goal is required and sent as the exact string with no trimming. The first character is never stripped. `limits.max_request_bytes` bounds the encoded request body, including the other fields and JSON encoding.
- The scoped picker lists only active sources of the selected project. Zero selected is blocked. Two selected submit with zero expected decisions. Exactly one selected submits with the note "Apollo may ask for the second note." The order shown is the order sent.
- Send builds `Submit` with `project_id`, `goal` and ordered `source_ids`. On Send the bridge binds the idempotency key to that exact payload and retains the pair until a definite answer. An explicit replay uses the same pair. Execution selection is omitted, so the deterministic workflow runs, until X1.5 enables agent choice.
- After `Admission`, navigate to `#/chat/:runId`. A `replayed: true` receipt opens the existing attempt and says "Already submitted."
- Desktop Core uses the explicit source checklist. CV1.3 adds `@` as a shortcut to the scoped source picker while keeping the checklist available. Provider selection, workflows, skills and attachments appear in their qualified slices.
- Enter submits only when not composing (`isComposing` false and no pending Telex/VNI composition). Shift+Enter inserts a newline.
- The selection that the picker showed, default or chosen, is kept. When one of its notes or its project loses its grant, however that becomes known, the composer says so and disables Send until the owner accepts the reduced selection. No other note takes the lost one's place.

A Recent result shows the step line only when it did not succeed, to say where it stopped. A revoked goal keeps the step line, which names no project content. A waiting attempt that lost a grant is in neither Needs you nor Running. Home finds it with the `waiting_for_input` state read and lists it under "Access revoked" with its attempt number, admission time and a link to Chat, where only Stop remains. It is not offered as a decision, and its state chip reads "Waiting, access revoked" wherever it appears. Such an attempt keeps Home. Once a lost grant is observed, open decision cards drop their note names and choices until the notes are read again.

States: no readable note shows the grant composer (section 4.1). Project grant revoked shows `denied` on the composer with a Settings link. `disconnected` keeps the draft and disables Send. `invalid_request` names the field.

### 4.3 Chat and attempt (`#/chat/:runId`)

One attempt in one reading column: goal, outcome or current step, one decision when needed, then details. The composer for the next goal stays reachable.

| Block | Fields | Operation | Contract |
| --- | --- | --- | --- |
| Header | Goal as the visible heading, attempt N (retry of attempt M link), admitted and settled times | G3 and Snapshot | [Snapshot](../contracts/v1/core.schema.json) |
| Progress | State chip and durable events as short sentences | `GET /v1/runs/{id}` then SSE watch from `cursor_seq` | [Run contract](../contracts/v1/runs.md#snapshot-watch-and-reconnect) |
| Decision | Prompt, source options, expiry countdown, Answer and Deny | Snapshot decision, `POST .../decisions/{decision_id}` | [Decision](../contracts/v1/outcomes.md#decision-and-checks) |
| Outcome | Headline, reason copy, check summary, report and evidence links | Snapshot outcome | [Outcome](../contracts/v1/outcomes.md) |
| Report preview | Bounded sanitized Markdown from the exact report. Clear it on observed denial or profile change and ignore late results from the previous authority context | `GET .../artifacts/{ref_id}` | Content |
| Actions | Stop, Retry, Copy link, Open details | Stop, retry | [Run contract](../contracts/v1/runs.md#lifecycle-and-stop) |
| Details (collapsed) | Run and task IDs, attempt chain, event list, source revisions, checks with pass/fail and raw codes, execution receipt when 1.1 | Snapshot, G1 | |

Behavior:
- Open fetches the snapshot, then watches after `cursor_seq`. The bridge applies events by sequence, ignores duplicates and refetches on `cursor_expired`. A terminal event closes the stream.
- Stop is available for `queued`, `running`, `waiting_for_input` and `verifying`. It sends no body. The chip becomes Stopping while `cancel_requested` is true. `already_terminal` shows the terminal snapshot without error.
- Retry is available only for the latest attempt in `failed`, `cancelled` or `interrupted` with `reconciliation_required` false and active grants. It states the effect: "Starts attempt N+1 with the same goal and the same note choices, read again from current permissions. Attempt N and its evidence are kept." The retry key is created on the first click and kept until a definite answer. `stale_attempt`, `run_already_active`, `reconciliation_required` and `grant_revoked` each show their own copy and a link to the right attempt.
- A newer attempt of the same task shows "A newer attempt exists" with a link, and disables Retry.
- Decision card, report and evidence use the shared components in sections 4.4 and 4.6.
- The selected report side panel is a convenience view. The link `#/runs/:runId/report/:refId` is the identity.

Workspace panel (D2.5). A "Report panel" control in the Chat header shows or hides a panel beside Chat, with the number of open tabs.
- **Tabs.** One tab per report or evidence of this attempt: "Report" and "Evidence N". A tab holds only its ref ID and the cited line. The tab strip scrolls, and the `+` that opens a menu of this attempt's report and evidence stays outside the scrolling list, so it is visible with any number of tabs. With no tab the panel shows an empty state that names `+`. An attempt without a report or evidence says so in the menu.
- **Bytes.** Only the active tab reads bytes, through the same authorized, digest-checked reads as the report and evidence routes, and drops them when a grant is lost. The report preview and the active tab read independently. A denied tab shows the denial and no content and stays in the strip. A runner restart or reload reads the active tab again.
- **Link.** The active tab is in the address: `#/chat/:runId?tab=run:<runId>/<refId>[:line]`. Switching, opening and closing replace the entry, never push. Reload restores the tabs of the attempt from the session and the active one from the address. Another profile never sees them.
- **Opening.** While the panel is open, report and evidence links of the attempt open as tabs: the Outcome link, Markdown links and citations in the preview and in a report tab. Chat keeps its draft, route and result. With the panel closed these links navigate to the exact route as in D1, and Ctrl, Shift and middle clicks always do. Each tab has "Open as a page" for its exact route.
- **Citations.** A citation opens or selects the evidence tab, marks the cited line and scrolls it into view. Closing an inactive tab leaves the active tab, its line and the address alone, and moves focus to the active tab.
- **Keyboard.** The strip is a tab list: Left, Right, Home and End move and activate, Delete closes the focused tab, and each tab has a Close button named for it. `+` opens a menu with Up and Down. Escape closes the menu and returns focus to `+`. Opening a tab moves focus to it.
- **Narrow windows.** Below 1024 CSS px the panel covers Chat and shows "Back to Chat". Back to Chat and Escape hide it and return focus to the control that opened it, such as the citation, or to the Report panel control.

States: `loading` skeleton. `disconnected` freezes progress and says whether the last applied event was terminal. `recovering` after reconnect. `stale` as above. `denied` when the grant is revoked: state and checks remain visible, the report and evidence show "Access to these notes was revoked. Stop still works."

### 4.4 Inbox (`#/inbox`, `#/inbox/:runId/:decisionId`)

The Inbox lists attempts in `waiting_for_input`. It is the same record as the Chat card.

| Field | Source |
| --- | --- |
| Goal, attempt, project | G1 |
| Decision kind `select_source` and plain action "Choose the second note to read" | Decision |
| Options: file name and folder per `option_id` | `GET /v1/projects/{id}/sources/{source_id}` |
| Effective resource, action, destination | The chosen note, read-only, for this attempt only. Report is stored in Apollo's data folder. |
| Expiry | `expires_at`, shown as local time and remaining time |
| Answer | `DecisionResponse` select or deny, from `POST .../decisions/{decision_id}` |

Rules:
- Selecting an option resumes the same run. Deny shows "This will end the attempt as failed with no report."
- Disable options the source metadata read identifies as revoked or unavailable. If every option is disabled the card says so and offers Deny and Stop. The answer operation and execution remain authoritative for changes after that read.
- A successful answer returns `DecisionReceipt` with the decision and run IDs, action and replay marker. Refetch to show the current run state. On `decision_conflict` or `decision_closed`, show that the decision was already answered or closed and refetch. A closed-decision link can still navigate to the exact run. The current snapshot and decision receipt do not expose the previously selected option and resolution time together.
- Expired decisions leave the Inbox and appear in Activity as failed with `decision_expired`.
- After an answer, focus moves to the next decision heading, or to the Inbox heading when none remain. Back after answering in Inbox from Chat returns to the same attempt and shows it resumed.

Empty: "Nothing needs you." with a link to Home.

### 4.5 Activity (`#/activity`)

Activity is the v0.0.1 screen, backed today by the authorized attempt list: a durable list of every attempt, active, needing you or settled, including stopped and interrupted ones, newest first. Recent in the sidebar links to Chat, not to Activity.

| Column | Source |
| --- | --- |
| Goal (bounded), project | G1 |
| Attempt N, retry marker | G1 |
| State and reason copy | G1 |
| Admitted and settled time (local) | G1 |
| Report link when present, check summary | G1 |

Rows are links to `#/runs/:runId` and keyboard focusable. Filters: state group (Active, Needs you, Succeeded, Not completed) and text search over the goal and project name in the loaded pages, with accent-insensitive matching. Pagination uses the cursor from G1 and "Load more". A search note states "Searching loaded history" until all pages are loaded.

Revoked or historical entries stay listed with state and checks. Source and report content opens only under current authority (section 4.6). An `unavailable` entry shows the digest. Empty: "No work yet" and the Home link.

### 4.6 Run details, report and evidence (`#/runs/:runId`, `.../report/:refId`, `.../evidence/:refId`)

Run details are the exact record of one attempt: IDs, attempt chain, checks, events and refs. The report and evidence views display immutable bytes.

D1.2c.1 delivers the exact record and content views. Chat and run details list the retained events of a settled attempt, which the existing watch replays ([bridge contract 4.6](desktop-bridge-contract.md#46-per-run-watch-and-cursor-recovery)). Events carry sequence, type, state and time, so revocation hides nothing in them.

| View | Fields | Operation |
| --- | --- | --- |
| Report | Title, run link, short digest, rendered Markdown, "Copy link" | `GET /v1/runs/{id}/artifacts/{ref_id}` |
| Evidence | Kind, run link, digest, raw text with line numbers, highlighted `line` | `GET /v1/runs/{id}/evidence/{ref_id}` |
| Citation | `[ref_id:Ln] excerpt` in report text becomes a link to the evidence view at that line | Renderer parses the canonical `# Comparison Report` format |

Rendering rules: decode base64 as UTF-8, verify `sha256` against the bytes before display and show a mismatch as an integrity error. Render Markdown with a sanitizer. No raw HTML, scripts, remote images, remote fonts or `javascript:` URLs. Allowed links are `#/runs/...` links in the same profile. External URLs render as inert text with a copy action in v1.0.0. A link to a different run, project or profile identity never navigates.

States: `denied` after revocation shows the metadata card: run ID, state, digest, and "Access to these notes was revoked." `unavailable` for 410. `not_found` for unknown refs, with the attempt link. Reports are immutable, so there is no stale state. A deep link works after restart because it contains `runId` and `refId` only.

Desktop observes revocation on a new read, including route entry, window focus, runner reattach or Refresh. When a denial is observed, remove the displayed bytes and discard pre-denial reads still in flight.

### 4.7 Settings (`#/settings/:section`)

| Section | Fields | Source |
| --- | --- | --- |
| `general` | Language (EN, VI), theme (System, Light, Dark), local date and time preview | Renderer preference |
| `runner` | Attached or detached, profile root, runner version, protocol range and selected version, schema version, started time, draining, Start, Reconnect, Stop runner | Status, capabilities, bridge. Stop runner is [G8](#gap-register) |
| `projects` | Projects and sources with grant state, read-only scope, Add folder or note, Revoke | Project and source lists, `POST .../revoke` |
| `about` | Desktop version, local diagnostics switch (On, Off, Unavailable, Busy with a reason), Desktop and runner writer conditions, observed log file count, size and last write, copy diagnostics with the copied summary shown | Bridge (`diagnostics_get`, `diagnostics_set`, `diagnostics_copy`) |

Desktop Core uses the shared responsive layout and control sizing. A user-selectable density preference is follow-on work.

Revoke names the effect: "Apollo will stop reading this note. Reports and evidence that used this grant will be hidden. Adding the note again allows new work only. You can still stop an active attempt." Revocation is idempotent. Activity retains the metadata of affected attempts. The original grant stays revoked. Registering a new ID for the same path grants access only through the new registration, and neither registration replay nor a new grant reopens the prior attempt's content.

The `projects` list holds active grants only, so a revoked note leaves it. Revoke asks for confirmation that names the note and starts on Cancel. Revoke is never repeated by Desktop: after an uncertain result the grants are read again, and a repeat needs the owner's Revoke and confirmation after a successful read. A composer selection that held the revoked note shows the denied copy and disables Send until the owner reviews the selection.

Destination approvals and cloud connections appear in their qualified Agents and Cloud settings. They are separate owner actions. Connecting a provider does not approve any transfer. C5.6 qualifies native Rust key entry. The renderer receives only the result and redacted readiness status. Key material stays out of the WebView, renderer IPC, diagnostics and screenshots.

### 4.8 Document folder: first use, recovery and Storage (D2.4b)

Contract: [documents](../contracts/v1/documents.md) sections 3, 4, 5 and 8.2. The renderer shows these surfaces only when the attached runner advertises `features.workspace`. Without it there is no Storage section, no notice and no confirmation, and `#/settings/storage` is not found. FD1.2 serves the routes and the bridge commands and qualifies the native flow. Until then the fixture scenes stand in for the bridge.

| Case | Data | Surface |
| --- | --- | --- |
| Fresh profile | `setup: first_use`, `state: unselected` | One confirmation before Home (`data-state="workspace_first_use"`). Home, the sidebar and the composer wait for it. The Apollo folder is offered first and already checked. Choose a folder opens the native dialog, then a check, then the same confirmation. Cancelling the dialog or a rejected check or select keeps the confirmation, with focus back on its button. An unknown send offers Send again and Discard |
| Existing profile | `setup: existing_profile`, `state: unselected` | Home opens as before and shows a dismissible notice with Set up and Not now. Not now is a renderer preference. A page that needs the folder shows the same confirmation in place of its content (`workspaceGate`). The first goal never needs it |
| Unavailable | `state: unavailable`, `reason` | Home, Activity, Inbox and runs on registered notes stay usable. A notice on Home opens Settings, Storage, which names the reason and offers Try again, Locate (only for `missing`, `marker_missing`, `marker_mismatch`), Restore from a backup and Start a new folder |
| Busy | `state: busy`, `operation` | Home notice and Storage progress with Cancel while the service accepts it. Reads continue, saving waits |
| Operation ended | `operation.state` of `failed`, `cancelled` or `abandoned` | The result with "Nothing changed" and the typed error, until the owner dismisses it |
| Rejected folder | check `verdict: rejected`, `reason` | The reason in plain words and a safe next step: Choose another folder, Use the Apollo folder, or for `unknown_workspace` Restore from a backup. `acl_unsafe` explains that other accounts can change files there. Nothing offers to use a rejected folder |
| Reuse | check `verdict: reuse`, `summary` | The counts of documents, revisions and collections and "Reconnect this folder" |

Display rules: the portable default is always "Apollo folder › data › workspace". An external folder shows the `root` that the service returned. The renderer never builds a path, sends a path or shows the profile root. Picks are opaque IDs bound to a purpose (`workspace`, `backup_destination`, `backup_source`).

Settings, Storage holds the location, its state, Move to another folder, Back up, Restore from a backup and the list of earlier locations with Reconnect. Backup shows the plan size first. An external destination needs the owner's review of that size before Create backup is enabled.

### 4.9 Files (D2.6)

Files appears in the navigation only when `features.documents` and `features.workspace` are both advertised, and an unadvertised route is "not found". Routes: `#/files` (Overview), `#/files/c/<collection_id>?dir&q&scope&sort&desc&sel` (Explorer), `#/files/doc/<document_id>[/<revision>?sha=<digest>]` (document, exact revision) and `#/files/trash`.

- **Overview** lists the personal places (Wiki, Digest), the project report collections, recent changes and a Trash link. Knowledge collections belong to the Knowledge screen and are not listed.
- **Explorer** shows a folder tree, breadcrumbs, scoped search (this folder or everything), sorting and a windowed list: only the rows near the viewport are in the page, with `aria-posinset` and `aria-setsize`, and arrow, Home, End and Page keys move the selection. The fixture holds more than 1,000 synthetic files. A project source folder is read-only. New and Delete show a denied cue and send no request.
- **Document** opens the head or an exact revision. An exact link names its digest; a digest that differs from the record shows `revision_mismatch` and requests no content. History lists each revision with its author and an Open link, and Restore asks for confirmation, then sends the `document_restore` intent with the head as `expected_parent`. A redacted document shows no path or content. Trashed documents are never edited.
- **Edit and conflict.** Saving sends `document_write` with `expected_parent`. A `revision_conflict` keeps both versions on screen with three equal choices (Keep both, Use my version, Keep current); none is preselected, and nothing is overwritten. Each choice is a new write against the current head: Keep both writes the current text followed by the owner's under a marker, and Use my version writes only the owner's. An exact link resolves its record through the history pages before any content request, so a digest that differs never asks for content.
- **Service gates.** Real Files data waits for FD1.2 and F1.3. Only Trash shows a pending-service note for restore. Rename, move, new folder and the Overview "needs attention" list have no contract command and are not drawn. F1.3 owns the Needs attention feed and general Files tabs beside Chat.

### 4.10 D2.7 screens: Knowledge, graphs, Agents, Usage and Notifications

These screens exist in the renderer so their presentation and local interaction are verified before their services exist. Each reads a small **view model** from a source registered in `ui/js/surfaces.js`. The models are renderer shapes, not wire DTOs; no endpoint, bridge command, capability key or permission rule is defined here. Production registers no source, so these screens have **no entry point** in production: not in the sidebar, the bell, the palette or Alt+digit, and a direct link opens the unavailable view with no data (scene `fixture_space_production_absent`). Fixture scenes register sources from the test target (`tests/fixture/space_bridge.js`). A control that changes data is enabled only when its model offers the action; no shipped path has one.

| Screen and route | Fixture coverage | Unresolved behavior | Integration gate |
| --- | --- | --- | --- |
| Knowledge `#/knowledge[/<project>[/audit \| graph \| t/<topic>]]` | Topics with readers and status, search, staged topic with Publish and Discard (neither preselected), disputed notice, Audit with one action per item, not-found for unknown project or topic, loading, denied, error, offline, empty | Editing a topic, URL ingestion (OD-4), growth replay and the agent overlay are not drawn: the accepted contract has no behavior for them | W1.1 to W1.4, K1.1, K1.2 |
| Knowledge graph `#/knowledge/<project>/graph` | List (primary, accessible) and Map forms with the same nodes, area filter, Evidence lens, focus by 1 or 2 hops, empty graph | Replay growth and the Agent overlay | K1.4, W1.4 |
| Files graph `#/files/graph`, linked from Files Overview | The same component, with its own source | Whether Files and Knowledge graphs share a canvas is open; they are separate screens | K1.4 |
| Agents `#/agents`, `#/agents/<id>[/memory]` | Readiness (ready, sign-in needed, not checked), tested version or "not observed", usage windows with unknown figures, Memory with scope pill, load receipt, own search, Promote needing a topic and a citation, denied Memory of another agent | Profile edit, Budget, Activity and Skills or MCP tabs: the design has them, no accepted state exists yet. The Skills and MCP tabs are links to their own screens | X1.5, AM1.1 to AM1.3 |
| Usage `#/usage` | Actual, estimated and unknown figures kept apart; an unknown figure has no bar and never reads as zero | Admission cap and reservation display (X1 service) | X1.5 |
| Notifications `#/notifications`, bell with unread count | Decision, result, schedule and quota items link to the exact record, mark read on open, empty | The design shows a drawer; a page is used so focus and Back stay standard. The F8 drawer return is S1.5 | N1.1, N1.3 |

**Private Memory scope.** Memory text is read only on its own agent's tab. It is absent from Knowledge, Audit, graphs, the palette and every list. A direct link to a Memory item through Knowledge is not found, and another agent's Memory shows the denied state. Scene `fixture_space_agents` asserts each.

**Computed styles.** The page policy blocks `style` attributes. `h()` accepts a `style` object and sets each property through CSSOM. Values come from bounded geometry: meter and progress widths are clamped to 0–100, and virtual rows use `index * 44`. The CSP is unchanged.

### 4.11 D2.7 screens: Schedules, Skills, MCP, Labs and Settings › Documents

These screens follow the same source registry as 4.10: no production source, no production entry point (the sidebar, palette, shortcuts and `#/settings/documents` all skip them, and a direct link opens the unavailable or not-found view). Models are renderer shapes, not wire DTOs, and every data-changing control is disabled without its action.

| Screen and route | Fixture coverage | Unresolved behavior | Integration gate |
| --- | --- | --- | --- |
| Schedules `#/schedules[/<id>]` | Agenda and Week forms, one schedule with catch-up policy (three choices, none implied), standing grant and expiry, Pause or Resume, Run now, per-occurrence Stop with the Pause versus Stop distinction, expired grant blocking every control, read-only without the action, loading, denied, error, offline, empty | Month view, quota-reset markers, quota wait and handoff state, Home catch-up and the F8 drawer return are not drawn: no accepted expected state yet | S1.1 to S1.3, S1.5 |
| Skills `#/skills[/<id>]` | Source, provenance, pinned revision, Off, Auto, Always or Block per agent as a radio group, the block note, read-only | Install or update actions and revision pin changes: no accepted state | SK1.1, SK1.2 |
| MCP `#/mcp[/<id>]` | Health, destination, data policy, per-tool policy with the reason a tool is denied, read-only note, a server with no tools | Tool identity proof and scoped invocation views | MCP1.1, MCP1.2 |
| Labs `#/labs[/<id>[/<tab>]]` | Prerequisites (Docker missing, isolation failed, ready), Terminal, Tests, Changes with a per-file promotion conflict, Preview ready or failed, Config, Start blocked without Docker | Reviewed promotion result states and cleanup flows. The terminal is read-only | L1.1, L1.2, F1.4 |
| Settings › Documents `#/settings/documents` | Each format ready, preview only or unavailable with its reason, the Office add-on off or on through the action | Add-on installation progress and licence notices (ST1) | F1.4, ST1.1 |

**Not delivered, with the gap.** Settings › Agents and accounts, Channels and Voice are in the v0.0.1 prototype but have no accepted state in the coverage map (X1.5 and C5 for accounts, voice and channels are listed as follow-on work). Agents › Skills, MCP, Budget and Activity tabs, Home catch-up and Knowledge editing, URL ingestion and Add to Wiki likewise have no expected state. No policy is invented for them.

## 5. Acceptance journeys

All journeys use synthetic Markdown notes in a disposable profile. Each step names what must be verifiable by ID. D1.2 verifies them with renderer tests and the service. D1.3 repeats them natively.

### J0. Fresh profile to first goal

1. Start from an empty `data/` directory and the portable launcher from another working directory. Attach shows `loading`, then Home with no setup step and the goal composer. A stopped runner shows the banner with Start.
2. Write a goal and press Send. Focus moves to "Choose a folder". Cancel the dialog: nothing changes and focus returns to the button.
3. Choose the fixture folder and register it. The folder step shows the folder name and read-only access.
4. Choose a note that is not Markdown: the error names `invalid_request`. Choose two notes: `GET /v1/projects/{id}/sources` returns both with `grant_active: true`.
5. The composer returns with the goal intact, both notes selected in order and focus in the goal field. Send submits the first goal.

Check: `project list` and `source list` in the CLI return the same IDs. A returning profile with a readable note opens Home with no prompt.

### J1. Zero-decision success

1. Home: enter the goal, confirm two sources, Send. Navigation lands on `#/chat/:runId`.
2. Progress reaches `succeeded`. The goal leads the page and "Verified report, 5 of 5 checks passed" appears above the exact report preview. Details shows the five check codes.
3. Open the report. Its link is `#/runs/:runId/report/:refId`. Open a citation. It lands on evidence with the highlighted line.
4. Reload, direct entry and Back each show the same attempt, report digest and citation target.

Check: `apollo-runner show RUN`, `apollo-runner artifact RUN REF` and the Desktop show the same IDs and SHA-256.

### J2. One decision shared by Chat and Inbox

1. Send with one source. The attempt shows `waiting_for_input`. Chat shows one decision card. The Inbox badge is 1.
2. Open `#/inbox/:runId/:decisionId` from the Inbox. It shows the same `decision_id`, options and expiry.
3. Answer in the Inbox. Focus moves per section 6. Back returns to Chat, which shows the same run's current state without reopening the decision.
4. The same run reaches `succeeded` with the same `run_id`, no second attempt.
5. Variants: Deny ends as failed with `decision_denied` and no report. A second window answering first shows `stale` copy for `decision_conflict` and, after expiry or Stop, `decision_closed`. A revoked option is disabled. The same journey re-run for an expired decision shows `decision_expired` in Activity.

### J3. Stop and eligible retry

1. Start work and press Stop while active. The chip says Stopping, then Stopped with `stop_requested`. No verified headline and no report appear.
2. Activity keeps the attempt with partial evidence if any.
3. Retry shows its effect statement. Confirm. A new attempt N+1 opens at `#/chat/:newRunId` with `parent_run_id` equal to the stopped attempt. The old attempt still opens by its exact link.
4. Retry on an attempt that is not the latest returns `stale_attempt`, and Retry on a succeeded attempt is not offered. An interrupted attempt with `reconciliation_required` shows Retry blocked.

### J4. Exact reopen after restart

1. Record `run_id`, `ref_id` and the report digest. Stop the runner explicitly and start it again.
2. The Desktop shows `disconnected` then `recovering`, attaches to the same `profile_id` and a new `instance_id`, and reopens the stored link.
3. Activity lists the same attempts, report digest and check results as the CLI. A run that was active at stop appears under its recovery outcome (`interrupted` with `service_restarted`, or the settled result).
4. A mutation in flight at the restart reports unknown, and only an explicit replay with the same key and payload runs again.

### J5. Disconnect during a run

1. Kill the runner while an attempt is running. The banner appears within the bridge deadline, the last progress stays visible and Send is disabled.
2. After restart, the bridge rediscovers once. The Desktop refetches the snapshot, watches from its cursor and shows `recovering` until consistent. A `cursor_expired` or `invalid_cursor` response triggers a fresh snapshot.

### J6. Revoked authority

1. Revoke one note in Settings. Submit with it is rejected `403 grant_revoked` with the denied copy.
2. A prior attempt that used it still lists in Activity. Its report shows the metadata card and Stop on an active attempt still works.
3. Register the same eligible note under a new ID. A new attempt can use the new grant. The old exact links still show metadata only.

## 6. Navigation, focus and presentation

### Deep links, reload and Back

- Every route is hash-addressable and restores from the URL after attach. Reload refetches snapshots. It never recreates a draft submission. The composer draft survives reload in session storage, the pending idempotent intent (key and payload) survives reload in the bridge until a definite answer.
- Back and Forward move through application routes only. Opening a report from Chat pushes one entry. Closing a side panel does not push. Answering in Inbox replaces the entry for that decision so Back leaves it.
- A link copied by "Copy link" contains the exact route above and works in another Desktop session on the same profile. It never embeds a bearer token, path or content.

### Focus return

| Opener | Closes with | Focus returns to |
| --- | --- | --- |
| Run row in Activity | Back or close | The same row's link |
| Report or evidence link in Chat | Back, Escape in the compact panel | That link |
| Citation in a report | Back | That citation |
| Decision answered in Chat | Resolution | Outcome heading, then Retry or Open report |
| Decision answered in Inbox | Resolution | Next decision heading, else Inbox heading |
| Stop | Result | The state chip, announced via a live region |
| Retry | New attempt opens | New attempt heading |
| Command palette | Escape or command | The previously focused element |
| Right pane at 720 px | Escape | The opener, with focus trapped while open |

Heading focus uses `tabindex="-1"`. Row links, not click handlers, carry the destinations.

### Light and Dark, widths, language

- Use semantic tokens from the [handoff tokens](../artifacts/apollo-v0.0.0/design/assets/tokens.css). Status text always accompanies icon and colour. Contrast meets WCAG AA in both themes.
- Layout at 1280 and 1180: sidebar, main column, optional right pane. At 1024: collapsible sidebar. At 720: icon rail or overlay sidebar, right pane as overlay with trap and return focus. No document-level horizontal overflow at any width.
- EN and VI cover every operational string, error copy, reason copy, check sentence, state chip and empty state. Dates and times use the selected locale and local time zone. Quoted user content (goals, file names, report text) is never translated. IDs and digests stay verbatim.
- Telex and VNI composition must not submit, lose characters or move focus. Enter during composition inserts nothing.

### Permission copy

| Moment | EN | VI (owner review) |
| --- | --- | --- |
| Folder grant | Apollo can read Markdown files in this folder. It cannot change them. | Apollo có thể đọc các tệp Markdown trong thư mục này. Apollo không thể sửa chúng. |
| Decision | Apollo needs one more note to compare. It can read the note you choose, for this attempt only. | Apollo cần thêm một ghi chú để so sánh. Apollo chỉ đọc ghi chú bạn chọn, chỉ cho lần chạy này. |
| Report destination | The report is saved inside Apollo's data folder on this PC. | Báo cáo được lưu trong thư mục dữ liệu của Apollo trên máy này. |
| Revoked | Access to these notes was revoked. | Quyền truy cập các ghi chú này đã bị thu hồi. |
| Denied transfer | This task cannot run because its destination is not approved. | Tác vụ này không thể chạy vì chưa cho phép nơi nhận. |

## 7. Native verification planned for D1.3

None of the items below were executed for this contract. D1.3 owns them on a disposable Windows profile with native WebView2.

| Area | Planned check |
| --- | --- |
| IDs | J1–J4 produce the same `task_id`, `run_id`, `ref_id` and digests in CLI and Desktop after disconnect, restart and reattach |
| Links | Direct entry, reload and Back for every route in section 1 |
| Focus | Each row of the focus table with keyboard only |
| Presentation | Light and Dark at 720, 1024, 1180 and 1280 CSS px. No overflow. Contrast |
| Language | EN and VI operational copy. Local date and time. Quoted content unchanged |
| Input | Native Telex and VNI in the composer, no premature submit |
| Accessibility | NVDA reading order and accessible names for chips, decisions and report landmarks |
| Containment | WebView cannot read the bearer or discovery file. External URLs inert |

D1.2 adds renderer tests for the scoped picker, command palette, sanitized Markdown, scoped links, typed states and the key lifecycle for submit and retry.

## Gap register

| ID | Route | Data required | Existing contract | Owner |
| --- | --- | --- | --- | --- |
| G1 | Home, Inbox, Activity | Paged run summaries with stable identity and attempt lineage, state, cancellation, reconciliation, admitted time, recorded settled time when available, outcome reason, report reference, check summary and pending decision when authorized. Include bounded goal text, project and submitted source IDs in order while authorized. Filter by state and `task_id`; also support the latest terminal results. Use stable cursor pagination and profile scope. | [Snapshot](../contracts/v1/core.schema.json) is run-keyed. [Run lifecycle](../contracts/v1/runs.md) defines exact lookup but no list. | D1.0a, additive under protocol 1.0 with a `features` flag |
| G2 | Inbox | Option labels for `select_source` options | Derivable with `GET /v1/projects/{id}/sources/{source_id}` once G1 supplies `project_id` | No new read. Verified by D1.0a |
| G3 | Chat and run details opened by link | Read the G1 summary by exact run ID. Render timestamp labels that match stored facts. | Same as G1 | D1.0a |
| G4 | Retry eligibility | Latest attempt and `reconciliation_required` for a task | Derivable from G1 with `task_id` filter and Snapshot. The service remains authoritative through its typed errors | D1.0a, covered by G1 |
| G5 | Home, Inbox | Bridge polls fixed first pages while the relevant surface is visible, refreshes on focus, reconnect and acknowledged local changes, and coalesces overlapping reads. Keep per-run watch for an open attempt. Label counts as partial when more pages exist. | [Watch](../contracts/v1/runs.md#snapshot-watch-and-reconnect) is per run. | D1.1 sets cadence and backoff; D1.2 presents updates |
| G6 | Chat, Activity | EN/VI catalog for the codes emitted by the deterministic workflow and a neutral fallback for unknown codes | [Outcome](../contracts/v1/outcomes.md) | D1.2 |
| G7 | First grant | Enumerating Markdown candidates under a granted folder | None, and not needed: native file dialog selection plus source registration works | F1 owns browsing. No v1.0.0 gap |
| G8 | Settings, runner | Explicit authenticated graceful shutdown for the attached runner instance, followed by separate launcher start after shutdown releases the profile lock. Keep lifecycle commands in Rust with no implicit restart or automatic mutation replay. | [PLAN D1.1](../PLAN.md#d1-desktop-core) requires authenticated stop. [Bootstrap](../contracts/v1/runtime-bootstrap.md) defines the drain order. | D1.1 reviews the service/bridge contract and verifies it through the service and CLI before enabling the action |
| G9 | Settings, general | Persisted theme and language | No service contract. Stored in WebView2 storage beneath the profile root | D1.1 confirms storage location |
| G10 | Home | Pending submit intent surviving reload | Bridge holds key and payload per [run identity](../contracts/v1/runs.md#identity-and-admission) | D1.1 |
| G11 | Settings, projects | Read of destination approvals | Only the 1.1 `PUT` exists. No `GET` | Hidden in Desktop Core. X1.5 and C5.6 own the gated provider surfaces |
| G12 | First grant | Folder and file pickers returning authorized absolute paths | Not a service operation | D1.1, bridge-owned, capability-allowlisted |
| G13 | Activity | Search | No server search | Client-side over loaded pages in v1.0.0. A server filter is optional in G1 |

Every service operation in sections 4 and 5 resolves to a row of the [operation table](../contracts/v1/api-cli.md#operations) or to G1, G3, G8 or G11. No endpoint name is proposed here. The [Desktop bridge contract](desktop-bridge-contract.md) proposes the resolution of G5, G8, G9, G10 and G12.

For G1 and G3, retain the attempt record after a required grant is revoked. Suppress the goal, project and source labels and IDs, and decision options when they no longer have current read authority, including when the revoked source was selected through a decision. Keep attempt IDs, state, check summary and immutable reference metadata. Report and evidence endpoints still authorize each content read. Evict affected cached fields and bytes once revocation or denial is observed.

## Differences from the Claude prototype

Only changes that affect normal use:

1. Routes are keyed by `run_id`, not `task_id`, and Activity is `#/activity` with real links on rows. The prototype used click-only rows and generic Not found for direct report and run links.
2. The composer is the first thing on Home. Catch-up, Plan, cost, receipts and Team status are absent.
3. The scoped two-note picker replaces the free file `@` mention, and the one-note path defers the second to a single decision.
4. Outcome headline derives from `outcome.state`, report and checks. The prototype's green "Verified result" on a partial answer is not carried over.
5. Stop and Retry are separate. Retry states its effect and creates a new attempt. The cancelled attempt appears in Activity with its evidence.
6. Chat and Inbox share one decision record. There is no drawer or toast. Revoked options are disabled.
7. Reports and evidence open by run and ref ID and resolve citations to a line. The side panel is a convenience view.
8. Only qualified capabilities appear in navigation and the palette. Agents and Usage follow X1.5. The deterministic slice excludes Skills, MCP, Labs, Knowledge, Schedules, Files and the states harness.

## Differences from v0.0.1 (D2.3)

The accepted v0.0.1 prototype is the visual baseline. These departures are deliberate. Paired captures (production fixture scenes against the prototype, EN/VI, Light/Dark, 720/1024/1180/1280 CSS px) are in the D2.3 review evidence.

| Prototype | Production | Reason |
| --- | --- | --- |
| Nine entries in three groups, Configure links, profile card | One Work group of delivered entries, Settings in the footer | Hidden entries are absent until their gate passes. No profile identity is available |
| Preview badge, provider and quota pill, notification bell | Runner state only | Provider readiness and quota need X1.5. Notifications are not built |
| "New task" | "New goal" | The Goal term is kept across the product |
| Sidebar toggle inside the sidebar, hidden in the icon rail | Toggle in the top bar, hidden below 800 CSS px, Ctrl+B | It stays reachable after the sidebar collapses. The rail is forced below 800 px |
| Alt+1…9 follow all nine entries | Alt+1…9 follow the visible entries only | A hidden destination has no key |
| Activity table with agent and result columns | Activity list with state filter, search, exact links and outcome reasons | Rows are links. Agents and results by workflow come later |
| Settings: simple mode, density, text size, reduce motion, Agents, Documents, Channels, Voice, Storage | General, Runner, Projects, About | The unbuilt sections stay absent |
| Palette placeholder "Search tasks, files, agents, commands…" and a "Go" hint per row | "Type a command or search activity", no hint | Only commands and loaded Activity exist |
| Light `--text-3` `#6B7180` | `#626877` | `#6B7180` is 4.40 and 4.06 against the panel colours. The production value reaches AA on every surface |
| Inline styles | None | The CSP forbids them |
| Panel beside Chat for documents, Files tabs and revisions | Panel for this attempt's report and evidence only | Files and revisions need F1.3. Report and evidence reads are qualified |
| Citations and links open the panel at all times | They open tabs only while the panel is open | Keeps the D1 route behavior and Back focus return until the owner opens the panel |
| `?tab=<collection>:<path>@<rev>` | `?tab=run:<runId>/<refId>[:line]` | Tabs name run artifacts by ID and digest, not by path |

The prototype's Welcome checklist (providers, Docker, repositories) and its project-first setup are not carried over. The first grant is asked for inside the first goal, and only for the folder and notes it needs.

Views with no prototype counterpart are production extensions and follow the same conventions: the Runner and Projects settings sections, the Activity filter, the held-attempt section and the blocking panels.

## Verification status

Planned, not executed: all renderer, bridge and native checks listed above. This document executes only link, route and coverage checks, strict doctor and `git diff --check`, recorded in `state/reports/claude.md`.
