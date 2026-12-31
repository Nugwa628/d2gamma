"""Numeric coverage merge and never-reached reports, without game files."""
import json
import tempfile
import unittest
from pathlib import Path

from tools.ci.coverage import merge, paths, main


def run(counts, rows=("0", "1", "2")):
    return {"coverage": {"format": "coverage 1", "counters": {"skills_cast": counts},
                         "tables": {"skills_cast": list(rows)}}}


class CoverageTests(unittest.TestCase):
    def test_merge_preserves_exact_counts_and_lists_never_reached(self):
        result = merge([run({"0": 2, "1": 0}), run({"0": 3, "2": 1})])
        self.assertEqual(result["counters"]["skills_cast"], {"0": 5, "1": 0, "2": 1})
        self.assertEqual(result["never_reached"], {"skills_cast": ["1"]})
        self.assertEqual(result["summary"]["skills_cast"], {"total": 3, "reached": 2, "never_reached": 1})

    def test_rejects_invalid_counters(self):
        for count in (-1, True, 1.5, "1"):
            with self.subTest(count=count), self.assertRaises(ValueError):
                merge([run({"0": count})])

    def test_missing_envelope_is_rejected(self):
        with self.assertRaises(ValueError):
            merge([{"format": "repro 1"}])

    def test_cli_directory_deduplicates_paths_and_avoids_aggregate(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            report = root / "case" / "repro.json"
            report.parent.mkdir()
            report.write_text(json.dumps(run({"1": 4})), encoding="utf-8")
            (root / "sweep.json").write_text("{}", encoding="utf-8")
            self.assertEqual(paths([root, report]), [report.resolve()])
            out = root / "merged.json"
            self.assertEqual(main([str(root), "--out", str(out)]), 0)
            self.assertEqual(json.loads(out.read_text())["never_reached"]["skills_cast"], ["0", "2"])

    def test_union_of_table_universes_and_no_hits(self):
        result = merge([run({}, ("1", "2")), run({}, ("2", "3"))])
        self.assertEqual(result["never_reached"]["skills_cast"], ["1", "2", "3"])


if __name__ == "__main__":
    unittest.main()
