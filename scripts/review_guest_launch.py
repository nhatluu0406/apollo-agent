#!/usr/bin/env python3
"""D2.8a Windows Sandbox host launcher and canary observation writer.

This is the host half of the guest run that `scripts/review_host.py` validates. It creates one run
folder, starts the host canary listeners, stages the three guest files, launches the `.wsb`, waits
(bounded), closes only this run's Sandbox when attribution is certain, stops the listeners, writes the
canary observation, validates the export through `review_host.validate_guest_export` and cleans up only
what it created.

Every side effect (processes, sockets, the clock, the Sandbox launch) goes through `Host`. Tests inject a
fake `Host`; `RealHost` is used only by `run`, which refuses to start without `--owner-authorized`.
`plan` prints the paths and the launch text and changes nothing.

Nothing here enables Windows Sandbox, elevates, changes an ACL, a firewall rule or any setting, or
reaches outside `%LOCALAPPDATA%\\ApolloReview\\run-<nonce8>` and the report folder.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import stat
import subprocess
import sys
import threading
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import review_host as rh  # noqa: E402

WAIT_SECONDS = 600          # the host waits at most this long after launch
POLL_SECONDS = 2.0
SETTLE_POLLS = 2            # consecutive polls with an unchanged export and no Sandbox process
OBSERVATION_NAME = "canary-observation.json"
EXPECTED_RUN_ENTRIES = {"stage", "export", "manifest.json", "run.wsb", OBSERVATION_NAME}
SANDBOX_PREFIX = "windowssandbox"       # WindowsSandbox.exe, WindowsSandboxClient.exe, ...
SANDBOX_EXTRA = ("vmmemwindowssandbox",)


PROCESS_LIST_SCRIPT = (
    "Get-CimInstance Win32_Process | ForEach-Object { [pscustomobject]@{ ProcessId = $_.ProcessId; "
    "CreationDate = $(if ($_.CreationDate) { $_.CreationDate.ToString('o') } else { '' }); Name = $_.Name; ExecutablePath = $_.ExecutablePath; "
    "ParentProcessId = $_.ParentProcessId; SessionId = $_.SessionId } } | ConvertTo-Json -Compress"
)


# --- processes -------------------------------------------------------------------------------------
@dataclass(frozen=True)
class Proc:
    pid: int
    created: str          # creation time as reported by the OS; with the pid it identifies the process
    name: str
    image: str
    parent: int
    session: int


def sandbox_related(proc: Proc) -> bool:
    name = proc.name.lower()
    return name.startswith(SANDBOX_PREFIX) or name in SANDBOX_EXTRA


def parse_process_json(text: str) -> list[Proc]:
    """Win32_Process rows as `ConvertTo-Json` prints them (one object or a list). Raises ValueError."""
    data = json.loads(text) if text.strip() else []
    rows = [data] if isinstance(data, dict) else data
    if not isinstance(rows, list):
        raise ValueError("process listing is not a list")
    procs = []
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError("process row is not an object")
        try:
            procs.append(Proc(int(row["ProcessId"]), "" if row.get("CreationDate") is None else str(row["CreationDate"]), str(row["Name"]), str(row.get("ExecutablePath") or ""), int(row.get("ParentProcessId") or 0), int(row.get("SessionId") or 0)))
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError(f"process row is malformed: {error}") from error
    return procs


def attribute_sandbox(before: list[Proc], after: list[Proc], launcher: Proc | None, system_root: str) -> tuple[list[Proc], list[str]]:
    """The Sandbox processes this run may close, or why attribution is unreliable (then none).

    All must hold: nothing Sandbox-related existed before; every new one is a user-session process
    whose image is under `<SystemRoot>\\System32`; the launcher's own process is among them with the
    creation time recorded at launch. SYSTEM-session workers (VM worker, vmmem) are never selected.
    """
    reasons: list[str] = []
    if any(sandbox_related(p) for p in before):
        reasons.append("a Sandbox-related process existed before launch")
    if launcher is None:
        reasons.append("the launcher process was not recorded")
    known = {(p.pid, p.created) for p in before}
    new = [p for p in after if sandbox_related(p) and (p.pid, p.created) not in known]
    system32 = os.path.normcase(os.path.normpath(os.path.join(system_root, "System32"))) + os.sep
    if any(not p.created for p in after if sandbox_related(p)):
        reasons.append("a Sandbox-related process has no creation time, so its identity cannot be proven")
    chosen = []
    for proc in new:
        if proc.name.lower() in SANDBOX_EXTRA or proc.session == 0:
            continue      # SYSTEM-owned: observed, never closed
        if not proc.created:
            continue
        if not os.path.normcase(os.path.normpath(proc.image)).startswith(system32) or ".." in Path(proc.image).parts:
            reasons.append(f"{proc.name} (pid {proc.pid}) runs from outside System32")
        else:
            chosen.append(proc)
    if launcher is not None and not any((p.pid, p.created) == (launcher.pid, launcher.created) for p in new):
        reasons.append("the recorded launcher is not among the new Sandbox processes (pid reuse or an early exit)")
    if not chosen:
        reasons.append("no closable Sandbox process was identified")
    return ([] if reasons else chosen), reasons


# --- host canaries ---------------------------------------------------------------------------------
class CanaryListener:
    """Accepts TCP connections on one address and only counts them. Never reads, writes or relays."""

    def __init__(self, host: "Host", address: str):
        self.host, self.address, self.port = host, address, 0
        self.hits = 0
        self.started = False
        self._sock = None
        self._thread: threading.Thread | None = None
        self._lock = threading.Lock()
        self._stop = threading.Event()

    @property
    def target(self) -> str:
        return f"{self.address}:{self.port}"

    def start(self) -> None:
        self._sock = self.host.bind(self.address)
        self.port = self._sock.getsockname()[1]
        self._sock.settimeout(0.2)
        self.started = True
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()

    def _serve(self) -> None:
        # After `stop` the loop keeps accepting until the backlog is empty (an accept timeout), so a
        # connection that arrived just before the stop is still counted, never lost as a false zero.
        while True:
            try:
                conn, _ = self._sock.accept()
            except TimeoutError:
                if self._stop.is_set():
                    return
                continue
            except OSError:
                return
            with self._lock:
                self.hits += 1
            try:
                conn.close()
            except OSError:
                pass

    def stop(self) -> None:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=5)       # the serving thread drains the backlog, then returns
        if self._sock is not None:
            try:
                self._sock.close()
            except OSError:
                pass

    def count(self) -> int:
        with self._lock:
            return self.hits


def canary_observation(listeners: list[CanaryListener], nonce: str) -> dict:
    return {
        "schema": rh.CANARY_SCHEMA, "nonce": nonce,
        "listeners": [{"target": l.target, "started": l.started, "hits": l.count()} for l in listeners],
    }


# --- the host boundary ----------------------------------------------------------------------------
class Host:
    """Everything the launcher does to the machine. Tests replace it; `RealHost` is the only real one."""

    system_root = r"C:\Windows"

    def now(self) -> float: raise NotImplementedError
    def sleep(self, seconds: float) -> None: raise NotImplementedError
    def processes(self) -> list[Proc]: raise NotImplementedError
    def launch_sandbox(self, wsb: Path) -> Proc | None: raise NotImplementedError
    def terminate(self, proc: Proc) -> None: raise NotImplementedError
    def bind(self, address: str): raise NotImplementedError
    def local_address(self) -> str | None: raise NotImplementedError
    def sandbox_available(self) -> bool: raise NotImplementedError


class RealHost(Host):
    def __init__(self) -> None:
        self.system_root = os.environ.get("SystemRoot", r"C:\Windows")

    def now(self) -> float:
        return time.monotonic()

    def sleep(self, seconds: float) -> None:
        time.sleep(seconds)

    def sandbox_available(self) -> bool:
        return (Path(self.system_root) / "System32" / "WindowsSandbox.exe").is_file()

    def processes(self) -> list[Proc]:
        out = subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", PROCESS_LIST_SCRIPT], capture_output=True, text=True, timeout=60, check=True)
        return parse_process_json(out.stdout)

    def launch_sandbox(self, wsb: Path) -> Proc | None:
        exe = Path(self.system_root) / "System32" / "WindowsSandbox.exe"
        child = subprocess.Popen([str(exe), str(wsb)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for proc in self.processes():
            if proc.pid == child.pid:
                return proc
        return None

    def terminate(self, proc: Proc) -> None:
        # Re-read the identity at the moment of the kill: a reused pid has another creation time.
        for current in self.processes():
            if proc.created and current.pid == proc.pid and current.created == proc.created:
                subprocess.run(["taskkill.exe", "/PID", str(proc.pid)], capture_output=True, timeout=30, check=False)
                return

    def bind(self, address: str):
        import socket
        sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        sock.bind((address, 0))
        sock.listen(16)
        return sock

    def local_address(self) -> str | None:
        """A non-loopback IPv4 address of this machine. A UDP connect to a documentation address sends nothing."""
        import socket
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            try:
                sock.connect(("192.0.2.1", 9))
                address = sock.getsockname()[0]
            except OSError:
                return None
        return None if address.startswith("127.") or address == "0.0.0.0" else address


# --- the run ---------------------------------------------------------------------------------------
@dataclass
class RunPaths:
    root: Path
    stage: Path
    export: Path
    manifest: Path
    wsb: Path
    observation: Path

    @classmethod
    def for_nonce(cls, parent: Path, nonce: str) -> "RunPaths":
        root = parent / f"run-{nonce[:8]}"
        return cls(root, root / "stage", root / "export", root / "manifest.json", root / "run.wsb", root / OBSERVATION_NAME)


def default_parent() -> Path:
    base = os.environ.get("LOCALAPPDATA")
    if not base:
        raise SystemExit("LOCALAPPDATA is not set")
    return Path(base) / "ApolloReview"


def load_host_report(path: Path) -> dict:
    """The accepted host proof this guest run reuses: pins, source and runtime facts."""
    data = json.loads(path.read_text(encoding="utf-8"))
    pins = data["pins"]
    harness = pins[f"{rh.SUITE}.exe"]
    return {
        "source_sha": data["source"]["sha"], "dirty": data["source"]["dirty"], "harness_path": Path(harness["path"]),
        "pinned": {name: pin["sha256"] for name, pin in pins.items() if name != f"{rh.SUITE}.exe"},
        "harness_sha256": harness["sha256"],
        "webview2": next(iter((data["runtime"].get("webview2_runtime") or {"": "unknown"}).values())),
        "verdict": data["evidence"]["fixture"],
    }


def write_stage(paths: RunPaths, report: dict, nonce: str, hold: int | None, canaries: list[str], absent: list[str]) -> dict:
    """Create stage and export, fill the stage and write the host's manifest and `.wsb`. Returns the manifest."""
    paths.stage.mkdir(parents=True)
    paths.export.mkdir()
    manifest, wsb = rh.build_guest_stage(
        paths.stage, paths.export, harness=report["harness_path"], script=Path(__file__).resolve().parent / rh.STAGED_SCRIPT,
        nonce=nonce, source_sha=report["source_sha"], hold_seconds=hold, absent_paths=absent, host_canaries=canaries,
        pinned=report["pinned"], webview2_version=report["webview2"],
    )
    paths.manifest.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    paths.wsb.write_bytes(wsb.encode("utf-8"))   # bytes, so the digest in the manifest is the digest on disk
    return manifest


