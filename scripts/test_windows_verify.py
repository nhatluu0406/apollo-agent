"""Offline checks of the CI failure summary in windows_verify.py."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import windows_verify as wv  # noqa: E402


class FailureSummary(unittest.TestCase):
    def test_names_the_failing_test_and_its_panic(self):
        lines = [
            "test a ... ok\n",
            "test rule7 ... FAILED\n",
            "failures:\n",
            "thread 'rule7' panicked at tests\\x.rs:9:5:\n",
            "assertion `left == right` failed\n",
            "  left: 1\n",
            "  right: 2\n",
            "error: test failed, to rerun pass `-p apollo-service --test x`\n",
        ]
        self.assertEqual(
            wv.failure_summary(lines),
            [
                "test rule7 ... FAILED",
                "thread 'rule7' panicked at tests\\x.rs:9:5:",
                "assertion `left == right` failed",
                "  left: 1",
                "error: test failed, to rerun pass `-p apollo-service --test x`",
            ],
        )

    def test_summary_is_bounded(self):
        lines = [f"test t{i} ... FAILED\n" for i in range(100)]
        self.assertEqual(len(wv.failure_summary(lines)), wv.MAX_SUMMARY_LINES)

    def test_annotation_is_one_escaped_line(self):
        text = wv.annotation("Workspace tests failed", ["a: 100%", "b,c"])
        self.assertTrue(text.startswith("::error title=Workspace tests failed::"))
        self.assertNotIn("\n", text)
        self.assertIn("a: 100%25%0Ab,c", text)
        self.assertEqual(wv.annotation("t", []).split("::")[-1], "no failure line matched")


if __name__ == "__main__":
    unittest.main()
