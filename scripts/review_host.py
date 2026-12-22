#!/usr/bin/env python3
"""D2.8a review-host proof: one build, pinned executables, a bounded session and one JSON report.

One `cargo test --no-run` builds the desktop binary and the `native_review_host` harness. Their exact
paths come from that build's compiler-artifact messages (never from file times). The harness runs
directly, in a clean environment under a disposable sandbox, with a bounded lifetime. No Cargo
command runs between recording the digests and re-checking them. The report keeps fixture, visual,
interactive accessibility and service integration evidence apart: this script produces fixture
evidence only and marks the other three `not_run`.

Usage: python scripts/review_host.py [--hold-seconds N]   (N is 1..60; no hold by default)
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import frontend_verify as fv  # noqa: E402
import review_capture as rc  # noqa: E402
import review_ledger as rl  # noqa: E402
from windows_verify import TEST_CLI, bin_artifact, common_env  # noqa: E402

ROOT = fv.ROOT
SUITE = "native_review_host"
FEATURE = "review-host"
SCENE = "review_host"
REPORT_DIR = ROOT / "state" / "reports" / "review-host"
RUN_TIMEOUT = 300
# The capture matrix is far longer than any other scene. The scene lifetime and this process bound agree.
CAPTURE_TIMEOUT = 840
# Strings of the review entry point. None may appear in the distributed executable or the UI.
ENTRY_TOKENS = ("APOLLO_REVIEW_HOLD", "APOLLO_REVIEW_REPORT", "APOLLO_REVIEW_NONCE", "APOLLO_REVIEW_SANDBOX", "review_host", "apollo-review-end", "APOLLO_REVIEW_CAPTURES", "APOLLO_REVIEW_TIMEOUT")
# What the harness is given from this process. Everything else is dropped, not scrubbed.
PASS_THROUGH = (
    "SystemRoot", "windir", "SystemDrive", "ComSpec", "PATHEXT", "ProgramData", "ProgramFiles",
    "ProgramFiles(x86)", "ProgramW6432", "CommonProgramFiles", "CommonProgramFiles(x86)",
    "CommonProgramW6432", "ALLUSERSPROFILE", "PUBLIC", "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE", "OS",
)
# Benign planted text under provider-like names. It is not a credential.
SYNTHETIC_MARKER = "synthetic-marker-not-a-credential"
SYNTHETIC_ENV = ("ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY", "GH_TOKEN", "CODEX_HOME")
# Provider CLI names that a decoy answers on PATH. A decoy that ran leaves a marker file.
DECOY_COMMANDS = ("claude", "codex", "gemini", "agy", "antigravity")
SCENE_KEYS = (
    "scene", "nonce", "harness_exe", "apollo_exe_env", "boundary", "seams", "sidebar", "routes",
    "navigation_clicks", "negative_controls", "actions", "proof_egress", "lifetime_egress",
    "lifetime_egress_complete", "profile_under_disposable_dir",
)
# D2.8b additions to the scene report.
HOST_SCENE_KEYS = SCENE_KEYS + ("ledger", "observed_checks", "performance", "capture")
NEGATIVE_KEYS = (
    "missing_destination", "wrong_view", "stale_view", "unknown_route_as_shown",
    "unknown_route_as_unavailable", "unavailable_as_not_found", "unavailable_as_shown",
)
ACTION_KEYS = ("workspace", "files", "surface_group_1", "surface_group_2", "receivers")


class ArtifactError(Exception):
    """The build did not name exactly one executable for a required target."""


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def same_path(a: str | Path, b: str | Path) -> bool:
    return os.path.normcase(os.path.realpath(str(a))) == os.path.normcase(os.path.realpath(str(b)))


# --- Provenance: exact artifacts from one Cargo build ---------------------------------------------


def select_artifacts(lines: list[str]) -> dict:
    """The desktop binary and the harness from one build's `compiler-artifact` messages.

    A target is identified by package, name and kind. A missing executable, or two different
    executables for one target, is an error: nothing is chosen by modification time.
    """
    found: dict[str, dict[str, dict]] = {"apollo": {}, SUITE: {}}
    for line in lines:
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") != "compiler-artifact" or not message.get("executable"):
            continue
        target = message.get("target") or {}
        package = str(message.get("package_id", ""))
        test = bool((message.get("profile") or {}).get("test"))
        kinds = target.get("kind", [])
        if target.get("name") == "apollo" and "bin" in kinds and not test and "apollo-desktop" in package:
            slot = "apollo"
        elif target.get("name") == SUITE and "test" in kinds and test and "apollo-desktop" in package:
            slot = SUITE
        else:
            continue
        executable = message["executable"]
        found[slot][os.path.normcase(executable)] = {
            "path": executable,
            "package_id": package,
            "kind": kinds,
            "fresh": bool(message.get("fresh")),
        }
    out = {}
    for slot, entries in found.items():
        if not entries:
            raise ArtifactError(f"the build reported no {slot} executable")
        if len(entries) > 1:
            raise ArtifactError(f"the build reported {len(entries)} different {slot} executables: {sorted(entries)}")
        out[slot] = next(iter(entries.values()))
    return out


def build_once(env: dict[str, str]) -> tuple[dict, dict]:
    """The one Cargo invocation that builds what the proof runs."""
    cmd = (
        "cargo", "test", "--locked", "-p", "apollo-desktop", "--features", FEATURE,
        "--test", SUITE, "--no-run", "--message-format=json-render-diagnostics",
    )
    print(f"\n==> Build apollo.exe and {SUITE} in one invocation\n$ {' '.join(cmd)}")
    started = time.perf_counter()
    done = subprocess.run(cmd, cwd=ROOT, env=env, check=False, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace")
    command = {"command": " ".join(cmd), "exit": done.returncode, "seconds": round(time.perf_counter() - started, 1)}
    if done.returncode != 0:
        raise SystemExit(f"build failed (exit {done.returncode})")
    arts = select_artifacts(done.stdout.splitlines())
    for slot in arts:
        arts[slot]["sha256"] = sha256(Path(arts[slot]["path"]))
    return arts, command


# --- Opt-in: the review host is not part of a default test run -------------------------------------


def opt_in_evidence(env: dict[str, str]) -> dict:
    """Prove from Cargo itself that the target needs the feature, and that nothing keys off it."""
    meta = subprocess.run(
        ("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"),
        cwd=ROOT, env=env, capture_output=True, text=True, encoding="utf-8", check=False,
    )
    required = None
    features = None
    if meta.returncode == 0:
        for package in json.loads(meta.stdout)["packages"]:
            if package["name"] == "apollo-desktop":
                features = sorted(package["features"])
                for target in package["targets"]:
                    if target["name"] == SUITE:
                        required = target.get("required-features")
    default = subprocess.run(
        ("cargo", "test", "--locked", "-p", "apollo-desktop", "--test", SUITE, "--no-run"),
        cwd=ROOT, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    refused = default.returncode != 0 and "requires the features" in default.stderr and FEATURE in default.stderr
    gated = subprocess.run(
        ("git", "grep", "-n", f'feature = "{FEATURE}"', "--", "apps/desktop/src", "crates"),
        cwd=ROOT, capture_output=True, text=True, check=False,
    )
    gate_text = (ROOT / "scripts" / "windows_verify.py").read_text(encoding="utf-8")
    default_gate_enables = FEATURE in gate_text or "--all-features" in gate_text
    ok = required == [FEATURE] and refused and not gated.stdout.strip() and FEATURE in (features or []) and not default_gate_enables
    return {
        "status": "passed" if ok else "failed",
        "required_features": required,
        "package_features": features,
        "default_features_run": {"exit": default.returncode, "refused_for_missing_feature": refused},
        "source_cfg_on_feature": gated.stdout.strip() or None,
        "default_gate_enables_feature": default_gate_enables,
        "selected_explicitly_by": f"cargo test -p apollo-desktop --features {FEATURE} --test {SUITE}",
    }


# --- Renderer and exclusion -----------------------------------------------------------------------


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


# --- Session boundary -----------------------------------------------------------------------------


class Sandbox:
    """A disposable root under the user's temp folder (the profile ACL check rejects `C:/Workspace`).

    Holds the redirected temp and home folders, a PATH of decoy provider CLIs and a decoy of the
    folders a real profile would use. Benign markers only: the decoys write a file when run.
    """

    def __init__(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="apollo-review-")).resolve()
        self.tmp = self.root / "tmp"
        self.home = self.root / "home"
        self.markers = self.root / "markers"
        self.bin = self.root / "decoy-bin"
        for folder in (self.tmp, self.markers, self.bin, self.home / "AppData" / "Roaming", self.home / "AppData" / "Local"):
            folder.mkdir(parents=True)
        for name in DECOY_COMMANDS:
            (self.bin / f"{name}.cmd").write_text(
                f'@echo invoked> "{self.markers / (name + ".marker")}"\r\n', encoding="ascii"
            )
        for sub in ("Roaming", "Local"):
            decoy = self.home / "AppData" / sub / "Apollo" / "decoy-profile"
            decoy.mkdir(parents=True)
            (decoy / "decoy.marker").write_text("benign decoy of a real profile folder\n", encoding="ascii")

    def decoy_tree(self) -> dict[str, str]:
        out = {}
        for base in (self.home / "AppData" / "Roaming" / "Apollo", self.home / "AppData" / "Local" / "Apollo"):
            for path in sorted(base.rglob("*")):
                out[str(path.relative_to(self.root))] = sha256(path) if path.is_file() else "<dir>"
        return out

    def environment(self, nonce: str, report: Path, hold_seconds: int | None, captures: Path | None = None) -> dict[str, str]:
        system = os.environ.get("SystemRoot", r"C:\Windows")
        env = {name: os.environ[name] for name in PASS_THROUGH if name in os.environ}
        env.update(
            TEMP=str(self.tmp), TMP=str(self.tmp), USERPROFILE=str(self.home), HOME=str(self.home),
            APPDATA=str(self.home / "AppData" / "Roaming"), LOCALAPPDATA=str(self.home / "AppData" / "Local"),
            PATH=os.pathsep.join((str(self.bin), str(Path(system) / "System32"), system)),
            APOLLO_REVIEW_REPORT=str(report), APOLLO_REVIEW_NONCE=nonce, APOLLO_REVIEW_SANDBOX=str(self.root),
        )
        if hold_seconds is not None:
            env["APOLLO_REVIEW_HOLD"] = str(hold_seconds)
        if captures is not None:
            env["APOLLO_REVIEW_CAPTURES"] = str(captures)
            env["APOLLO_REVIEW_TIMEOUT"] = str(CAPTURE_TIMEOUT)
        return env

    def cleanup(self) -> None:
        shutil.rmtree(self.root, ignore_errors=True)


def plant_synthetic_markers() -> list[str]:
    """Put benign provider-like variables in THIS process so the clean environment has something to drop."""
    for name in SYNTHETIC_ENV:
        os.environ[name] = f"{SYNTHETIC_MARKER}-{name.lower()}"
    return list(SYNTHETIC_ENV)


class ProcessWatch(threading.Thread):
    """Samples the harness's descendants and records the executables they run from."""

    def __init__(self, root_pid: int) -> None:
        super().__init__(daemon=True)
        self.root_pid = root_pid
        self.seen: set[str] = set()
        self.samples = 0
        self.stop = threading.Event()

    def run(self) -> None:
        script = "Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,ExecutablePath | ConvertTo-Json -Compress"
        while not self.stop.is_set():
            out = subprocess.run(("powershell", "-NoProfile", "-NonInteractive", "-Command", script), capture_output=True, text=True, check=False)
            try:
                rows = json.loads(out.stdout)
            except json.JSONDecodeError:
                rows = []
            children: dict[int, list[dict]] = {}
            for row in rows if isinstance(rows, list) else []:
                children.setdefault(row["ParentProcessId"], []).append(row)
            pending = [self.root_pid]
            while pending:
                for row in children.get(pending.pop(), []):
                    self.seen.add(row.get("ExecutablePath") or "<unknown>")
                    pending.append(row["ProcessId"])
            self.samples += 1
            self.stop.wait(0.5)


