# Core plan and contract review record

## Independent plan review (Opus)

Opus reviewed `3782c3e` and returned **Ready with changes**. The coordinator recorded the disposition in `328bde9`.

| Finding | Disposition |
| --- | --- |
| Production project/source provisioning and per-run adapter selection had no owner. | C6.1 and C6.2 own qualification through the normal service and CLI before live adapters use either capability. X1.1 owns the shared contract. |
| The proposed adapter roles implied separate workflows without an independent verifier. | All three required CLI adapters first qualify on the same scoped comparison. R0.1 owns release scope for additional workflows and features that affect navigation. |
| CLI execution needed explicit destination approval, containment, and usage accounting. | X1.1 defines the boundaries. X1.2–X1.4 and C5 qualify actual Windows CLI and cloud behavior. |
| Portable launch, packaging, and scope decisions lacked explicit sequencing. | D1.1 owns launcher and runner lifecycle. R1.0 owns packaging and recovery preparation. R1.1 qualifies the portable package on a standard-user Windows profile. C4.4 owns the hosted Windows regression separately. |

The [delivery order and agent assignments](../PLAN.md#remaining-delivery-order) supersede the review's proposed milestone labels and staffing. Opus verified the offline Node design checks and repository checks in its review environment. Rust, native Windows and portable package acceptance remain separate evidence.

## X1.1 contract review (Opus and coordinator)

Opus returned **Changes required** on `85007a0`. Gemini candidate `e834f30` resolved the findings below, and the coordinator accepted the corrected contract with clarifications on pinned dispatch and budget headroom. Windows checks reproduced 23 accepted and 9 rejected Core examples, 22 accepted and 19 rejected execution examples, 9 legacy and 14 projection checks, and the Core Rust contract round-trip.

- **Dispatch and recovery (B1–B3).** Serialize current authority and Stop with the durable dispatch marker before writing per-run inputs. Preserve the separate publication cutoff. Recover usage from durable observations. An unresolved execution effect holds its concurrency slot and blocks retry until reconciled.
- **Budget and connection identity (B4–B6).** Give shared scopes authoritative caps and concurrency limits. Preserve budget and connection identity across routine key rotation. Track verified or unknown CLI account identity and reject an observed mismatch. Qualify actual account detection in each adapter gate.
- **Wire contract.** Require the execution field in v1.1 snapshots, close public receipts to undeclared fields, and verify the v1.0 projection against the frozen Core schema. Preserve the existing SSE event vocabulary.

The [execution contract](../contracts/v1/execution.md) is the accepted X1.1 specification. Runtime race, crash and adapter evidence follows in C6.2, X1.2–X1.4 and C5.3a.

## Pre-C0 plan review (Gemini)

Received on 2026-12-14 from Gemini 4 Neon (High) via Antigravity. This P0.4 request supplied the draft plan, architecture, stack, implementation skills and selected proposal excerpts inline. The separate [Claude architecture review](v0-architecture-review.md) and [design review](v0-design-review.md) were P0.2 inputs outside Gemini's snapshot. The findings below retain the paths and skill names from that draft. An **[open]** label records a question or an evidence gap at the time of review.

## Disposition

- **B1–B2, M2, m3:** Revised the architecture to verify staged bytes before publication, expose reports only after settled receipts, preserve partial evidence, and reject retries while reconciliation is required. Exact source snapshots and Windows path/revocation tests are now part of C3. C0 still freezes error and race semantics.
- **B3, M3:** Added OS-enforced profile ownership, service-instance transport checks and a consistent snapshot cursor. The discovery and credential mechanism and HTTP watch transport remain C0 decisions. The existing HTTP direction stays provisional.
- **B4, M1:** Added project/grant fixtures and remaining CLI paths. C0 validates schemas/examples, C1 adds Rust round-trips, D1 checks the native bridge. Clarified queued/waiting recovery and left decision termination reasons and exits for C0.
- **B5, M6:** Scoped C5 to tool-off structured output. X1 now owns spend/admission before delegation or fallback. W1 and S1 serialize shared migrations. Actual provider choice and qualification remain open.
- **M4–M5, m1–m2:** Added Wiki drift and retention pins, stable schedule dispatch keys and unattended behavior, and tightened the affected skills for native rendering, Manager phasing and Lab isolation. Design references remain UX inputs.
- **Status:** P0.4 complete. C0 decisions and runtime acceptance are tracked in [PLAN.md](../PLAN.md).

---

# Independent Architecture & Plan Review — Apollo v1 (Pre-C0)

## Overall Verdict

**Hold C0 contract freeze — approve with targeted pre-C0 revisions.**

The Windows-first headless Core architecture can reach verified completion (C1–C4) without Tauri, Bun sidecars, multiple providers, Wiki, or schedules. However, five blocking gaps—crash-after-publish reconciliation, Stop-vs-publication precedence, Windows loopback auth/locking safety, missing Core CLI/grant contract surface, and C5 provider native-tool containment—must be settled before freezing `contracts/v1/`.

---

## Blocking Findings

### B1. Crash-after-publish reconciliation lacks an unresolved state, retry lock, and verify-before-publish ordering
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Identity, workflow and decision*; *Durable execution and effects*); `PLAN.md` (C0, C4); `skills/apollo-core-module/SKILL.md`.
- **Failure scenario:** The service persists `publication_intent`, writes the report to the internal artifact store, and crashes before committing the durable receipt. On restart, two rules collide: interrupted processes mark the attempt `interrupted` and require explicit retry (new `run_id`), yet settled reports remain linked to the original attempt and ambiguous writes must return "an explicit unresolved outcome instead of repeating the effect." The lifecycle (`queued → running ↔ waiting_for_input → verifying → succeeded | failed | cancelled | interrupted`) has no `unresolved` state blocking retry, and does not specify whether `verifying` runs before or after publication—risking unverified bytes in the published store or duplicate publication on retry.
- **Smallest resolution:** Verify staged bytes *before* publishing; store Core internal reports as content-addressed immutable blobs (`<store>/<sha256>`). On recovery, if an intact blob matches `publication_intent.digest` and verification passed, promote the original attempt to `succeeded` (completing its receipt rather than duplicating on retry); if identity cannot be proven, transition to an explicit `unresolved` terminal state (or `reconciliation_required` flag) that rejects `retry` until resolved.
- **Affects:** Steps C0, C2, C3, C4; skills `apollo-core-module`, `apollo-contracts`.

