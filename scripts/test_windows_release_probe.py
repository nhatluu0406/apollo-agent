#!/usr/bin/env python3
"""Focused checks for `windows_release_probe.py` (O1.8): the probe trusts only a manifest-backed artifact.

Run: python scripts/test_windows_release_probe.py
"""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import windows_release_probe as probe  # noqa: E402


class Manifest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.exe = self.tmp / "apollo-runner.exe"
        self.exe.write_bytes(b"candidate")
        self.path = self.tmp / "manifest.json"

    def write(self, **fields):
        data = {"schema": probe.MANIFEST_SCHEMA, "exe": str(self.exe), "sha256": probe.sha256_file(self.exe), **fields}
        self.path.write_text(json.dumps(data), encoding="utf-8")

    def rejected(self, *args):
        with self.assertRaises(SystemExit) as raised:
            probe.run_probe(self.path, True) if not args else args[0]()
        return str(raised.exception)

    def test_valid_manifest_dry_run(self):
        self.write()
        self.assertEqual(probe.run_probe(self.path, True), 0)

    def test_missing_manifest(self):
        self.assertIn("missing manifest", self.rejected())

    def test_unsupported_schema(self):
        self.write(schema="other")
        self.assertIn("unsupported manifest schema", self.rejected())

    def test_invalid_fields(self):
        self.write(sha256="short")
        self.assertIn("invalid manifest fields", self.rejected())

    def test_stale_artifact_is_rejected(self):
        self.write()
        self.exe.write_bytes(b"replaced after the manifest was recorded")
        self.assertIn("digest does not match", self.rejected())

    def test_missing_executable_is_rejected(self):
        self.write()
        self.exe.unlink()
        self.assertIn("missing executable", self.rejected())

    def test_no_manifest_means_no_exe_provenance(self):
        with mock_argv(["windows_release_probe.py"]):
            with self.assertRaises(SystemExit) as raised:
                probe.main()
        self.assertIn("--manifest is required", str(raised.exception))


class Outcome(unittest.TestCase):
    PASSED = "\n".join(f"test {name} ... ok" for name in probe.PROBE_TESTS) + f"\ntest result: ok. {len(probe.PROBE_TESTS)} passed; 0 failed; 0 ignored"

    def test_both_named_tests_pass(self):
        self.assertTrue(probe.all_probes_passed(self.PASSED))

    def test_a_test_that_did_not_run_is_not_a_pass(self):
        only_first = f"test {probe.PROBE_TESTS[0]} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored"
        self.assertFalse(probe.all_probes_passed(only_first))
        self.assertFalse(probe.all_probes_passed("running 0 tests\ntest result: ok. 0 passed; 0 failed"))

    def test_the_second_probe_is_named(self):
        self.assertEqual(len(probe.PROBE_TESTS), 2)
        self.assertIn("release_runner_uses_sibling_data_from_another_cwd", probe.PROBE_TESTS)


class mock_argv:
    def __init__(self, argv):
        self.argv = argv

    def __enter__(self):
        self.saved, sys.argv = sys.argv, self.argv

    def __exit__(self, *exc):
        sys.argv = self.saved


if __name__ == "__main__":
    unittest.main()