def classify_processes(seen: set[str], harness: Path) -> dict:
    allowed = [r"\microsoft\edgewebview\application", r"\windows\system32\conhost.exe"]
    unexpected = sorted(
        p for p in seen
        if p != "<unknown>" and not same_path(p, harness) and not any(a in p.lower() for a in allowed)
    )
    return {"observed": sorted(seen), "unexpected": unexpected}


# --- The run and its checks -----------------------------------------------------------------------


def run_harness(harness: Path, env: dict[str, str], log: Path, hold_seconds: int | None, capture: bool = False) -> dict:
    cmd = (str(harness),)
    started = time.perf_counter()
    timeout = (CAPTURE_TIMEOUT + 60 if capture else RUN_TIMEOUT) + (hold_seconds or 0)
    with log.open("w", encoding="utf-8") as sink:
        proc = subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=sink, stderr=subprocess.STDOUT, text=True)
        watch = ProcessWatch(proc.pid)
        watch.start()
        try:
            exit_code = proc.wait(timeout=timeout)
            timed_out = False
        except subprocess.TimeoutExpired:
            subprocess.run(("taskkill", "/PID", str(proc.pid), "/T", "/F"), capture_output=True, check=False)
            exit_code, timed_out = proc.wait(), True
        watch.stop.set()
        watch.join(timeout=10)
    text = log.read_text(encoding="utf-8", errors="replace")
    passed = [m for m in re.findall(r"^test (\S+) \.\.\. ok$", text, re.M)]
    failed = re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)
    ok = exit_code == 0 and not timed_out and passed == [SCENE] and not failed
    return {
        "command": " ".join(cmd), "exit": exit_code, "timed_out": timed_out, "timeout_seconds": timeout,
        "seconds": round(time.perf_counter() - started, 1), "scenes_passed": passed, "scenes_failed": failed,
        "status": "passed" if ok else "failed", "log": str(log.relative_to(ROOT)),
        "processes": {**classify_processes(watch.seen, harness), "samples": watch.samples},
    }


