# LeanLoop upstream report: PreCompact hook output and nested working directories

Paste-ready issue or PR brief for the LeanLoop repository. Downstream fix: Apollo commit `bb06bd3cc000b8f7bda03a202d3fcd2e33efbcef`. The upstream checkout at `8442e9e` did not contain the fix when reviewed on 2026-12-24.

## Suggested title

`fix(hooks): emit plain PreCompact stdout and resolve the project root from nested working directories`

## Observed errors

**1. Rejected JSON output (every `/compact`).**

```text
PreCompact [python .leanloop/kit/.claude/hooks/precompact_checkpoint.py] failed: Hook JSON output validation failed — hookSpecificOutput.hookEventName: expected one of "PreToolUse" | "UserPromptSubmit" | "UserPromptExpansion" | "SessionStart" | "Setup" | "PreModelSwitch" | …

The hook's output was: {
  "hookSpecificOutput": {
    "hookEventName": "PreCompact",
    "customInstructions": "KEEP: ... Durable checkpoint: state/CHECKPOINT.md."
  }
}
```

**2. Relative script path from a nested working directory.** When the session's working directory is a subfolder, the hook commands resolve against that folder. For example, from a nested folder `artifacts/apollo-v0.0.1/compare`:

```text
can't open file '<checkout>\artifacts\apollo-v0.0.1\compare\.leanloop\kit\.claude\hooks\read_guard.py': [Errno 2] No such file or directory
```

The same applies to PreCompact and SessionStart. If the script is found, the old code used the raw `cwd` as the root, so it could write `state/CHECKPOINT.md` under the nested folder.

## Minimal repro

1. Install LeanLoop into a Git checkout on Windows with Git Bash. The generated hooks are `python .leanloop/kit/.claude/hooks/<hook>.py`.
2. In Claude Code, run `/compact` from the project root. Error 1 appears.
3. Run `cd state/reports` (any nested folder), then `/compact`. The hook cannot be found (error 2). With an absolute path but the old code, the hook would write state under `state/reports/state/`.

## Root causes

1. PreCompact does not accept `hookSpecificOutput`. On exit 0, Claude Code uses the hook's plain stdout as extra compaction instructions. Exit 2 blocks compaction.
2. `install.py` `desired_hook_commands` writes commands relative to the project directory, so they depend on the session's working directory.
3. `precompact_checkpoint.py` and `session_start.py` use `Path(data["cwd"] or os.getcwd())` as the project root, not the checkout or worktree that contains it.

## Changes to port (all in Apollo `bb06bd3`)

| Upstream file | Change |
| --- | --- |
| `.claude/hooks/_leanloop_state.py` | Add `project_root(cwd)`. It walks up from `cwd` to the nearest directory that has both `.git` (directory or worktree file) and a `.leanloop` directory. If none is found or `cwd` cannot be resolved (`OSError`), it falls back to the checkout holding the script (`Path(__file__).resolve().parents[N]`, where N matches the installed layout). |
| `.claude/hooks/precompact_checkpoint.py` | Print the guidance as plain stdout, followed by `Durable checkpoint: <rel>.` (after one space) only when the checkpoint path was resolved and written. Always return 0. Treat non-dict or invalid JSON as `{}`. Create the stub only when the checkpoint is missing or under 60 bytes, so an existing checkpoint is preserved. |
| `.claude/hooks/session_start.py` | Use `project_root(data.get("cwd"))`. Output is unchanged: SessionStart does support `hookSpecificOutput.additionalContext`. |
| `scripts/leanloop/install.py` | `desired_hook_commands` emits `f'{python_command} "$CLAUDE_PROJECT_DIR"/{hook_prefix}/<hook>.py'` for PreCompact, SessionStart and PreToolUse (Read). |

`read_guard.py` needs no output change, because PreToolUse accepts `hookSpecificOutput`. It is fixed by the anchored command alone.

## Downstream files an upgrade must reproduce

- `.claude/settings.json`: the three LeanLoop hook commands become `python "$CLAUDE_PROJECT_DIR"/.leanloop/kit/.claude/hooks/<hook>.py`. Unrelated user hooks and the `statusLine` entry are unchanged.
- `.leanloop/install.json`:
  - `claude.hook_commands` lists the new commands, so a later upgrade or uninstall can find and remove them.
  - Five `managed_files` sha256 digests change: the three hooks under `.leanloop/kit/.claude/hooks/` (`_leanloop_state.py`, `precompact_checkpoint.py` and `session_start.py`), `.leanloop/kit/scripts/leanloop/install.py`, and `scripts/leanloop/install.py`.
- The kit copy `.leanloop/kit/scripts/leanloop/install.py` is identical to `scripts/leanloop/install.py`.
- `doctor.py --strict` passes against the new digests.

