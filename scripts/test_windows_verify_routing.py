"""Unit tests for windows_verify route map."""

from __future__ import annotations

import unittest

from windows_verify import (
    FOCUSED_SLICES,
    decide_route,
    requires_full_gate,
    route_focused_slices,
)


class WindowsVerifyRoutingTests(unittest.TestCase):
    def test_contract_change_routes_full(self) -> None:
        reason = requires_full_gate(["contracts/v1/core.schema.json"])
        self.assertIsNotNone(reason)
        decision = decide_route(["contracts/v1/core.schema.json"])
        self.assertEqual(decision.mode, "full")

    def test_desktop_only_focused_slice(self) -> None:
        paths = ["apps/desktop/tests/startup_deadline.rs"]
        decision = decide_route(paths)
        self.assertEqual(decision.mode, "focused")
        self.assertEqual(decision.slices, ("desktop_launcher",))

    def test_cli_diff_includes_harness_and_shutdown(self) -> None:
        slices = route_focused_slices(["apps/cli/src/main.rs"])
        self.assertIn("cli_harness", slices)
        self.assertIn("cli_runner_shutdown", slices)

    def test_crates_routes_full(self) -> None:
        decision = decide_route(["crates/service/src/main.rs"])
        self.assertEqual(decision.mode, "full")

    def test_unmapped_paths_route_full(self) -> None:
        decision = decide_route(["README.md"])
        self.assertEqual(decision.mode, "full")

    def test_unavailable_diff_routes_full(self) -> None:
        decision = decide_route(None)
        self.assertEqual(decision.mode, "full")


if __name__ == "__main__":
    unittest.main()