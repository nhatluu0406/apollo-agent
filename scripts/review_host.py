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
import ntpath
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path
from xml.sax.saxutils import escape as xml_escape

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
# D2.8b additions. The retired guest export validator keeps the keys it was written for.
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


# --- Guest report mode ----------------------------------------------------------------------------
# A Windows Sandbox guest exports a fixed set of files into one folder. That folder is untrusted
# input: its files are measured and parsed as data, never executed or followed. The host-written
# manifest, not the export, says what the guest was given.

GUEST_MANIFEST_SCHEMA = "apollo-review-guest-manifest/1"
GUEST_SCHEMAS = {"done": "apollo-review-guest-done/1", "probe": "apollo-review-guest-probe/1"}
# Allowed export names and the largest each may be. Anything else in the folder is rejected.
EXPORT_LIMITS = {
    "done.json": 64 * 1024,
    "probe.json": 256 * 1024,
    "scene-report.json": 4 * 1024 * 1024,
    "netlog.json": 32 * 1024 * 1024,
    "guest-run.log": 1024 * 1024,
}
EXPORT_REQUIRED = ("done.json", "probe.json", "scene-report.json", "netlog.json")
EXPORT_TOTAL_LIMIT = 40 * 1024 * 1024
REPARSE_POINT = 0x400
EXTERNAL_TARGET = "192.0.2.1:443"
MAX_STRING = 4096
MAX_LIST = 2000
HEX64 = re.compile(r"[0-9a-f]{64}")
HEX32 = re.compile(r"[0-9a-f]{32}")
HEX40 = re.compile(r"[0-9a-f]{40}")
GUEST_AREAS = (
    "export", "manifest_binding", "scene", "netlog", "guest_inventory", "external_network_boundary", "host_path_absence", "loopback_tls",
)
# The optional human hold is zero unless the host asks for 1..MAX_HOLD_SECONDS. This is the hard bound
# of the tooling: the host mode, the manifest, the guest runner and the guest's report all enforce it.
MAX_HOLD_SECONDS = 60
CANARY_SCHEMA = "apollo-review-host-canary/1"
GUEST_CONFIG_SCHEMA = "apollo-review-guest-config/1"
STAGED_HARNESS = "native_review_host.exe"
STAGED_SCRIPT = "guest-run.ps1"
STAGED_CONFIG = "guest-config.json"
GUEST_STAGE = "C:\\stage"
GUEST_EXPORT = "C:\\export"
CANARY_TARGET = re.compile(r"\d{1,3}(\.\d{1,3}){3}:\d{1,5}")
# Names that mark a provider credential or provider home. Found in the guest session they are an
# inherited marker. Only names are ever exported, never values.
PROVIDER_MARKER = re.compile(
    r"API_?KEY|TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL|ANTHROPIC|OPENAI|GEMINI|CODEX|CLAUDE|COPILOT|^GH_|^GITHUB_", re.IGNORECASE
)
# Host-owned expectations about the Sandbox image. NONE OF THIS IS VERIFIED: no Sandbox exists on this
# machine yet. The first guest run may show a different image; a mismatch fails closed and the owner
# decides whether to amend the expectation in the manifest, never the validator.
DEFAULT_GUEST_EXPECT = {
    "account": "wdagutilityaccount",
    "users_dirs": ["All Users", "Default", "Default User", "Public", "WDAGUtilityAccount"],
    "drive_letters": ["C"],
    "env_allowed_names": [
        "ALLUSERSPROFILE", "APPDATA", "CommonProgramFiles", "CommonProgramFiles(x86)", "CommonProgramW6432", "COMPUTERNAME",
        "ComSpec", "DriverData", "HOMEDRIVE", "HOMEPATH", "LOCALAPPDATA", "LOGONSERVER", "NUMBER_OF_PROCESSORS", "OS", "Path",
        "PATHEXT", "PROCESSOR_ARCHITECTURE", "PROCESSOR_IDENTIFIER", "PROCESSOR_LEVEL", "PROCESSOR_REVISION", "ProgramData",
        "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "PSModulePath", "PUBLIC", "SESSIONNAME", "SystemDrive",
        "SystemRoot", "TEMP", "TMP", "USERDOMAIN", "USERDOMAIN_ROAMINGPROFILE", "USERNAME", "USERPROFILE", "windir",
    ],
}


