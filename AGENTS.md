# Apollo repository instructions

Start with [PLAN.md](PLAN.md) for the next unblocked subtask and its verifier, then read [STACK.md](STACK.md) for ownership and naming. For Core work, use the [architecture draft](docs/core-architecture.md) until the corresponding contract is accepted in `contracts/v1/`. The Apollo rules here take precedence over the generic LeanLoop adapter below.

## Work in this repository

- Use English for source, engineering documents, commit messages and agent briefs. Reply to the owner in Vietnamese.
- Work one named subtask at a time. Add a checkbox only for work with a concrete outcome and verifier. Mark it complete after recording the result, and keep shared contract and migration changes sequential.
- Follow the batch sequence in PLAN. Reuse a warm target and verified binaries across focused local checks. Rebuild affected Cargo units and verify the changed behavior and its dependents. Use the full gate where the plan or CI calls for full qualification.
- Core owns domain behavior. The independent service owns transport, persistence and Windows integration. CLI and desktop call the same service API. Add modules as working entry points and focused tests need them. Check the applicable CLI and service gate before enabling a native screen.
- Use [Claude's handoff](artifacts/apollo-v0.0.0/README.md) as the active UX reference until D2.1 acceptance; the [v0.0.1 revision](artifacts/apollo-v0.0.1/README.md) is a candidate under review. Use `C:/Workspace/apollo` as a read-only prototype reference. Use reviewed assets and synthetic fixtures. Put one-off review inputs in ignored `state/reports/` and durable decisions in `docs/`.
- At handoff, overwrite `state/reports/<agent>.md` with the current subtask, changed files, actual verification results, and any blocker. In chat, return a short verdict and the report path. After acceptance, the coordinator keeps binding decisions in the plan, contract or architecture and may remove the temporary report. Keep temporary reports out of Git and out of `artifacts/`.
- When a handoff calls for Gemini review, run `.\scripts\review_with_gemini.ps1 -Candidate <sha> -BriefPath <path>` after committing the candidate. Put the scope and exact verification commands in the local brief. The script overwrites `state/reports/gemini.md` and retains the latest CLI result and diagnostics in the same directory. Review the reported evidence before accepting the milestone.

## Git workflow

- `main` is the stable branch. Use one release branch per version, named `dev/v<major>.<minor>.<patch>` such as `dev/v1.0.0`. A patch release uses the same pattern and starts from the relevant stable `main` commit. Use the version branch for sequential implementation and the release PR. For isolation, use a detached worktree at the agreed SHA and record the candidate commit in the handoff. Creating a task or worker branch requires explicit owner approval. This rule takes precedence over the LeanLoop commands below that create branches.
- Git tags mark accepted release milestones only. The owner authorizes each milestone tag after its exit gate passes. Use the milestone ID (`R1`, `R2`, and so on) for preview milestones and reserve `v<version>` for the approved stable release commit. Record ordinary task candidates by commit SHA.
- Keep bootstrap and planning changes unstaged until the owner starts official implementation. Before committing, confirm the intended version branch, review the exact diff, run the plan verifier and `git diff --check`, and verify that the index contains only the intended changes. Use `python scripts/leanloop/safe_commit.py -m "type(scope): summary" <paths>` to stage the explicit file list and commit one coherent change.
- Use a short English imperative summary. Use a lowercase scope for the affected area, such as `core`, `api`, `cli`, `desktop`, `wiki` or `schedule`.

| Type | Use for | Example |
| --- | --- | --- |
| `feat` | New behavior | `feat(core): admit scoped comparison tasks` |
| `fix` | Correct behavior | `fix(service): preserve evidence after restart` |
| `refactor` | Structural change with preserved behavior | `refactor(api): share request validation` |
| `test` | Verification code or fixtures | `test(cli): cover idempotent submission` |
| `docs` | Engineering or product documentation | `docs(core): record cancellation semantics` |
| `build` | Build tooling or package dependencies | `build(core): configure the Rust workspace` |
| `ci` | CI workflow changes | `ci(windows): run service contract checks` |
| `chore` | Repository maintenance | `chore(skills): sync project copies` |

- Changes enter `main` through a release PR from the matching version branch after its release gate passes and the owner authorizes release. Use **Squash and merge** so the release adds exactly one commit on top of the previous `main` tip. Name the commit `release: v<version>`, for example `release: v1.0.0`. Verify the new commit's sole parent is the recorded pre-merge tip, then tag the squash commit `v<version>`. The PR retains the detailed development history.

## Project skills

Use `core-module` for runtime ownership, `contracts` for API/CLI boundaries, and `testing-release` for verification gates. Load `agent-adapter`, `orchestrator`, `wiki-memory`, `scheduler`, `labs-docker` or `frontend` when that capability is in scope.

Edit project skills in `.agents/skills/`. Run `python scripts/sync_project_skills.py` to refresh Claude Code and Cursor copies, and `python scripts/sync_project_skills.py --check` to verify them. LeanLoop manages its own set through `scripts/leanloop/sync.py`.

<!-- LEANLOOP:ADAPTER:START -->
# LeanLoop — Codex adapter

**Spend tokens on decisions, not repetition.** Treat chat context as disposable; crystallize decisions and task state to disk.

## Start every task
1. Read `STACK.md` / `PLAN.md` when present, plus active task state (`python3 scripts/leanloop/task.py path`). Create missing planning files from templates before non-trivial work.
2. Use `state/REPOMAP.md` before exploratory reads; grep first, then ranged reads.
3. Run `python3 scripts/leanloop/git_guard.py` before editing. If the main tree is dirty, isolate the task in a Git worktree rather than touching existing changes.

## Hard rules
- Non-trivial code requires PLAN.md with per-step machine verifiers and explicit non-goals.
- STACK.md is project law; contracts are the source of truth for boundaries; DB changes use migrations.
- Parallel implementation is allowed only across isolated Git worktrees/branches. Never let workers share a working tree or Git index.
- Use risk-adaptive model routing: cheap execution for deterministic low-risk work; strongest available reasoning for security, concurrency, data loss, migrations, architecture-sensitive refactors, or ambiguous failures.
- Same error 3 times → stop, persist a stuck report under active task state, escalate.
- Gate every step: formatter/lint → typecheck → step verifier → impacted tests → domain gates → `git diff --check` → diff review.
- Commit only explicit paths (`python3 scripts/leanloop/safe_commit.py ...`); `git add .`, wildcard staging, and mixed-scope commits are forbidden.
- After a green step: commit → tick PLAN.md → refresh task checkpoint/handoff. Session end: write HANDOFF.
- Replies and delegated reports stay compressed; details belong in files, not repeated chat.

## Skills
Codex discovers canonical skills from `.agents/skills/`. Do not duplicate their descriptions here. Tier membership is defined once in `.leanloop/kit/skills.json`; use only skills relevant to the project/task.

Full workflow: `.leanloop/kit/PLAYBOOK.md`.
<!-- LEANLOOP:ADAPTER:END -->