def scene_problems(report: dict, nonce: str) -> list[str]:
    """The checks on a scene report that do not depend on where the harness ran from."""
    bad: list[str] = []
    if report["scene"] != SCENE:
        bad.append(f"scene report is for {report['scene']!r}")
    if report["nonce"] != nonce:
        bad.append("scene report is from another invocation (nonce differs)")
    boundary = report["boundary"]
    if not isinstance(boundary, dict):
        return bad + ["boundary is not an object"]
    if boundary.get("enforced") is not True:
        bad.append("boundary was not enforced")
    for key in ("unexpected_names", "synthetic_marker_names", "roots_outside_sandbox"):
        if boundary.get(key):
            bad.append(f"boundary {key}: {boundary[key]}")
    path_dirs = [str(p).lower() for p in boundary.get("path_entries", [])]
    if len(path_dirs) != 3 or not path_dirs[1].endswith(r"\system32") or not path_dirs[0].endswith("decoy-bin"):
        bad.append(f"PATH is not the decoy directory plus system folders: {path_dirs}")
    negatives, actions = report["negative_controls"], report["actions"]
    bad += [f"negative control missing: {k}" for k in NEGATIVE_KEYS if not isinstance(negatives, dict) or k not in negatives]
    bad += [f"action missing: {k}" for k in ACTION_KEYS if not isinstance(actions, dict) or k not in actions]
    if report["profile_under_disposable_dir"] is not True:
        bad.append("profile was outside the disposable directory")
    for label in ("proof_egress", "lifetime_egress"):
        egress = report[label]
        if not isinstance(egress, dict) or egress.get("captured") is not True or egress.get("connect_attempts") != [] or egress.get("resolution_work") != []:
            bad.append(f"{label} is not a zero-egress capture")
    if report["lifetime_egress_complete"] is not True:
        bad.append("lifetime egress was not read after the window closed")
    return bad


