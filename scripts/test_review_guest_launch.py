#!/usr/bin/env python3
"""Focused checks for `review_guest_launch.py` (D2.8a). Synthetic inputs and a fake `Host` only.

Run: python scripts/test_review_guest_launch.py
No Windows Sandbox, listener, socket, elevated action or real process is used: `Host` is replaced by a
fake that records every call, and the sockets are fakes that never bind. `RealHost` is never created.
"""
from __future__ import annotations

import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import review_guest_launch as gl  # noqa: E402
import review_host as rh  # noqa: E402
from test_review_host import synthetic_netlog  # noqa: E402

SYSROOT = r"C:\Windows"
LAUNCHER = gl.Proc(4100, "2026-12-22T10:00:00.0000000Z", "WindowsSandbox.exe", SYSROOT + r"\System32\WindowsSandbox.exe", 900, 1)
CLIENT = gl.Proc(4200, "2026-12-22T10:00:05.0000000Z", "WindowsSandboxClient.exe", SYSROOT + r"\System32\WindowsSandboxClient.exe", 4100, 1)
VMMEM = gl.Proc(4300, "2026-12-22T10:00:06.0000000Z", "vmmemWindowsSandbox", "", 4, 0)
UNRELATED = gl.Proc(500, "2026-12-22T09:00:00.0000000Z", "explorer.exe", SYSROOT + r"\explorer.exe", 1, 1)


class FakeSock:
    def __init__(self, address: str, port: int, incoming: int = 0):
        self.address, self.port, self.incoming, self.closed, self.timeout = address, port, incoming, False, None

    def getsockname(self):
        return (self.address, self.port)

    def settimeout(self, value):
        self.timeout = value

    def accept(self):
        # Like a socket with a timeout: wait, then report a pending connection if one arrived meanwhile.
        import time
        if self.closed:
            raise OSError("closed")
        if self.incoming <= 0:
            time.sleep(0.01)
        if self.incoming > 0:
            self.incoming -= 1
            return mock.Mock(), ("10.9.9.9", 1)
        raise TimeoutError

    def close(self):
        self.closed = True


class FakeHost(gl.Host):
    """Virtual clock, scripted process table and a guest that writes a synthetic export when launched."""

    def __init__(self, parent: Path, *, preexisting=(), guest="ok", hits=0, local="10.1.2.3", available=True, launch_proc=LAUNCHER, hold=None):
        self.system_root = SYSROOT
        self.parent, self.preexisting, self.guest, self.hits = parent, list(preexisting), guest, hits
        self.local, self.available, self.launch_proc, self.hold = local, available, launch_proc, hold
        self.clock, self.launched, self.terminated, self.socks, self.calls = 0.0, False, [], [], []
        self.stubborn = False
        self.alive_after_launch = [LAUNCHER, CLIENT, VMMEM]

    def now(self):
        return self.clock

    def sleep(self, seconds):
        self.clock += seconds

    def sandbox_available(self):
        return self.available

    def local_address(self):
        return self.local

    def bind(self, address):
        sock = FakeSock(address, 40000 + len(self.socks))
        self.socks.append(sock)
        return sock

    def processes(self):
        procs = [UNRELATED, *self.preexisting]
        if self.launched and not self.guest_exited():
            procs += [p for p in self.alive_after_launch if self.stubborn or p not in self.terminated]
        return procs

    def guest_exited(self):
        return self.guest in ("ok", "bad-export") and self.clock > self.launch_clock + 20

    def terminate(self, proc):
        self.terminated.append(proc)

    def launch_sandbox(self, wsb: Path):
        self.calls.append(("launch", str(wsb)))
        self.launched, self.launch_clock = True, self.clock
        run = wsb.parent
        manifest = json.loads((run / "manifest.json").read_text(encoding="utf-8"))
        # Count hits on the canary sockets as the guest would produce them.
        for sock in self.socks:
            sock.incoming = self.hits
        if self.guest in ("ok", "bad-export", "export-then-hang"):
            write_guest_export(run / "export", manifest, self.hold, bad=self.guest == "bad-export")
        return self.launch_proc


