"""Frontend verification entry point (D2.2): fixture scenes, native journeys, or both as a gate.

Modes:
  fixture  Core fixture scenes through the shipping renderer (`native_fixture`) and the check that
           fixture data stays out of the shipped bundle.
  native   The service-backed first-grant and goal journeys (`native_welcome`, `native_goal`).
  gate     Both. Any failed, missing or unattributable result exits non-zero.
  bundle   Only the pair checks: bundle exclusion, the staged smoke and the digest recheck. The
           hosted full gate runs the suites in `cargo test --workspace`, so CI adds this mode once
           instead of running the scenes twice.

Every mode builds and stages one executable pair (`apollo.exe` and `apollo-runner.exe`) from the
current source, records its digests, smoke-checks the disposable staged bundle and re-checks both
digests after the suites ran. The JSON report goes to `state/reports/frontend-verify/`.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from windows_verify import TEST_CLI, bin_artifact, common_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / "apps" / "desktop"
TAURI_CONF = DESKTOP / "tauri.conf.json"
SCENES_SOURCE = DESKTOP / "tests" / "fixture" / "scenes.rs"
LAUNCHER_SOURCE = ROOT / "crates" / "service" / "tests" / "codex_launcher" / "mod.rs"
REPORT_DIR = ROOT / "state" / "reports" / "frontend-verify"
MANIFEST_PATH = ROOT / "target" / ".apollo-frontend-candidate.json"

FIXTURE_SUITES = ("native_fixture",)
NATIVE_SUITES = ("native_welcome", "native_goal")

# The fixture runner's bearer token (`tests/common/api_fixture.rs`). Test-only, like the sentinel.
FIXTURE_BEARER = "fixture-bearer-d11c1"
# Shipped UI files must not name test fixtures or harness paths.
FORBIDDEN_UI_TEXT = re.compile(r"fixture|qualification|mock_status|api_fixture|tests[/\\]", re.I)
FORBIDDEN_UI_NAME = re.compile(r"fixture|mock|scene|qualif", re.I)
UI_TEXT_SUFFIXES = {".html", ".js", ".mjs", ".css", ".json", ".svg", ".txt", ".map"}

WEBVIEW2_CLIENT = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
EDGE_CLIENT = "{56EB18F8-B008-4CBD-B6D2-8C97FE7E9062}"

SCENE_LINE = re.compile(r"^test (\S+) \.\.\. (ok|FAILED)\b")
LIST_LINE = re.compile(r"^(\S+): test$")


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def git(*args: str) -> str:
    out = subprocess.run(("git", *args), cwd=ROOT, check=True, capture_output=True, text=True)
    return out.stdout.strip()


def source_facts() -> dict:
    dirty = [line for line in git("status", "--porcelain", "--untracked-files=no").splitlines() if line]
    return {"sha": git("rev-parse", "HEAD"), "dirty": bool(dirty), "dirty_paths": dirty}


def tool_version(*cmd: str) -> str | None:
    try:
        out = subprocess.run(cmd, cwd=ROOT, check=True, capture_output=True, text=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.stdout.strip() or None


def runtime_facts() -> dict:
    """WebView2 Runtime and Edge versions as EdgeUpdate registers them, per hive."""
    found: dict[str, dict[str, str]] = {"webview2_runtime": {}, "edge_browser": {}}
    if os.name == "nt":
        import winreg

        hives = (
            ("HKLM_WOW6432", winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients"),
            ("HKLM", winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\EdgeUpdate\Clients"),
            ("HKCU", winreg.HKEY_CURRENT_USER, r"Software\Microsoft\EdgeUpdate\Clients"),
        )
        for label, client in (("webview2_runtime", WEBVIEW2_CLIENT), ("edge_browser", EDGE_CLIENT)):
            for hive_name, hive, base in hives:
                try:
                    with winreg.OpenKey(hive, f"{base}\\{client}") as key:
                        value, _ = winreg.QueryValueEx(key, "pv")
                except OSError:
                    continue
                if value and value != "0.0.0.0":
                    found[label][hive_name] = value
    return {
        **found,
        "windows": platform.platform(),
        "rustc": tool_version("rustc", "-V"),
        "cargo": tool_version("cargo", "-V"),
        "python": platform.python_version(),
    }


def fixture_sentinel() -> str:
    match = re.search(r'pub const SENTINEL: &str = "([^"]+)";', SCENES_SOURCE.read_text(encoding="utf-8"))
    if not match:
        raise SystemExit(f"bundle check: no SENTINEL in {SCENES_SOURCE.relative_to(ROOT)}")
    return match.group(1)


def launcher_marker() -> str:
    match = re.search(r'pub const LAUNCHER_MARKER: &str = "([^"]+)";', LAUNCHER_SOURCE.read_text(encoding="utf-8"))
    if not match:
        raise SystemExit(f"bundle check: no LAUNCHER_MARKER in {LAUNCHER_SOURCE.relative_to(ROOT)}")
    return match.group(1)


def bundle_exclusion(desktop_exe: Path, runner_exe: Path) -> dict:
    """Fixture data must stay in the test targets.

    Tauri embeds `frontendDist` into `apollo.exe` compressed, so the byte scan of the executable
    cannot see UI text. The primary check is therefore the shipped `frontendDist` tree itself: it
    must be `apps/desktop/ui`, outside `tests/`, with no fixture-named files or fixture references.
    The executable scan then catches test code or fixture strings linked into the shipped binary.
    """
    checks: list[dict] = []

    def check(name: str, ok: bool, detail: str) -> None:
        checks.append({"check": name, "status": "passed" if ok else "failed", "detail": detail})

    conf = json.loads(TAURI_CONF.read_text(encoding="utf-8"))
    dist = (DESKTOP / conf["build"]["frontendDist"]).resolve()
    tests_dir = (DESKTOP / "tests").resolve()
    check(
        "frontend_dist_is_ui",
        dist == (DESKTOP / "ui").resolve() and tests_dir not in dist.parents,
        str(dist.relative_to(ROOT)),
    )
    sentinel = fixture_sentinel()
    bad_names: list[str] = []
    bad_text: list[str] = []
    files = [p for p in dist.rglob("*") if p.is_file()]
    for path in files:
        rel = str(path.relative_to(ROOT))
        if FORBIDDEN_UI_NAME.search(path.name):
            bad_names.append(rel)
        if path.suffix.lower() in UI_TEXT_SUFFIXES:
            text = path.read_text(encoding="utf-8", errors="replace")
            for token in (sentinel, FIXTURE_BEARER):
                if token in text:
                    bad_text.append(f"{rel}: {token}")
            match = FORBIDDEN_UI_TEXT.search(text)
            if match:
                bad_text.append(f"{rel}: {match.group(0)}")
    check("ui_file_names", not bad_names, ", ".join(bad_names) or f"{len(files)} files")
    check("ui_file_text", not bad_text, "; ".join(bad_text) or "no fixture references")

    exe = desktop_exe.read_bytes()
    leaked = [
        token
        for token in (sentinel, FIXTURE_BEARER)
        if token.encode() in exe or token.encode("utf-16-le") in exe
    ]
    check("apollo_exe_strings", not leaked, ", ".join(leaked) or "no fixture strings")
    # The test-only Codex qualification launcher (execution 4.3.9) is in neither release binary.
    marker = launcher_marker()
    carried = [
        exe_path.name
        for exe_path in (desktop_exe, runner_exe)
        for data in (exe_path.read_bytes(),)
        if marker.encode() in data or marker.encode("utf-16-le") in data
    ]
    check("no_qualification_launcher", not carried, ", ".join(carried) or "absent from both")
    status = "passed" if all(c["status"] == "passed" for c in checks) else "failed"
    return {"status": status, "checks": checks}


class Pair:
    """The staged executable pair and its recorded provenance."""

    def __init__(self, desktop: Path, runner: Path, desktop_fresh: bool, runner_fresh: bool | None):
        self.desktop = desktop
        self.runner = runner
        self.desktop_sha = sha256(desktop)
        self.runner_sha = sha256(runner)
        self.fresh = {"apollo.exe": desktop_fresh, "apollo-runner.exe": runner_fresh}

    def facts(self) -> dict:
        return {
            "apollo.exe": {"path": str(self.desktop), "sha256": self.desktop_sha},
            "apollo-runner.exe": {"path": str(self.runner), "sha256": self.runner_sha},
            "cargo_fresh": self.fresh,
        }

    def recheck(self) -> dict:
        now = {"apollo.exe": sha256(self.desktop), "apollo-runner.exe": sha256(self.runner)}
        ok = now == {"apollo.exe": self.desktop_sha, "apollo-runner.exe": self.runner_sha}
        return {"status": "passed" if ok else "failed", "after": now}


def reusable_runner(source: dict) -> bool:
    """The staged test CLI is reused only for the same clean source with the recorded digest."""
    if source["dirty"] or not MANIFEST_PATH.is_file() or not TEST_CLI.is_file():
        return False
    try:
        manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
        recorded = manifest["pair"]["apollo-runner.exe"]["sha256"]
    except (OSError, ValueError, KeyError):
        return False
    return manifest.get("source_sha") == source["sha"] and recorded == sha256(TEST_CLI)


def prepare_pair(suites: tuple[str, ...], env: dict[str, str], source: dict, reuse: bool) -> Pair:
    if reuse and reusable_runner(source):
        print(f"provenance: reusing {TEST_CLI} recorded for {source['sha'][:12]}")
        runner_fresh = None
    else:
        built, runner_fresh = bin_artifact(
            "apollo-runner",
            (
                "cargo", "build", "--locked", "-p", "apollo-cli", "--bin", "apollo-runner",
                "--message-format=json-render-diagnostics",
            ),
            env,
        )
        TEST_CLI.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(built, TEST_CLI)
    tests = [arg for suite in suites for arg in ("--test", suite)]
    # The suites embed the shipping renderer from this build. `CARGO_BIN_EXE_apollo` is this file.
    desktop, desktop_fresh = bin_artifact(
        "apollo",
        (
            "cargo", "test", "--locked", "-p", "apollo-desktop", *tests, "--no-run",
            "--message-format=json-render-diagnostics",
        ),
        env,
    )
    pair = Pair(desktop, TEST_CLI, desktop_fresh, runner_fresh)
    env["APOLLO_TEST_APOLLO_EXE"] = str(TEST_CLI)
    env["APOLLO_TEST_APOLLO_SHA256"] = pair.runner_sha
    print(f"provenance: apollo.exe sha256 {pair.desktop_sha}")
    print(f"provenance: apollo-runner.exe sha256 {pair.runner_sha}")
    return pair


def staged_smoke(pair: Pair) -> dict:
    """Stage the pair in a disposable bundle under a Vietnamese parent, as the native tests do."""
    with tempfile.TemporaryDirectory(prefix="apollo-frontend-") as tmp:
        bundle = Path(tmp) / "Apollo thử nghiệm" / "apollo-v1.0.0"
        bundle.mkdir(parents=True)
        shutil.copyfile(pair.desktop, bundle / "apollo.exe")
        shutil.copyfile(pair.runner, bundle / "apollo-runner.exe")
        digests_ok = (
            sha256(bundle / "apollo.exe") == pair.desktop_sha
            and sha256(bundle / "apollo-runner.exe") == pair.runner_sha
        )
        version = subprocess.run(
            (str(bundle / "apollo-runner.exe"), "--version"),
            cwd=tmp, capture_output=True, text=True, timeout=60, check=False,
        )
        contents = sorted(p.name for p in bundle.iterdir())
        ok = (
            digests_ok
            and version.returncode == 0
            and contents == ["apollo-runner.exe", "apollo.exe"]
        )
        return {
            "status": "passed" if ok else "failed",
            "staged_digests_match": digests_ok,
            "runner_version": version.stdout.strip(),
            "runner_version_exit": version.returncode,
            "bundle_contents_after": contents,
        }


def list_scenes(suite: str, env: dict[str, str]) -> list[str]:
    out = subprocess.run(
        ("cargo", "test", "--locked", "-p", "apollo-desktop", "--test", suite, "--", "--list"),
        cwd=ROOT, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    if out.returncode != 0:
        raise SystemExit(f"{suite}: listing scenes failed (exit {out.returncode})\n{out.stderr}")
    return [m.group(1) for line in out.stdout.splitlines() if (m := LIST_LINE.match(line.strip()))]


def run_suite(suite: str, kind: str, env: dict[str, str], log_dir: Path, stamp: str) -> dict:
    expected = list_scenes(suite, env)
    cmd = ("cargo", "test", "--locked", "-p", "apollo-desktop", "--test", suite)
    log = log_dir / f"{stamp}-{suite}.log"
    print(f"\n==> {kind} suite {suite} ({len(expected)} scenes)\n$ {' '.join(cmd)}")
    started = time.perf_counter()
    seen: dict[str, str] = {}
    with log.open("w", encoding="utf-8") as sink:
        proc = subprocess.Popen(
            cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, encoding="utf-8", errors="replace",
        )
        assert proc.stdout is not None
        for line in proc.stdout:
            sys.stdout.write(line)
            sink.write(line)
            match = SCENE_LINE.match(line.strip())
            if match:
                seen[match.group(1)] = "passed" if match.group(2) == "ok" else "failed"
        exit_code = proc.wait()
    elapsed = time.perf_counter() - started
    scenes = [{"scene": name, "status": seen.get(name, "missing")} for name in expected]
    scenes += [{"scene": n, "status": s, "unexpected": True} for n, s in seen.items() if n not in expected]
    ok = exit_code == 0 and bool(expected) and all(s["status"] == "passed" for s in scenes)
    print(f"<== {suite}: {'passed' if ok else 'FAILED'} (exit {exit_code}, {elapsed:.1f}s)")
    return {
        "suite": suite,
        "kind": kind,
        "command": " ".join(cmd),
        "exit": exit_code,
        "status": "passed" if ok else "failed",
        "seconds": round(elapsed, 1),
        "scenes": scenes,
        "log": str(log.relative_to(ROOT)),
    }


def verdict(results: list[dict], extra: list[dict] = ()) -> str:
    if not results:
        return "not_run"
    parts = [*results, *extra]
    return "passed" if all(p["status"] == "passed" for p in parts) else "failed"


def write_manifest(source: dict, pair: Pair) -> None:
    MANIFEST_PATH.parent.mkdir(parents=True, exist_ok=True)
    manifest = {"source_sha": source["sha"], "source_dirty": source["dirty"], "pair": pair.facts()}
    MANIFEST_PATH.write_text(json.dumps(manifest, indent=2), encoding="utf-8")


def main() -> int:
    # A failing page prints its text, which can hold characters the console code page lacks.
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(errors="replace")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--mode", choices=("fixture", "native", "gate", "bundle"), required=True)
    parser.add_argument(
        "--reuse",
        action="store_true",
        help="Reuse the staged apollo-runner.exe when the manifest records it for this clean source",
    )
    parser.add_argument(
        "--allow-dirty",
        action="store_true",
        help="Let gate mode pass on a tree with uncommitted tracked changes",
    )
    args = parser.parse_args()

    run_fixture = args.mode in ("fixture", "gate")
    run_native = args.mode in ("native", "gate")
    suites = (FIXTURE_SUITES if run_fixture else ()) + (NATIVE_SUITES if run_native else ())
    check_bundle = run_fixture or args.mode == "bundle"

    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    env = common_env()
    source = source_facts()
    if source["dirty"]:
        print(f"source: {source['sha'][:12]} with uncommitted tracked changes", file=sys.stderr)

    pair = prepare_pair(suites, env, source, args.reuse)
    write_manifest(source, pair)
    smoke = staged_smoke(pair)
    print(f"staged pair smoke: {smoke['status']} ({smoke['runner_version']})")

    report: dict = {
        "mode": args.mode,
        "started_utc": stamp,
        "source": source,
        "pair": pair.facts(),
        "staged_smoke": smoke,
        "runtime": runtime_facts(),
        "suites": [],
    }
    exclusion = None
    if check_bundle:
        exclusion = bundle_exclusion(pair.desktop, pair.runner)
        report["bundle_exclusion"] = exclusion
        print(f"bundle exclusion: {exclusion['status']}")
        for check in exclusion["checks"]:
            print(f"  {check['check']}: {check['status']} ({check['detail']})")

    fixture_results = []
    native_results = []
    for suite in suites:
        kind = "fixture" if suite in FIXTURE_SUITES else "native"
        result = run_suite(suite, kind, env, REPORT_DIR, stamp)
        report["suites"].append(result)
        (fixture_results if kind == "fixture" else native_results).append(result)

    recheck = pair.recheck()
    report["pair_recheck"] = recheck
    shared = [smoke, recheck]
    report["fixture_status"] = verdict(fixture_results, [exclusion, *shared] if exclusion else shared)
    report["native_status"] = verdict(native_results, shared)

    required = []
    if args.mode == "bundle":
        bundle_ok = all(part["status"] == "passed" for part in (exclusion, *shared))
        report["bundle_status"] = "passed" if bundle_ok else "failed"
        required.append(report["bundle_status"])
    if run_fixture:
        required.append(report["fixture_status"])
    if run_native:
        required.append(report["native_status"])
    ok = all(status == "passed" for status in required)
    if args.mode == "gate" and source["dirty"] and not args.allow_dirty:
        report["gate_blocker"] = "source_dirty"
        ok = False
    report["status"] = "passed" if ok else "failed"

    path = REPORT_DIR / f"{args.mode}-{stamp}.json"
    text = json.dumps(report, indent=2, ensure_ascii=False)
    path.write_text(text, encoding="utf-8")
    (REPORT_DIR / f"latest-{args.mode}.json").write_text(text, encoding="utf-8")

    print(f"\n# frontend verify ({args.mode}): {report['status']}")
    print(f"  fixture_status: {report['fixture_status']}")
    print(f"  native_status: {report['native_status']}")
    if "bundle_status" in report:
        print(f"  bundle_status: {report['bundle_status']}")
    print(f"  pair recheck: {recheck['status']}; staged smoke: {smoke['status']}")
    if "gate_blocker" in report:
        print(f"  gate blocker: {report['gate_blocker']}")
    print(f"  report: {path.relative_to(ROOT)}")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