def ledger_routes() -> tuple[list[str], int]:
    """Fixed routes of the ledger in order, each once, and how many identifier routes it lists."""
    fixed: list[str] = []
    dynamic = 0
    for screen in rl.load()["screens"]:
        for route in screen["routes"]:
            if route.get("dynamic"):
                dynamic += 1
            elif route["hash"] not in fixed:
                fixed.append(route["hash"])
    return fixed, dynamic


def ledger_problems(report: dict) -> list[str]:
    """The host opened exactly the routes the ledger lists and observed every check it names."""
    bad: list[str] = []
    fixed, dynamic = ledger_routes()
    ledger = report.get("ledger")
    if not isinstance(ledger, dict) or ledger.get("fixed_routes") != fixed:
        bad.append("the host opened a different set of fixed routes than the ledger lists")
    elif len(ledger.get("dynamic_routes") or []) != dynamic:
        bad.append("the host opened a different number of identifier routes than the ledger lists")
    routes = report.get("routes") if isinstance(report.get("routes"), list) else []
    visited = [r.get("route") for r in routes if isinstance(r, dict)]
    if isinstance(ledger, dict) and visited != (ledger.get("fixed_routes") or []) + (ledger.get("dynamic_routes") or []):
        bad.append("the routes in the report are not the routes the host says it opened")
    observed = report.get("observed_checks") if isinstance(report.get("observed_checks"), list) else []
    if sorted(observed) != sorted(rl.HOST_CHECKS):
        bad.append(f"observed checks {observed} differ from the ledger's host checks {list(rl.HOST_CHECKS)}")
    timing = [r.get("draw_ms") for r in routes if isinstance(r, dict)]
    if any(not isinstance(v, (int, float)) or v < 0 for v in timing):
        bad.append("a route has no draw time or timed out")
    return bad


