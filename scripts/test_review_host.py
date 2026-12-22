#!/usr/bin/env python3
"""Focused regression checks for the failure paths of `review_host.py` (D2.8a).

Run: python scripts/test_review_host.py
Each case builds the smallest input that must stop a fixture pass and asserts that it does.
"""
from __future__ import annotations

import copy
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import review_host as rh  # noqa: E402


def artifact(name, kind, exe, test=False, package="path+file:///w/apps/desktop#apollo-desktop@1.0.0"):
    return json.dumps({
        "reason": "compiler-artifact", "package_id": package, "target": {"name": name, "kind": kind},
        "profile": {"test": test}, "executable": exe, "fresh": False,
    })


GOOD = [
    artifact("apollo", ["bin"], "C:/t/debug/apollo.exe"),
    artifact(rh.SUITE, ["test"], "C:/t/debug/build/x/out/native_review_host-1.exe", test=True),
]


class SelectArtifacts(unittest.TestCase):
    def test_exact_pair(self):
        arts = rh.select_artifacts(GOOD)
        self.assertTrue(arts["apollo"]["path"].endswith("apollo.exe"))
        self.assertTrue(arts[rh.SUITE]["path"].endswith("native_review_host-1.exe"))

    def test_missing_harness(self):
        with self.assertRaises(rh.ArtifactError):
            rh.select_artifacts(GOOD[:1])

    def test_missing_binary(self):
        with self.assertRaises(rh.ArtifactError):
            rh.select_artifacts(GOOD[1:])

    def test_ambiguous_harness(self):
        other = artifact(rh.SUITE, ["test"], "C:/t/debug/deps/native_review_host-2.exe", test=True)
        with self.assertRaises(rh.ArtifactError):
            rh.select_artifacts([*GOOD, other])

    def test_same_executable_twice_is_one(self):
        self.assertEqual(rh.select_artifacts([*GOOD, GOOD[1]])[rh.SUITE]["path"], rh.select_artifacts(GOOD)[rh.SUITE]["path"])

    def test_other_package_or_profile_is_ignored(self):
        noise = [
            artifact("apollo", ["bin"], "C:/t/debug/other.exe", package="path+file:///w/apps/other#other@1"),
            artifact("apollo", ["bin"], "C:/t/debug/apollo-test.exe", test=True),
        ]
        self.assertTrue(rh.select_artifacts([*noise, *GOOD])["apollo"]["path"].endswith("apollo.exe"))


