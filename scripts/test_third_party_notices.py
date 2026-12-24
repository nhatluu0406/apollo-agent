"""Tests for scripts/third_party_notices.py (offline; reads cargo metadata and the registry)."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import third_party_notices as tpn  # noqa: E402


class Expressions(unittest.TestCase):
    def test_identifiers_split_every_operator_form(self):
        self.assertEqual(tpn.identifiers("MIT/Apache-2.0"), {"MIT", "Apache-2.0"})
        self.assertEqual(
            tpn.identifiers("ISC AND (Apache-2.0 OR ISC) AND MIT"), {"ISC", "Apache-2.0", "MIT"}
        )
        self.assertEqual(tpn.identifiers("Apache-2.0 / MIT"), {"Apache-2.0", "MIT"})

    def test_copyleft_beyond_mpl_is_not_allowed(self):
        for term in ("GPL-3.0", "LGPL-2.1", "AGPL-3.0", "EUPL-1.2"):
            self.assertNotIn(term, tpn.ALLOWED)


class Inventory(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inv = tpn.inventory()
        cls.text = tpn.render(cls.inv)

    def test_no_problem_and_no_workspace_or_build_only_crate(self):
        self.assertEqual(self.inv["problems"], [])
        names = {c["name"] for c in self.inv["crates"]}
        self.assertFalse(names & {"apollo-core", "apollo-service", "apollo-client", "apollo-desktop", "apollo-cli"})
        # Procedural macros run at build time only, and so does everything only they depend on.
        self.assertNotIn("serde_derive", names)
        # `syn` is reached only through macros. (`quote` stays: `tauri-utils` links it.)
        self.assertNotIn("syn", names)
        self.assertIn("webview2-com-sys", names)

    def test_reviewed_texts_and_font_license_are_reproduced(self):
        for path in {p for paths in tpn.REVIEWED_TEXTS.values() for p in paths}:
            first = path.read_text(encoding="utf-8").replace("\r\n", "\n").strip().splitlines()[0]
            self.assertIn(first, self.text, path.name)
        self.assertIn("SIL OPEN FONT LICENSE", self.text.upper())

    def test_no_local_path_reaches_the_notices(self):
        home = str(Path.home())
        self.assertNotIn(home, self.text)
        self.assertNotIn(".cargo", self.text)
        self.assertNotIn(str(tpn.ROOT), self.text)


if __name__ == "__main__":
    unittest.main()
