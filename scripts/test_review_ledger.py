"""Tests for the D2.8b review ledger validator (scripts/review_ledger.py)."""
import copy
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import review_ledger as rl  # noqa: E402


def screen(data, sid):
    return next(s for s in data["screens"] if s["id"] == sid)


class Ledger(unittest.TestCase):
    def setUp(self):
        self.data = copy.deepcopy(rl.load())

    def problems(self):
        return rl.problems(self.data)

    def test_committed_ledger_is_valid(self):
        self.assertEqual(self.problems(), [])

    def test_generated_page_is_current(self):
        self.assertEqual(rl.DOC.read_text(encoding="utf-8"), rl.render(self.data))

    def test_unknown_scene_is_rejected(self):
        screen(self.data, "home")["actions"][0]["fixture"] = "scene:fixture_nope"
        self.assertTrue(any("fixture_nope" in p for p in self.problems()))

    def test_unknown_capture_is_rejected(self):
        screen(self.data, "home")["actions"][0]["visual"] = "capture:nope"
        self.assertTrue(any("capture 'nope'" in p for p in self.problems()))

    def test_unknown_reference_scene_is_rejected(self):
        screen(self.data, "home")["reference"] = "nope"
        self.assertTrue(any("reference scene" in p for p in self.problems()))

    def test_unknown_host_check_is_rejected(self):
        screen(self.data, "schedules")["actions"][2]["fixture"] = "host:nope"
        self.assertTrue(any("host check" in p for p in self.problems()))

    def test_gap_without_explanation_is_rejected(self):
        s = screen(self.data, "home")
        s["missing"] = []
        self.assertTrue(any("`missing` must say" in p for p in self.problems()))

    def test_accessibility_cannot_claim_a_result_before_d2_12(self):
        screen(self.data, "home")["actions"][0]["accessibility"] = "passed"
        self.assertTrue(any("not_run until D2.12" in p for p in self.problems()))

    def test_service_gate_must_be_a_plan_subtask(self):
        screen(self.data, "home")["actions"][0]["service"] = "gate:ZZ9.9"
        self.assertTrue(any("ZZ9.9" in p for p in self.problems()))

    def test_owner_must_be_a_plan_subtask(self):
        screen(self.data, "home")["backend"] = "ZZ9.9"
        self.assertTrue(any("not a PLAN subtask" in p for p in self.problems()))

    def test_sidebar_destination_must_be_covered(self):
        screen(self.data, "labs")["nav"] = "labs-gone"
        self.assertTrue(any("navigation" in p for p in self.problems()))

    def test_screen_without_routes_is_rejected(self):
        screen(self.data, "usage")["routes"] = []
        self.assertTrue(any("needs at least one route" in p for p in self.problems()))

    def test_superseded_entry_needs_a_note(self):
        del screen(self.data, "welcome-route")["note"]
        self.assertTrue(any("needs a note" in p for p in self.problems()))

    def test_differences_are_required_and_typed(self):
        self.data["differences"][0]["kind"] = "whatever"
        self.assertTrue(any("kind 'whatever'" in p for p in self.problems()))
        self.data["differences"] = []
        self.assertTrue(any("records no" in p for p in self.problems()))

    def test_every_fixture_only_screen_is_labeled(self):
        only = [s["id"] for s in self.data["screens"] if s["status"] == "fixture_only"]
        self.assertTrue(only)
        self.assertTrue(any(d["id"] == "fixture-only" for d in self.data["differences"]))


if __name__ == "__main__":
    unittest.main()
