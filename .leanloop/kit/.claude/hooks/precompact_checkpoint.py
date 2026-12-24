#!/usr/bin/env python3
"""PreCompact: persist a task-scoped checkpoint and print keep/drop guidance.

Claude Code uses plain stdout from a PreCompact hook that exits 0 as extra
instructions for the compaction summary; PreCompact does not accept
``hookSpecificOutput``. This hook always exits 0 and never blocks compaction;
checkpoint failures only drop the checkpoint pointer.
"""
from __future__ import annotations

import datetime
import json
import sys

from _leanloop_state import active_task, project_root, state_dir

GUIDANCE = (
    "KEEP: architectural decisions, exact paths in flight, unresolved errors, "
    "PLAN step status, contract changes. DROP: file contents already applied, old "
    "tool output, resolved discussion."
)


def write_checkpoint(data: dict) -> str | None:
    root = project_root(data.get("cwd"))
    state = state_dir(root)
    state.mkdir(parents=True, exist_ok=True)
    cp = state / "CHECKPOINT.md"
    if not cp.exists() or cp.stat().st_size < 60:
        stamp = datetime.datetime.now().astimezone().isoformat(timespec="seconds")
        trigger = data.get("trigger") or "unknown"
        task = active_task(root)
        cp.write_text(
            f"# CHECKPOINT ({trigger} compact @ {stamp})\n\n"
            f"- Task: {task or 'default'}\n"
            "- PLAN step: \n- Decisions: \n- Open problem: \n"
            "- Files in flight: \n- Do NOT redo: \n",
            encoding="utf-8",
        )
    return cp.relative_to(root).as_posix()


def main() -> int:
    try:
        data = json.load(sys.stdin)
        if not isinstance(data, dict):
            data = {}
    except Exception:
        data = {}
    try:
        rel = write_checkpoint(data)
    except Exception:
        rel = None
    try:
        suffix = f" Durable checkpoint: {rel}." if rel else ""
        sys.stdout.write(GUIDANCE + suffix + "\n")
    except Exception:
        pass
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
