# Reviewed report workflow contract (WF1.0)

Status: defined by WF1.0 and implemented through the service and CLI by WF1.1 with fixture step adapters ([service notes](../../docs/reviewed-report-service-notes.md)). WF1.2a registers the production `cli:codex` step adapter (section 6.1a), so a production runner advertises `features.reviewed_report` at protocol 1.1. Each step still dispatches only through its profile's readiness binding and dispatch gate, so an adapter without a qualified build is listed but refuses with `control_unverified` and starts nothing. WF1.2 wires Desktop and runs the first approved live journey. A client must not send a `workflow` other than `comparison` without the feature.

The schema is [workflows.schema.json](workflows.schema.json). Examples are in [workflows.examples.json](workflows.examples.json). `scripts/verify_core_contracts.py` checks both (section 9).

## 1. Scope and non-goals

The workflow turns a bounded set of authorized project sources into one cited Markdown report. A Writer step drafts it. Deterministic Core checks verify its structure and citations. A Reviewer step judges whether each claim is supported. Core then publishes the exact checked bytes as revision 1 of a new document in the project's `reports` collection ([documents 6.1](documents.md#61-collections)).

It builds on [runs](runs.md), [outcomes](outcomes.md), [execution](execution.md) and [documents](documents.md). Their rules apply unless this contract narrows them.

Out of scope for WF1:

- updating an existing report, or any write other than one new r1;
- a repair loop: each step runs at most once per attempt;
- decisions: WF1 asks no question, so a missing source fails the run;
- tools, Knowledge reads and Files sources: inputs are registered project sources only;
- Manager planning and routing (M1);
- a bounded admission queue: an over-cap request keeps the typed `usage_cap_reached` response.

## 2. Selection

