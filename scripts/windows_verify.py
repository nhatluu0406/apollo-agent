"""Focused and full Windows verification orchestration (O1.7)."""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import time
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

FULL_FALLBACK_PREFIXES = (
    "Cargo.toml",
    "Cargo.lock",
    ".github/",
    "contracts/",
    "crates/",
    "rust-toolchain",
    "rust-toolchain.toml",
    "migrations/",
)

FULL_FALLBACK_CONTAINS = (
    "/migrations/",
    "scripts/sync_project_skills.py",
    "scripts/leanloop/",
)

FOCUSED_SLICES: dict[str, tuple[str, ...]] = {
    "cli_harness": (
        "cargo",
        "test",
        "-j",
        "1",
        "--locked",
        "-p",
        "apollo-cli",
        "--test",
        "openai_smoke_harness_gates",
        "--",
        "--test-threads=1",
    ),
    "cli_runner_shutdown": (
        "cargo",
        "test",
        "-j",
        "1",
        "--locked",
        "-p",
        "apollo-cli",
        "--test",
        "runner_shutdown_cli",
        "--",
        "--test-threads=1",
    ),
    "desktop_launcher": (
        "cargo",
        "test",
        "-j",
        "1",
        "--locked",
        "-p",
        "apollo-desktop",
        "--test",
        "startup_deadline",
        "--test",
        "launcher_v4",
        "--test",
        "launcher_race",
        "--test",
        "portable_paths",
        "--",
        "--test-threads=1",
    ),
}


@dataclass(frozen=True)
class RouteDecision:
    mode: str
    reason: str
    slices: tuple[str, ...]