def validate_scene_report(path: Path, nonce: str, harness: Path, apollo: Path) -> tuple[dict | None, list[str]]:
    """The report this invocation's scene wrote, or the reasons it cannot be trusted."""
    if not path.is_file():
        return None, ["scene report missing"]
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        return None, [f"scene report malformed: {error}"]
    if not isinstance(report, dict):
        return None, ["scene report is not an object"]
    bad = [f"scene report lacks {key}" for key in HOST_SCENE_KEYS if key not in report]
    if bad:
        return report, bad
    bad += scene_problems(report, nonce) + ledger_problems(report)
    if not same_path(report["harness_exe"], harness):
        bad.append("scene ran from a different harness executable than the pinned one")
    if not same_path(report["apollo_exe_env"], apollo):
        bad.append("scene was built against a different apollo.exe than the pinned one")
    return report, bad


def recheck(pins: dict[str, Path], digests: dict[str, str]) -> dict:
    now = {}
    for name, path in pins.items():
        try:
            now[name] = sha256(path)
        except OSError:
            now[name] = "<unreadable>"
    return {"status": "passed" if now == digests else "failed", "before": digests, "after": now}


def capture_evidence(scene: dict | None, folder: Path | None) -> dict:
    """The capture folder against the host's own report. Geometry goes beside the PNGs, not into the report."""
    if scene is None or folder is None or scene.get("capture") is None:
        return {"status": "not_run", "reason": "no capture was requested"}
    names = [rc.route_slug(h) for h in scene["ledger"]["fixed_routes"] + scene["ledger"]["dynamic_routes"]]
    summary = rc.summarize(folder, scene["capture"], names)
    geometry = summary.pop("geometry", {})
    if folder.is_dir():
        (folder / "geometry.json").write_text(json.dumps(geometry, indent=1), encoding="utf-8")
    return summary