class AnyOf:
    def __init__(self, *shapes) -> None:
        self.shapes = shapes


def shape_errors(value, shape, where: str) -> list[str]:
    """Exact-shape check: objects must hold exactly the named keys; strings and lists are bounded."""
    if isinstance(shape, dict):
        if not isinstance(value, dict):
            return [f"{where} is not an object"]
        errors = [f"{where}.{k} missing" for k in shape if k not in value]
        errors += [f"{where}.{k} unexpected" for k in value if k not in shape]
        for key, sub in shape.items():
            if key in value:
                errors += shape_errors(value[key], sub, f"{where}.{key}")
        return errors
    if isinstance(shape, list):
        if not isinstance(value, list) or len(value) > MAX_LIST:
            return [f"{where} is not a list of at most {MAX_LIST}"]
        return [e for i, item in enumerate(value) for e in shape_errors(item, shape[0], f"{where}[{i}]")]
    if isinstance(shape, AnyOf):
        return [] if any(not shape_errors(value, s, where) for s in shape.shapes) else [f"{where} has an unexpected type or value"]
    if shape is None:
        return [] if value is None else [f"{where} must be null"]
    if isinstance(shape, re.Pattern):
        return [] if isinstance(value, str) and shape.fullmatch(value) else [f"{where} has an unexpected value"]
    if isinstance(shape, str):
        return [] if value == shape else [f"{where} must be {shape!r}"]
    if shape is dict:
        ok = isinstance(value, dict)
    elif shape is bool:
        ok = isinstance(value, bool)
    elif shape is int:
        ok = isinstance(value, int) and not isinstance(value, bool)
    elif shape is float:
        ok = isinstance(value, (int, float)) and not isinstance(value, bool) and value >= 0
    else:
        ok = isinstance(value, str) and len(value) <= MAX_STRING
    return [] if ok else [f"{where} has the wrong type"]


def strict_json(data: bytes):
    """JSON with no duplicate keys, no NaN or Infinity and bounded nesting. A UTF-8 BOM is accepted."""
    def pairs(items):
        out: dict = {}
        for key, value in items:
            if key in out:
                raise ValueError(f"duplicate key {key!r}")
            out[key] = value
        return out

    def constant(name):
        raise ValueError(f"non-finite number {name}")

    try:
        return json.loads(data.decode("utf-8-sig"), object_pairs_hook=pairs, parse_constant=constant)
    except RecursionError as error:
        raise ValueError("nesting too deep") from error


MANIFEST_SHAPE = {
    "schema": GUEST_MANIFEST_SCHEMA,
    "nonce": HEX32,
    "source_sha": HEX40,
    "harness": {"name": str, "sha256": HEX64, "guest_path": str},
    "stage_files": dict,  # name -> sha256, checked by digest_map_errors
    "pinned_not_executed": dict,  # name -> sha256, informational
    "absent_paths": [str],
    "host_canaries": [str],
    "hold_seconds": AnyOf(None, int),
    "host_webview2_version": str,
    "launch_config_sha256": HEX64,
    "expect": {"account": str, "users_dirs": [str], "drive_letters": [str], "env_allowed_names": [str]},
}
DONE_SHAPE = {
    "schema": GUEST_SCHEMAS["done"],
    "nonce": HEX32,
    "harness_sha256_before": HEX64,
    "harness_sha256_after": HEX64,
    "stage_before": dict,
    "stage_after": dict,
    "harness_exit": int,
    "timed_out": bool,
    "seconds": float,
    "hold_seconds": AnyOf(None, int),
    "webview2": {"version": str, "exe_present": bool},
}
CONNECT_SHAPE = [{"target": str, "connected": bool}]
PROBE_SHAPE = {
    "schema": GUEST_SCHEMAS["probe"],
    "nonce": HEX32,
    "user": str,
    "users_dirs": [str],
    "drive_letters": [str],
    "absent_paths_checked": [str],
    "absent_paths_present": [str],
    "provider_commands_resolved": [str],
    "provider_dirs_present": [str],
    "addresses_enumerated": bool,
    "non_loopback_addresses": [str],
    "external_connects": CONNECT_SHAPE,
    "host_canary_connects": CONNECT_SHAPE,
    "loopback_tls": {"handshake": bool, "protocol": str},
    "environment_names": [str],
}