class SceneReport(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.harness = self.tmp / "native_review_host-1.exe"
        self.apollo = self.tmp / "apollo.exe"
        self.path = self.tmp / "host.json"
        egress = {"captured": True, "connect_attempts": [], "resolution_work": []}
        fixed, dynamic = rh.ledger_routes()
        dyn = [f"#/dynamic/{n}" for n in range(dynamic)]
        self.report = {
            "scene": rh.SCENE, "nonce": "n1", "harness_exe": str(self.harness), "apollo_exe_env": str(self.apollo),
            "boundary": {"enforced": True, "unexpected_names": [], "synthetic_marker_names": [], "roots_outside_sandbox": [],
                         "path_entries": [r"C:\s\decoy-bin", r"C:\Windows\System32", r"C:\Windows"]},
            "seams": {}, "sidebar": [], "navigation_clicks": [],
            "routes": [{"route": h, "draw_ms": 12.5} for h in fixed + dyn],
            "ledger": {"fixed_routes": fixed, "dynamic_routes": dyn, "file": "review_ledger.json"},
            "observed_checks": list(rh.rl.HOST_CHECKS), "performance": {"explorer_big_search_ms": 40.0}, "capture": None,
            "negative_controls": {k: "x" for k in rh.NEGATIVE_KEYS}, "actions": {k: 1 for k in rh.ACTION_KEYS},
            "proof_egress": egress, "lifetime_egress": egress, "lifetime_egress_complete": True,
            "profile_under_disposable_dir": True,
        }

    def check(self):
        return rh.validate_scene_report(self.path, "n1", self.harness, self.apollo)[1]

    def write(self):
        self.path.write_text(json.dumps(self.report), encoding="utf-8")

    def test_valid(self):
        self.write()
        self.assertEqual(self.check(), [])

    def test_missing(self):
        self.assertIn("scene report missing", self.check())

    def test_route_the_ledger_lists_was_not_opened(self):
        self.report["ledger"]["fixed_routes"].pop()
        self.write()
        self.assertTrue(any("different set of fixed routes" in f for f in self.check()))

    def test_route_opened_that_the_ledger_lacks(self):
        self.report["ledger"]["fixed_routes"].append("#/extra")
        self.write()
        self.assertTrue(any("different set of fixed routes" in f for f in self.check()))

    def test_report_routes_do_not_match_claim(self):
        self.report["routes"].pop()
        self.write()
        self.assertTrue(any("routes in the report" in f for f in self.check()))

    def test_unobserved_host_check(self):
        self.report["observed_checks"].pop()
        self.write()
        self.assertTrue(any("observed checks" in f for f in self.check()))

    def test_route_without_draw_time(self):
        self.report["routes"][0]["draw_ms"] = -1
        self.write()
        self.assertTrue(any("draw time" in f for f in self.check()))

    def test_malformed(self):
        self.path.write_text("{not json", encoding="utf-8")
        self.assertTrue(self.check()[0].startswith("scene report malformed"))

    def test_other_invocation(self):
        self.report["nonce"] = "old"
        self.write()
        self.assertTrue(any("another invocation" in f for f in self.check()))

    def test_other_harness(self):
        self.report["harness_exe"] = str(self.tmp / "other.exe")
        self.write()
        self.assertTrue(any("different harness" in f for f in self.check()))

    def test_missing_negative_control(self):
        del self.report["negative_controls"]["stale_view"]
        self.write()
        self.assertTrue(any("stale_view" in f for f in self.check()))

    def test_unenforced_boundary(self):
        self.report["boundary"]["enforced"] = False
        self.write()
        self.assertTrue(any("not enforced" in f for f in self.check()))

    def test_leaked_marker(self):
        self.report["boundary"]["synthetic_marker_names"] = ["OPENAI_API_KEY"]
        self.write()
        self.assertTrue(any("synthetic_marker_names" in f for f in self.check()))

    def test_egress_with_connection(self):
        self.report["lifetime_egress"] = {**self.report["lifetime_egress"], "connect_attempts": ["1.2.3.4:443"]}
        self.write()
        self.assertTrue(any("lifetime_egress" in f for f in self.check()))


class Verdicts(unittest.TestCase):
    def test_changed_digest_fails_recheck(self):
        f = Path(tempfile.mkdtemp()) / "a.exe"
        f.write_bytes(b"one")
        digests = {"a": rh.sha256(f)}
        self.assertEqual(rh.recheck({"a": f}, digests)["status"], "passed")
        f.write_bytes(b"two")
        self.assertEqual(rh.recheck({"a": f}, digests)["status"], "failed")

    def test_unreadable_pin_fails(self):
        self.assertEqual(rh.recheck({"a": Path("C:/no/such.exe")}, {"a": "x"})["status"], "failed")

    def test_any_failure_blocks_pass(self):
        self.assertEqual(rh.fixture_status({"a": "passed"}, []), "passed")
        self.assertEqual(rh.fixture_status({"a": "failed"}, []), "failed")
        self.assertEqual(rh.fixture_status({"a": "passed"}, ["scene report missing"]), "failed")


NONCE = "a" * 32
H1, H2 = "1" * 64, "2" * 64
GUEST_HARNESS = r"C:\stage\native_review_host.exe"


def synthetic_netlog(extra_events=()):
    constants = {
        "logEventTypes": {"HOST_RESOLVER_MANAGER_REQUEST": 1, "TCP_CONNECT_ATTEMPT": 2, "REQUEST_ALIVE": 3},
        "clientInfo": {"command_line": 'x.exe --host-resolver-rules="MAP * ~NOTFOUND"'},
    }
    events = [{"type": 3, "params": None}, {"type": 3}, {"type": 1, "params": {"host": "http://~notfound"}}, *extra_events]
    lines = ['{"constants":' + json.dumps(constants) + ",", '"events": [']
    lines += [json.dumps(e) + "," for e in events]
    return "\n".join(lines).encode("utf-8")


class GuestExport(unittest.TestCase):
    """The untrusted export of a Windows Sandbox guest, built from synthetic files only."""

    def setUp(self):
        base = Path(tempfile.mkdtemp())
        self.export, self.stage = base / "export", base / "stage"
        self.export.mkdir()
        self.stage.mkdir()
        (self.stage / "native_review_host.exe").write_bytes(b"synthetic harness")
        (self.stage / "guest-run.ps1").write_bytes(b"synthetic runner")
        stage_files = {n: rh.sha256(self.stage / n) for n in ("native_review_host.exe", "guest-run.ps1")}
        self.manifest = {
            "schema": rh.GUEST_MANIFEST_SCHEMA, "nonce": NONCE, "source_sha": "b" * 40,
            "harness": {"name": "native_review_host.exe", "sha256": stage_files["native_review_host.exe"], "guest_path": GUEST_HARNESS},
            "stage_files": stage_files, "pinned_not_executed": {"apollo.exe": H1}, "absent_paths": ["C:\\Workspace", "G:\\"],
            "host_canaries": ["192.168.0.2:40001"], "hold_seconds": 12, "host_webview2_version": "159.0.4402.72",
            "launch_config_sha256": H2, "expect": json.loads(json.dumps(rh.DEFAULT_GUEST_EXPECT)),
        }
        egress = {"captured": True, "connect_attempts": [], "resolution_work": [], "events": 3, "resolver_hosts": ["http://~notfound"]}
        self.scene = {
            "scene": rh.SCENE, "nonce": NONCE, "harness_exe": GUEST_HARNESS.lower(),
            "apollo_exe_env": r"C:\host\only\apollo.exe", "hold": "12",  # the harness writes null or a decimal string
            "boundary": {"enforced": True, "unexpected_names": [], "synthetic_marker_names": [], "roots_outside_sandbox": [],
                         "path_entries": [r"C:\s\decoy-bin", r"C:\Windows\System32", r"C:\Windows"]},
            "seams": {}, "sidebar": [], "routes": [], "navigation_clicks": [],
            "negative_controls": {k: "x" for k in rh.NEGATIVE_KEYS}, "actions": {k: 1 for k in rh.ACTION_KEYS},
            "proof_egress": egress, "lifetime_egress": egress, "lifetime_egress_complete": True, "profile_under_disposable_dir": True,
        }
        self.done = {
            "schema": rh.GUEST_SCHEMAS["done"], "nonce": NONCE,
            "harness_sha256_before": stage_files["native_review_host.exe"], "harness_sha256_after": stage_files["native_review_host.exe"],
            "stage_before": dict(stage_files), "stage_after": dict(stage_files),
            "harness_exit": 0, "timed_out": False, "seconds": 20.5, "hold_seconds": 12,
            "webview2": {"version": "159.0.4402.72", "exe_present": True},
        }
        self.probe = {
            "schema": rh.GUEST_SCHEMAS["probe"], "nonce": NONCE, "user": "SBX-HOST\\WDAGUtilityAccount", "users_dirs": ["WDAGUtilityAccount", "Public", "Default", "Default User", "All Users"],
            "drive_letters": ["C"], "absent_paths_checked": ["C:\\Workspace", "G:\\", "C:\\other"], "absent_paths_present": [],
            "provider_commands_resolved": [], "provider_dirs_present": [], "addresses_enumerated": True, "non_loopback_addresses": [],
            "external_connects": [{"target": rh.EXTERNAL_TARGET, "connected": False}],
            "host_canary_connects": [{"target": "192.168.0.2:40001", "connected": False}],
            "loopback_tls": {"handshake": True, "protocol": "Tls13"}, "environment_names": ["Path", "TEMP", "USERNAME", "SystemRoot"],
        }
        self.netlog = synthetic_netlog()
        self.write()

    def write(self):
        for entry in self.export.iterdir():
            if entry.is_file():
                entry.unlink()
        for name, value in (("done.json", self.done), ("probe.json", self.probe), ("scene-report.json", self.scene)):
            (self.export / name).write_text(json.dumps(value), encoding="utf-8")
        (self.export / "netlog.json").write_bytes(self.netlog)

    def canary_ok(self, hits=0, started=True, nonce=NONCE, targets=None):
        targets = targets if targets is not None else list(self.manifest["host_canaries"])
        return {"schema": rh.CANARY_SCHEMA, "nonce": nonce, "listeners": [{"target": t, "started": started, "hits": hits} for t in targets]}

    def run_check(self, canary="ok", stage=True):
        self.write()
        observation = self.canary_ok() if isinstance(canary, str) and canary == "ok" else canary
        return rh.validate_guest_export(self.export, self.manifest, self.stage if stage else None, observation)

    def failures(self, **kw):
        return " | ".join(self.run_check(**kw)["failures"])

    def test_valid_export_with_host_checks(self):
        result = self.run_check()
        self.assertEqual(result["failures"], [])
        self.assertEqual(result["status"], "passed")
        self.assertEqual(result["evidence"]["fixture"], "passed")
        self.assertEqual(result["evidence"]["visual_parity"], "not_run")
        self.assertEqual(result["facts"]["executed"], "native_review_host.exe")

    def test_does_not_need_the_host_production_path(self):
        self.assertEqual(self.run_check()["failures"], [])  # apollo_exe_env names a path absent on this machine

    def test_host_checks_missing_leave_it_incomplete(self):
        self.assertEqual(self.run_check(canary=None, stage=False)["status"], "incomplete")
        self.assertEqual(self.run_check(stage=False)["status"], "incomplete")

    def test_host_canary_hit_fails(self):
        result = self.run_check(canary=self.canary_ok(hits=3))
        self.assertIn("host_canaries: host canaries received 3 hits", " | ".join(result["failures"]))
        self.assertEqual(result["status"], "failed")
        self.assertEqual(result["host_side"]["canaries"], "failed")
        self.assertEqual(result["guest_side"]["external_network_boundary"], "passed")  # the two stay apart

    def test_invalid_canary_observations_never_pass(self):
        bad = {
            "not started": self.canary_ok(started=False),
            "other nonce": self.canary_ok(nonce="c" * 32),
            "wrong targets": self.canary_ok(targets=["192.168.0.9:1"]),
            "negative hits": self.canary_ok(hits=-1),
            "no listeners": {**self.canary_ok(), "listeners": []},
            "extra key": {**self.canary_ok(), "ok": True},
            "a bare number": 0,
            "unreadable file": "unreadable: boom",
        }
        for label, observation in bad.items():
            with self.subTest(label):
                result = self.run_check(canary=observation)
                self.assertEqual(result["host_side"]["canaries"], "invalid")
                self.assertEqual(result["status"], "failed")

    def test_missing_canary_observation_stays_incomplete(self):
        result = self.run_check(canary=None)
        self.assertEqual(result["host_side"]["canaries"], "not_collected")
        self.assertEqual(result["status"], "incomplete")

    def test_other_nonce(self):
        self.scene["nonce"] = "b" * 32
        self.assertIn("another invocation", self.failures())

    def test_other_guest_executable(self):
        self.scene["harness_exe"] = r"C:\elsewhere\native_review_host.exe"
        self.assertIn("different executable than the staged harness", self.failures())

    def test_harness_digest_differs_in_guest(self):
        self.done["harness_sha256_after"] = H2
        self.assertIn("staged harness digest in the guest differs", self.failures())

    def test_stage_changed_after_run(self):
        self.write()
        (self.stage / "native_review_host.exe").write_bytes(b"swapped")
        self.assertIn("no longer has the manifest digest", " | ".join(rh.validate_guest_export(self.export, self.manifest, self.stage, None)["failures"]))

    def test_extra_staged_file(self):
        self.write()
        (self.stage / "extra.dll").write_bytes(b"x")
        self.assertIn("stage folder holds", " | ".join(rh.validate_guest_export(self.export, self.manifest, self.stage, None)["failures"]))

    def test_unexpected_export_file(self):
        self.write()
        (self.export / "payload.exe").write_bytes(b"MZ")
        result = rh.validate_guest_export(self.export, self.manifest, self.stage, None)
        self.assertIn("unexpected export entry 'payload.exe'", " | ".join(result["failures"]))
        self.assertEqual(result["status"], "failed")

    def test_wrong_case_name(self):
        self.write()
        (self.export / "guest-run.LOG").write_bytes(b"x")
        self.assertIn("unexpected export entry", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_subdirectory(self):
        self.write()
        (self.export / "nested").mkdir()
        self.assertIn("unexpected export entry 'nested'", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_directory_named_like_an_allowed_file(self):
        self.write()
        (self.export / "guest-run.log").mkdir()
        self.assertIn("not a regular file", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_oversized_file(self):
        with mock.patch.dict(rh.EXPORT_LIMITS, {"done.json": 20}):
            self.assertIn("done.json is larger than 20 bytes", self.failures())

    def test_missing_required_file(self):
        self.write()
        (self.export / "probe.json").unlink()
        self.assertIn("export lacks probe.json", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_symlink_is_rejected(self):
        self.write()
        target = self.export.parent / "elsewhere.log"
        target.write_bytes(b"x")
        try:
            os.symlink(target, self.export / "guest-run.log")
        except (OSError, NotImplementedError):
            self.skipTest("symlinks need a privilege this account lacks")
        self.assertIn("link or reparse point", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def junction(self, link: Path, target: Path):
        made = subprocess.run(("cmd", "/c", "mklink", "/J", str(link), str(target)), capture_output=True, text=True, check=False)
        if made.returncode != 0:
            self.skipTest("junctions unavailable")

    def test_junction_entry_is_rejected(self):
        self.write()
        target = self.export.parent / "junction-target"
        target.mkdir()
        self.junction(self.export / "guest-run.log", target)
        self.assertIn("link or reparse point", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_export_folder_that_is_a_junction(self):
        self.write()
        link = self.export.parent / "export-link"
        self.junction(link, self.export)
        self.assertIn("not a plain directory", " | ".join(rh.validate_guest_export(link, self.manifest, None, None)["failures"]))

    def test_hard_link_is_rejected(self):
        self.write()
        target = self.export.parent / "elsewhere.log"
        target.write_bytes(b"x")
        try:
            os.link(target, self.export / "guest-run.log")
        except OSError:
            self.skipTest("hard links unavailable")
        self.assertIn("hard link", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_export_folder_is_a_file(self):
        marker = self.export.parent / "notadir"
        marker.write_bytes(b"x")
        self.assertIn("not a plain directory", " | ".join(rh.validate_guest_export(marker, self.manifest, None, None)["failures"]))

    def test_duplicate_keys_and_non_finite_numbers(self):
        self.write()
        (self.export / "done.json").write_text('{"nonce": "a", "nonce": "b"}', encoding="utf-8")
        self.assertIn("duplicate key", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))
        (self.export / "done.json").write_text('{"seconds": NaN}', encoding="utf-8")
        self.assertIn("non-finite", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_deep_nesting_is_rejected(self):
        self.write()
        (self.export / "done.json").write_text("[" * 5000 + "]" * 5000, encoding="utf-8")
        self.assertIn("is not strict JSON", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"]))

    def test_extra_or_missing_schema_keys(self):
        self.done["surprise"] = 1
        del self.probe["user"]
        failures = self.failures()
        self.assertIn("done.surprise unexpected", failures)
        self.assertIn("probe.user missing", failures)

    def test_bom_is_accepted(self):
        self.write()
        data = (self.export / "probe.json").read_bytes()
        (self.export / "probe.json").write_bytes(b"\xef\xbb\xbf" + data)
        self.assertEqual(rh.validate_guest_export(self.export, self.manifest, None, None)["failures"], [])

    def test_probe_external_connect_succeeded(self):
        self.probe["external_connects"][0]["connected"] = True
        self.assertIn("guest connected to 192.0.2.1:443", self.failures())

    def test_probe_without_the_external_attempt(self):
        self.probe["external_connects"] = []
        self.assertIn("no external connect attempt", self.failures())

    def test_probe_guest_has_an_adapter(self):
        self.probe["non_loopback_addresses"] = ["10.0.0.5"]
        self.assertIn("non-loopback addresses", self.failures())

    def test_probe_address_enumeration_failed(self):
        # The runner reports a failed Get-NetIPAddress as an empty list plus a false flag.
        self.probe["addresses_enumerated"] = False
        self.assertEqual(self.probe["non_loopback_addresses"], [])
        failures = self.failures()
        self.assertIn("did not enumerate its network addresses", failures)
        self.assertEqual(self.run_check()["status"], "failed")

    def test_probe_successful_empty_enumeration_passes(self):
        self.probe["addresses_enumerated"] = True
        self.probe["non_loopback_addresses"] = []
        self.assertEqual(self.run_check()["failures"], [])

    def test_probe_enumeration_flag_must_be_a_boolean(self):
        for bad in ("true", 1, None):
            with self.subTest(bad=bad):
                self.probe["addresses_enumerated"] = bad
                self.assertIn("probe", self.failures())
        del self.probe["addresses_enumerated"]
        self.assertIn("probe", self.failures())

    def test_probe_host_path_present(self):
        self.probe["absent_paths_present"] = ["C:\\Workspace"]
        self.assertIn("host_path_absence: absent_paths_present", self.failures())

    def test_probe_did_not_check_a_manifest_path(self):
        self.probe["absent_paths_checked"] = ["C:\\Workspace"]
        self.assertIn("did not check every path", self.failures())

    def test_probe_canaries_differ_from_manifest(self):
        self.probe["host_canary_connects"] = []
        self.assertIn("exactly the manifest's host canaries", self.failures())

    def test_probe_tls_failed(self):
        self.probe["loopback_tls"]["handshake"] = False
        self.assertIn("loopback_tls: the guest's loopback TLS", self.failures())

    def test_netlog_with_a_connect(self):
        self.netlog = synthetic_netlog([{"type": 2, "params": {"address": "1.2.3.4:443"}}])
        failures = self.failures()
        self.assertIn("netlog shows connects", failures)
        self.assertIn("does not match the scene's own lifetime capture", failures)

    def test_netlog_without_constants(self):
        self.netlog = b'{"type": 1}\n'
        self.assertIn("no parseable constants header", self.failures())

    def test_netlog_resolver_host_outside_the_rule(self):
        self.netlog = synthetic_netlog([{"type": 1, "params": {"host": "example.com"}}])
        self.assertIn("netlog resolver hosts", self.failures())

    def test_webview2_missing_in_guest(self):
        self.done["webview2"]["exe_present"] = False
        self.assertIn("no WebView2 runtime", self.failures())

    def test_harness_nonzero_exit(self):
        self.done["harness_exit"] = 101
        self.assertIn("did not finish cleanly", self.failures())

    def test_manifest_validation(self):
        path = Path(tempfile.mkdtemp()) / "manifest.json"
        path.write_text(json.dumps(self.manifest), encoding="utf-8")
        self.assertEqual(rh.load_manifest(path)[1], [])
        broken = copy.deepcopy(self.manifest)
        broken["stage_files"].pop("native_review_host.exe")
        path.write_text(json.dumps(broken), encoding="utf-8")
        self.assertIn("does not list the harness", " ".join(rh.load_manifest(path)[1]))
        path.write_text("{}", encoding="utf-8")
        self.assertTrue(rh.load_manifest(path)[1])

    def test_command_line_exit_codes_and_report(self):
        self.write()
        manifest = self.export.parent / "manifest.json"
        manifest.write_text(json.dumps(self.manifest), encoding="utf-8")
        out = self.export.parent / "out"
        observation = self.export.parent / "canary.json"
        observation.write_text(json.dumps(self.canary_ok()), encoding="utf-8")
        args = mock.Mock(guest_manifest=str(manifest), guest_report=str(self.export), stage_dir=str(self.stage), host_canary_observation=str(observation))
        with mock.patch.object(rh, "ROOT", self.export.parent), mock.patch.object(rh, "REPORT_DIR", out), mock.patch("builtins.print"):
            self.assertEqual(rh.guest_main(args), 0)
            report = json.loads(next(out.glob("guest-review-*.json")).read_text(encoding="utf-8"))
            self.assertEqual(report["status"], "passed")
            self.assertEqual(report["evidence"]["service_integration"], "not_run")
            args.host_canary_observation = None
            self.assertEqual(rh.guest_main(args), 2)
            observation.write_text(json.dumps(self.canary_ok(hits=1)), encoding="utf-8")
            args.host_canary_observation = str(observation)
            self.assertEqual(rh.guest_main(args), 1)
            observation.write_text("{not json", encoding="utf-8")
            self.assertEqual(rh.guest_main(args), 1)
            args.guest_manifest = str(self.export / "done.json")
            self.assertEqual(rh.guest_main(args), 1)

    # --- Inventory of the guest, against the manifest's own expectations --------------------------

    def test_inventory_mismatches_fail_each_field(self):
        cases = {
            "another account": ("user", "SBX-HOST\\OwnerAccount", "guest account is"),
            "extra user folder": ("users_dirs", self.probe["users_dirs"] + ["Owner Name"], "unexpected ['owner name']"),
            "missing user folder": ("users_dirs", [d for d in self.probe["users_dirs"] if d != "Public"], "missing ['public']"),
            "extra drive": ("drive_letters", ["C", "G"], "unexpected ['G']"),
            "missing drive": ("drive_letters", [], "missing ['C']"),
            "provider marker": ("environment_names", self.probe["environment_names"] + ["OPENAI_API_KEY"], "provider markers"),
            "token-like name": ("environment_names", self.probe["environment_names"] + ["MY_SERVICE_TOKEN"], "provider markers"),
            "name outside the policy": ("environment_names", self.probe["environment_names"] + ["SOMETHING_ELSE"], "outside the guest policy"),
        }
        for label, (field, value, expected) in cases.items():
            with self.subTest(label):
                self.probe[field] = value
                result = self.run_check()
                self.assertIn(expected, " | ".join(result["failures"]))
                self.assertEqual(result["guest_side"]["guest_inventory"], "failed")
                self.assertEqual(result["status"], "failed")
                self.probe = copy.deepcopy(self.probe)
                self.setUp()

    def test_inventory_is_compared_as_normalized_sets(self):
        self.probe["users_dirs"] = [d.upper() for d in reversed(self.probe["users_dirs"])] + ["PUBLIC"]
        self.probe["drive_letters"] = ["c:\\"]
        self.probe["user"] = "wdagutilityaccount"
        self.probe["environment_names"] = ["PATH", "temp", "UserName"]
        self.assertEqual(self.run_check()["failures"], [])

    def test_provider_marker_message_never_carries_a_value(self):
        self.probe["environment_names"] = self.probe["environment_names"] + ["ANTHROPIC_API_KEY"]
        failures = self.failures()
        self.assertIn("ANTHROPIC_API_KEY", failures)
        self.assertNotIn(rh.SYNTHETIC_MARKER, failures)

    def test_manifest_requires_canaries_and_a_sane_expectation(self):
        path = Path(tempfile.mkdtemp()) / "manifest.json"
        cases = {
            "no canaries": (lambda m: m.update(host_canaries=[]), "host_canaries is empty"),
            "bad canary": (lambda m: m.update(host_canaries=["not-a-target"]), "is not ip:port"),
            "repeated canary": (lambda m: m.update(host_canaries=["10.0.0.1:1", "10.0.0.1:1"]), "repeats a target"),
            "hold zero": (lambda m: m.update(hold_seconds=0), "null or 1..60"),
            "hold too long": (lambda m: m.update(hold_seconds=61), "null or 1..60"),
            "account folder missing": (lambda m: m["expect"].update(users_dirs=["Public"]), "own folder"),
            "marker allowed": (lambda m: m["expect"]["env_allowed_names"].append("OPENAI_API_KEY"), "provider marker"),
            "empty drives": (lambda m: m["expect"].update(drive_letters=[]), "drive_letters is empty"),
            "no launch digest": (lambda m: m.pop("launch_config_sha256"), "launch_config_sha256 missing"),
        }
        for label, (mutate, expected) in cases.items():
            with self.subTest(label):
                manifest = copy.deepcopy(self.manifest)
                mutate(manifest)
                path.write_text(json.dumps(manifest), encoding="utf-8")
                self.assertIn(expected, " ".join(rh.load_manifest(path)[1]))
        manifest = copy.deepcopy(self.manifest)
        manifest["hold_seconds"] = None
        path.write_text(json.dumps(manifest), encoding="utf-8")
        self.assertEqual(rh.load_manifest(path)[1], [])

    def test_scene_hold_uses_the_real_report_shape(self):
        # review.rs writes `"hold": hold` from Option<String>: null, or a decimal string.
        cases = [
            ("null with no manifest hold", None, None, True),
            ("string 12 with manifest 12", "12", 12, True),
            ("string 1", "1", 1, True),
            ("string 60", "60", 60, True),
            ("null while the manifest holds", None, 12, False),
            ("string while the manifest has none", "12", None, False),
            ("mismatch", "13", 12, False),
            ("integer instead of string", 12, 12, False),
            ("boolean", True, 1, False),
            ("float", 12.0, 12, False),
            ("list", ["12"], 12, False),
            ("leading zero", "012", 12, False),
            ("leading space", " 12", 12, False),
            ("plus sign", "+12", 12, False),
            ("trailing newline", "12\n", 12, False),
            ("non-ascii digits", "\u0661\u0662", 12, False),
            ("zero", "0", 12, False),
            ("above the cap", "61", 12, False),
            ("text", "abc", 12, False),
            ("empty", "", 12, False),
        ]
        for label, scene_hold, manifest_hold, ok in cases:
            with self.subTest(label):
                self.scene["hold"] = scene_hold
                self.manifest["hold_seconds"] = manifest_hold
                self.done["hold_seconds"] = manifest_hold
                failures = self.failures()
                if ok:
                    self.assertEqual(failures, "", failures)
                else:
                    self.assertIn("scene: ", failures)
                    self.assertIn("hold", failures)

    def test_scene_without_a_hold_key_fails(self):
        del self.scene["hold"]
        self.assertIn("the scene report lacks hold", self.failures())

    def test_guest_hold_outside_the_bound(self):
        self.done["hold_seconds"] = 61
        self.assertIn("hold outside 1..60", self.failures())

    def test_host_mode_hold_bound(self):
        for value in ("0", "61", "-3"):
            with self.subTest(value), mock.patch.object(sys, "argv", ["review_host.py", "--hold-seconds", value]):
                with self.assertRaises(SystemExit) as raised, mock.patch("sys.stderr"):
                    rh.main()
                self.assertEqual(raised.exception.code, 2)

    # --- NetLog against the scene's own capture ---------------------------------------------------

    def test_netlog_event_count_differs_from_the_scene(self):
        self.scene["lifetime_egress"] = {**self.scene["lifetime_egress"], "events": 4}
        self.assertIn("does not match the scene's own lifetime capture", self.failures())

    def test_netlog_host_list_differs_from_the_scene(self):
        self.scene["lifetime_egress"] = {**self.scene["lifetime_egress"], "resolver_hosts": ["https://~notfound"]}
        self.assertIn("does not match the scene's own lifetime capture", self.failures())

    def test_netlog_matching_the_scene_passes(self):
        result = self.run_check()
        self.assertEqual(result["facts"]["netlog"]["events"], 3)
        self.assertEqual(result["guest_side"]["netlog"], "passed")

    # --- Size and identity races (focused, synthetic) ---------------------------------------------

    def test_total_size_limit(self):
        with mock.patch.object(rh, "EXPORT_TOTAL_LIMIT", 100):
            self.assertIn("larger than the total limit", self.failures())

    def test_file_that_is_swapped_between_listing_and_open(self):
        with mock.patch.object(rh.os.path, "samestat", return_value=False):
            self.assertIn("changed while it was opened", self.failures())

    def test_file_that_grows_after_it_was_measured(self):
        real = os.lstat

        class Smaller:
            def __init__(self, info):
                self.info = info

            def __getattr__(self, name):
                return 1 if name == "st_size" else getattr(self.info, name)

        def lstat(path, *a, **k):
            info = real(path, *a, **k)
            return Smaller(info) if str(path).endswith("done.json") else info

        with mock.patch.dict(rh.EXPORT_LIMITS, {"done.json": 30}), mock.patch.object(rh.os, "lstat", lstat):
            self.assertIn("done.json is larger than 30 bytes", self.failures())

    # --- Staging, launch config and the guest runner ----------------------------------------------

    def staged(self, hold=None):
        base = Path(tempfile.mkdtemp())
        stage, export = base / "stage", base / "export"
        stage.mkdir()
        export.mkdir()
        harness = base / "native_review_host-abc.exe"
        harness.write_bytes(b"synthetic harness")
        manifest, wsb = rh.build_guest_stage(
            stage, export, harness=harness, script=Path(rh.__file__).with_name("guest-run.ps1"), nonce=NONCE, source_sha="b" * 40,
            hold_seconds=hold, absent_paths=["C:\\Workspace"], host_canaries=["192.168.0.2:40001"], pinned={"apollo.exe": H1},
            webview2_version="159.0.4402.72",
        )
        return stage, export, manifest, wsb

    def test_staged_folder_and_manifest_agree(self):
        stage, _, manifest, wsb = self.staged(hold=None)
        self.assertEqual(sorted(p.name for p in stage.iterdir()), sorted([rh.STAGED_HARNESS, rh.STAGED_SCRIPT, rh.STAGED_CONFIG]))
        self.assertEqual(sorted(manifest["stage_files"]), sorted(p.name for p in stage.iterdir()))
        self.assertEqual(rh.stage_recheck(stage, manifest), [])
        self.assertEqual(manifest["harness"]["guest_path"], r"C:\stage\native_review_host.exe")
        self.assertIsNone(manifest["hold_seconds"])  # zero hold unless asked
        path = stage.parent / "manifest.json"
        path.write_text(json.dumps(manifest), encoding="utf-8")
        self.assertEqual(rh.load_manifest(path)[1], [])
        self.assertEqual(manifest["launch_config_sha256"], __import__("hashlib").sha256(wsb.encode()).hexdigest())
        config = json.loads((stage / rh.STAGED_CONFIG).read_text(encoding="utf-8"))
        self.assertEqual(config["external_target"], rh.EXTERNAL_TARGET)
        self.assertEqual(config["harness_sha256"], manifest["harness"]["sha256"])

    def test_stage_must_start_empty(self):
        stage, export, _, _ = self.staged()
        with self.assertRaises(ValueError):
            rh.build_guest_stage(stage, export, harness=stage / rh.STAGED_HARNESS, script=stage / rh.STAGED_SCRIPT, nonce=NONCE, source_sha="b" * 40,
                                 hold_seconds=None, absent_paths=["x"], host_canaries=["10.0.0.1:1"], pinned={}, webview2_version="1")

    def test_wsb_matches_the_authorization(self):
        _, _, _, wsb = self.staged()
        for fragment in (
            "<vGPU>Disable</vGPU>", "<Networking>Disable</Networking>", "<AudioInput>Disable</AudioInput>", "<VideoInput>Disable</VideoInput>",
            "<PrinterRedirection>Disable</PrinterRedirection>", "<ClipboardRedirection>Disable</ClipboardRedirection>",
            "<ProtectedClient>Enable</ProtectedClient>", "<MemoryInMB>4096</MemoryInMB>",
            r"<SandboxFolder>C:\stage</SandboxFolder><ReadOnly>true</ReadOnly>", r"<SandboxFolder>C:\export</SandboxFolder><ReadOnly>false</ReadOnly>",
            r"-File C:\stage\guest-run.ps1</Command>",
        ):
            self.assertIn(fragment, wsb)
        self.assertEqual(wsb.count("<MappedFolder>"), 2)
        self.assertNotIn("Enable</Networking>", wsb)

    def guest_script(self):
        return Path(rh.__file__).with_name("guest-run.ps1").read_text(encoding="utf-8")

    def test_guest_script_is_ascii_and_aligned_with_the_tooling(self):
        text = self.guest_script()
        text.encode("ascii")
        self.assertIn(f"$MaxHoldSeconds = {rh.MAX_HOLD_SECONDS}", text)
        for schema in (*rh.GUEST_SCHEMAS.values(), rh.GUEST_CONFIG_SCHEMA):
            self.assertIn(f"'{schema}'", text)
        for name in rh.EXPORT_LIMITS:
            self.assertIn(name, text)
        for name in (*rh.PASS_THROUGH, *rh.DECOY_COMMANDS):
            self.assertIn(f"'{name}'", text)
        self.assertIn(rf"$Stage = '{rh.GUEST_STAGE}'", text)
        self.assertIn(rf"$Export = '{rh.GUEST_EXPORT}'", text)
        self.assertIn(rf"$RunTimeoutSeconds = {rh.RUN_TIMEOUT}", text)
        for key in (*rh.PROBE_SHAPE, *rh.DONE_SHAPE):
            self.assertIn(key, text)
        self.assertIn("shutdown.exe", text)

    def test_guest_script_writes_no_value_of_the_environment(self):
        text = self.guest_script()
        self.assertIn("GetEnvironmentVariables().Keys", text)
        self.assertNotIn("GetEnvironmentVariables().Values", text)
        self.assertNotIn("Get-ChildItem Env:", text)

    def run_powershell_check(self, body: str):
        """Run a small check script that only parses or compiles the guest runner; it never runs it."""
        exe = shutil.which("powershell.exe")
        if exe is None:
            self.skipTest("Windows PowerShell is not available")
        check = Path(tempfile.mkdtemp()) / "check.ps1"
        check.write_text("param([string]$Script)\n" + body, encoding="ascii")
        script = str(Path(rh.__file__).with_name("guest-run.ps1"))
        return subprocess.run(
            (exe, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(check), "-Script", script),
            capture_output=True, text=True, check=False, timeout=120,
        )

    def test_guest_script_parses_without_being_run(self):
        done = self.run_powershell_check(
            "$t = $null; $e = $null\n"
            "[void][System.Management.Automation.Language.Parser]::ParseFile($Script, [ref]$t, [ref]$e)\n"
            "if ($e.Count -gt 0) { $e | ForEach-Object { $_.Message }; exit 1 }\n"
        )
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)

    def test_guest_script_csharp_compiles_without_being_run(self):
        done = self.run_powershell_check(
            "$t = $null; $e = $null\n"
            "$ast = [System.Management.Automation.Language.Parser]::ParseFile($Script, [ref]$t, [ref]$e)\n"
            "$f = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.StringConstantExpressionAst] -and $n.Value -like '*ReviewLoopbackTls*' }, $true))\n"
            "if ($f.Count -ne 1) { 'no single C# source'; exit 2 }\n"
            "$o = New-Object System.CodeDom.Compiler.CompilerParameters\n"
            "$o.GenerateInMemory = $true\n"
            "[void]$o.ReferencedAssemblies.Add('System.dll'); [void]$o.ReferencedAssemblies.Add('System.Core.dll')\n"
            "$r = (New-Object Microsoft.CSharp.CSharpCodeProvider).CompileAssemblyFromSource($o, $f[0].Value)\n"
            "if ($r.Errors.Count -gt 0) { $r.Errors | ForEach-Object { $_.ErrorText }; exit 1 }\n"
        )
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)

    def test_host_validator_still_requires_the_host_paths(self):
        path = self.export.parent / "host.json"
        # The guest scene predates the D2.8b keys; the host validator needs them present to reach the path checks.
        scene = {**self.scene, **{key: None for key in rh.HOST_SCENE_KEYS if key not in self.scene}}
        path.write_text(json.dumps(scene), encoding="utf-8")
        failures = rh.validate_scene_report(path, NONCE, Path(r"C:\host\native_review_host.exe"), Path(r"C:\host\apollo.exe"))[1]
        self.assertTrue(any("different harness" in f for f in failures))
        self.assertTrue(any("different apollo.exe" in f for f in failures))


if __name__ == "__main__":
    unittest.main()
