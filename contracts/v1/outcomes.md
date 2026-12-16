# Grants, decisions and verified outcomes

## Sources and authority

Projects and Markdown sources are registered under explicit owner read grants through the authenticated provisioning API/CLI (or synthetic profile fixtures for isolated tests). Source references are opaque registered IDs scoped to a project. The project folder is the authority boundary: registration and resolution verify the opened Windows directory and file handles against the authorized scope, reject out-of-root paths, cross-project IDs and escaping reparse points, and pin bounded immutable bytes with a revision ID and SHA-256 digest before comparison. Project and read authority are checked at registration, scoped metadata reads, resolution and again before final receipt. Revocation is idempotent and disables new work and subsequent report/evidence reads; replaying an earlier registration key after revocation returns the original receipt without restoring authority.

The routine submits two ordered source references and has zero decisions. When exactly one required reference is missing, the run may request one selection from the eligible registered sources. Any explicit invalid or unauthorized reference fails closed. An incomplete request with no valid selection fails with `input_unavailable`.

## Decision and checks

A decision binds its UUID, run ID, kind `select_source`, permitted opaque option IDs, and expiry in UTC. First valid selection resumes the same run after checking the selected source's current grant. Denial settles the run as failed with `decision_denied`. Expiry settles it as failed with `decision_expired`, even when detected during restart. Stop settles an outstanding decision with the run. Identical replay of an accepted decision response returns its recorded confirmation to the authenticated history caller without resuming again. A changed response returns `decision_conflict`. An unanswered decision closed by expiry or Stop rejects late responses with `decision_closed`. Response handling, state/event changes and the response receipt commit together.

The deterministic comparison adapter stages Markdown without publishing. An independent verifier checks the pinned revisions, resolves each citation and checks compliance with the required output and exact staged digest. Persist each check with a code, pass/fail and relevant exact evidence references. A failed check yields a failed outcome and no verified report reference.

An outcome carries the terminal state, a reason when applicable, checks and exact artifact/evidence references. For runs using an external CLI or cloud execution profile under v1.1, the attempt's immutable execution receipt and reconciled usage live on the versioned run snapshot defined in [execution.md](execution.md#31-single-authoritative-attempt-receipt) while `Outcome`, `report`, `evidence` immutability, and independent verification remain unchanged. An artifact reference identifies an owned immutable report for one run. An evidence reference identifies one immutable snapshot or recorded check input for that run. References carry IDs and SHA-256 digests and resolve by run plus reference ID. The service rechecks current authorization before serving report or evidence contents. If retained metadata remains and bytes are unavailable, return `evidence_unavailable`. Open references never resolve through the current source filename.

## Publication and recovery

1. Verify staged bytes. Under the state owner, persist publication intent with successful check records, run identity, owned target identity and expected digest before moving bytes.
2. Publish only to the internal data root. Use a unique per-intent target, with staging and final locations on the same volume. C3 and C4 qualify a no-replace publication primitive and retained identity evidence on Windows. Treat a pre-existing or unprovable destination as ambiguous.
3. In one transaction, confirm the verified intent, proven destination ownership, current grant, and absence of a winning Stop. Commit the final receipt, successful outcome and terminal event. Only this receipt exposes the report through the API.
4. On restart, serialize recovery before accepting mutations. First classify ownership. If ownership or settlement is ambiguous, keep the target inaccessible, retain evidence and set `reconciliation_required` on the interrupted outcome. An existing digest match alone does not establish ownership. When ownership is proven or the effect is proven absent, settle as cancelled if Stop won, failed with `grant_revoked` if authority is gone, or succeeded if the original verifying run has proven owned bytes and passed checks. Otherwise settle as interrupted. An owned blob without a success receipt stays quarantined.

Core never creates a verified report on a failed, cancelled or interrupted attempt. Active grants authorize new work. A matching admission replay and a separately authorized historical read exercise different permissions.

## Acceptance

- Compare two authorized pinned revisions with zero decisions. With one missing input, answer once and prove same-run continuation. Exercise denial, expiry, stale or conflicting replies and revocation after an option is offered.
- Reject a Windows path escape and a replaced source that cannot be proved in scope. Verify exact historical evidence after the source changes. Test unrecoverable or unauthorized reads without fallback to current bytes.
- Inject failures before intent, after intent, after owned publication and after receipt. Verify exact recovery and a blocked retry when ownership is ambiguous. Run Stop and live revocation on both sides of the final receipt cutoff.