def export_signature(export: Path) -> tuple:
    try:
        return tuple(sorted((e.name, e.stat().st_size) for e in os.scandir(export)))
    except OSError:
        return ()


def wait_for_guest(host: Host, paths: RunPaths, before: list[Proc], budget: float = WAIT_SECONDS) -> tuple[str, list[Proc]]:
    """Wait for `done.json`, no Sandbox process and an unchanged export. Returns (outcome, last process list).

    outcome is `settled`, or `timeout` (the caller then decides whether attribution allows closing).
    """
    deadline = host.now() + budget
    stable, last = 0, export_signature(paths.export)
    after: list[Proc] = []
    while host.now() < deadline:
        host.sleep(POLL_SECONDS)
        after = host.processes()
        signature = export_signature(paths.export)
        running = any(sandbox_related(p) and (p.pid, p.created) not in {(b.pid, b.created) for b in before} for p in after)
        if (paths.export / "done.json").is_file() and not running and signature == last:
            stable += 1
            if stable >= SETTLE_POLLS:
                return "settled", after
        else:
            stable = 0
        last = signature
    return "timeout", after


def wait_until_gone(host: Host, procs: list[Proc], budget: float = 60.0) -> bool:
    """True once none of `procs` (pid and creation time) is in the process table, within the budget."""
    identity = {(p.pid, p.created) for p in procs}
    deadline = host.now() + budget
    while True:
        if not any((q.pid, q.created) in identity for q in host.processes()):
            return True
        if host.now() >= deadline:
            return False
        host.sleep(POLL_SECONDS)