def digest_map_errors(value, where: str) -> list[str]:
    if not isinstance(value, dict) or len(value) > MAX_LIST:
        return [f"{where} is not an object"]
    return [f"{where}[{k!r}] is not a sha256" for k, v in value.items() if not isinstance(k, str) or not isinstance(v, str) or not HEX64.fullmatch(v)]


SCENE_HOLD = re.compile(r"[1-9][0-9]?")


def scene_hold_problem(scene: dict, manifest_hold: int | None) -> str | None:
    """The harness writes `hold` from APOLLO_REVIEW_HOLD as JSON null or a decimal string, never a number.

    Accepted: null when the manifest has no hold, or a canonical decimal string (1..60, no sign, no
    leading zero or space) equal to the manifest's integer. Anything else is a problem.
    """
    if "hold" not in scene:
        return "the scene report lacks hold"
    value = scene["hold"]
    if value is None:
        return None if manifest_hold is None else f"the scene reports no hold, the manifest says {manifest_hold}"
    if not isinstance(value, str):
        return f"the scene's hold is a {type(value).__name__}, not null or a decimal string"
    if not SCENE_HOLD.fullmatch(value) or not 1 <= int(value) <= MAX_HOLD_SECONDS:
        return f"the scene's hold {value[:20]!r} is not a canonical decimal in 1..{MAX_HOLD_SECONDS}"
    if int(value) != manifest_hold:
        return f"the scene's hold {value} differs from the manifest's {manifest_hold}"
    return None


def hold_ok(value) -> bool:
    return value is None or (isinstance(value, int) and not isinstance(value, bool) and 1 <= value <= MAX_HOLD_SECONDS)


def norm_account(value: str) -> str:
    return ntpath.basename(value.strip().replace("/", "\\")).lower()


def norm_dir(value: str) -> str:
    return value.strip().lower()


def norm_drive(value: str) -> str:
    return value.strip().rstrip(":\\/").upper()


def norm_env(value: str) -> str:
    return value.strip().upper()


def is_provider_marker(name: str) -> bool:
    return bool(PROVIDER_MARKER.search(name)) or name.upper() in {n.upper() for n in SYNTHETIC_ENV}


def set_difference(label: str, actual: list[str], expected: list[str], fn) -> list[str]:
    got, want = {fn(v) for v in actual}, {fn(v) for v in expected}
    if got == want:
        return []
    return [f"{label}: unexpected {sorted(got - want)}, missing {sorted(want - got)}"]


CANARY_SHAPE = {"schema": CANARY_SCHEMA, "nonce": HEX32, "listeners": [{"target": str, "started": bool, "hits": int}]}


def check_canary(observation, manifest: dict) -> tuple[str, list[str]]:
    """The host canary observation: `not_collected` until supplied, then `passed`, `failed` or `invalid`."""
    if observation is None:
        return "not_collected", []
    errors = shape_errors(observation, CANARY_SHAPE, "canary")
    if errors:
        return "invalid", errors
    if observation["nonce"] != manifest["nonce"]:
        return "invalid", ["canary observation is from another invocation (nonce differs)"]
    targets = [item["target"] for item in observation["listeners"]]
    if sorted(targets) != sorted(manifest["host_canaries"]):
        return "invalid", ["canary observation does not cover exactly the manifest's host canaries"]
    if any(not item["started"] for item in observation["listeners"]):
        return "invalid", ["a canary listener never started, so zero hits shows nothing"]
    if any(item["hits"] < 0 for item in observation["listeners"]):
        return "invalid", ["a canary reports a negative hit count"]
    hits = sum(item["hits"] for item in observation["listeners"])
    if hits:
        return "failed", [f"host canaries received {hits} hits"]
    return "passed", []


