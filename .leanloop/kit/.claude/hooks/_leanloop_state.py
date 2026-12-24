#!/usr/bin/env python3
"""Shared state-path helpers for Claude hooks. Stdlib only."""
from __future__ import annotations

import os
import re
from pathlib import Path

SLUG_RE = re.compile(r"^[a-z0-9][a-z0-9._-]{0,63}$")


def active_task(root: Path) -> str | None:
    value = os.environ.get("LEANLOOP_TASK", "").strip().lower()
    if not value:
        try:
            value = (root / "state" / "CURRENT_TASK").read_text(encoding="utf-8").strip().lower()
        except OSError:
            return None
    return value if SLUG_RE.fullmatch(value) else None


def _script_checkout() -> Path:
    """Return the checkout that holds these hooks.

    The hooks live at ``.claude/hooks`` in the LeanLoop source checkout and at
    ``.leanloop/kit/.claude/hooks`` in an installed project.
    """
    root = Path(__file__).resolve().parents[2]
    if root.name == "kit" and root.parent.name == ".leanloop":
        return root.parent.parent
    return root


def _is_leanloop_root(candidate: Path) -> bool:
    if not (candidate / ".git").exists():
        return False
    return (candidate / ".leanloop").is_dir() or (candidate / ".claude/hooks/_leanloop_state.py").is_file()


def project_root(cwd: object = None) -> Path:
    """Return the LeanLoop checkout or worktree that contains ``cwd``.

    A hook may run from a nested directory such as ``state/reports``. Walk up to
    the nearest directory holding both a Git marker (``.git`` directory or
    worktree file) and LeanLoop (an installed ``.leanloop`` directory or the
    source hooks). Fall back to the checkout that holds this script so state
    never lands in an arbitrary nested or unrelated folder.
    """
    try:
        start = Path(cwd if isinstance(cwd, (str, os.PathLike)) and cwd else os.getcwd()).resolve()
    except (OSError, TypeError, ValueError):
        start = None
    if start is not None:
        for candidate in (start, *start.parents):
            try:
                if _is_leanloop_root(candidate):
                    return candidate
            except OSError:
                continue
    return _script_checkout()


def state_dir(root: Path) -> Path:
    task = active_task(root)
    return root / "state" / "tasks" / task if task else root / "state"
