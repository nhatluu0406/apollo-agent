"""Offline checks of the CI failure summary in windows_verify.py."""

import io
import os
import sys
import unittest
from pathlib import Path
from unittest import mock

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


class TeedStep(unittest.TestCase):
    """`run_step` on Actions with a cp1252 stdout, as a piped Windows runner has."""

    def run_ci(self, code: str) -> tuple[bytes, str]:
        raw = io.BytesIO()
        stream = io.TextIOWrapper(raw, encoding="cp1252", errors="strict", write_through=True)
        env = dict(os.environ, GITHUB_ACTIONS="true")
        outcome = "ok"
        with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}), mock.patch.object(
            sys, "stdout", stream
        ):
            try:
                wv.run_step("demo", (sys.executable, "-c", code), env)
            except SystemExit as exit_:
                outcome = str(exit_)
            stream.flush()
        return raw.getvalue(), outcome

    def test_non_cp1252_and_invalid_bytes_pass_through_unchanged(self):
        code = (
            "import sys; b = sys.stdout.buffer; "
            "b.write('Tiếng Việt ✓\\n'.encode()); b.write(b'\\xff\\xfe bad\\n')"
        )
        out, outcome = self.run_ci(code)
        self.assertEqual(outcome, "ok")
        self.assertIn("Tiếng Việt ✓\n".encode(), out)
        self.assertIn(b"\xff\xfe bad\n", out)
        self.assertNotIn(b"::error", out)

    def test_a_failure_is_annotated_even_without_output_or_with_unicode(self):
        out, outcome = self.run_ci("import sys; sys.exit(4)")
        self.assertIn("failed (exit 4)", outcome)
        self.assertIn(b"::error title=demo failed::no failure line matched", out)
        code = "import sys; sys.stdout.buffer.write('test lỗi ... FAILED\\n'.encode()); sys.exit(1)"
        out, outcome = self.run_ci(code)
        self.assertIn("failed (exit 1)", outcome)
        self.assertIn("::error title=demo failed::test lỗi ... FAILED".encode(), out)


if __name__ == "__main__":
    unittest.main()
