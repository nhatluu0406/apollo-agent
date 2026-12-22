#!/usr/bin/env python3
"""Focused regression checks for the failure paths of `review_host.py` (D2.8a).

Run: python scripts/test_review_host.py
Each case builds the smallest input that must stop a fixture pass and asserts that it does.
"""
from __future__ import annotations

import json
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

    def test_other_apollo(self):
        self.report["apollo_exe_env"] = str(self.tmp / "other-apollo.exe")
        self.write()
        self.assertTrue(any("different apollo.exe" in f for f in self.check()))
        self.report["apollo_exe_env"] = str(self.apollo)
        self.report["harness_exe"] = str(self.tmp / "other.exe")
        self.write()
        failures = self.check()
        self.assertTrue(any("different harness" in f for f in failures))
        self.assertFalse(any("different apollo.exe" in f for f in failures))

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


class HostMode(unittest.TestCase):
    def test_hold_bound(self):
        for value in ("0", "61", "-3"):
            with self.subTest(value), mock.patch.object(sys, "argv", ["review_host.py", "--hold-seconds", value]):
                with self.assertRaises(SystemExit) as raised, mock.patch("sys.stderr"):
                    rh.main()
                self.assertEqual(raised.exception.code, 2)

    def test_guest_options_are_gone(self):
        for option in ("--guest-report", "--guest-manifest"):
            with self.subTest(option), mock.patch.object(sys, "argv", ["review_host.py", option, "x"]):
                with self.assertRaises(SystemExit) as raised, mock.patch("sys.stderr"):
                    rh.main()
                self.assertEqual(raised.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
