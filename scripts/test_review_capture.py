"""Tests for the D2.8b capture evidence reader (scripts/review_capture.py)."""
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import review_capture as rc  # noqa: E402

PNG = rc.PNG_MAGIC + b"\0" * 2000
UUID = "d0000000-0000-4000-8000-000000000001"


def write_cells(folder: Path, names: list[str], skip: str | None = None, metrics: dict | None = None) -> list[dict]:
    cells = []
    for lang in rc.LANGS:
        for theme in rc.THEMES:
            for width in rc.WIDTHS:
                for name in names:
                    stem = rc.cell_stem(name, width, theme, lang)
                    cells.append({"route": name, "name": name, "lang": lang, "theme": theme, "width": width, "draw_ms": 10.0})
                    if stem == skip:
                        continue
                    (folder / f"{stem}.png").write_bytes(PNG)
                    (folder / f"{stem}.json").write_text(json.dumps(metrics or {"nodes": 5, "overflow": [], "unnamed_controls": 0, "landmarks": {"side": None}}), encoding="utf-8")
    return cells


class Slug(unittest.TestCase):
    def test_plain(self):
        self.assertEqual(rc.route_slug("#/home"), "home")
        self.assertEqual(rc.route_slug("#/files/graph"), "files_graph")
        self.assertEqual(rc.route_slug("#/settings/general"), "settings_general")

    def test_identifier_is_named_by_shape(self):
        self.assertEqual(rc.route_slug(f"#/files/doc/{UUID}"), "files_doc_id")
        self.assertEqual(rc.route_slug(f"#/runs/{UUID}/report/{UUID}"), "runs_id_report_id")

    def test_query_parts_are_kept(self):
        self.assertEqual(rc.route_slug(f"#/files/c/{UUID}?q=file-&scope=all"), "files_c_id_q_file-_scope_all")

    def test_ledger_routes_never_collide(self):
        import review_host as rh
        fixed, _ = rh.ledger_routes()
        slugs = [rc.route_slug(h) for h in fixed]
        self.assertEqual(len(slugs), len(set(slugs)))


class Summarize(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.names = ["home", "files_graph"]

    def run_summary(self, cells):
        return rc.summarize(self.dir, {"cells": cells}, self.names)

    def test_not_requested(self):
        self.assertEqual(rc.summarize(self.dir, None, self.names)["status"], "not_run")

    def test_complete(self):
        out = self.run_summary(write_cells(self.dir, self.names))
        self.assertEqual(out["status"], "captured")
        self.assertEqual(out["cells_expected"], 2 * 2 * 4 * 2)
        self.assertEqual(out["cells_intact"], out["cells_expected"])

    def test_missing_cell(self):
        stem = rc.cell_stem("home", 720, "light", "en")
        out = self.run_summary(write_cells(self.dir, self.names, skip=stem))
        self.assertEqual(out["status"], "failed")
        self.assertEqual(out["missing"], [stem])

    def test_unsettled_cell_is_not_captured(self):
        cells = write_cells(self.dir, self.names)
        cells[0] = {**cells[0], "draw_ms": -1.0}
        out = self.run_summary(cells)
        self.assertEqual(out["status"], "failed")
        self.assertTrue(any("did not settle" in problem for problem in out["problems"]))

    def test_short_png_is_rejected(self):
        cells = write_cells(self.dir, self.names)
        (self.dir / f"{rc.cell_stem('home', 720, 'light', 'en')}.png").write_bytes(b"x")
        out = self.run_summary(cells)
        self.assertEqual(out["status"], "failed")
        self.assertTrue(out["problems"])

    def test_host_reported_fewer_cells_than_expected(self):
        cells = write_cells(self.dir, self.names)[:-1]
        self.assertEqual(self.run_summary(cells)["status"], "failed")

    def test_overflow_and_unnamed_controls_are_recorded_not_judged(self):
        cells = write_cells(self.dir, self.names, metrics={"nodes": 9, "overflow": ["view"], "unnamed_controls": 2, "landmarks": {}})
        out = self.run_summary(cells)
        self.assertEqual(out["status"], "captured")
        self.assertEqual(len(out["static_checks"]["cells_with_overflow"]), out["cells_expected"])
        self.assertEqual(out["static_checks"]["unnamed_controls_total"], 2 * out["cells_expected"])

    def test_digest_changes_with_content(self):
        cells = write_cells(self.dir, self.names)
        first = self.run_summary(cells)["tree_sha256"]
        (self.dir / f"{rc.cell_stem('home', 720, 'light', 'en')}.png").write_bytes(rc.PNG_MAGIC + b"\1" * 2000)
        self.assertNotEqual(first, self.run_summary(cells)["tree_sha256"])


class Budget(unittest.TestCase):
    def test_within(self):
        out = rc.budget_verdict({"count": 3, "max_ms": 60.0}, 15.0, {"draw_ms": {"count": 9, "max_ms": 50.0}, "static_checks": {"max_nodes": 370}})
        self.assertEqual((out["status"], out["over"]), ("within_budget", []))

    def test_over_is_named(self):
        out = rc.budget_verdict({"count": 3, "max_ms": 400.0}, 15.0, {"static_checks": {"max_nodes": 2000}})
        self.assertEqual(out["status"], "over_budget")
        self.assertEqual(out["over"], ["cell_nodes_max", "route_draw_max_ms"])

    def test_unsettled_explorer_search_is_not_within_budget(self):
        out = rc.budget_verdict({"count": 3, "max_ms": 60.0}, -1.0, {})
        self.assertEqual(out["status"], "failed")
        self.assertEqual(out["over"], ["explorer_big_search_ms"])

    def test_nothing_measured_is_not_a_pass_by_omission(self):
        self.assertEqual(rc.budget_verdict({"count": 0}, None, {})["checks"], {})


class Timing(unittest.TestCase):
    def test_stats(self):
        out = rc.timing_stats([10, 20, 30, 40, 100])
        self.assertEqual((out["count"], out["median_ms"], out["max_ms"]), (5, 30, 100))

    def test_timeouts_are_counted_apart(self):
        out = rc.timing_stats([10, -1])
        self.assertEqual((out["count"], out["timed_out"]), (1, 1))

    def test_empty(self):
        self.assertEqual(rc.timing_stats([]), {"count": 0})


if __name__ == "__main__":
    unittest.main()