def is_reparse(path: Path) -> bool:
    """A symlink or an NTFS junction (any reparse point). Unreadable counts as one."""
    try:
        info = os.lstat(path)
    except OSError:
        return True
    return stat.S_ISLNK(info.st_mode) or bool(getattr(info, "st_file_attributes", 0) & 0x400)


def cleanup_run(paths: RunPaths) -> dict:
    """Delete the run folder only if it holds exactly the entries this launcher creates."""
    if not paths.root.is_dir():
        return {"deleted": False, "reason": "no run folder", "entries": []}
    if is_reparse(paths.root):
        return {"deleted": False, "reason": "the run folder is a link or junction", "entries": [], "unexpected": [str(paths.root)]}
    entries = sorted(e.name for e in os.scandir(paths.root))
    unexpected = [e for e in entries if e not in EXPECTED_RUN_ENTRIES]
    unexpected += [f"{e} is a link or junction" for e in entries if e in EXPECTED_RUN_ENTRIES and is_reparse(paths.root / e)]
    for name in ("stage", "export"):
        child = paths.root / name
        if child.exists() and not child.is_dir():
            unexpected.append(f"{name} is not a plain folder")
    if unexpected:
        return {"deleted": False, "reason": "unexpected entries left in place", "entries": entries, "unexpected": unexpected}
    shutil.rmtree(paths.root)
    return {"deleted": True, "entries": entries}