def render_wsb(stage: Path, export: Path) -> str:
    """The Windows Sandbox configuration for one run. Text only; writing and launching it is the host's job."""
    return (
        "<Configuration>\n"
        "  <vGPU>Disable</vGPU>\n"
        "  <Networking>Disable</Networking>\n"
        "  <AudioInput>Disable</AudioInput>\n"
        "  <VideoInput>Disable</VideoInput>\n"
        "  <PrinterRedirection>Disable</PrinterRedirection>\n"
        "  <ClipboardRedirection>Disable</ClipboardRedirection>\n"
        "  <ProtectedClient>Enable</ProtectedClient>\n"
        "  <MemoryInMB>4096</MemoryInMB>\n"
        "  <MappedFolders>\n"
        f"    <MappedFolder><HostFolder>{xml_escape(str(stage))}</HostFolder><SandboxFolder>{GUEST_STAGE}</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>\n"
        f"    <MappedFolder><HostFolder>{xml_escape(str(export))}</HostFolder><SandboxFolder>{GUEST_EXPORT}</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>\n"
        "  </MappedFolders>\n"
        "  <LogonCommand>\n"
        f"    <Command>powershell.exe -NoProfile -ExecutionPolicy Bypass -File {GUEST_STAGE}\\{STAGED_SCRIPT}</Command>\n"
        "  </LogonCommand>\n"
        "</Configuration>\n"
    )


def build_guest_stage(
    stage: Path, export: Path, *, harness: Path, script: Path, nonce: str, source_sha: str, hold_seconds: int | None,
    absent_paths: list[str], host_canaries: list[str], pinned: dict[str, str], webview2_version: str, expect: dict | None = None,
) -> tuple[dict, str]:
    """Fill an EMPTY stage folder with the three staged files and return (manifest, wsb text).

    The manifest is the host's own record and is never placed in the stage. Not called by any run in
    this change: the real stage is created only after the owner authorizes the guest run.
    """
    if any(stage.iterdir()):
        raise ValueError("the stage folder must start empty")
    harness_sha = sha256(harness)
    shutil.copyfile(harness, stage / STAGED_HARNESS)
    shutil.copyfile(script, stage / STAGED_SCRIPT)
    config = {
        "schema": GUEST_CONFIG_SCHEMA, "nonce": nonce, "harness_name": STAGED_HARNESS, "harness_sha256": harness_sha,
        "hold_seconds": hold_seconds, "absent_paths": absent_paths, "host_canaries": host_canaries, "external_target": EXTERNAL_TARGET,
    }
    (stage / STAGED_CONFIG).write_text(json.dumps(config, indent=2), encoding="utf-8")
    wsb = render_wsb(stage, export)
    manifest = {
        "schema": GUEST_MANIFEST_SCHEMA, "nonce": nonce, "source_sha": source_sha,
        "harness": {"name": STAGED_HARNESS, "sha256": harness_sha, "guest_path": f"{GUEST_STAGE}\\{STAGED_HARNESS}"},
        "stage_files": {p.name: sha256(p) for p in sorted(stage.iterdir())},
        "pinned_not_executed": pinned, "absent_paths": absent_paths, "host_canaries": host_canaries,
        "hold_seconds": hold_seconds, "host_webview2_version": webview2_version,
        "launch_config_sha256": hashlib.sha256(wsb.encode("utf-8")).hexdigest(),
        "expect": json.loads(json.dumps(expect or DEFAULT_GUEST_EXPECT)),
    }
    return manifest, wsb