## Required behavior

- **Plain stdout:** PreCompact emits text, never JSON.
- **Fail-open:** a JSON parse error, an unresolvable root or an unwritable state path (for example a regular file at `state`) still exits 0 with the guidance and no stderr. Only the checkpoint pointer is dropped.
- **Nested root and worktree resolution:** the hook finds the checkout from any nested `cwd`. A linked worktree (`.git` file) resolves to its own root, not the main checkout. A nested non-LeanLoop `.git` is skipped. A `cwd` outside any checkout falls back to the hook's checkout and creates nothing in that folder.
- **Checkpoint preservation:** an existing checkpoint of 60 bytes or more is never rewritten.
- **Upgrade from old to new:** an upgrade replaces the old relative commands. It does not duplicate them, and it preserves unrelated user hooks.
- **Idempotence:** a second upgrade changes nothing.
- **Uninstall:** removes only LeanLoop-managed hooks and the `statusLine`, and keeps unrelated user hooks.

## Validation executed downstream (Apollo, Windows, Git Bash)

These checks ran against `bb06bd3` and again in an independent Agy Neon review at `213648487489ef270b2ff77f077828991429beb6` (PASS). The hook and installer checks were local. The scratch scripts were not retained, so the commands below are the exact invocations; the inputs are as listed.

- **Exact settings command through Git Bash:**
  - Command: `"C:\Program Files\Git\bin\bash.exe" -c 'python "$CLAUDE_PROJECT_DIR"/.leanloop/kit/.claude/hooks/precompact_checkpoint.py'`, with `CLAUDE_PROJECT_DIR` set to the checkout (Windows and `/c/...` forms) and a JSON payload on stdin.
  - Inputs that each exited 0, with plain guidance and empty stderr: a root `cwd`, a `state/reports` `cwd`, a missing `cwd`, `{bad json`, `[1, 2, 3]`, and `{"cwd": 12345}`.
  - A checkout path with spaces worked.
  - The existing checkpoint SHA-256 was unchanged before and after, and no `state/reports/state` folder was created.
- **SessionStart and read_guard:** the exact settings commands, run from `state/reports`, both exited 0 with empty stderr.
- **Temporary-directory tests:**
  - With `LEANLOOP_TASK=synth-task-1`, the hook created `state/tasks/synth-task-1/CHECKPOINT.md`.
  - Root resolution passed four cases: a nested inner `.git`, a `cwd` outside any checkout, a worktree started from `crates/core/src`, and a blocked `state` path.
- **Installer lifecycle:** `merge_claude_settings` and `uninstall_claude_settings` ran in a temporary project, upgrading from pre-`bb06bd3` relative commands. The upgrade matched the committed `install.json` metadata, a second upgrade was idempotent, and uninstall preserved an unrelated user hook.
- **Repo checks:** `python scripts/leanloop/doctor.py --strict` and `python scripts/leanloop/sync.py --check` both exited 0.
- **Live Claude Code:** after the fix, `/compact` reported `PreCompact [python "$CLAUDE_PROJECT_DIR"/.leanloop/kit/.claude/hooks/precompact_checkpoint.py] completed successfully: KEEP: ... Durable checkpoint: state/CHECKPOINT.md.`

## Known limits and follow-ups

- **Only Git Bash was tested.** On Windows, Claude Code runs shell-form hooks in Git Bash when it is installed and falls back to PowerShell otherwise. The bare `"$CLAUDE_PROJECT_DIR"/...` form is unverified under that fallback. In PowerShell, `$CLAUDE_PROJECT_DIR` is not an environment variable reference (that would be `$env:CLAUDE_PROJECT_DIR`), so the path likely fails there. Before claiming cross-shell compatibility, verify a documented path form that works in every shell Claude Code can use. For example, check whether Claude Code expands `${CLAUDE_PROJECT_DIR}` itself, or have Python resolve the script from an environment variable.
- **Status line:** the `statusLine` command is still relative (`python .leanloop/kit/.claude/hooks/statusline.py`), and `statusline.py` reads the raw `cwd`. Fix this separately with the same anchoring and `project_root`.
- **Non-string `cwd`:** `project_root` catches only `OSError`, so `{"cwd": 12345}` raises `TypeError`. The callers' fail-open handling absorbs it today, but upstream should also catch `TypeError`.

## Upgrade risk if upstream stays unpatched

The downstream `install.json` records the patched files' digests. An upgrade overwrites any managed file whose current digest matches its recorded digest. An `install.py --upgrade` from the unpatched upstream would therefore silently restore the old files: the rejected JSON hook, the raw-`cwd` root and the relative commands. Doctor would then pass against the reverted digests, so nothing would flag the regression. Port this fix upstream before any downstream upgrade, or pin downstream upgrades until it lands.
