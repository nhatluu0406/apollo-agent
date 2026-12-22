#!/usr/bin/env python3
"""D2.8b capture evidence: read what the review host wrote and state what is and is not proven.

The host writes one PNG and one measurement file per cell (route, language, theme, width) into a
folder it was given. This module checks that every expected cell exists and is intact, hashes the
folder, and summarizes the measurements the page took of itself. It judges nothing visual: a capture
is `captured`, never `passed`. Reviewers and the paired comparison decide parity.
"""
from __future__ import annotations

import hashlib
import json
import statistics
from pathlib import Path

LANGS = ("en", "vi")
THEMES = ("light", "dark")
WIDTHS = (720, 1024, 1180, 1280)
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
# Proposed budgets (D2.8b), pending Codex acceptance. Each is about 2.3 times the worst value seen in
# two full runs on the development machine (route draw 73.2 ms, large Explorer search 13.7 ms, 370 nodes).
# The draws run against in-page stand-ins with no service latency, so they bound renderer work only.
BUDGETS = {"route_draw_max_ms": 150.0, "explorer_big_search_ms": 40.0, "cell_nodes_max": 850}
# Tolerances (D2.8b), from the same-build noise floor (mean abs difference p95 0.17, max 0.83 of 255;
# over 16 levels p95 0.2%, max 0.8%) and the shell geometry measured against v0.0.1 (0 CSS px for the
# sidebar, top bar, main and view; the limit leaves 2).
TOLERANCES = {"same_build_mean_abs": 1.5, "same_build_over16": 0.015, "shell_geometry_px": 2}
LANDMARKS = ("side", "topbar", "main", "view", "panel", "composer")


def is_uuid(part: str) -> bool:
    return len(part) == 36 and all(c == "-" if i in (8, 13, 18, 23) else c in "0123456789abcdefABCDEF" for i, c in enumerate(part))


def route_slug(route: str) -> str:
    """The Rust `route_slug`: a route's shape, with identifiers written `id`."""
    out, part = [], ""
    for ch in route.removeprefix("#/") + "\0":
        if ch.isascii() and (ch.isalnum() or ch == "-"):
            part += ch
            continue
        if part:
            out.append("id" if is_uuid(part) else part)
        part = ""
    return "_".join(out)


def cell_stem(name: str, width: int, theme: str, lang: str) -> str:
    return f"{name}-{width}-{theme}-{lang}"


def expected_stems(names: list[str]) -> list[str]:
    return [cell_stem(n, w, t, l) for l in LANGS for t in THEMES for w in WIDTHS for n in names]


def tree_digest(files: dict[str, str]) -> str:
    return hashlib.sha256("\n".join(f"{k} {v}" for k, v in sorted(files.items())).encode()).hexdigest()


def percentile(values: list[float], fraction: float) -> float:
    ordered = sorted(values)
    if not ordered:
        return 0.0
    return ordered[min(len(ordered) - 1, int(round(fraction * (len(ordered) - 1))))]


def timing_stats(values: list[float]) -> dict:
    ok = [v for v in values if v >= 0]
    if not ok:
        return {"count": 0}
    return {
        "count": len(ok),
        "median_ms": round(statistics.median(ok), 1),
        "p95_ms": round(percentile(ok, 0.95), 1),
        "max_ms": round(max(ok), 1),
        "timed_out": len(values) - len(ok),
    }


def budget_verdict(first_visit: dict, explorer_ms, capture: dict) -> dict:
    """Each measured value against its proposed budget. Over budget is recorded, never hidden."""
    checks = {}
    if first_visit.get("count"):
        checks["route_draw_max_ms"] = (first_visit["max_ms"], BUDGETS["route_draw_max_ms"])
    if isinstance(explorer_ms, (int, float)):
        if explorer_ms < 0:
            return {"status": "failed", "over": ["explorer_big_search_ms"], "checks": {}, "problem": "explorer search did not settle"}
        checks["explorer_big_search_ms"] = (explorer_ms, BUDGETS["explorer_big_search_ms"])
    cell = capture.get("draw_ms") if isinstance(capture, dict) else None
    if cell and cell.get("count"):
        checks["capture_cell_draw_max_ms"] = (cell["max_ms"], BUDGETS["route_draw_max_ms"])
    nodes = (capture.get("static_checks") or {}).get("max_nodes") if isinstance(capture, dict) else None
    if nodes:
        checks["cell_nodes_max"] = (nodes, BUDGETS["cell_nodes_max"])
    over = sorted(k for k, (value, limit) in checks.items() if value > limit)
    return {"status": "over_budget" if over else "within_budget", "over": over,
            "checks": {k: {"measured": v, "budget": b} for k, (v, b) in checks.items()}}


def summarize(folder: Path, scene_capture: dict | None, route_names: list[str]) -> dict:
    """Intactness and measurements of one capture folder against the routes the host reported."""
    if scene_capture is None:
        return {"status": "not_run", "reason": "no capture was requested"}
    want = expected_stems(route_names)
    files: dict[str, str] = {}
    missing: list[str] = []
    bad: list[str] = []
    overflow: list[str] = []
    unnamed: dict[str, int] = {}
    nodes: list[int] = []
    geometry: dict[str, dict] = {}
    for stem in want:
        png, meta = folder / f"{stem}.png", folder / f"{stem}.json"
        if not png.is_file() or not meta.is_file():
            missing.append(stem)
            continue
        data = png.read_bytes()
        if not data.startswith(PNG_MAGIC) or len(data) < 1000:
            bad.append(f"{stem}.png is not a plausible PNG ({len(data)} bytes)")
            continue
        try:
            metrics = json.loads(meta.read_text(encoding="utf-8"))
        except ValueError:
            bad.append(f"{stem}.json is not JSON")
            continue
        files[png.name] = hashlib.sha256(data).hexdigest()
        files[meta.name] = hashlib.sha256(meta.read_bytes()).hexdigest()
        if metrics.get("overflow"):
            overflow.append(stem)
        if metrics.get("unnamed_controls"):
            unnamed[stem] = metrics["unnamed_controls"]
        if isinstance(metrics.get("nodes"), int):
            nodes.append(metrics["nodes"])
        geometry[stem] = metrics.get("landmarks", {})
    cells = scene_capture.get("cells", [])
    expected_count = len(want)
    timed_out = [c.get("name") for c in cells if not isinstance(c.get("draw_ms"), (int, float)) or c["draw_ms"] < 0]
    if timed_out:
        bad.append(f"{len(timed_out)} cells did not settle: {timed_out[:3]}")
    complete = not missing and not bad and len(cells) == expected_count and len(files) == 2 * expected_count
    return {
        "status": "captured" if complete and not timed_out else "failed",
        "cells_expected": expected_count,
        "cells_reported": len(cells),
        "cells_intact": len(files) // 2,
        "missing": missing,
        "problems": bad,
        "folder": folder.name,
        "tree_sha256": tree_digest(files),
        "files": files,
        "static_checks": {
            "cells_with_overflow": overflow,
            "cells_with_unnamed_controls": len(unnamed),
            "unnamed_controls_total": sum(unnamed.values()),
            "max_nodes": max(nodes) if nodes else 0,
        },
        "draw_ms": timing_stats([c["draw_ms"] for c in cells if isinstance(c.get("draw_ms"), (int, float))]),
        "geometry": geometry,
    }