def load_manifest(path: Path) -> tuple[dict | None, list[str]]:
    try:
        manifest = strict_json(path.read_bytes())
    except (OSError, ValueError) as error:
        return None, [f"manifest unreadable: {error}"]
    errors = shape_errors(manifest, MANIFEST_SHAPE, "manifest")
    if errors:
        return None, errors
    errors += digest_map_errors(manifest["stage_files"], "manifest.stage_files") + digest_map_errors(manifest["pinned_not_executed"], "manifest.pinned_not_executed")
    harness = manifest["harness"]
    if manifest["stage_files"].get(harness["name"]) != harness["sha256"]:
        errors.append("manifest.stage_files does not list the harness with its digest")
    if not manifest["absent_paths"]:
        errors.append("manifest.absent_paths is empty")
    if not manifest["host_canaries"]:
        errors.append("manifest.host_canaries is empty: a guest canary check needs targets")
    errors += [f"manifest.host_canaries entry {c!r} is not ip:port" for c in manifest["host_canaries"] if not CANARY_TARGET.fullmatch(c)]
    if len(set(manifest["host_canaries"])) != len(manifest["host_canaries"]):
        errors.append("manifest.host_canaries repeats a target")
    if not hold_ok(manifest["hold_seconds"]):
        errors.append(f"manifest.hold_seconds must be null or 1..{MAX_HOLD_SECONDS}")
    expect = manifest["expect"]
    for key in ("users_dirs", "drive_letters", "env_allowed_names"):
        if not expect[key]:
            errors.append(f"manifest.expect.{key} is empty")
    if norm_account(expect["account"]) not in {norm_dir(d) for d in expect["users_dirs"]}:
        errors.append("manifest.expect.users_dirs does not hold the guest account's own folder")
    errors += [f"manifest.expect.env_allowed_names lists a provider marker: {n}" for n in expect["env_allowed_names"] if is_provider_marker(n)]
    return (None if errors else manifest), errors


def win_norm(path: str) -> str:
    return ntpath.normcase(ntpath.normpath(path))


def read_export(folder: Path) -> tuple[dict[str, bytes], list[str]]:
    """The allowed files of the export folder, or the reasons it cannot be read as data."""
    problems: list[str] = []
    try:
        info = folder.lstat()
    except OSError as error:
        return {}, [f"export folder unreadable: {error}"]
    if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & REPARSE_POINT:
        return {}, ["export folder is not a plain directory"]
    files: dict[str, bytes] = {}
    total = 0
    with os.scandir(folder) as scan:
        entries = sorted(scan, key=lambda e: e.name)
    for entry in entries:
        if entry.name not in EXPORT_LIMITS:
            problems.append(f"unexpected export entry {entry.name!r}")
            continue
        limit = EXPORT_LIMITS[entry.name]
        listed = os.lstat(entry.path)  # DirEntry.stat leaves st_ino empty on Windows
        if entry.is_symlink() or getattr(listed, "st_file_attributes", 0) & REPARSE_POINT:
            problems.append(f"{entry.name} is a link or reparse point")
        elif not stat.S_ISREG(listed.st_mode):
            problems.append(f"{entry.name} is not a regular file")
        elif listed.st_nlink > 1:
            problems.append(f"{entry.name} has more than one hard link")
        elif listed.st_size > limit:
            problems.append(f"{entry.name} is larger than {limit} bytes")
        else:
            try:
                with open(entry.path, "rb") as handle:
                    if not os.path.samestat(listed, os.fstat(handle.fileno())):
                        problems.append(f"{entry.name} changed while it was opened")
                        continue
                    data = handle.read(limit + 1)
            except OSError as error:
                problems.append(f"{entry.name} unreadable: {error}")
                continue
            if len(data) > limit:
                problems.append(f"{entry.name} is larger than {limit} bytes")
                continue
            total += len(data)
            files[entry.name] = data
    if total > EXPORT_TOTAL_LIMIT:
        problems.append("export is larger than the total limit")
    problems += [f"export lacks {name}" for name in EXPORT_REQUIRED if name not in files]
    return files, problems


