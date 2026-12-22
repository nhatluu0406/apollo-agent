#!/usr/bin/env python3
"""D2.8b route and state ledger: validate the data and render `docs/frontend-review-ledger.md`.

The data lives beside the review host (`apps/desktop/tests/fixture/review_ledger.json`) because the
host reads the same file to decide which routes it must open. This script checks that every name the
ledger uses exists where it points: native fixture scenes, capture names, v0.0.1 reference scenes,
sidebar destinations and PLAN subtask identifiers. An action without a fixture must be explained by
the screen's `missing` list.

Usage: python scripts/review_ledger.py            validate and print the counts
       python scripts/review_ledger.py --write    also rewrite the generated document
       python scripts/review_ledger.py --check    fail when the document is out of date
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEDGER = ROOT / "apps" / "desktop" / "tests" / "fixture" / "review_ledger.json"
DOC = ROOT / "docs" / "frontend-review-ledger.md"
SCENES_RS = ROOT / "apps" / "desktop" / "tests" / "fixture" / "scenes.rs"
FIXTURE_DIR = ROOT / "apps" / "desktop" / "tests" / "fixture"
REVIEW_RS = FIXTURE_DIR / "review.rs"
COMPARE_SCENES = ROOT / "artifacts" / "apollo-v0.0.1" / "compare" / "scenes.js"
PLAN = ROOT / "PLAN.md"

SCHEMA = "apollo-review-ledger/1"
STATUSES = ("shipped", "fixture_only", "optional", "superseded")
EVIDENCE_KINDS = ("fixture", "visual", "accessibility", "service")
# Checks the review host itself performs. The host report lists the ones it observed.
HOST_CHECKS = ("files-write-intent", "notifications-read", "schedules-pause", "workspace-relocate-intent")
MILESTONES = tuple(f"R{n}" for n in range(1, 12)) + ("n/a",)
NO_OWNER = ("n/a", "open option")
SCREEN_KEYS = ("id", "title", "status", "routes", "reference", "frontend", "backend", "milestone", "actions", "states", "missing")
ACTION_KEYS = ("id", "label", *EVIDENCE_KINDS)
DIFFERENCE_KEYS = ("id", "area", "reference", "desktop", "kind", "decision")
DIFFERENCE_KINDS = ("intentional", "deferred", "open")


def load() -> dict:
    return json.loads(LEDGER.read_text(encoding="utf-8"))


def known_scenes() -> set[str]:
    return set(re.findall(r'"(fixture_[a-z0-9_]+)"', SCENES_RS.read_text(encoding="utf-8")))


def known_captures() -> set[str]:
    names: set[str] = set()
    for path in FIXTURE_DIR.glob("*.rs"):
        names |= set(re.findall(r'matrix(?:_in|_open)?\(\s*ui,\s*"([a-z0-9-]+)"', path.read_text(encoding="utf-8")))
    return names


def reference_scenes() -> set[str]:
    return set(re.findall(r'\{ id: "([a-z0-9-]+)"', COMPARE_SCENES.read_text(encoding="utf-8")))


def sidebar() -> set[str]:
    text = REVIEW_RS.read_text(encoding="utf-8")
    block = re.search(r"const SIDEBAR: \[&str; \d+\] = \[(.*?)\];", text, re.S)
    return set(re.findall(r'"([a-z]+)"', block.group(1))) if block else set()


def plan_ids() -> str:
    return PLAN.read_text(encoding="utf-8")


def screen_nav(screen: dict) -> list[str]:
    nav = screen.get("nav", [])
    return [nav] if isinstance(nav, str) else list(nav)


def problems(data: dict) -> list[str]:
    bad: list[str] = []
    if data.get("schema") != SCHEMA:
        bad.append(f"schema is {data.get('schema')!r}, expected {SCHEMA!r}")
    scenes, captures, refs, side, plan = known_scenes(), known_captures(), reference_scenes(), sidebar(), plan_ids()
    ids: set[str] = set()
    for diff in data.get("differences", []):
        did = diff.get("id", "<no id>")
        bad += [f"difference {did}: missing {key}" for key in DIFFERENCE_KEYS if key not in diff]
        if did in ids:
            bad.append(f"difference {did}: duplicate id")
        ids.add(did)
        if diff.get("kind") not in DIFFERENCE_KINDS:
            bad.append(f"difference {did}: kind {diff.get('kind')!r} is not one of {DIFFERENCE_KINDS}")
    if not data.get("differences"):
        bad.append("the ledger records no intentional, deferred or open difference from the design")
    seen_ids: set[str] = set()
    seen_routes: dict[str, str] = {}
    nav_seen: set[str] = set()
    for screen in data.get("screens", []):
        sid = screen.get("id", "<no id>")
        where = f"screen {sid}"
        bad += [f"{where}: missing {key}" for key in SCREEN_KEYS if key not in screen]
        if sid in seen_ids:
            bad.append(f"{where}: duplicate id")
        seen_ids.add(sid)
        if screen.get("status") not in STATUSES:
            bad.append(f"{where}: status {screen.get('status')!r} is not one of {STATUSES}")
        if screen.get("milestone") not in MILESTONES:
            bad.append(f"{where}: milestone {screen.get('milestone')!r} is not a release milestone")
        for key in ("frontend", "backend"):
            value = screen.get(key)
            if value not in NO_OWNER and not re.search(rf"\b{re.escape(str(value))}\b", plan):
                bad.append(f"{where}: {key} owner {value!r} is not a PLAN subtask")
        reference = screen.get("reference")
        if reference is not None and reference not in refs:
            bad.append(f"{where}: reference scene {reference!r} is not in the v0.0.1 comparison")
        for nav in screen_nav(screen):
            nav_seen.add(nav)
        for route in screen.get("routes", []):
            hash_, title = route.get("hash"), route.get("title")
            if not (isinstance(hash_, str) and hash_.startswith("#/") and title):
                bad.append(f"{where}: route {route!r} needs a hash and a title")
            elif not route.get("dynamic"):
                if hash_ in seen_routes and seen_routes[hash_] != sid and hash_ != "#/home" and hash_ != "#/chat":
                    bad.append(f"{where}: route {hash_} is also listed by {seen_routes[hash_]}")
                seen_routes.setdefault(hash_, sid)
        if screen.get("status") in ("superseded", "optional"):
            if not screen.get("note"):
                bad.append(f"{where}: a {screen.get('status')} entry needs a note")
            continue
        if not screen.get("routes"):
            bad.append(f"{where}: a {screen.get('status')} screen needs at least one route")
        if not screen.get("actions"):
            bad.append(f"{where}: a {screen.get('status')} screen needs principal actions")
        action_ids: set[str] = set()
        gap = False
        for action in screen.get("actions", []):
            aid = action.get("id", "<no id>")
            here = f"{where} action {aid}"
            bad += [f"{here}: missing {key}" for key in ACTION_KEYS if key not in action]
            if aid in action_ids:
                bad.append(f"{here}: duplicate id")
            action_ids.add(aid)
            fixture = action.get("fixture", "")
            if fixture == "missing":
                gap = True
            elif fixture.startswith("scene:"):
                if fixture[6:] not in scenes:
                    bad.append(f"{here}: fixture scene {fixture[6:]!r} does not exist")
            elif fixture.startswith("host:"):
                if fixture[5:] not in HOST_CHECKS:
                    bad.append(f"{here}: host check {fixture[5:]!r} is unknown")
            else:
                bad.append(f"{here}: fixture {fixture!r} must be scene:<name>, host:<check> or missing")
            visual = action.get("visual", "")
            if visual.startswith("capture:"):
                if visual[8:] not in captures:
                    bad.append(f"{here}: capture {visual[8:]!r} is not written by any scene")
            elif visual != "not_run":
                bad.append(f"{here}: visual {visual!r} must be capture:<name> or not_run")
            if action.get("accessibility") != "not_run":
                bad.append(f"{here}: interactive accessibility is not_run until D2.12")
            service = action.get("service", "")
            if service.startswith("suite:"):
                if not (ROOT / "apps" / "desktop" / "tests" / f"{service[6:]}.rs").is_file():
                    bad.append(f"{here}: suite {service[6:]!r} does not exist")
            elif service.startswith("gate:"):
                if not re.search(rf"\b{re.escape(service[5:])}\b", plan):
                    bad.append(f"{here}: gate {service[5:]!r} is not a PLAN subtask")
            elif service != "n/a":
                bad.append(f"{here}: service {service!r} must be suite:<name>, gate:<subtask> or n/a")
        if gap and not screen.get("missing"):
            bad.append(f"{where}: an action has no fixture, so `missing` must say what is absent")
    if nav_seen != side:
        bad.append(f"navigation: ledger has {sorted(nav_seen - side)} the sidebar lacks and lacks {sorted(side - nav_seen)}")
    return bad


def counts(data: dict) -> dict:
    out = {"screens": 0, "routes": 0, "actions": 0, "no_fixture": 0, "no_capture": 0}
    for screen in data["screens"]:
        out["screens"] += 1
        out["routes"] += len(screen["routes"])
        for action in screen["actions"]:
            out["actions"] += 1
            out["no_fixture"] += action["fixture"] == "missing"
            out["no_capture"] += action["visual"] == "not_run"
    return out


def cell(text: str) -> str:
    return text.replace("|", "\\|")


def render(data: dict) -> str:
    total = counts(data)
    lines = [
        "# Frontend review ledger",
        "",
        "Generated by `python scripts/review_ledger.py --write` from "
        "[review_ledger.json](../apps/desktop/tests/fixture/review_ledger.json). Edit the data, not this page. "
        "The [review host](frontend-verification.md#review-session) opens every listed route in one window "
        f"and compares it with the [{data['design']} design](../artifacts/apollo-v0.0.1/README.md).",
        "",
        f"{total['screens']} entries, {total['routes']} routes and {total['actions']} principal actions. "
        f"{total['no_fixture']} actions have no fixture and {total['no_capture']} have no capture. "
        "Fixture, visual, accessibility and service evidence stay separate. Interactive accessibility is "
        "`not_run` until D2.12, and no service result is claimed for a fixture-only screen.",
        "",
        "| Status | Meaning |",
        "| --- | --- |",
        "| shipped | In the production renderer with qualified operations |",
        "| fixture_only | Production shows the unavailable view until its integration gate passes |",
        "| optional | Open product option with no accepted screen |",
        "| superseded | Replaced by another screen or by a test harness |",
        "",
    ]
    lines += [
        "## Differences from the design",
        "",
        "`intentional` differences are decided and labeled. `deferred` ones wait for the named integration. "
        "`open` ones need a decision before D2.12.",
        "",
        "| Area | v0.0.1 | Desktop | Kind | Decision |",
        "| --- | --- | --- | --- | --- |",
    ]
    for diff in data["differences"]:
        lines.append("| " + " | ".join(cell(x) for x in (diff["area"], diff["reference"], diff["desktop"], f"`{diff['kind']}`", diff["decision"])) + " |")
    lines.append("")
    for screen in data["screens"]:
        lines += [f"## {screen['title']}", ""]
        facts = [
            f"Status `{screen['status']}`",
            f"frontend {screen['frontend']}",
            f"service {screen['backend']}",
            f"milestone {screen['milestone']}",
        ]
        if screen.get("reference"):
            facts.append(f"reference scene `{screen['reference']}`")
        lines += [", ".join(facts) + ".", ""]
        if screen["routes"]:
            lines += ["Routes: " + ", ".join(f"`{r['hash']}`" for r in screen["routes"]) + ".", ""]
        if screen.get("note"):
            lines += [screen["note"], ""]
        if screen["states"]:
            lines += ["States: " + ", ".join(screen["states"]) + ".", ""]
        if screen["actions"]:
            lines += ["| Principal action | Fixture | Visual | Accessibility | Service |", "| --- | --- | --- | --- | --- |"]
            for action in screen["actions"]:
                lines.append("| " + " | ".join(cell(x) for x in (action["label"], *(f"`{action[k]}`" for k in EVIDENCE_KINDS))) + " |")
            lines.append("")
        for gap in screen["missing"]:
            lines += [f"Missing: {gap}", ""]
    return "\n".join(lines).rstrip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data = load()
    bad = problems(data)
    for line in bad:
        print(f"ledger: {line}")
    if bad:
        return 1
    text = render(data)
    if args.write:
        DOC.write_text(text, encoding="utf-8", newline="\n")
    if args.check and (not DOC.is_file() or DOC.read_text(encoding="utf-8") != text):
        print("ledger: docs/frontend-review-ledger.md is out of date; run with --write")
        return 1
    print("ledger ok: " + ", ".join(f"{v} {k.replace('_', ' ')}" for k, v in counts(data).items()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