def write_guest_export(export: Path, manifest: dict, hold, bad=False) -> None:
    """The export a healthy guest would write for this manifest, from synthetic values only."""
    nonce, harness = manifest["nonce"], manifest["harness"]
    egress = {"captured": True, "connect_attempts": [], "resolution_work": [], "events": 3, "resolver_hosts": ["http://~notfound"]}
    scene = {
        "scene": rh.SCENE, "nonce": nonce, "harness_exe": harness["guest_path"].lower(), "apollo_exe_env": r"C:\host\only\apollo.exe",
        "hold": None if hold is None else str(hold),
        "boundary": {"enforced": True, "unexpected_names": [], "synthetic_marker_names": [], "roots_outside_sandbox": [],
                     "path_entries": [r"C:\s\decoy-bin", r"C:\Windows\System32", r"C:\Windows"]},
        "seams": {}, "sidebar": [], "routes": [], "navigation_clicks": [],
        "negative_controls": {k: "x" for k in rh.NEGATIVE_KEYS}, "actions": {k: 1 for k in rh.ACTION_KEYS},
        "proof_egress": egress, "lifetime_egress": egress, "lifetime_egress_complete": True, "profile_under_disposable_dir": True,
    }
    stage = manifest["stage_files"]
    done = {
        "schema": rh.GUEST_SCHEMAS["done"], "nonce": nonce, "harness_sha256_before": harness["sha256"], "harness_sha256_after": harness["sha256"],
        "stage_before": dict(stage), "stage_after": dict(stage), "harness_exit": 0, "timed_out": False, "seconds": 20.5, "hold_seconds": hold,
        "webview2": {"version": "159.0.4402.72", "exe_present": True},
    }
    probe = {
        "schema": rh.GUEST_SCHEMAS["probe"], "nonce": nonce, "user": "SBX\\WDAGUtilityAccount", "users_dirs": list(manifest["expect"]["users_dirs"]),
        "drive_letters": ["C"], "absent_paths_checked": list(manifest["absent_paths"]), "absent_paths_present": [],
        "provider_commands_resolved": [], "provider_dirs_present": [], "addresses_enumerated": True, "non_loopback_addresses": [],
        "external_connects": [{"target": rh.EXTERNAL_TARGET, "connected": False}],
        "host_canary_connects": [{"target": t, "connected": False} for t in manifest["host_canaries"]],
        "loopback_tls": {"handshake": True, "protocol": "Tls12"}, "environment_names": ["Path", "TEMP", "USERNAME", "SystemRoot"],
    }
    if bad:
        probe["addresses_enumerated"] = False
    for name, value in (("done.json", done), ("probe.json", probe), ("scene-report.json", scene)):
        (export / name).write_text(json.dumps(value), encoding="utf-8")
    (export / "netlog.json").write_bytes(synthetic_netlog())


def make_report(base: Path, **over) -> dict:
    harness = base / "native_review_host.exe"
    harness.write_bytes(b"synthetic harness")
    report = {
        "source_sha": "b" * 40, "dirty": False, "harness_path": harness, "harness_sha256": rh.sha256(harness),
        "pinned": {"apollo.exe": "1" * 64, "apollo-runner.exe": "2" * 64}, "webview2": "159.0.4402.72", "verdict": "passed",
    }
    report.update(over)
    return report


class Base(unittest.TestCase):
    def setUp(self):
        self.base = Path(tempfile.mkdtemp())
        self.parent = self.base / "ApolloReview"
        self.report = make_report(self.base)
        self.absent = ["C:\\Workspace", "G:\\"]
        # The staged script is the repository's real guest-run.ps1; only text is copied.
        self.nonce = "c" * 32

    def run_it(self, host, hold=None, report=None):
        return gl.orchestrate(host, report or self.report, self.parent, hold, self.absent, "20261222T000000Z", self.nonce)

    def run_dir(self):
        return self.parent / f"run-{self.nonce[:8]}"