def orchestrate(host: Host, report: dict, parent: Path, hold: int | None, absent: list[str], stamp: str, nonce: str | None = None) -> dict:
    """The whole run against `host`. Returns the validation result plus what the launcher recorded."""
    nonce = nonce or uuid.uuid4().hex
    log: dict = {"nonce": nonce, "listeners": [], "closure": {}, "events": []}
    if hold is not None and not 1 <= hold <= rh.MAX_HOLD_SECONDS:
        raise ValueError(f"hold must be 1..{rh.MAX_HOLD_SECONDS}")
    if report["verdict"] != "passed" or report["dirty"]:
        raise ValueError("the host report is not a passing proof of a clean tree")
    if rh.sha256(report["harness_path"]) != report["harness_sha256"]:
        raise ValueError("the pinned harness no longer matches its recorded digest")
    if not host.sandbox_available():
        raise ValueError("WindowsSandbox.exe is not present: the feature is not enabled")
    before = host.processes()
    if any(sandbox_related(p) for p in before):
        raise ValueError("a Sandbox-related process already exists: close it first (nothing was created)")
    paths = RunPaths.for_nonce(parent, nonce)
    if paths.root.exists():
        raise ValueError(f"{paths.root} already exists")
    paths.root.mkdir(parents=True)
    listeners: list[CanaryListener] = []
    launcher: Proc | None = None
    result: dict = {}
    manifest: dict | None = None
    try:
        loopback = CanaryListener(host, "127.0.0.1")
        loopback.start()
        listeners.append(loopback)
        local = host.local_address()
        if local is None:
            raise ValueError("no non-loopback local address is available for the second canary")
        second = CanaryListener(host, local)
        second.start()
        listeners.append(second)
        log["listeners"] = [l.target for l in listeners]
        manifest = write_stage(paths, report, nonce, hold, [l.target for l in listeners], absent)
        launcher = host.launch_sandbox(paths.wsb)
        log["launcher"] = None if launcher is None else {"pid": launcher.pid, "created": launcher.created}
        outcome, after = wait_for_guest(host, paths, before)
        log["wait"] = outcome
        chosen, reasons = attribute_sandbox(before, after, launcher, host.system_root)
        if outcome == "timeout":
            if chosen:
                for proc in chosen:
                    host.terminate(proc)
                gone = wait_until_gone(host, chosen)
                log["closure"] = {"closed": [{"pid": p.pid, "created": p.created} for p in chosen], "confirmed_exited": gone}
            else:
                log["closure"] = {"closed": [], "operator_action": "close the Sandbox window; nothing was terminated", "reasons": reasons}
        else:
            log["closure"] = {"closed": [], "reason": "the guest shut itself down"}
    except BaseException:
        for listener in listeners:
            listener.stop()
        if manifest is None:       # nothing was launched: remove only what this call created
            cleanup_run(paths)
        raise
    for listener in listeners:
        listener.stop()
    observation = canary_observation(listeners, nonce)
    paths.observation.write_text(json.dumps(observation, indent=2), encoding="utf-8")
    if log["closure"].get("operator_action"):
        result = {"status": "incomplete", "failures": ["the Sandbox could not be attributed; close it and validate with --guest-report"]}
    else:
        result = rh.validate_guest_export(paths.export, manifest, paths.stage, observation)
        if log["wait"] == "timeout" and result["status"] == "passed":
            # A guest that did not shut itself down within the wait is never a clean pass.
            result = {**result, "status": "incomplete", "failures": ["the guest did not shut itself down within the wait; the run was closed by the host"]}
    # Only a passing run is deleted. A failed or incomplete one keeps its folder for review.
    log["cleanup"] = cleanup_run(paths) if result.get("status") == "passed" else {"deleted": False, "reason": f"status {result.get('status')}: the run folder is kept for review"}
    return {"started_utc": stamp, "source_sha": report["source_sha"], "launcher": log, **result}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("plan", "run"):
        p = sub.add_parser(name)
        p.add_argument("--host-report", required=True, metavar="FILE", help="a passing review-host report (pins, source and runtime facts)")
        p.add_argument("--hold-seconds", type=int, default=None, help=f"optional human hold, 1..{rh.MAX_HOLD_SECONDS}")
        p.add_argument("--absent-path", action="append", default=None, help="a host path the guest must not see (repeatable)")
    sub.choices["run"].add_argument("--owner-authorized", action="store_true", help="required: the owner authorized this guest run")
    args = parser.parse_args()
    if args.hold_seconds is not None and not 1 <= args.hold_seconds <= rh.MAX_HOLD_SECONDS:
        parser.error(f"--hold-seconds must be 1..{rh.MAX_HOLD_SECONDS}")
    report = load_host_report(Path(args.host_report))
    absent = args.absent_path or [str(rh.ROOT), "C:\\Workspace", "G:\\"]
    parent = default_parent()
    nonce = uuid.uuid4().hex
    paths = RunPaths.for_nonce(parent, nonce)
    if args.command == "plan":
        print(json.dumps({
            "run_folder": str(paths.root), "stage": str(paths.stage), "export": str(paths.export), "hold_seconds": args.hold_seconds,
            "staged_files": [rh.STAGED_HARNESS, rh.STAGED_SCRIPT, rh.STAGED_CONFIG], "harness_source": str(report["harness_path"]),
            "wsb": rh.render_wsb(paths.stage, paths.export), "note": "plan only: nothing was created, started or launched",
        }, indent=2))
        return 0
    if not args.owner_authorized:
        parser.error("run needs --owner-authorized (the owner's separate decision)")
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    outcome = orchestrate(RealHost(), report, parent, args.hold_seconds, absent, stamp, nonce)
    rh.REPORT_DIR.mkdir(parents=True, exist_ok=True)
    out = rh.REPORT_DIR / f"guest-run-{stamp}.json"
    out.write_text(json.dumps(outcome, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"# guest run: {outcome['status']}\n  report: {out}")
    for line in outcome.get("failures", []):
        print(f"  FAILED: {line}")
    return {"passed": 0, "incomplete": 2}.get(outcome["status"], 1)


if __name__ == "__main__":
    raise SystemExit(main())
