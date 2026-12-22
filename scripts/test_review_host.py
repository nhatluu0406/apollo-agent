#!/usr/bin/env python3
"""Focused regression checks for the failure paths of `review_host.py` (D2.8a).

Run: python scripts/test_review_host.py
Each case builds the smallest input that must stop a fixture pass and asserts that it does.
"""
from __future__ import annotations

import copy
import json
import os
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
        self.report = {
            "scene": rh.SCENE, "nonce": "n1", "harness_exe": str(self.harness), "apollo_exe_env": str(self.apollo),
            "boundary": {"enforced": True, "unexpected_names": [], "synthetic_marker_names": [], "roots_outside_sandbox": [],
                         "path_entries": [r"C:\s\decoy-bin", r"C:\Windows\System32", r"C:\Windows"]},
            "seams": {}, "sidebar": [], "routes": [], "navigation_clicks": [],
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
        }
        egress = {"captured": True, "connect_attempts": [], "resolution_work": [], "events": 3, "resolver_hosts": ["http://~notfound"]}
        self.scene = {
            "scene": rh.SCENE, "nonce": NONCE, "harness_exe": GUEST_HARNESS.lower(),
            "apollo_exe_env": r"C:\host\only\apollo.exe", "hold": 12,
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
            "schema": rh.GUEST_SCHEMAS["probe"], "nonce": NONCE, "user": "guest", "users_dirs": ["guest", "Public"],
            "drive_letters": ["C"], "absent_paths_checked": ["C:\\Workspace", "G:\\", "C:\\other"], "absent_paths_present": [],
            "provider_commands_resolved": [], "provider_dirs_present": [], "non_loopback_addresses": [],
            "external_connects": [{"target": rh.EXTERNAL_TARGET, "connected": False}],
            "host_canary_connects": [{"target": "192.168.0.2:40001", "connected": False}],
            "loopback_tls": {"handshake": True, "protocol": "Tls13"}, "environment_names": ["PATH"],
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

    def run_check(self, canary=0, stage=True):
        self.write()
        return rh.validate_guest_export(self.export, self.manifest, self.stage if stage else None, canary)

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

    def test_host_canary_hit_fails(self):
        self.assertIn("canaries received 3 hits", self.failures(canary=3))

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
        self.assertIn("no longer has the manifest digest", " | ".join(rh.validate_guest_export(self.export, self.manifest, self.stage, 0)["failures"]))

    def test_extra_staged_file(self):
        self.write()
        (self.stage / "extra.dll").write_bytes(b"x")
        self.assertIn("stage folder holds", " | ".join(rh.validate_guest_export(self.export, self.manifest, self.stage, 0)["failures"]))

    def test_unexpected_export_file(self):
        self.write()
        (self.export / "payload.exe").write_bytes(b"MZ")
        result = rh.validate_guest_export(self.export, self.manifest, self.stage, 0)
        self.assertIn("unexpected export entry 'payload.exe'", " | ".join(result["failures"]))
        self.assertEqual(result["status"], "failed")

    def test_wrong_case_name(self):
        self.write()
        (self.export / "guest-run.LOG").write_bytes(b"x")
        self.assertIn("unexpected export entry", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_subdirectory(self):
        self.write()
        (self.export / "nested").mkdir()
        self.assertIn("unexpected export entry 'nested'", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_directory_named_like_an_allowed_file(self):
        self.write()
        (self.export / "guest-run.log").mkdir()
        self.assertIn("not a regular file", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_oversized_file(self):
        with mock.patch.dict(rh.EXPORT_LIMITS, {"done.json": 20}):
            self.assertIn("done.json is larger than 20 bytes", self.failures())

    def test_missing_required_file(self):
        self.write()
        (self.export / "probe.json").unlink()
        self.assertIn("export lacks probe.json", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_symlink_is_rejected(self):
        self.write()
        target = self.export.parent / "elsewhere.log"
        target.write_bytes(b"x")
        try:
            os.symlink(target, self.export / "guest-run.log")
        except (OSError, NotImplementedError):
            self.skipTest("symlinks need a privilege this account lacks")
        self.assertIn("link or reparse point", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def junction(self, link: Path, target: Path):
        made = subprocess.run(("cmd", "/c", "mklink", "/J", str(link), str(target)), capture_output=True, text=True, check=False)
        if made.returncode != 0:
            self.skipTest("junctions unavailable")

    def test_junction_entry_is_rejected(self):
        self.write()
        target = self.export.parent / "junction-target"
        target.mkdir()
        self.junction(self.export / "guest-run.log", target)
        self.assertIn("link or reparse point", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_export_folder_that_is_a_junction(self):
        self.write()
        link = self.export.parent / "export-link"
        self.junction(link, self.export)
        self.assertIn("not a plain directory", " | ".join(rh.validate_guest_export(link, self.manifest, None, 0)["failures"]))

    def test_hard_link_is_rejected(self):
        self.write()
        target = self.export.parent / "elsewhere.log"
        target.write_bytes(b"x")
        try:
            os.link(target, self.export / "guest-run.log")
        except OSError:
            self.skipTest("hard links unavailable")
        self.assertIn("hard link", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_export_folder_is_a_file(self):
        marker = self.export.parent / "notadir"
        marker.write_bytes(b"x")
        self.assertIn("not a plain directory", " | ".join(rh.validate_guest_export(marker, self.manifest, None, 0)["failures"]))

    def test_duplicate_keys_and_non_finite_numbers(self):
        self.write()
        (self.export / "done.json").write_text('{"nonce": "a", "nonce": "b"}', encoding="utf-8")
        self.assertIn("duplicate key", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))
        (self.export / "done.json").write_text('{"seconds": NaN}', encoding="utf-8")
        self.assertIn("non-finite", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

    def test_deep_nesting_is_rejected(self):
        self.write()
        (self.export / "done.json").write_text("[" * 5000 + "]" * 5000, encoding="utf-8")
        self.assertIn("is not strict JSON", " | ".join(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"]))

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
        self.assertEqual(rh.validate_guest_export(self.export, self.manifest, None, 0)["failures"], [])

    def test_probe_external_connect_succeeded(self):
        self.probe["external_connects"][0]["connected"] = True
        self.assertIn("guest connected to 192.0.2.1:443", self.failures())

    def test_probe_without_the_external_attempt(self):
        self.probe["external_connects"] = []
        self.assertIn("no external connect attempt", self.failures())

    def test_probe_guest_has_an_adapter(self):
        self.probe["non_loopback_addresses"] = ["10.0.0.5"]
        self.assertIn("non-loopback addresses", self.failures())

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
        args = mock.Mock(guest_manifest=str(manifest), guest_report=str(self.export), stage_dir=str(self.stage), host_canary_hits=0)
        with mock.patch.object(rh, "ROOT", self.export.parent), mock.patch.object(rh, "REPORT_DIR", out), mock.patch("builtins.print"):
            self.assertEqual(rh.guest_main(args), 0)
            report = json.loads(next(out.glob("guest-review-*.json")).read_text(encoding="utf-8"))
            self.assertEqual(report["status"], "passed")
            self.assertEqual(report["evidence"]["service_integration"], "not_run")
            args.host_canary_hits = None
            self.assertEqual(rh.guest_main(args), 2)
            args.host_canary_hits = 1
            self.assertEqual(rh.guest_main(args), 1)
            args.guest_manifest = str(self.export / "done.json")
            self.assertEqual(rh.guest_main(args), 1)

    def test_host_validator_still_requires_the_host_paths(self):
        path = self.export.parent / "host.json"
        path.write_text(json.dumps(self.scene), encoding="utf-8")
        failures = rh.validate_scene_report(path, NONCE, Path(r"C:\host\native_review_host.exe"), Path(r"C:\host\apollo.exe"))[1]
        self.assertTrue(any("different harness" in f for f in failures))
        self.assertTrue(any("different apollo.exe" in f for f in failures))


if __name__ == "__main__":
    unittest.main()
