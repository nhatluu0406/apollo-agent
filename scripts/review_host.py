#!/usr/bin/env python3
"""D2.8a review-host proof: provenance, bundle exclusion and the single-session scene.

Builds the exact pair (`apollo.exe`, `apollo-runner.exe`) and the separate `native_review_host`
harness, records the renderer asset digests, checks that the distributed executable holds neither
the fixtures nor the review entry point, runs the one-window proof with a network capture and
writes one JSON report to `state/reports/review-host/`. The report keeps fixture, visual,
interactive accessibility and service integration evidence apart: this script produces fixture
evidence only and marks the other three `not_run`.
"""
from __future__ import annotations

import datetime as dt
import hashlib
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import frontend_verify as fv  # noqa: E402
from windows_verify import common_env  # noqa: E402

ROOT = fv.ROOT
SUITE = "native_review_host"
REPORT_DIR = ROOT / "state" / "reports" / "review-host"
# Strings of the review entry point. None may appear in the distributed executable or the UI.
ENTRY_TOKENS = ("APOLLO_REVIEW_HOLD", "APOLLO_REVIEW_REPORT", "review_host", "apollo-review-end")


def renderer_digests() -> dict:
    conf = json.loads(fv.TAURI_CONF.read_text(encoding="utf-8"))
    dist = (fv.DESKTOP / conf["build"]["frontendDist"]).resolve()
    files = {
        str(p.relative_to(dist)).replace("\\", "/"): hashlib.sha256(p.read_bytes()).hexdigest()
        for p in sorted(dist.rglob("*")) if p.is_file()
    }
    tree = hashlib.sha256("\n".join(f"{k} {v}" for k, v in files.items()).encode()).hexdigest()
    return {
        "frontend_dist": str(dist.relative_to(ROOT)),
        "tauri_conf_sha256": fv.sha256(fv.TAURI_CONF),
        "file_count": len(files),
        "tree_sha256": tree,
        "files": files,
    }


def entry_point_exclusion(desktop: Path, dist: Path) -> dict:
    exe = desktop.read_bytes()
    in_exe = [t for t in ENTRY_TOKENS if t.encode() in exe or t.encode("utf-16-le") in exe]
    in_ui = []
    for path in dist.rglob("*"):
        if path.is_file() and path.suffix.lower() in fv.UI_TEXT_SUFFIXES:
            text = path.read_text(encoding="utf-8", errors="replace")
            in_ui += [f"{path.name}: {t}" for t in ENTRY_TOKENS if t in text]
    ok = not in_exe and not in_ui
    return {"status": "passed" if ok else "failed", "in_apollo_exe": in_exe, "in_ui": in_ui}


def harness_exe() -> dict:
    found = sorted((ROOT / "target" / "debug").rglob(f"{SUITE}-*.exe"), key=lambda p: p.stat().st_mtime)
    if not found:
        return {"path": None, "sha256": None}
    return {"path": str(found[-1].relative_to(ROOT)), "sha256": fv.sha256(found[-1])}


def main() -> int:
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    env = common_env()
    source = fv.source_facts()
    pair = fv.prepare_pair((SUITE,), env, source, reuse=True)
    renderer = renderer_digests()
    dist = ROOT / renderer["frontend_dist"]
    exclusion = fv.bundle_exclusion(pair.desktop)
    entry = entry_point_exclusion(pair.desktop, dist)
    host_report = REPORT_DIR / f"host-{stamp}.json"
    env["APOLLO_REVIEW_REPORT"] = str(host_report)
    suite = fv.run_suite(SUITE, "fixture", env, REPORT_DIR, stamp)
    recheck = pair.recheck()
    scene = json.loads(host_report.read_text(encoding="utf-8")) if host_report.is_file() else None
    parts = [suite["status"], exclusion["status"], entry["status"], recheck["status"]]
    report = {
        "started_utc": stamp,
        "source": source,
        "pair": pair.facts(),
        "pair_recheck": recheck,
        "harness": harness_exe(),
        "renderer": renderer,
        "runtime": fv.runtime_facts(),
        "bundle_exclusion": exclusion,
        "entry_point_exclusion": entry,
        "suite": suite,
        "scene": scene,
        "evidence": {
            "fixture": "passed" if all(p == "passed" for p in parts) else "failed",
            "visual_parity": "not_run",
            "interactive_accessibility": "not_run",
            "service_integration": "not_run",
        },
    }
    path = REPORT_DIR / f"review-host-{stamp}.json"
    path.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"\n# review host: fixture evidence {report['evidence']['fixture']}\n  report: {path.relative_to(ROOT)}")
    return 0 if report["evidence"]["fixture"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