def git_diff_paths(base: str) -> list[str] | None:
    completed = subprocess.run(
        ["git", "diff", "--name-only", base, "HEAD"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if completed.returncode != 0:
        return None
    return [line.strip() for line in completed.stdout.splitlines() if line.strip()]


def requires_full_gate(paths: Iterable[str]) -> str | None:
    for path in paths:
        normalized = path.replace("\\", "/")
        for prefix in FULL_FALLBACK_PREFIXES:
            if normalized == prefix or normalized.startswith(prefix):
                return f"matched full-only prefix: {prefix!r} in {normalized!r}"
        for needle in FULL_FALLBACK_CONTAINS:
            if needle in normalized:
                return f"matched full-only pattern: {needle!r} in {normalized!r}"
    return None


def path_eligible_for_focused_gate(path: str) -> bool:
    normalized = path.replace("\\", "/")
    if requires_full_gate([path]):
        return False
    if normalized.startswith("apps/cli/"):
        return True
    if normalized.startswith("apps/desktop/"):
        return True
    if normalized.startswith("scripts/openai"):
        return True
    return False


def route_focused_slices(paths: list[str]) -> set[str]:
    chosen: set[str] = set()
    for path in paths:
        normalized = path.replace("\\", "/")
        if normalized.startswith("apps/cli/") or normalized.startswith("scripts/openai"):
            chosen.update({"cli_harness", "cli_runner_shutdown"})
        if normalized.startswith("apps/desktop/"):
            chosen.add("desktop_launcher")
    return chosen


def decide_route(paths: list[str] | None) -> RouteDecision:
    if paths is None:
        return RouteDecision("full", "git diff unavailable; conservative full gate", ())
    if not paths:
        return RouteDecision("full", "empty diff; conservative full gate", ())
    full_reason = requires_full_gate(paths)
    if full_reason:
        return RouteDecision("full", full_reason, ())
    outside = [p for p in paths if not path_eligible_for_focused_gate(p)]
    if outside:
        sample = ", ".join(outside[:5])
        suffix = "…" if len(outside) > 5 else ""
        return RouteDecision(
            "full",
            f"diff includes paths outside focused CLI/desktop domains ({sample}{suffix})",
            (),
        )
    slices = route_focused_slices(paths)
    if not slices:
        sample = ", ".join(paths[:5])
        suffix = "…" if len(paths) > 5 else ""
        return RouteDecision(
            "full",
            f"no focused slice mapping for diff ({sample}{suffix}); conservative full gate",
            (),
        )
    return RouteDecision(
        "focused",
        f"diff touches {len(paths)} path(s); running slices: {', '.join(sorted(slices))}",
        tuple(sorted(slices)),
    )


def inventory_before_after() -> str:
    lines = ["# integration test binaries (apollo-cli)",]
    cli_tests = sorted((ROOT / "apps/cli/tests").glob("*.rs"))
    for path in cli_tests:
        lines.append(f"  - {path.name}")
    lines.append("# named qualification (ignored in default cargo test --workspace)")
    lines.append("  - runner_shutdown_release_probe.rs (via scripts/windows_release_probe.py)")
    return "\n".join(lines)


def run_step(name: str, cmd: tuple[str, ...], env: dict[str, str]) -> float:
    print(f"\n==> {name}\n$ {' '.join(cmd)}")
    started = time.perf_counter()
    completed = subprocess.run(cmd, cwd=ROOT, env=env, check=False)
    elapsed = time.perf_counter() - started
    if completed.returncode != 0:
        raise SystemExit(
            f"{name} failed (exit {completed.returncode}) after {elapsed:.1f}s"
        )
    print(f"<== {name} ok ({elapsed:.1f}s wall)")
    return elapsed


def common_env() -> dict[str, str]:
    env = os.environ.copy()
    env.setdefault("CARGO_INCREMENTAL", "0")
    return env


def run_focused(slice_names: tuple[str, ...] | None, ci: bool) -> int:
    env = common_env()
    names = slice_names or tuple(FOCUSED_SLICES)
    timings: list[tuple[str, float]] = []

    timings.append(
        ("fmt", run_step("Format (fmt --check)", ("cargo", "fmt", "--check"), env))
    )
    build_started = time.perf_counter()
    run_step(
        "Focused build (debug, cli+desktop)",
        (
            "cargo",
            "build",
            "-j",
            "1",
            "--locked",
            "-p",
            "apollo-cli",
            "-p",
            "apollo-desktop",
        ),
        env,
    )
    timings.append(("focused_build", time.perf_counter() - build_started))
    run_step(
        "Clippy (cli+desktop)",
        (
            "cargo",
            "clippy",
            "-j",
            "1",
            "--locked",
            "-p",
            "apollo-cli",
            "-p",
            "apollo-desktop",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ),
        env,
    )
    for name in names:
        if name not in FOCUSED_SLICES:
            raise SystemExit(f"unknown focused slice: {name}")
        timings.append(
            (name, run_step(f"Slice {name}", FOCUSED_SLICES[name], env))
        )

    release_build_started = time.perf_counter()
    run_step(
        "Release candidate build",
        ("cargo", "build", "-j", "1", "--locked", "--release", "-p", "apollo-cli"),
        env,
    )
    timings.append(("release_build", time.perf_counter() - release_build_started))

    probe_started = time.perf_counter()
    run_step(
        "Release serve probe",
        (sys.executable, str(ROOT / "scripts" / "windows_release_probe.py"),),
        env,
    )
    timings.append(("release_probe_exec", time.perf_counter() - probe_started))

    run_step("Core contracts", (sys.executable, "scripts/verify_core_contracts.py"), env)
    run_step("LeanLoop doctor", (sys.executable, "scripts/leanloop/doctor.py", "--strict"), env)
    run_step(
        "Skill sync check",
        (sys.executable, "scripts/sync_project_skills.py", "--check"),
        env,
    )
    run_step("Whitespace", ("git", "diff", "--check"), env)

    print("\n# focused timings (wall seconds)")
    for label, secs in timings:
        print(f"  {label}: {secs:.1f}")
    if ci:
        print("focused mode complete (CI PR path)")
    return 0


def run_full(ci: bool) -> int:
    env = common_env()
    timings: list[tuple[str, float]] = []

    timings.append(
        ("fmt", run_step("Format", ("cargo", "fmt", "--check"), env))
    )
    clippy_started = time.perf_counter()
    run_step(
        "Clippy (workspace)",
        (
            "cargo",
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ),
        env,
    )
    timings.append(("clippy", time.perf_counter() - clippy_started))

    release_started = time.perf_counter()
    run_step(
        "Release candidate build",
        ("cargo", "build", "--locked", "--release", "-p", "apollo-cli"),
        env,
    )
    timings.append(("release_build", time.perf_counter() - release_started))

    probe_started = time.perf_counter()
    run_step(
        "Release serve probe",
        (sys.executable, str(ROOT / "scripts" / "windows_release_probe.py"),),
        env,
    )
    timings.append(("release_probe_exec", time.perf_counter() - probe_started))

    tests_started = time.perf_counter()
    run_step(
        "Workspace tests",
        ("cargo", "test", "--locked", "--workspace"),
        env,
    )
    timings.append(("workspace_tests", time.perf_counter() - tests_started))

    run_step(
        "Codex fixture qualification",
        (
            "cargo",
            "test",
            "--locked",
            "-p",
            "apollo-cli",
            "--features",
            "qualification-fixture",
            "--test",
            "codex_cli_headless",
        ),
        env,
    )
    run_step("Core contracts", (sys.executable, "scripts/verify_core_contracts.py"), env)
    run_step("LeanLoop doctor", (sys.executable, "scripts/leanloop/doctor.py", "--strict"), env)
    run_step(
        "Skill sync check",
        (sys.executable, "scripts/sync_project_skills.py", "--check"),
        env,
    )
    run_step("Whitespace", ("git", "diff", "--check"), env)

    print("\n# full gate timings (wall seconds; compile linked inside each step)")
    for label, secs in timings:
        print(f"  {label}: {secs:.1f}")
    if ci:
        print("full mode complete (CI push path)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode",
        choices=("focused", "full", "auto", "route", "inventory"),
        required=True,
    )
    parser.add_argument(
        "--diff-base",
        default="HEAD~1",
        help="Git ref for --mode auto|route (default: HEAD~1)",
    )
    parser.add_argument(
        "--ci",
        action="store_true",
        help="Annotate output for hosted runners",
    )
    parser.add_argument(
        "--slices",
        help="Comma-separated focused slices (focused mode only)",
    )
    args = parser.parse_args()

    if args.mode == "inventory":
        print(inventory_before_after())
        return 0

    if args.mode == "route":
        paths = git_diff_paths(args.diff_base)
        decision = decide_route(paths)
        print(f"mode={decision.mode}")
        print(f"reason={decision.reason}")
        if decision.slices:
            print(f"slices={','.join(decision.slices)}")
        return 0

    if args.mode == "auto":
        paths = git_diff_paths(args.diff_base)
        decision = decide_route(paths)
        print(f"auto route: {decision.mode} ({decision.reason})")
        if decision.mode == "full":
            return run_full(args.ci)
        return run_focused(decision.slices, args.ci)

    if args.mode == "full":
        return run_full(args.ci)

    slice_names: tuple[str, ...] | None = None
    if args.slices:
        slice_names = tuple(s.strip() for s in args.slices.split(",") if s.strip())
    return run_focused(slice_names, args.ci)


if __name__ == "__main__":
    raise SystemExit(main())