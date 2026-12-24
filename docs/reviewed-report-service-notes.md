# Reviewed report service notes (WF1.1)

These notes record how the service implements [the workflows contract](../contracts/v1/workflows.md) where the contract leaves a choice. A later contract revision may adopt or replace them.

## Exposure

The runner advertises `features.reviewed_report` under protocol 1.1 only when its executor holds a `ReportStepAdapter` (`crates/service/src/reviewed_report.rs`). No production step adapter exists yet, so production stays fail-closed and a `reviewed_report` submit returns `capability_unavailable` (CLI exit 5). Tests register fixture step adapters beside the readiness fakes. A live adapter registers only after its own qualification gate.

## Store

Migration v9 (`DB_SCHEMA_VERSION = 9`) adds:

- `wf_runs`: the immutable selection, pinned destination, retained draft, checks, verdict and publication receipt of each reviewed report run;
- `wf_steps`: the `write` and `review` rows with state, input and output digests, slot and usage reservation, and the sealed `ExecutionReceipt` JSON and digest.

Each step holds its own concurrency slot and usage reservation. The usage ledger counts `wf_steps` reservations beside ordinary attempts. A step settles its usage when it ends, so the Reviewer's spend bound sees the Writer's actual usage. Admission counts one slot per run in a scope: a run whose own step already holds the slot in a profile's scope is not counted against it, so Writer and Reviewer profiles of one adapter kind run in sequence. A step whose effect cannot be proven absent keeps its slot; the run settles `interrupted` with `reconciliation_required`, retry is refused, and reconciliation releases the slot only when every step and attempt effect of the run is proven absent. Retry rechecks the `reviewed_report` feature and the selected workspace.

## Admission and dispatch

- Admission checks the workspace, the report path in the project's `reports` collection (created on first use), both profiles' readiness and destinations, and the spend bound in one transaction. A refusal commits nothing.
- The service pins source bytes once before the Writer step. Both steps receive the same pinned bytes, even if the file changes on disk.
- Before each step it rechecks grants, the destination approval and readiness. A loss settles the run with the existing reason, and the unstarted step becomes `skipped`.
- Every run transaction sweeps unstarted steps of a terminal run: `pending` becomes `skipped`, or `cancelled` when the run was cancelled. A running step of a terminal run becomes `failed` or `cancelled`.

## Publication

The document revision and the run's terminal receipt commit in one SQLite transaction (`Workspaces::publish_reviewed_report`). A Stop, revocation or occupied path detected inside it rolls back both, so a run never reports a revision that does not exist, and a revision never exists without its run receipt.

## Unresolved step effects and Stop

`exec_settle_effect_unresolved` (`crates/service/src/store/exec.rs`) re-holds only `exec_usage_reservations.slot_held` on its already-terminal branch, not `wf_steps.slot_held`. For a reviewed report this branch cannot leave a step slot released, traced at the WF1.2 batch:

1. The step path first calls `wf_finish_step` with `effect_unresolved`. That marks the step `unresolved` and seals it, and `settle_step_usage_in_tx` keeps `slot_held = 1` while the reservation is still `reserved`.
2. A step reservation is settled earlier only by `sweep_terminal_steps`, which runs only after a transaction has made the run terminal. No transaction does that while the executor holds a running step. Stop on a `running` run only sets `cancel_requested` (`evaluate_stop`). Revocation settles no run. WF1 asks no decision. Publication follows both steps. Start-up recovery runs in a new process, where no step finish follows.
3. `exec_resolve_effect` and reconciliation release `wf_steps.slot_held` together with the attempt rows.

A later change that settles a running reviewed report run outside the executor, such as a forced Stop, must re-hold `wf_steps.slot_held` for steps whose `effect_state` is `unresolved` in the same transaction.

## Restart

Start-up recovery settles a running reviewed report run as `interrupted`. A running step that cannot prove its result becomes `unresolved`. A retry admits a new attempt with the stored selection, reruns both steps and publishes r1 once. A succeeded run cannot be retried, and its path stays occupied.
