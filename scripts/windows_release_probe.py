"""Run the named release probes against a manifest from this candidate's release build."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MANIFEST_SCHEMA = "apollo.release_probe_manifest.v1"
# The ignored tests of `runner_shutdown_release_probe`, each run by exact name against the verified exe.
PROBE_TESTS = (
    "release_serve_ignores_shutdown_test_fixture_env",
    "release_runner_uses_sibling_data_from_another_cwd",
)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while chunk := handle.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def load_manifest(path: Path) -> dict[str, str]:
    if not path.is_file():
        raise SystemExit(
            f"release probe: missing manifest at {path} "
            "(full gate must record candidate provenance immediately after cargo build)"
        )
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("schema") != MANIFEST_SCHEMA:
        raise SystemExit(f"release probe: unsupported manifest schema in {path}")
    exe = data.get("exe")
    digest = data.get("sha256")
    if not isinstance(exe, str) or not isinstance(digest, str) or len(digest) != 64:
        raise SystemExit(f"release probe: invalid manifest fields in {path}")
    return {"exe": exe, "sha256": digest}


def verify_manifest_against_disk(manifest: dict[str, str]) -> Path:
    exe = Path(manifest["exe"]).resolve()
    if not exe.is_file():
        raise SystemExit(
            f"release probe: manifest points to a missing executable: {exe}"
        )
    actual = sha256_file(exe)
    expected = manifest["sha256"]
    if actual != expected:
        raise SystemExit(
            "release probe: on-disk executable digest does not match manifest "
            f"(expected {expected[:12]}… got {actual[:12]}…); stale or replaced artifact"
        )
    return exe


def write_manifest(exe: Path) -> Path:
    exe = exe.resolve()
    if not exe.is_file():
        raise SystemExit(f"release probe: cannot record manifest for missing {exe}")
    manifest_path = ROOT / "target" / ".apollo-release-candidate.json"
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    digest = sha256_file(exe)
    payload = {
        "schema": MANIFEST_SCHEMA,
        "exe": str(exe),
        "sha256": digest,
        "package": "apollo-cli",
        "profile": "release",
    }
    manifest_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    return manifest_path


def all_probes_passed(output: str) -> bool:
    """Every named test ran and passed: a renamed or filtered-out test must not pass silently."""
    return all(f"test {name} ... ok" in output for name in PROBE_TESTS) and f"{len(PROBE_TESTS)} passed; 0 failed" in output


def run_probe(manifest_path: Path, dry_run: bool) -> int:
    manifest = load_manifest(manifest_path)
    exe = verify_manifest_against_disk(manifest)
    digest = manifest["sha256"]
    if dry_run:
        print(f"release probe: manifest={manifest_path} exe={exe} sha256={digest}")
        return 0
    env = os.environ.copy()
    env["APOLLO_RELEASE_PROBE_EXE"] = str(exe)
    env["APOLLO_RELEASE_PROBE_SHA256"] = digest
    env["APOLLO_RELEASE_PROBE_MANIFEST"] = str(manifest_path.resolve())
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
        "--",
        "--test-threads=1",
        "--include-ignored",
        "--exact",
        *PROBE_TESTS,
    ]
    print(
        f"release probe: running {len(PROBE_TESTS)} ignored qualification tests "
        f"(exe={exe.name} sha256={digest[:12]}… manifest={manifest_path.name})"
    )
    completed = subprocess.run(cmd, cwd=ROOT, env=env, check=False, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
    print(completed.stdout, end="")
    if completed.returncode == 0 and not all_probes_passed(completed.stdout):
        print("release probe: not every named test ran and passed")
        return 1
    return int(completed.returncode)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--manifest",
        type=Path,
        help="Candidate provenance JSON from this gate's release build step",
    )
    parser.add_argument(
        "--write-manifest-for",
        type=Path,
        metavar="EXE",
        help="Hash EXE and write target/.apollo-release-candidate.json (used by full gate)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate manifest + on-disk digest only (no cargo test)",
    )
    args = parser.parse_args()
    if args.write_manifest_for is not None:
        path = write_manifest(args.write_manifest_for)
        print(f"release probe: wrote manifest {path}")
        return 0
    if args.manifest is None:
        raise SystemExit(
            "release probe: --manifest is required; hashing an arbitrary --exe path "
            "does not establish candidate provenance"
        )
    return run_probe(args.manifest.resolve(), args.dry_run)


if __name__ == "__main__":
    raise SystemExit(main())