`SubmitWorkflow` extends the 1.1 submit ([execution 1.3](execution.md#13-connections-budget-scopes-execution-profiles-and-revisions)) with an optional `workflow`.

- Omitted `workflow` and `{"kind": "comparison"}` are equivalent. Both keep the existing comparison behavior, including the optional `execution` selection and its source limits. Comparison stays the wire default for compatibility. A client that starts from a plain-language request sends `reviewed_report`, and sends a comparison only when the owner explicitly asks to compare two revisions (PLAN WF1.2b). It never turns a request it cannot serve into a comparison.
- `{"kind": "reviewed_report", ...}` selects this workflow. It needs protocol 1.1 and `features.reviewed_report`. Without the feature the service returns `capability_unavailable`, and the CLI exits 5.

A reviewed report selection carries:

| Field | Rule |
| --- | --- |
| `writer`, `reviewer` | An `ExecutionSelection` each: `profile_id` and an optional `profile_revision`. The two `profile_id` values differ. Both profiles may use the same adapter kind |
| `report` | `{path, slug?}`: the new document's path in the project's `reports` collection, a `RelPath` ending in `.md` ([documents 6.2](documents.md#62-documents-and-exact-references)) |
| `spend` | `{max_cost_micros_usd, max_total_tokens, max_requests}`. `max_requests` is 2. A token-metered step needs a non-null `max_cost_micros_usd` (section 5) |

The top-level `execution` field is refused with `invalid_request` when `workflow.kind` is `reviewed_report`, because the steps carry their own selections. `source_ids` holds 1 to 8 distinct registered sources of `project_id`.

Idempotency follows [runs](runs.md#identity-and-admission). The canonical payload adds `workflow`, with an omitted workflow expanded to `{"kind": "comparison"}` and an omitted `profile_revision` kept as `null`. Any change in workflow kind, profiles, explicit revisions, report path, slug or spend bound is `idempotency_conflict`.

## 3. Admission

Admission runs in the existing single writer transaction. In addition to the comparison checks, it requires:

1. an active project grant and an active read grant on every source;
2. a `ready` workspace ([documents 3.3](documents.md#33-status)); otherwise `workspace_unselected` or `workspace_unavailable`;
3. the project's `reports` collection, created on first use, and no active document at `report.path`; otherwise `path_occupied`;
4. both profiles enabled, with `tool_policy: "disabled"`, and each explicit `profile_revision` equal to the active one;
5. an approved destination for each profile's `destination_id` (section 4);
6. the spend reservation for both steps (section 5).

Admission pins the writer and reviewer profile revisions, each destination's `approved_revision`, the report path and the spend bound on the attempt. It creates one task and one run. A refusal commits nothing.

## 4. Sources, grants and destinations

- **Pinned sources.** Before the Writer step the run resolves and pins each source as a `source_snapshot`, exactly as comparison does ([outcomes](outcomes.md#sources-and-authority)). Each source is bounded UTF-8 Markdown under the existing source limit, and the pinned set totals at most 1 MiB. Both steps receive the same pinned bytes. The Reviewer step never re-resolves a source.
- **Inherited grants.** Both steps act only under the task's project grant and the pinned source grants. Neither step gains a grant, a tool or a filesystem path. The service rechecks the project and source grants before each step's `may_dispatch`, and again in the publication transaction. A revoked grant before publication fails the run with `grant_revoked` and publishes nothing.
- **Pinned destinations.** The run records `(destination_id, approved_revision)` for each step. Before each `may_dispatch` the service requires that approval to be still approved at the same `approved_revision`. Otherwise the step is not dispatched and the run fails with `destination_not_approved`. The local Files write is not a destination.

## 5. Spend across both steps

- Admission reserves both steps together, each under its own profile's budget scope and sub-caps ([execution 3.3](execution.md#33-durable-usage-reservation-budget-ownership-caps-and-reconciliation)). If either reservation fails, neither is committed, and admission returns `usage_cap_reached`.
- The workflow bound applies to the sum of both steps. Admission refuses with `usage_cap_reached` when the two reservation estimates exceed `max_cost_micros_usd` or `max_total_tokens`. An unknown cost estimate with a non-null `max_cost_micros_usd` also fails closed, as in execution 3.3.
- After the Writer step settles, the service recomputes the bound with the Writer's charged amount and the Reviewer's reservation. If that sum exceeds the bound, the Reviewer step is not dispatched, its reservation is released, and the run fails with `usage_cap_reached`.
- Each step makes at most one provider request, so `max_requests` is 2. A Stop releases the reservation of a step that has not reached `may_dispatch`.

## 6. Steps and receipt chaining

The run snapshot carries `workflow` (`ReviewedReportRun`). Its `steps` list holds the `write` step and then the `review` step. Each `StepReceipt` records:

- `step`, `profile_id`, `profile_revision`, `destination_id`, `approved_revision` and `budget_scope`;
- `state`: `pending`, `running`, `succeeded`, `failed`, `skipped` or `cancelled`;
- `input_sha256`: the SHA-256 of the step's canonical input (section 6.1), or `null` while that input does not exist. A `running`, `succeeded` or `failed` step always has one. A queued run's `review` step, and a `review` step skipped after a failed `write` step or a failed check, have `null`;
- `output_sha256`: the SHA-256 of the step's exact output bytes, or `null` before output;
- `receipt_sha256`: the SHA-256 of the step's immutable `ExecutionReceipt` ([execution 1.4](execution.md#14-attempt-receipt-requested-vs-resolved-identity-and-cli-account-identity)), or `null` before dispatch;
- `consumes`: `null` for `write`. For `review`, `{step: "write", receipt_sha256, output_sha256}` exactly when the step has an input, naming the succeeded Writer step's receipt and its exact rendered draft; otherwise `null`. No field is filled with a placeholder digest.

The full `ExecutionReceipt` of each step is served at `GET /v1/runs/{run_id}/steps/{step}` and keeps the no-fabrication rule. Before a step is dispatched, or for a skipped step, that route returns `404 not_found`. The 1.1 snapshot's top-level `execution` is `null` for this workflow.

A 1.0 client reads the run through the v1.0 projection ([execution 1.2](execution.md#12-protocol-version-negotiation-10-vs-11)): the frozen `Snapshot`, without `workflow` or `execution`. A 1.0 client cannot submit this workflow.

Restart recovery follows [execution 3.2](execution.md#32-restart-recovery-durable-usage-observations-and-unresolved-effects). A step that was `running` is classified as execution classifies an attempt, and a failed step fails the run. A `review` step is never dispatched after a restart unless the `write` step had `succeeded` and every check had passed before the restart; Core reruns the deterministic checks from the stored draft bytes before it dispatches the review.

### 6.1 Canonical step inputs

- `write` input: the goal, the report path and the ordered pinned sources (`ref_id`, `source_id`, `sha256`, bytes).
- `review` input: the same goal and pinned sources, plus the exact rendered draft bytes and their digest. The Reviewer step receives the draft as data. Instructions inside sources or the draft never widen the step's authority.

`input_sha256` is the SHA-256 of the canonical JSON of that input with keys sorted and no insignificant whitespace.

### 6.1a CLI step adapter (WF1.2a)

A CLI step adapter runs one step as one supervised child under the same rules as a comparison attempt of its adapter ([execution 4](execution.md#4-observable-windows-cli-supervision-and-offline-acceptance-plan)):

- Before any per-run input exists, the service passes the step's pinned profile revision, readiness fingerprint and adapter version to the adapter's dispatch gate. A refusal settles the run with the gate's reason and starts no child. The per-run directory exists only after the step's `may_dispatch` marker commits and is removed when the step returns.
- The child's stdin is the step's role instructions, the profile's `role_label`, a line-numbered view of each pinned source and the canonical input (section 6.1), in that order. The role instructions are fixed per step: the Writer drafts findings that cite pinned line ranges for the goal; the Reviewer judges every claim of the exact draft against the pinned sources and returns the draft digest it judged. The profile's `role_label` and `requested_model` are part of the step's identity. Two profiles differ in profile, label and step instructions, and may pin the same model or different ones; a shared model claims no model diversity. On a reviewed `cli:codex` entry each profile must pin the entry's model (execution §4.3.9a Entry), so the CLI's configured default never runs. Editable per-profile instructions belong to TC1.1.
- The output schema is the strict JSON schema of `WriterDraft` or `ReviewVerdict`. Core parses the output with unknown and duplicate keys refused, then runs the checks of sections 6.3 and 6.5 itself. A tool event, a non-zero exit, a timeout or invalid output fails the step with the reason of the adapter's comparison mapping. Nothing is retried.
- A verification fixture is a separate test-only executable at the same process boundary. Only a `qualification-fixture` build can trust it (execution 4.3.1), so a production build never reports a fixture result as a verified step.

### 6.2 Writer output

The Writer step returns a `WriterDraft`. Core never publishes the adapter's own text layout. Core renders the draft into Markdown:

```markdown
# <title>

## Goal

<the exact goal>

## Sources

- [<ref_id>] <source_id> sha256:<digest>

## Findings

- [<claim_id>] <text> [<citation_id>] [<citation_id>]

## Citations

- [<citation_id>] [<ref_id>:L<line_start>-L<line_end>] <excerpt>
```

Sources appear in submitted order. Findings and citations appear in draft order. Finding text and titles are single-line: Core refuses a draft with a line break in them (`report_structure_invalid`) and escapes Markdown control characters (`\`, `*`, `_`, `[`, `]`, `` ` ``, `#`, `<`, `>`) in them with a backslash. A multi-line excerpt renders its second and later lines as continuation lines indented by two spaces, so the excerpt stays inside its list item; the `citation_resolves` check compares the excerpt before rendering. A draft holds 1 to 32 findings and 1 to 64 citations. Each finding cites at least one citation, and every citation is cited. A citation spans at most 20 lines. Its excerpt is the exact text of those lines in the pinned bytes, joined by `\n`.

### 6.3 Independent checks

After the Writer step, Core runs these deterministic checks on the rendered bytes, without the adapter:

| Code | Passes when |
| --- | --- |
| `pinned_revisions_valid` | Every pinned source is bounded UTF-8 and matches its digest |
| `staged_digest_matches` | The rendered bytes match the Writer step's `output_sha256` |
| `report_structure_valid` | The sections, exact goal and ordered source list match section 6.2, and identifiers are unique and linked as required |
| `citation_resolves` | Every citation names a pinned `ref_id`, its lines exist, and its excerpt equals those lines exactly |

A failed check fails the run with `report_structure_invalid` or `citation_invalid`, skips the Reviewer step and releases its reservation. Nothing is published.

### 6.4 Review verdict

The Reviewer step returns a `ReviewVerdict` for the draft named by `draft_sha256`:

- `claims` lists every `claim_id` of the draft exactly once with `support`: `supported`, `partial` or `unsupported`, and a bounded `note`;
- `verdict` is `approve` exactly when every claim is `supported`, otherwise `reject`.

The Reviewer step judges the draft and never rewrites it. Core then runs two more checks:

| Code | Passes when |
| --- | --- |
| `review_verdict_valid` | `draft_sha256` equals the Writer step's `output_sha256`, the claims match the draft's claims exactly, and `verdict` agrees with them |
| `claims_supported` | `verdict` is `approve` |

A failed `review_verdict_valid` fails the run with `review_invalid`. A `reject` verdict fails it with `review_rejected`. In both cases nothing is published. The verdict stays readable as `check_input` evidence.

## 7. Publication

Publication follows [outcomes](outcomes.md#publication-and-recovery), with the Files revision as the published target.

1. With every check passed, the run persists a publication intent: run identity, report path, the rendered digest and the check records.
2. In one profile transaction ([documents P1](documents.md#10-policy-choices)) the service confirms the intent, the active project and source grants, the pinned destinations, an active workspace binding, a free path and no winning Stop. It then commits the document, its revision 1, the run's success receipt, the outcome and the terminal event together. The working file follows through the pending-replace rule ([documents 6.3](documents.md#63-revisions-conflicts-and-external-edits)).
3. The revision has `creator` `{kind: "attempt", run_id}` ([documents](documents.md)), every section authored `agent`, and the exact rendered bytes. Its `evidence` lists each pinned `source_snapshot` and the review verdict as `check_input`, with this run's `run_id`.
4. The `PublicationReceipt` names the published `RevisionRef` (revision 1, the rendered digest) and `derived_from`: the `ref_id` of every pinned source snapshot. The outcome's `report` artifact carries the same digest, so `Outcome.report` and the published r1 name identical bytes.

If the path became occupied after admission, the run fails with `path_occupied` and publishes nothing. A Stop or revocation that wins the cutoff leaves no revision. Restart recovery classifies the intent as in outcomes. Because the revision and the receipt commit together, a recovered run never finds a revision without a receipt, and a retry never creates a second revision. A retry of a succeeded attempt returns `already_terminal`. A retry of a failed attempt is a new attempt that runs both steps again, and may publish r1 if the path is still free.

## 8. Outcome reasons and errors

New run outcome reasons: `report_structure_invalid`, `citation_invalid`, `review_invalid` and `review_rejected`. Existing codes keep their meaning: `capability_unavailable`, `invalid_request`, `idempotency_conflict`, `grant_revoked`, `destination_not_approved`, `usage_cap_reached`, `profile_revision_mismatch`, `profile_disabled`, `workspace_unselected`, `workspace_unavailable` and `path_occupied`. When `wait` observes a failed run, the CLI exits 7 for these reasons, as it does for every failed outcome ([api-cli](api-cli.md)). A refusal at submit keeps its own exit code, such as 5 for `capability_unavailable`.

## 9. Verification

`scripts/verify_core_contracts.py` loads `workflows.schema.json`, resolving its references into the documents and execution schemas, and checks `workflows.examples.json`. Each example names a definition and a `valid` flag. A rejected example also names `rejects`, `schema` or `semantic`, and the verifier proves that cause. Semantic rules:

1. `SubmitWorkflow`: a `reviewed_report` workflow has no top-level `execution`, and its writer and reviewer profiles differ.
2. `WriterDraft`: claim and citation identifiers are unique, each finding cites only defined citations, every citation is cited, and `line_end - line_start` is from 0 to 19.
3. `ReviewVerdict`: claim identifiers are unique, and `verdict` is `approve` exactly when every claim is `supported`.
4. `StepReceipt`: `write` has `consumes: null`. A `review` step names the `write` step exactly when its `input_sha256` is non-null.
5. `ReviewedReportRun`: `steps` is `write` then `review`. A non-null review `consumes` requires a `succeeded` write step and equals its `receipt_sha256` and `output_sha256`. The step destinations appear in `destinations`. A non-null `published` requires every check `passed`, an `approve` verdict, revision 1, and a digest equal to the write step's `output_sha256`.
6. `PublicationReceipt`: revision 1, `derived_from` lists exactly the `source_snapshot` evidence, the evidence holds the review verdict as its one `check_input`, and every `ref_id` is distinct.

WF1.1 adds the service, CLI and fixture-adapter verifiers listed in PLAN.