class Processes(unittest.TestCase):
    def test_parse_single_object_and_list(self):
        row = {"ProcessId": 7, "CreationDate": "t", "Name": "a.exe", "ExecutablePath": None, "ParentProcessId": 1, "SessionId": 0}
        self.assertEqual(gl.parse_process_json(json.dumps(row))[0].pid, 7)
        self.assertEqual(len(gl.parse_process_json(json.dumps([row, row]))), 2)
        self.assertEqual(gl.parse_process_json("  "), [])

    def test_parse_rejects_malformed(self):
        for text in ("[1]", '{"Name": "x"}', '"text"', "not json"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                gl.parse_process_json(text)

    def test_attribution_selects_only_user_session_system32_processes(self):
        chosen, reasons = gl.attribute_sandbox([UNRELATED], [UNRELATED, LAUNCHER, CLIENT, VMMEM], LAUNCHER, SYSROOT)
        self.assertEqual(reasons, [])
        self.assertEqual({p.pid for p in chosen}, {4100, 4200})      # vmmem (session 0) is never selected

    def test_attribution_refuses_when_unreliable(self):
        reused = gl.Proc(4100, "2026-12-22T10:30:00.0000000Z", "WindowsSandbox.exe", LAUNCHER.image, 900, 1)
        outside = gl.Proc(4200, "t", "WindowsSandboxClient.exe", r"D:\evil\WindowsSandboxClient.exe", 4100, 1)
        cases = {
            "existing sandbox process": ([CLIENT], [CLIENT, LAUNCHER], LAUNCHER),
            "launcher unrecorded": ([], [LAUNCHER], None),
            "pid reused with another creation time": ([], [reused], LAUNCHER),
            "image outside System32": ([], [LAUNCHER, outside], LAUNCHER),
            "nothing new": ([], [UNRELATED], LAUNCHER),
        }
        for label, (before, after, launcher) in cases.items():
            with self.subTest(label):
                chosen, reasons = gl.attribute_sandbox(before, after, launcher, SYSROOT)
                self.assertEqual(chosen, [])
                self.assertTrue(reasons)


class ProcessIdentity(unittest.TestCase):
    def test_missing_creation_time_is_empty_not_the_text_none(self):
        row = {"ProcessId": 0, "CreationDate": None, "Name": "System Idle Process", "ExecutablePath": None, "ParentProcessId": 0, "SessionId": 0}
        self.assertEqual(gl.parse_process_json(json.dumps(row))[0].created, "")

    def test_sandbox_process_without_a_creation_time_blocks_attribution(self):
        nameless = gl.Proc(4100, "", "WindowsSandbox.exe", LAUNCHER.image, 900, 1)
        chosen, reasons = gl.attribute_sandbox([], [nameless, CLIENT], nameless, SYSROOT)
        self.assertEqual(chosen, [])
        self.assertTrue(any("no creation time" in r for r in reasons))

    def test_dotdot_and_unnormalized_images_are_not_trusted(self):
        sneaky = gl.Proc(4200, "t", "WindowsSandboxClient.exe", SYSROOT + r"\System32\..\Temp\WindowsSandboxClient.exe", 4100, 1)
        chosen, reasons = gl.attribute_sandbox([], [LAUNCHER, sneaky], LAUNCHER, SYSROOT)
        self.assertEqual(chosen, [])
        self.assertTrue(any("outside System32" in r for r in reasons))

    def test_listing_script_tolerates_a_missing_creation_date(self):
        self.assertIn("if ($_.CreationDate)", gl.PROCESS_LIST_SCRIPT)


class Canaries(unittest.TestCase):
    def test_listener_counts_connections_and_stops(self):
        host = mock.Mock()
        sock = FakeSock("127.0.0.1", 40123, incoming=3)
        host.bind.return_value = sock
        listener = gl.CanaryListener(host, "127.0.0.1")
        self.assertFalse(listener.started)
        listener.start()
        for _ in range(100):
            if listener.count() == 3:
                break
            import time
            time.sleep(0.02)
        listener.stop()
        self.assertEqual((listener.target, listener.started, listener.count()), ("127.0.0.1:40123", True, 3))
        self.assertTrue(sock.closed)

    def test_observation_matches_the_validator(self):
        manifest = {"nonce": "d" * 32, "host_canaries": ["127.0.0.1:40000", "10.1.2.3:40001"]}
        host = mock.Mock()
        listeners = []
        for address, port in (("127.0.0.1", 40000), ("10.1.2.3", 40001)):
            host.bind.return_value = FakeSock(address, port)
            item = gl.CanaryListener(host, address)
            item.start()
            listeners.append(item)
        observation = gl.canary_observation(listeners, "d" * 32)
        for item in listeners:
            item.stop()
        self.assertEqual(rh.check_canary(observation, manifest), ("passed", []))
        listeners[0].hits = 2
        self.assertEqual(rh.check_canary(gl.canary_observation(listeners, "d" * 32), manifest)[0], "failed")

    def test_unstarted_listener_never_reads_as_zero_hits(self):
        listener = gl.CanaryListener(mock.Mock(), "127.0.0.1")
        observation = {"schema": rh.CANARY_SCHEMA, "nonce": "d" * 32, "listeners": [{"target": "127.0.0.1:1", "started": listener.started, "hits": 0}]}
        self.assertEqual(rh.check_canary(observation, {"nonce": "d" * 32, "host_canaries": ["127.0.0.1:1"]})[0], "invalid")


class Orchestration(Base):
    def test_clean_run_passes_and_removes_only_its_folder(self):
        host = FakeHost(self.parent)
        outcome = self.run_it(host)
        self.assertEqual(outcome["status"], "passed", outcome["failures"])
        self.assertEqual(host.terminated, [])
        self.assertTrue(all(s.closed for s in host.socks))
        self.assertEqual(len(host.socks), 2)
        self.assertEqual({s.address for s in host.socks}, {"127.0.0.1", "10.1.2.3"})
        self.assertTrue(outcome["launcher"]["cleanup"]["deleted"])
        self.assertFalse(self.run_dir().exists())
        self.assertEqual(list(self.parent.iterdir()), [])

    def test_hold_is_carried_through_the_manifest_and_the_scene(self):
        host = FakeHost(self.parent, hold=12)
        self.assertEqual(self.run_it(host, hold=12)["status"], "passed")

    def test_canary_hit_fails_and_keeps_the_folder(self):
        host = FakeHost(self.parent, hits=2)
        outcome = self.run_it(host)
        self.assertEqual(outcome["status"], "failed")
        self.assertTrue(any("host canaries received" in f for f in outcome["failures"]))
        self.assertFalse(outcome["launcher"]["cleanup"]["deleted"])
        self.assertTrue(self.run_dir().is_dir())
        observation = json.loads((self.run_dir() / gl.OBSERVATION_NAME).read_text(encoding="utf-8"))
        self.assertGreater(sum(item["hits"] for item in observation["listeners"]), 0)

    def test_bad_export_fails_and_keeps_the_folder(self):
        outcome = self.run_it(FakeHost(self.parent, guest="bad-export"))
        self.assertEqual(outcome["status"], "failed")
        self.assertTrue(self.run_dir().is_dir())

    def test_existing_sandbox_process_blocks_before_anything_is_created(self):
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.run_it(FakeHost(self.parent, preexisting=[CLIENT]))
        self.assertFalse(self.parent.exists())

    def test_missing_feature_blocks_before_anything_is_created(self):
        with self.assertRaisesRegex(ValueError, "not enabled"):
            self.run_it(FakeHost(self.parent, available=False))
        self.assertFalse(self.parent.exists())

    def test_existing_run_folder_blocks(self):
        self.run_dir().mkdir(parents=True)
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.run_it(FakeHost(self.parent))
        self.assertTrue(self.run_dir().is_dir())       # not this call's folder: left alone

    def test_report_guards(self):
        for label, over in (("not passed", {"verdict": "failed"}), ("dirty", {"dirty": True}), ("digest", {"harness_sha256": "0" * 64})):
            with self.subTest(label), self.assertRaises(ValueError):
                self.run_it(FakeHost(self.parent), report={**self.report, **over})
        self.assertFalse(self.parent.exists())

    def test_hold_bounds(self):
        for hold in (0, 61, -1):
            with self.subTest(hold=hold), self.assertRaises(ValueError):
                self.run_it(FakeHost(self.parent), hold=hold)

    def test_no_second_address_stops_the_first_listener_and_removes_the_run(self):
        host = FakeHost(self.parent, local=None)
        with self.assertRaisesRegex(ValueError, "non-loopback"):
            self.run_it(host)
        self.assertTrue(all(s.closed for s in host.socks))
        self.assertFalse(self.run_dir().exists())
        self.assertFalse(host.launched)

    def test_timeout_with_certain_attribution_closes_exactly_those_processes(self):
        host = FakeHost(self.parent, guest="hang")
        outcome = self.run_it(host)
        self.assertEqual(outcome["launcher"]["wait"], "timeout")
        self.assertEqual({p.pid for p in host.terminated}, {4100, 4200})
        self.assertNotIn(VMMEM.pid, {p.pid for p in host.terminated})
        self.assertNotEqual(outcome["status"], "passed")
        self.assertTrue(self.run_dir().is_dir())

    def test_timed_out_run_with_a_valid_export_is_never_a_pass(self):
        # The guest wrote everything, then hung on shutdown: the host closed it; that is not a clean run.
        host = FakeHost(self.parent, guest="export-then-hang")
        outcome = self.run_it(host)
        self.assertEqual(outcome["launcher"]["wait"], "timeout")
        self.assertEqual(outcome["status"], "incomplete")
        self.assertTrue(any("did not shut itself down" in f for f in outcome["failures"]))
        self.assertTrue(outcome["launcher"]["closure"]["confirmed_exited"])
        self.assertFalse(outcome["launcher"]["cleanup"]["deleted"])
        self.assertTrue(self.run_dir().is_dir())

    def test_closure_that_does_not_end_the_process_is_reported(self):
        host = FakeHost(self.parent, guest="export-then-hang")
        host.stubborn = True
        outcome = self.run_it(host)
        self.assertFalse(outcome["launcher"]["closure"]["confirmed_exited"])
        self.assertEqual(outcome["status"], "incomplete")
        self.assertTrue(self.run_dir().is_dir())
        self.assertTrue(all(s.closed for s in host.socks))

    def test_timeout_with_unreliable_attribution_terminates_nothing(self):
        host = FakeHost(self.parent, guest="hang", launch_proc=None)
        outcome = self.run_it(host)
        self.assertEqual(host.terminated, [])
        self.assertIn("operator_action", outcome["launcher"]["closure"])
        self.assertEqual(outcome["status"], "incomplete")
        self.assertTrue(self.run_dir().is_dir())
        self.assertTrue(all(s.closed for s in host.socks))

    def test_wait_is_bounded(self):
        host = FakeHost(self.parent, guest="hang")
        self.run_it(host)
        self.assertLessEqual(host.clock, gl.WAIT_SECONDS + gl.POLL_SECONDS * 2)


class Cleanup(Base):
    def test_unexpected_entries_are_left_in_place(self):
        paths = gl.RunPaths.for_nonce(self.parent, self.nonce)
        paths.stage.mkdir(parents=True)
        paths.export.mkdir()
        (paths.root / "surprise.txt").write_text("x", encoding="utf-8")
        outcome = gl.cleanup_run(paths)
        self.assertFalse(outcome["deleted"])
        self.assertEqual(outcome["unexpected"], ["surprise.txt"])
        self.assertTrue((paths.root / "surprise.txt").is_file())

    def test_only_expected_entries_are_deleted(self):
        paths = gl.RunPaths.for_nonce(self.parent, self.nonce)
        paths.stage.mkdir(parents=True)
        paths.export.mkdir()
        paths.manifest.write_text("{}", encoding="utf-8")
        self.assertTrue(gl.cleanup_run(paths)["deleted"])
        self.assertTrue(self.parent.is_dir())            # the parent is never removed

    def test_a_link_or_junction_is_never_followed_or_deleted(self):
        paths = gl.RunPaths.for_nonce(self.parent, self.nonce)
        paths.stage.mkdir(parents=True)
        paths.export.mkdir()
        for target in ("stage", "export", "root"):
            with self.subTest(target=target):
                chosen = paths.root if target == "root" else paths.root / target
                with mock.patch.object(gl, "is_reparse", side_effect=lambda p, chosen=chosen: Path(p) == chosen):
                    outcome = gl.cleanup_run(paths)
                self.assertFalse(outcome["deleted"])
                self.assertTrue(paths.stage.is_dir() and paths.export.is_dir())

    def test_is_reparse_treats_an_unreadable_path_as_one(self):
        self.assertTrue(gl.is_reparse(self.base / "does-not-exist"))
        self.assertFalse(gl.is_reparse(self.base))

    def test_missing_folder_is_not_an_error(self):
        self.assertFalse(gl.cleanup_run(gl.RunPaths.for_nonce(self.parent, self.nonce))["deleted"])


class StagedTextAgreement(Base):
    def test_stage_manifest_wsb_and_config_agree(self):
        host = FakeHost(self.parent)
        paths = gl.RunPaths.for_nonce(self.parent, self.nonce)
        paths.root.mkdir(parents=True)
        manifest = gl.write_stage(paths, self.report, self.nonce, 5, ["127.0.0.1:1", "10.1.2.3:2"], self.absent)
        self.assertEqual(sorted(p.name for p in paths.stage.iterdir()), sorted([rh.STAGED_HARNESS, rh.STAGED_SCRIPT, rh.STAGED_CONFIG]))
        config = json.loads((paths.stage / rh.STAGED_CONFIG).read_text(encoding="utf-8"))
        self.assertEqual((config["nonce"], config["hold_seconds"], config["host_canaries"]), (self.nonce, 5, manifest["host_canaries"]))
        self.assertEqual(manifest["stage_files"][rh.STAGED_CONFIG], rh.sha256(paths.stage / rh.STAGED_CONFIG))
        self.assertEqual(rh.sha256(paths.stage / rh.STAGED_SCRIPT), rh.sha256(Path(gl.__file__).parent / "guest-run.ps1"))
        loaded, errors = rh.load_manifest(paths.manifest)
        self.assertEqual(errors, [])
        self.assertEqual(paths.wsb.read_text(encoding="utf-8"), rh.render_wsb(paths.stage, paths.export))
        import hashlib
        self.assertEqual(loaded["launch_config_sha256"], hashlib.sha256(paths.wsb.read_bytes()).hexdigest())
        self.assertEqual(host.calls, [])


class Cli(Base):
    def write_report(self) -> Path:
        path = self.base / "review-host.json"
        path.write_text(json.dumps({
            "source": {"sha": "b" * 40, "dirty": False}, "evidence": {"fixture": "passed"},
            "runtime": {"webview2_runtime": {"HKLM_WOW6432": "159.0.4402.72"}},
            "pins": {n: {"path": str(self.base / n), "sha256": d} for n, d in
                     (("apollo.exe", "1" * 64), ("apollo-runner.exe", "2" * 64), ("native_review_host.exe", "3" * 64))},
        }), encoding="utf-8")
        return path

    def call(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(sys, "argv", ["review_guest_launch.py", *argv]), mock.patch.dict("os.environ", {"LOCALAPPDATA": str(self.base / "lad")}), \
                redirect_stdout(out), redirect_stderr(err):
            try:
                code = gl.main()
            except SystemExit as exit_:
                code = exit_.code
        return code, out.getvalue(), err.getvalue()

    def test_plan_changes_nothing(self):
        with mock.patch.object(gl, "RealHost", side_effect=AssertionError("plan must not build a host")):
            code, out, _ = self.call("plan", "--host-report", str(self.write_report()))
        self.assertEqual(code, 0)
        plan = json.loads(out)
        self.assertIn("ApolloReview", plan["run_folder"])
        self.assertIn("plan only", plan["note"])
        self.assertFalse((self.base / "lad").exists())

    def test_run_needs_the_owner_flag(self):
        with mock.patch.object(gl, "RealHost", side_effect=AssertionError("must not run")):
            code, _, err = self.call("run", "--host-report", str(self.write_report()))
        self.assertEqual(code, 2)
        self.assertIn("--owner-authorized", err)

    def test_hold_bound_on_the_command_line(self):
        for value in ("0", "61"):
            code, _, err = self.call("plan", "--host-report", str(self.write_report()), "--hold-seconds", value)
            self.assertEqual(code, 2, value)
            self.assertIn("1..60", err)

    def test_run_folder_name_uses_the_first_eight_hex_of_the_nonce(self):
        _, out, _ = self.call("plan", "--host-report", str(self.write_report()))
        folder = Path(json.loads(out)["run_folder"]).name
        self.assertRegex(folder, r"^run-[0-9a-f]{8}$")


class SourceAgreement(unittest.TestCase):
    def test_process_listing_script_parses(self):
        # Parse only: ParseInput builds a syntax tree and runs nothing.
        import os
        import subprocess
        check = "$e = $null; [void][System.Management.Automation.Language.Parser]::ParseInput($env:CHECK_TEXT, [ref]$null, [ref]$e); $e.Count"
        done = subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", check], capture_output=True, text=True, timeout=60,
                              env={**os.environ, "CHECK_TEXT": gl.PROCESS_LIST_SCRIPT})
        self.assertEqual(done.stdout.strip(), "0", done.stderr)

    def test_launcher_uses_only_documented_side_effects(self):
        text = Path(gl.__file__).read_text(encoding="utf-8")
        for forbidden in ("Enable-WindowsOptionalFeature", "icacls", "netsh", "Set-NetFirewall", "shutdown", "Restart-Computer", "runas", "Start-Process -Verb"):
            self.assertNotIn(forbidden, text)
        self.assertIn("--owner-authorized", text)


if __name__ == "__main__":
    unittest.main()
