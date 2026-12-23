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


def project_root(cwd: str | os.PathLike[str] | None = None) -> Path:
    """Return the LeanLoop checkout or worktree that contains ``cwd``.

    A hook may run from a nested directory such as ``state/reports``. Walk up to
    the nearest directory holding both a Git marker (``.git`` directory or
    worktree file) and ``.leanloop``. Fall back to the checkout that holds this
    script so state never lands in an arbitrary nested folder.
    """
    try:
        start = Path(cwd or os.getcwd()).resolve()
    except OSError:
        start = None
    if start is not None:
        for candidate in (start, *start.parents):
            if (candidate / ".git").exists() and (candidate / ".leanloop").is_dir():
                return candidate
    return Path(__file__).resolve().parents[4]


def state_dir(root: Path) -> Path:
    task = active_task(root)
    return root / "state" / "tasks" / task if task else root / "state"