### B2. Stop racing with publication/verification is unspecified, risking torn terminal state
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Durable execution and effects*); `PLAN.md` (C0, C2, C4).
- **Failure scenario:** A client sends `stop` while `verifying` or internal publication is in flight. Without a single atomic cutoff, the service can mark the run `cancelled` after publishing a report visible to readers, or report `succeeded` after honoring cancellation—breaking deterministic replay and CLI exit codes.
- **Smallest resolution:** Freeze one commit boundary in C0: verify staged output first, then check `cancel_requested == false` atomically when admitting `publication_intent` and committing the final receipt. Cancellation before receipt commit transitions to `cancelled` and quarantines/discards staging bytes; once the receipt commits, `succeeded` wins and `stop` returns a typed `already_terminal` response.
- **Affects:** Steps C0, C2, C4; skills `apollo-contracts`, `apollo-core-module`, `apollo-orchestrator`.

### B3. Windows profile lock and loopback discovery/auth are unsafe as underspecified
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Ownership and entry points*; Q1); `PLAN.md` (C0, C1); `skills/apollo-contracts/SKILL.md`; `skills/apollo-testing-release/SKILL.md`.
- **Failure scenario:** (1) A PID file is unsafe on Windows crashes/PID reuse. (2) With loopback HTTP (`127.0.0.1:<port>`), a crash leaves a stale discovery file; if another local process binds that port, the next CLI invocation transmits a static bearer token to an attacker over plaintext HTTP. Missing `Host`/`Origin` validation also exposes loopback HTTP to browser DNS-rebinding/CSRF.
- **Smallest resolution:** Mandate an OS-enforced single-writer lock in C1 (exclusive `CreateFileW` lock handle or per-profile `Local\` named mutex). For transport, either use user-SID ACL'd Windows Named Pipes (`PIPE_REJECT_REMOTE_CLIENTS`) OR harden loopback HTTP with per-boot rotated ephemeral tokens in a user-SID DACL directory, `instance_id` verification, strict `Host: 127.0.0.1:<port>` checking, and browser `Origin` rejection. **[open: owner choice between Named Pipes vs. hardened loopback HTTP in C0.]**
- **Affects:** Steps C0, C1; skills `apollo-contracts`, `apollo-testing-release`.

### B4. Core API/CLI surface omits project/grant registration, decision/retry/read commands, and C0 test runner readiness
- **File/section:** `PLAN.md` (C0–C4); `docs/apollo-v1-core-architecture.md` (*Ownership and entry points*); `skills/apollo-contracts/SKILL.md`.
- **Failure scenario:** C3/C4 verify registered projects, active read grants, effect-time grant rechecks, decision responses, explicit retry, and exact artifact/source reopening via CLI (`headless_core`). Yet the candidate API lacks project/grant registration/revocation, C2/C3 CLI scope only names `serve/status/submit/show/watch/stop` (missing `decide`, `retry`, and artifact/evidence read commands), and C0 requires contract round-trip tests before the Cargo workspace exists in C1.
- **Smallest resolution:** Add minimal project/grant registration (or typed profile fixture config + revocation hook) and CLI subcommands (`decide`, `retry`, `artifact`/`evidence`) to C0. Stage contract verification explicitly: JSON Schema + example validation in C0, Rust serde round-trip in C1, Tauri/TS client round-trip in D1.
- **Affects:** Steps C0–C4; skill `apollo-contracts`.

### B5. C5 live provider qualification conflicts with `claude/DECISIONS.md` D4 native tools without X1 containment
- **File/section:** `PLAN.md` (C5, X1); `docs/apollo-v1-core-architecture.md` (*Authority and verification boundaries*); `claude/DECISIONS.md` (D4); `skills/apollo-agent-adapter/SKILL.md`.
- **Failure scenario:** `apollo-agent-adapter` cites Claude's v0 orchestration proposal where CLI agents keep native shell/filesystem tools and self-enable skills (D4). Running such a provider in C5 bypasses Apollo's read grants and destination boundaries before Labs/OS containment exists in X1.
- **Smallest resolution:** Explicitly prohibit D4 native-tool execution and skill self-enablement in C5: a C5-qualified provider must be either a pure API/structured-output adapter or a CLI adapter with verified tool/write disablement. Any host-tool provider waits for X1 containment. **[open: which single provider C5 targets and whether it supports verifiable tool-off mode requires owner input and runtime evidence.]**
- **Affects:** Steps C5, X1; skill `apollo-agent-adapter`.

---

## Major Findings

### M1. Decision denial, expiry, restart-while-waiting, and replay keys are undefined
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Identity, workflow and decision*); `PLAN.md` (C0, C3).
- **Failure scenario:** Terminal states and CLI exit codes for decision denial vs. expiry are unspecified; a service restart during `waiting_for_input` or `queued` could wrongly mark a parked run `interrupted`; and decision replay semantics do not state whether replay is keyed by `(decision_id, idempotency_key)` or canonical choice payload.
- **Smallest resolution:** Freeze in C0: denial → `cancelled` (`decision_denied`), expiry → `failed` (`decision_expired`) with distinct CLI exit codes; preserve `waiting_for_input` and `queued` across restarts (only active `running`/`verifying`/publishing attempts become `interrupted`); key decision replay on `(decision_id, idempotency_key)` with canonical payload equality check.
- **Affects:** Steps C0, C2, C3; skills `apollo-contracts`, `apollo-core-module`.

### M2. Windows TOCTOU identity checks and immutable source byte pinning lack concrete verifiers
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Identity*; *Authority and verification boundaries*); `PLAN.md` (C3, C4); `skills/apollo-core-module/SKILL.md`; `skills/apollo-testing-release/SKILL.md`.
- **Failure scenario:** Path-prefix checks on Windows fail against junctions/symlinks, 8.3 names, case-folding, alternate data streams, and TOCTOU swaps. Pinning only `(path, sha256)` also cannot reopen exact source versions after a fixture is edited (C3/C4), and neither C3 nor C4 verifies symlink escape or grant revocation at effect time.
- **Smallest resolution:** Validate sources via open Windows file handles (`GetFinalPathNameByHandleW` / `BY_HANDLE_FILE_INFORMATION` inside canonical grant root, rejecting escaping reparse points), copy bounded source bytes into an immutable profile snapshot store at resolution, and add Windows symlink-escape and mid-run grant-revocation tests to C3.
- **Affects:** Steps C3, C4; skills `apollo-core-module`, `apollo-testing-release`.

### M3. Stream transport, snapshot/cursor atomicity, and pruned-cursor resync are unpinned
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Durable execution and effects*); `baseline/API.md`; `claude/ARCHITECTURE.md` (§5); `PLAN.md` (C0, C2).
- **Failure scenario:** `/v1/runs/{run_id}/events?after=…` leaves transport unchosen (SSE vs. poll vs. WebSocket); non-atomic snapshot + cursor reads can miss an event on reconnect; and retention pruning without a typed `cursor_expired` error breaks reconnectable streaming.
- **Smallest resolution:** Pick SSE (or HTTP long-poll) over loopback HTTP in C0, read run snapshot and `cursor_seq` in a single SQLite read transaction, keep coalesced transient deltas outside `seq`, and return `cursor_expired` to trigger snapshot resync when `after` predates retained events.
- **Affects:** Steps C0, C2, D1; skills `apollo-contracts`, `apollo-core-module`, `apollo-frontend`.

### M4. Wiki (W1) omits external-edit detection mechanics, cross-project skill rule, and retention pinning
- **File/section:** `PLAN.md` (W1); `docs/apollo-v1-core-architecture.md` (Q5); `skills/apollo-wiki-memory/SKILL.md`.
- **Failure scenario:** Without comparing workspace file bytes against the last-published hash (or separating generated vs. user blocks), routine Wiki writes can overwrite external user edits. Separately, Core artifact retention (Q5) can prune source snapshots still referenced by active Wiki receipts.
- **Smallest resolution:** Require optimistic base-hash checks on disk writes (conflict on external drift), prevent retention GC from pruning evidence pinned by active Wiki revisions (or define a tombstoned-evidence wire representation in C0), and add cross-project denial to `apollo-wiki-memory`.
- **Affects:** Steps C0 (retention hook), W1; skill `apollo-wiki-memory`.

### M5. Schedules (S1) omit occurrence-to-run idempotency binding and unattended decision policy
- **File/section:** `PLAN.md` (S1); `skills/apollo-scheduler/SKILL.md`.
- **Failure scenario:** Crashing between claiming an occurrence slot and persisting `run_id` can double-dispatch the slot on restart. Also, if a headless scheduled run triggers `waiting_for_input` with GUI closed, it can stall overlapping slots indefinitely.
- **Smallest resolution:** Derive Core submission idempotency keys deterministically from `(policy_id, policy_revision, occurrence_id)`; fail closed (or short-timeout fail) on unexpected decisions in unattended schedules without deadlocking future slots, and mark pre-edit missed slots skipped on policy revision changes.
- **Affects:** Step S1; skill `apollo-scheduler`.

### M6. Post-C4 parallel migration collision (W1/S1) and orphaned budget prerequisite (X1)
- **File/section:** `PLAN.md` (*Later slices*; final paragraph).
- **Failure scenario:** `PLAN.md` allows parallel worktrees after C4 while giving both W1 and S1 "sequential contract/migration ownership" over the same SQLite DB and `contracts/v1/`. Also, X1 requires "budget", yet no step in C1–C5 owns budget tracking or enforcement.
- **Smallest resolution:** Serialize W1/S1 DB migrations (or assign module-scoped migration/contract namespaces) and explicitly assign spend/usage budget enforcement to C5 or X1.0.
- **Affects:** Steps C5, W1, S1, X1.

---

## Minor Findings

### m1. Skill drift in `apollo-orchestrator` and `apollo-frontend` (Manager framing, stale design path, WebView2 XSS)
- **File/section:** `skills/apollo-orchestrator/SKILL.md`; `skills/apollo-frontend/SKILL.md`; `STACK.md`; `PLAN.md` (D1).
- **Conflict/scenario:** `apollo-orchestrator` states "The Manager proposes work", pulling a deferred abstraction into C1–C4. `apollo-frontend` points only to `artifacts/apollo-v0.0.0/...` (omitting `design/apollo-v1/` from `STACK.md`) and omits safe Markdown sanitization in WebView2 (XSS in WebView2 can invoke every Tauri bridge command) and Desktop-to-service boot/version-mismatch handling.
- **Smallest resolution:** Scope `apollo-orchestrator` to the fixed deterministic workflow in Core before Manager; update `apollo-frontend` to reference `design/apollo-v1/`, require sanitized Markdown rendering with no raw `file://` navigation, and specify service-attach/mismatch UX for D1.
- **Affects:** Steps C2–C4, D1; skills `apollo-orchestrator`, `apollo-frontend`.

### m2. `apollo-labs-docker` omits container-escape bans and Windows reboot orphan cleanup
- **File/section:** `skills/apollo-labs-docker/SKILL.md`; `claude/DECISIONS.md` (D5).
- **Failure scenario:** Without banning Docker socket mounts, privileged containers, and unrestricted host networking—and without label-based boot cleanup after a Windows/WSL2 reboot—Labs can leak or escape containment.
- **Smallest resolution:** Add non-privileged/no-docker-socket defaults and label-based startup sweeping to `apollo-labs-docker`. **[open: Docker Desktop/WSL2 resource-limit behavior requires Windows runtime evidence in X1.]**
- **Affects:** Step X1; skill `apollo-labs-docker`.

### m3. Idempotent replay after grant revocation and deterministic check failure state
- **File/section:** `docs/apollo-v1-core-architecture.md` (*Identity*; *Durable execution*); `PLAN.md` (C0, C3).
- **Failure scenario:** Replaying an idempotent `submit` after a project's read grant is revoked has ambiguous behavior (`403` vs. returning the existing historical run), and a deterministic check failure lacks an explicit transition rule.
- **Smallest resolution:** Freeze in C0 whether replay requires current read permission (`403` if revoked) or returns existing read-only metadata, and specify `verifying → failed` with attached `Check` records and no verified `ArtifactRef` on check failure.
- **Affects:** Steps C0, C2, C3; skills `apollo-contracts`, `apollo-core-module`.

---

## Three Most Important Decisions Before C0

1. **Windows loopback transport, single-writer lock, and credential lifecycle:** Choose between user-ACL'd Named Pipes vs. hardened loopback HTTP (per-boot rotated token, user-SID DACL discovery, `instance_id`, strict `Host`/`Origin` validation) plus OS-enforced profile lock. **[open]**
2. **Effect reconciliation and Stop-vs-publication commit boundary:** Freeze verify-before-publish, content-addressed internal blobs, deterministic recovery promotion vs. explicit `unresolved` retry lock, and the atomic cutoff where `succeeded` beats `stop`.
3. **Complete Core C0 wire & CLI contract:** Freeze project/grant registration, `decide`/`retry`/`artifact` CLI commands, decision denial/expiry/restart states, idempotency TTL/revocation behavior, and SSE/poll `cursor_expired` resync.

---

## Strongest Part to Preserve

**The headless-Core-first vertical slice with deterministic verification and a credential-free native bridge.** Proving one Windows CLI/service comparison workflow end-to-end—using pinned immutable source snapshots, a deterministic fixture adapter, independent code-level checks, crash-injection recovery, and zero-decision routine execution—*before* enabling Tauri, live LLM providers, Bun sidecars, Wiki, or schedules keeps one authoritative Rust service boundary and eliminates the premature multi-process complexity in Claude's v0 roadmap.