def performance_evidence(scene: dict | None, capture: dict) -> dict:
    """Draw times the page measured for itself, with no budget applied until the budgets are accepted."""
    if scene is None:
        return {"status": "not_run"}
    routes = [r["draw_ms"] for r in scene.get("routes", []) if isinstance(r, dict) and isinstance(r.get("draw_ms"), (int, float))]
    first = rc.timing_stats(routes)
    explorer = scene.get("performance", {}).get("explorer_big_search_ms")
    return {
        "status": "measured",
        "first_visit": first,
        "explorer_big_search_ms": explorer,
        "capture_cells": capture.get("draw_ms") if capture.get("status") != "not_run" else None,
        "budget": rc.budget_verdict(first, explorer, capture),
        "budget_note": "proposed budgets awaiting acceptance; in-page stand-ins without service latency",
    }


def fixture_status(parts: dict[str, str], failures: list[str]) -> str:
    """Fixture evidence passes only when every part passed and nothing was left unexplained."""
    return "passed" if all(v == "passed" for v in parts.values()) and not failures else "failed"


def stage_runner(env: dict[str, str], source: dict) -> tuple[Path, bool | None]:
    if fv.reusable_runner(source):
        print(f"provenance: reusing {TEST_CLI} recorded for {source['sha'][:12]}")
        return TEST_CLI, None
    built, fresh = bin_artifact(
        "apollo-runner",
        ("cargo", "build", "--locked", "-p", "apollo-cli", "--bin", "apollo-runner", "--message-format=json-render-diagnostics"),
        env,
    )
    TEST_CLI.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(built, TEST_CLI)
    return TEST_CLI, fresh