def netlog_summary(data: bytes) -> tuple[dict | None, list[str]]:
    """Recount the exported NetLog, the way the scene's own parser does, from its raw bytes."""
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return None, ["netlog is not UTF-8"]
    constants = None
    events: list[dict] = []
    for line in text.splitlines():
        line = line.strip().rstrip(",")
        if line.startswith('{"constants":'):
            try:
                constants = strict_json(line[len('{"constants":'):].encode("utf-8"))
            except ValueError:
                constants = None
        elif line.startswith("{"):
            try:
                event = json.loads(line)
            except (ValueError, RecursionError):
                continue
            if isinstance(event, dict) and "type" in event:
                events.append(event)
    if not isinstance(constants, dict) or not isinstance(constants.get("logEventTypes"), dict):
        return None, ["netlog has no parseable constants header"]
    names = {v: k for k, v in constants["logEventTypes"].items() if isinstance(v, int) and not isinstance(v, bool)}
    named = [(names.get(e["type"], "") if isinstance(e["type"], int) else "", e) for e in events]
    hosts = sorted({
        str(e["params"]["host"]).lower() for n, e in named
        if n.startswith("HOST_RESOLVER_MANAGER_REQUEST") and isinstance(e.get("params"), dict) and isinstance(e["params"].get("host"), str)
    })
    work = sorted({
        n for n, _ in named
        if n.startswith("DNS_TRANSACTION") or (n.startswith("HOST_RESOLVER") and ("JOB" in n or "_TASK" in n) and "TASK_SEQUENCE" not in n)
    })
    connects = [json.dumps(e.get("params")) for n, e in named if n.startswith("TCP_CONNECT_ATTEMPT") and e.get("params") is not None]
    client = constants.get("clientInfo")
    command_line = client.get("command_line", "") if isinstance(client, dict) and isinstance(client.get("command_line"), str) else ""
    return {
        "events": len(events), "resolver_hosts": hosts, "resolution_work": work, "connect_attempts": connects,
        "host_resolver_rules": '--host-resolver-rules="MAP * ~NOTFOUND"' in command_line,
    }, []


def stage_recheck(stage_dir: Path, manifest: dict) -> list[str]:
    """Host-side digests of the staged folder against the manifest. Extra or missing files fail."""
    problems: list[str] = []
    try:
        present = sorted(p.name for p in stage_dir.iterdir())
    except OSError as error:
        return [f"stage folder unreadable: {error}"]
    expected = sorted(manifest["stage_files"])
    if present != expected:
        problems.append(f"stage folder holds {present}, the manifest lists {expected}")
    for name, digest in manifest["stage_files"].items():
        try:
            actual = sha256(stage_dir / name)
        except OSError:
            actual = "<unreadable>"
        if actual != digest:
            problems.append(f"staged {name} no longer has the manifest digest")
    return problems


