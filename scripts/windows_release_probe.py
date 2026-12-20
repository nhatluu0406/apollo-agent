"""Run the named release serve probe against a verified candidate apollo.exe."""

from __future__ import annotations

import argparse
import hashlib
import os
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_EXE = ROOT / "target" / "release" / "apollo.exe"


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while chunk := handle.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def resolve_exe(explicit: Path | None) -> Path:
    if explicit is not None:
        exe = explicit.resolve()
    else:
        exe = DEFAULT_EXE.resolve()
    if not exe.is_file():
        raise SystemExit(
            f"release probe: missing candidate executable at {exe} "
            "(build with: cargo build --locked --release -p apollo-cli)"
        )
    return exe


def run_probe(exe: Path, dry_run: bool) -> int:
    digest = sha256_file(exe)
    if dry_run:
        print(f"release probe: candidate={exe} sha256={digest}")
        return 0
    env = os.environ.copy()
    env["APOLLO_RELEASE_PROBE_EXE"] = str(exe)
    env["APOLLO_RELEASE_PROBE_SHA256"] = digest
    env.setdefault("CARGO_INCREMENTAL", "0")
    cmd = [
        "cargo",
        "test",
        "-j",
        "1",
        "--locked",
        "-p",
        "apollo-cli",
        "--test",
        "runner_shutdown_release_probe",
        "release_serve_ignores_shutdown_test_fixture_env",
        "--",
        "--test-threads=1",
        "--include-ignored",
    ]
    print(
        f"release probe: running ignored qualification test "
        f"(exe={exe.name} sha256={digest[:12]}…)"
    )
    completed = subprocess.run(cmd, cwd=ROOT, env=env, check=False)
    return int(completed.returncode)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--exe",
        type=Path,
        help=f"Candidate release apollo.exe (default: {DEFAULT_EXE})",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print resolved exe + digest only (no cargo test)",
    )
    args = parser.parse_args()
    exe = resolve_exe(args.exe)
    return run_probe(exe, args.dry_run)


if __name__ == "__main__":
    raise SystemExit(main())