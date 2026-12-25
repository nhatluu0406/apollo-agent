"""Local Windows verification: explicit full gate or focused slices (O1.7)."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RELEASE_EXE = ROOT / "target" / "release" / "apollo-runner.exe"
MANIFEST_PATH = ROOT / "target" / ".apollo-release-candidate.json"
PROBE_SCRIPT = ROOT / "scripts" / "windows_release_probe.py"
# Desktop native tests stage this copy of the CLI, never a sibling left in target/debug.
TEST_CLI = ROOT / "target" / "apollo-test-cli" / "apollo-runner.exe"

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
    # V11 capture startup: the three V11 scenarios with sanitized capture diagnostics.
    "desktop_v11": (
        "cargo",
        "test",
        "-j",
        "1",
        "--locked",
        "-p",
        "apollo-desktop",
        "--test",
        "native_read_bridge",
        "v11_",
    ),
    "desktop_webview2": (
        "cargo",
        "test",
        "-j",
        "1",
        "--locked",
        "-p",
        "apollo-desktop",
        "--test",
        "webview2_overrides",
        "--",
        "--test-threads=1",
    ),
}

SLICE_PACKAGES: dict[str, tuple[str, ...]] = {
    "cli_harness": ("apollo-cli",),
    "cli_runner_shutdown": ("apollo-cli",),
    "desktop_launcher": ("apollo-desktop",),
    "desktop_v11": ("apollo-desktop",),
    "desktop_webview2": ("apollo-desktop",),
}


def inventory_gate() -> str:
    lines = [
        "# Core Windows gate (hosted: always --mode full)",
        "  - cargo fmt --check",
        "  - cargo clippy --workspace --all-targets",
        "  - cargo build --release -p apollo-cli",
        "  - release serve probe (manifest-backed runner_shutdown_release_probe)",
        "  - cargo test --workspace --no-run, then stage the test CLI with its sha256",
        "  - cargo test --workspace",
        "  - codex_cli_headless (qualification-fixture)",
        "  - verify_core_contracts, verify_execution_contract",
        "  - doctor --strict, sync_project_skills --check",
        "  - git diff --check",
        "",
        "# Local focused slices (explicit --slices; no release build)",
    ]
    for name in sorted(FOCUSED_SLICES):
        pkgs = ", ".join(SLICE_PACKAGES[name])
        lines.append(f"  - {name} (packages: {pkgs})")
    lines.append("# integration test binaries (apollo-cli)")
    for path in sorted((ROOT / "apps/cli/tests").glob("*.rs")):
        lines.append(f"  - {path.name}")
    lines.append(
        "# named qualification (ignored in default cargo test --workspace): "
        "runner_shutdown_release_probe.rs"
    )
    return "\n".join(lines)


# Lines that name a failure: the failing test, its panic and the next lines of its message.
FAILURE_MARKERS = (" ... FAILED", "panicked at", "error: test failed", "error[", "error:")
MAX_SUMMARY_LINES = 40


def failure_summary(lines: list[str]) -> list[str]:
    """The lines that name what failed, each panic with the two lines after it, bounded."""
    out: list[str] = []
    follow = 0
    for line in lines:
        text = line.rstrip("\r\n")
        if any(marker in text for marker in FAILURE_MARKERS):
            out.append(text)
            follow = 2 if "panicked at" in text else 0
        elif follow:
            out.append(text)
            follow -= 1
        if len(out) >= MAX_SUMMARY_LINES:
            break
    return out


def annotation(title: str, lines: list[str]) -> str:
    """A GitHub Actions error annotation. Annotations are readable without the job log."""
    def escape(text: str) -> str:
        return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")

    body = "\n".join(lines)[:4000] or "no failure line matched"
    return f"::error title={escape(title).replace(':', '%3A').replace(',', '%2C')}::{escape(body)}"


def run_teed(cmd: tuple[str, ...], env: dict[str, str]) -> tuple[int, list[str]]:
    """Runs `cmd`, copying its output bytes unchanged to this process's stdout, and keeps its
    lines, decoded as UTF-8 with replacement, for the summary. Writing bytes avoids the console
    code page, so no character can fail the step."""
    kept: list[str] = []
    out = sys.stdout.buffer
    with subprocess.Popen(
        cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
    ) as proc:
        assert proc.stdout is not None
        try:
            for raw in proc.stdout:
                out.write(raw)
                out.flush()
                kept.append(raw.decode("utf-8", errors="replace"))
        finally:
            if proc.poll() is None:
                proc.wait()
    return proc.returncode, kept


def say(text: str) -> None:
    """Prints `text`; a character the stdout code page lacks is replaced, never fatal."""
    encoding = getattr(sys.stdout, "encoding", None) or "utf-8"
    print(text.encode(encoding, errors="replace").decode(encoding), flush=True)


def run_step(name: str, cmd: tuple[str, ...], env: dict[str, str]) -> float:
    say(f"\n==> {name}\n$ {' '.join(cmd)}")
    started = time.perf_counter()
    ci = os.environ.get("GITHUB_ACTIONS") == "true"
    if ci:
        returncode, lines = run_teed(cmd, env)
    else:
        returncode, lines = subprocess.run(cmd, cwd=ROOT, env=env, check=False).returncode, []
    elapsed = time.perf_counter() - started
    if returncode != 0:
        if ci:
            note = annotation(f"{name} failed", failure_summary(lines))
            sys.stdout.buffer.write(note.encode("utf-8") + b"\n")
            sys.stdout.buffer.flush()
        raise SystemExit(
            f"{name} failed (exit {returncode}) after {elapsed:.1f}s"
        )
    say(f"<== {name} ok ({elapsed:.1f}s wall)")
    return elapsed


def bin_artifact(name: str, cmd: tuple[str, ...], env: dict[str, str]) -> tuple[Path, bool]:
    """Run a cargo build step and return the named binary it produced and whether it was fresh."""
    print(f"\n==> Build {name} for provenance\n$ {' '.join(cmd)}")
    started = time.perf_counter()
    completed = subprocess.run(
        cmd, cwd=ROOT, env=env, check=False, stdout=subprocess.PIPE, text=True
    )
    if completed.returncode != 0:
        raise SystemExit(f"Build {name} failed (exit {completed.returncode})")
    found: tuple[Path, bool] | None = None
    for line in completed.stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        target = message.get("target") or {}
        if (
            message.get("reason") == "compiler-artifact"
            and target.get("name") == name
            and "bin" in target.get("kind", [])
            and not (message.get("profile") or {}).get("test")
            and message.get("executable")
        ):
            found = (Path(message["executable"]), bool(message.get("fresh")))
    if found is None:
        raise SystemExit(f"provenance: the build reported no {name} executable")
    print(f"<== Build {name} ok ({time.perf_counter() - started:.1f}s wall)")
    return found


def stage_test_cli(built: tuple[Path, bool], env: dict[str, str]) -> None:
    """Copy the CLI this run built for its source and name it, with its digest, to the tests."""
    source, fresh = built
    TEST_CLI.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, TEST_CLI)
    digest = hashlib.sha256(TEST_CLI.read_bytes()).hexdigest()
    env["APOLLO_TEST_APOLLO_EXE"] = str(TEST_CLI)
    env["APOLLO_TEST_APOLLO_SHA256"] = digest
    print(f"provenance: test CLI sha256 {digest} (cargo fresh: {str(fresh).lower()})")


def common_env() -> dict[str, str]:
    env = os.environ.copy()
    env.setdefault("CARGO_INCREMENTAL", "0")
    return env


def packages_for_slices(slice_names: tuple[str, ...]) -> tuple[str, ...]:
    names: set[str] = set()
    for slice_name in slice_names:
        if slice_name not in SLICE_PACKAGES:
            raise SystemExit(f"unknown focused slice: {slice_name}")
        names.update(SLICE_PACKAGES[slice_name])
    return tuple(sorted(names))


def build_packages(packages: tuple[str, ...], env: dict[str, str]) -> float:
    started = time.perf_counter()
    for package in packages:
        run_step(
            f"Build ({package})",
            ("cargo", "build", "-j", "1", "--locked", "-p", package),
            env,
        )
    return time.perf_counter() - started


def clippy_packages(packages: tuple[str, ...], env: dict[str, str]) -> float:
    started = time.perf_counter()
    for package in packages:
        run_step(
            f"Clippy ({package})",
            (
                "cargo",
                "clippy",
                "-j",
                "1",
                "--locked",
                "-p",
                package,
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ),
            env,
        )
    return time.perf_counter() - started


def record_release_manifest(env: dict[str, str]) -> None:
    run_step(
        "Record release candidate manifest",
        (
            sys.executable,
            str(PROBE_SCRIPT),
            "--write-manifest-for",
            str(RELEASE_EXE),
        ),
        env,
    )
    if not MANIFEST_PATH.is_file():
        raise SystemExit("release probe: manifest was not written after release build")


def run_release_probe(env: dict[str, str]) -> float:
    started = time.perf_counter()
    run_step(
        "Release serve probe",
        (sys.executable, str(PROBE_SCRIPT), "--manifest", str(MANIFEST_PATH)),
        env,
    )
    return time.perf_counter() - started


def run_focused(slice_names: tuple[str, ...]) -> int:
    env = common_env()
    timings: list[tuple[str, float]] = []
    packages = packages_for_slices(slice_names)

    timings.append(
        ("fmt", run_step("Format (fmt --check)", ("cargo", "fmt", "--check"), env))
    )
    timings.append(("focused_build", build_packages(packages, env)))
    if "apollo-desktop" in packages:
        cli_started = time.perf_counter()
        stage_test_cli(
            bin_artifact(
                "apollo-runner",
                (
                    "cargo",
                    "build",
                    "-j",
                    "1",
                    "--locked",
                    "-p",
                    "apollo-cli",
                    "--bin",
                    "apollo-runner",
                    "--message-format=json-render-diagnostics",
                ),
                env,
            ),
            env,
        )
        timings.append(("test_cli_build", time.perf_counter() - cli_started))
    timings.append(("focused_clippy", clippy_packages(packages, env)))
    for name in slice_names:
        timings.append(
            (name, run_step(f"Slice {name}", FOCUSED_SLICES[name], env))
        )

    print("\n# focused timings (wall seconds)")
    for label, secs in timings:
        print(f"  {label}: {secs:.1f}")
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
    record_release_manifest(env)
    timings.append(("release_probe_exec", run_release_probe(env)))

    tests_started = time.perf_counter()
    # Build first so the desktop tests stage the CLI from this exact build.
    stage_test_cli(
        bin_artifact(
            "apollo-runner",
            (
                "cargo",
                "test",
                "--locked",
                "--workspace",
                "--no-run",
                "--message-format=json-render-diagnostics",
            ),
            env,
        ),
        env,
    )
    timings.append(("workspace_test_build", time.perf_counter() - tests_started))
    run_started = time.perf_counter()
    run_step(
        "Workspace tests",
        ("cargo", "test", "--locked", "--workspace"),
        env,
    )
    timings.append(("workspace_tests", time.perf_counter() - run_started))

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
    run_step(
        "Execution contract",
        (sys.executable, "scripts/verify_execution_contract.py"),
        env,
    )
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
        print("full gate complete (hosted path)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode",
        choices=("focused", "full", "inventory"),
        required=True,
    )
    parser.add_argument(
        "--slices",
        required=False,
        help="Comma-separated focused slices (required for --mode focused)",
    )
    parser.add_argument(
        "--ci",
        action="store_true",
        help="Annotate output for hosted runners",
    )
    args = parser.parse_args()

    if args.mode == "inventory":
        print(inventory_gate())
        return 0

    if args.mode == "full":
        return run_full(args.ci)

    if not args.slices:
        raise SystemExit(
            "focused mode requires --slices (for example: desktop_webview2 or cli_harness)"
        )
    slice_names = tuple(s.strip() for s in args.slices.split(",") if s.strip())
    if not slice_names:
        raise SystemExit("focused mode: --slices was empty")
    return run_focused(slice_names)


if __name__ == "__main__":
    raise SystemExit(main())