# The optional human hold is zero unless the host asks for 1..MAX_HOLD_SECONDS. This is the hard bound
# of the tooling: the host mode and the harness both enforce it.
MAX_HOLD_SECONDS = 60


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--hold-seconds", type=int, default=None, help="keep the window open this long after the proof")
    parser.add_argument("--capture", action="store_true", help="capture every ledger route in each language, theme and width (about 5 minutes)")
    args = parser.parse_args()
    if args.hold_seconds is not None and not 1 <= args.hold_seconds <= MAX_HOLD_SECONDS:
        parser.error(f"--hold-seconds must be 1..{MAX_HOLD_SECONDS}")
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    nonce = uuid.uuid4().hex
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    env = common_env()
    source = fv.source_facts()
    failures: list[str] = []

    runner, runner_fresh = stage_runner(env, source)
    opt_in = opt_in_evidence(env)
    arts, build = build_once(env)
    apollo, harness = Path(arts["apollo"]["path"]), Path(arts[SUITE]["path"])
    pins = {"apollo.exe": apollo, "apollo-runner.exe": runner, f"{SUITE}.exe": harness}
    digests = {name: sha256(path) for name, path in pins.items()}
    print("".join(f"provenance: {name} sha256 {digest}\n" for name, digest in digests.items()), end="")

    renderer = renderer_digests()
    exclusion = fv.bundle_exclusion(apollo)
    entry = entry_point_exclusion(apollo, ROOT / renderer["frontend_dist"])

    host_report = REPORT_DIR / f"host-{stamp}-{nonce[:8]}.json"
    capture_dir = REPORT_DIR / f"captures-{stamp}" if args.capture else None
    if host_report.exists():
        raise SystemExit(f"{host_report} exists before the run")
    sandbox = Sandbox()
    planted = plant_synthetic_markers()
    decoy_before = sandbox.decoy_tree()
    try:
        run = run_harness(harness, sandbox.environment(nonce, host_report, args.hold_seconds, capture_dir), REPORT_DIR / f"run-{stamp}-{nonce[:8]}.log", args.hold_seconds, capture_dir is not None)
        decoy_after = sandbox.decoy_tree()
        invoked = sorted(p.name for p in sandbox.markers.iterdir())
    finally:
        sandbox.cleanup()
    scene, scene_failures = validate_scene_report(host_report, nonce, harness, apollo)
    failures += scene_failures
    boundary_obs = {
        "sandbox": "disposable folder under the user's temp; removed after the run",
        "synthetic_names_planted_in_launcher": planted,
        "decoy_provider_cli_invoked": invoked,
        "decoy_profile_tree_unchanged": decoy_before == decoy_after,
        "child_executables": run["processes"],
    }
    if invoked or decoy_before != decoy_after or run["processes"]["unexpected"]:
        failures.append(f"boundary observation failed: {boundary_obs}")
    check = recheck(pins, digests)
    capture = capture_evidence(scene, capture_dir)
    if capture["status"] == "failed":
        failures.append(f"capture evidence is incomplete: {capture.get('problems') or capture.get('missing', [])[:5]}")
    parts = {
        "build": "passed", "opt_in": opt_in["status"], "run": run["status"], "bundle_exclusion": exclusion["status"],
        "entry_point_exclusion": entry["status"], "recheck": check["status"],
    }
    report = {
        "started_utc": stamp,
        "nonce": nonce,
        "source": source,
        "build": {**build, "artifacts": arts, "runner_fresh": runner_fresh, "feature_set": [FEATURE]},
        "roles": {"executed": f"{SUITE}.exe", "pinned_not_executed": ["apollo.exe", "apollo-runner.exe"]},
        "pins": {name: {"path": str(path), "sha256": digests[name]} for name, path in pins.items()},
        "pin_recheck": check,
        "renderer": renderer,
        "runtime": fv.runtime_facts(),
        "opt_in": opt_in,
        "bundle_exclusion": exclusion,
        "entry_point_exclusion": entry,
        "run": run,
        "session_boundary": {
            "enforced": [
                "environment rebuilt from an allow-list; synthetic provider-like variables in this process do not reach the harness (asserted in the scene)",
                "TEMP, USERPROFILE, HOME, APPDATA, LOCALAPPDATA redirected into the sandbox (asserted in the scene)",
                "PATH is the sandbox decoy directory plus system folders",
                "bounded lifetime: Job object kill-on-close in the harness and a process timeout here",
                "window resolver rules MAP * ~NOTFOUND; fixture runner on loopback only",
            ],
            "observed_not_enforced": [
                "no provider CLI decoy ran; decoy profile folders unchanged; descendants of the harness were runtime or harness executables",
            ],
            "not_enforced": [
                "file system access: the process runs as the user and could read or write any file the user can",
                "network access by code other than the window (no firewall rule, AppContainer or low integrity level)",
                "short-lived processes between samples",
            ],
            "observation": boundary_obs,
        },
        "scene": scene,
        "failures": failures,
        "parts": parts,
        "evidence": {
            "fixture": fixture_status(parts, failures),
            "visual_parity": capture["status"] if capture["status"] != "not_run" else "not_run",
            "static_accessibility": "measured" if capture["status"] == "captured" else "not_run",
            "interactive_accessibility": "not_run",
            "service_integration": "not_run",
        },
        "capture": capture,
        "performance": performance_evidence(scene, capture),
    }
    path = REPORT_DIR / f"review-host-{stamp}.json"
    path.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    verdict = report["evidence"]["fixture"]
    print(f"\n# review host: fixture evidence {verdict}\n  report: {path.relative_to(ROOT)}")
    for line in failures:
        print(f"  FAILED: {line}")
    return 0 if verdict == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