def validate_guest_export(export: Path, manifest: dict, stage_dir: Path | None, canary_observation=None) -> dict:
    """Validate an untrusted guest export against the host-written manifest. Nothing in it is run."""
    areas: dict[str, list[str]] = {name: [] for name in GUEST_AREAS}
    files, problems = read_export(export)
    areas["export"] += problems
    parsed: dict[str, object] = {}
    for name in ("done.json", "probe.json", "scene-report.json"):
        if name in files:
            try:
                parsed[name] = strict_json(files[name])
            except ValueError as error:
                areas["export"].append(f"{name} is not strict JSON: {error}")
    done, probe, scene = parsed.get("done.json"), parsed.get("probe.json"), parsed.get("scene-report.json")
    nonce, harness = manifest["nonce"], manifest["harness"]

    if done is not None:
        errors = shape_errors(done, DONE_SHAPE, "done")
        if not errors:
            errors += digest_map_errors(done["stage_before"], "done.stage_before") + digest_map_errors(done["stage_after"], "done.stage_after")
        areas["export"] += errors
        if not errors:
            binding = areas["manifest_binding"]
            if done["nonce"] != nonce:
                binding.append("done.json is from another invocation (nonce differs)")
            if done["harness_sha256_before"] != harness["sha256"] or done["harness_sha256_after"] != harness["sha256"]:
                binding.append("the staged harness digest in the guest differs from the manifest")
            if done["stage_before"] != manifest["stage_files"] or done["stage_after"] != manifest["stage_files"]:
                binding.append("the staged folder as the guest saw it differs from the manifest")
            if done["harness_exit"] != 0 or done["timed_out"]:
                binding.append(f"the harness did not finish cleanly (exit {done['harness_exit']}, timed out {done['timed_out']})")
            if not hold_ok(done["hold_seconds"]):
                binding.append(f"the guest reports a hold outside 1..{MAX_HOLD_SECONDS}")
            if done["hold_seconds"] != manifest["hold_seconds"]:
                binding.append("the guest ran with a different hold than the manifest")
            if not done["webview2"]["exe_present"]:
                areas["loopback_tls"].append("no WebView2 runtime in the guest")

    if scene is not None:
        if not isinstance(scene, dict):
            areas["export"].append("scene-report.json is not an object")
        else:
            lacking = [f"scene report lacks {key}" for key in SCENE_KEYS if key not in scene]
            areas["scene"] += lacking
            if not lacking:
                areas["scene"] += scene_problems(scene, nonce)
                if not isinstance(scene["harness_exe"], str) or win_norm(scene["harness_exe"]) != win_norm(harness["guest_path"]):
                    areas["manifest_binding"].append("the scene ran from a different executable than the staged harness")
                if not isinstance(scene["apollo_exe_env"], str):
                    areas["scene"].append("apollo_exe_env is not a string")
                hold_problem = scene_hold_problem(scene, manifest["hold_seconds"])
                if hold_problem:
                    areas["scene"].append(hold_problem)

    summary = None
    if "netlog.json" in files:
        summary, errors = netlog_summary(files["netlog.json"])
        areas["netlog"] += errors
    if summary is not None:
        if not summary["events"]:
            areas["netlog"].append("netlog holds no events")
        if summary["connect_attempts"] or summary["resolution_work"]:
            areas["external_network_boundary"].append(f"netlog shows connects {summary['connect_attempts']} or resolution {summary['resolution_work']}")
        if not summary["host_resolver_rules"]:
            areas["netlog"].append("netlog command line lacks the host resolver rule")
        if any("~notfound" not in h for h in summary["resolver_hosts"]):
            areas["external_network_boundary"].append(f"netlog resolver hosts: {summary['resolver_hosts']}")
        egress = scene.get("lifetime_egress") if isinstance(scene, dict) else None
        if isinstance(egress, dict) and (egress.get("events") != summary["events"] or sorted(egress.get("resolver_hosts") or []) != summary["resolver_hosts"]):
            areas["netlog"].append("the exported netlog does not match the scene's own lifetime capture")

    if probe is not None:
        errors = shape_errors(probe, PROBE_SHAPE, "probe")
        areas["export"] += errors
        if not errors:
            if probe["nonce"] != nonce:
                areas["manifest_binding"].append("probe.json is from another invocation (nonce differs)")
            expect, inventory = manifest["expect"], areas["guest_inventory"]
            if norm_account(probe["user"]) != norm_account(expect["account"]):
                inventory.append(f"guest account is {norm_account(probe['user'])!r}, expected {norm_account(expect['account'])!r}")
            inventory += set_difference("C:\\Users folders", probe["users_dirs"], expect["users_dirs"], norm_dir)
            inventory += set_difference("drive letters", probe["drive_letters"], expect["drive_letters"], norm_drive)
            markers = sorted(n for n in probe["environment_names"] if is_provider_marker(n))
            if markers:
                inventory.append(f"inherited provider markers in the guest environment (names only): {markers}")
            allowed = {norm_env(n) for n in expect["env_allowed_names"]}
            extra = sorted(n for n in probe["environment_names"] if norm_env(n) not in allowed and n not in markers)
            if extra:
                inventory.append(f"environment names outside the guest policy: {extra}")
            if probe["addresses_enumerated"] is not True:
                areas["external_network_boundary"].append("the guest did not enumerate its network addresses, so an empty list proves nothing")
            if probe["non_loopback_addresses"]:
                areas["external_network_boundary"].append(f"the guest has non-loopback addresses: {probe['non_loopback_addresses']}")
            targets = [c["target"] for c in probe["external_connects"]]
            if EXTERNAL_TARGET not in targets:
                areas["external_network_boundary"].append(f"no external connect attempt to {EXTERNAL_TARGET} was recorded")
            areas["external_network_boundary"] += [f"guest connected to {c['target']}" for c in probe["external_connects"] if c["connected"]]
            canaries = sorted(c["target"] for c in probe["host_canary_connects"])
            if canaries != sorted(manifest["host_canaries"]):
                areas["external_network_boundary"].append("the guest did not try exactly the manifest's host canaries")
            areas["external_network_boundary"] += [f"guest connected to host canary {c['target']}" for c in probe["host_canary_connects"] if c["connected"]]
            if not set(manifest["absent_paths"]) <= set(probe["absent_paths_checked"]):
                areas["host_path_absence"].append("the probe did not check every path the manifest lists")
            for key in ("absent_paths_present", "provider_commands_resolved", "provider_dirs_present"):
                if probe[key]:
                    areas["host_path_absence"].append(f"{key}: {probe[key]}")
            if probe["loopback_tls"]["handshake"] is not True:
                areas["loopback_tls"].append("the guest's loopback TLS handshake did not complete")

    stage = "not_run"
    if stage_dir is not None:
        stage_problems = stage_recheck(stage_dir, manifest)
        stage = "failed" if stage_problems else "passed"
        areas["manifest_binding"] += [f"host stage recheck: {p}" for p in stage_problems]
    canary, canary_problems = check_canary(canary_observation, manifest)

    failures = [f"{area}: {msg}" for area in GUEST_AREAS for msg in areas[area]]
    failures += [f"host_canaries: {msg}" for msg in canary_problems]
    guest_side = {area: ("failed" if areas[area] else "passed") for area in GUEST_AREAS}
    host_side = {"canaries": canary, "stage_digests": stage}
    if failures:
        status = "failed"
    elif canary == "passed" and stage == "passed":
        status = "passed"
    else:
        status = "incomplete"
    run_ok = not any(areas[a] for a in ("export", "manifest_binding", "scene", "netlog"))
    return {
        "status": status, "failures": failures, "guest_side": guest_side, "host_side": host_side,
        "facts": {
            "executed": harness["name"], "pinned_not_executed": manifest["pinned_not_executed"],
            "apollo_exe_env_reported": scene.get("apollo_exe_env") if isinstance(scene, dict) else None,
            "webview2_guest": done.get("webview2") if isinstance(done, dict) else None,
            "webview2_host": manifest["host_webview2_version"],
            "netlog": summary,
        },
        "evidence": {
            "fixture": "passed" if run_ok else "failed",
            "isolation": status,
            "visual_parity": "not_run", "interactive_accessibility": "not_run", "service_integration": "not_run",
        },
    }


def guest_main(args: argparse.Namespace) -> int:
    manifest, errors = load_manifest(Path(args.guest_manifest))
    if manifest is None:
        print("guest manifest rejected:\n  " + "\n  ".join(errors))
        return 1
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    observation = None
    if args.host_canary_observation:
        try:
            raw = Path(args.host_canary_observation).read_bytes()
            observation = strict_json(raw) if len(raw) <= 65536 else "oversized"
        except (OSError, ValueError) as error:
            observation = f"unreadable: {error}"
    result = validate_guest_export(Path(args.guest_report), manifest, Path(args.stage_dir) if args.stage_dir else None, observation)
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    path = REPORT_DIR / f"guest-review-{stamp}.json"
    path.write_text(json.dumps({"started_utc": stamp, "source_sha": manifest["source_sha"], "nonce": manifest["nonce"], **result}, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"\n# guest review: {result['status']}\n  report: {path.relative_to(ROOT)}")
    for line in result["failures"]:
        print(f"  FAILED: {line}")
    return {"passed": 0, "incomplete": 2}.get(result["status"], 1)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--hold-seconds", type=int, default=None, help="keep the window open this long after the proof")
    parser.add_argument("--capture", action="store_true", help="capture every ledger route in each language, theme and width (about 5 minutes)")
    parser.add_argument("--guest-report", metavar="EXPORT_DIR", help="validate a Windows Sandbox guest export instead of running the host proof")
    parser.add_argument("--guest-manifest", metavar="FILE", help="host-written manifest for --guest-report")
    parser.add_argument("--stage-dir", metavar="DIR", help="with --guest-report: re-hash the host stage folder against the manifest")
    parser.add_argument("--host-canary-observation", metavar="FILE", help="with --guest-report: the host canary observation (apollo-review-host-canary/1)")
    args = parser.parse_args()
    if args.hold_seconds is not None and not 1 <= args.hold_seconds <= MAX_HOLD_SECONDS:
        parser.error(f"--hold-seconds must be 1..{MAX_HOLD_SECONDS}")
    if args.guest_report:
        if not args.guest_manifest:
            parser.error("--guest-report needs --guest-manifest")
        return guest_main(args)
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
