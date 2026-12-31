#!/usr/bin/env python3
"""Tests for tools/release/page-markers and its versioned marker table."""
from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "page-markers"
TABLE = HERE / "page-markers.json"


class PageMarkersTest(unittest.TestCase):
    def run_cli(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args],
            text=True,
            capture_output=True,
            check=False,
        )

    def test_the_versioned_table_references_known_keys_only(self) -> None:
        data = json.loads(TABLE.read_text(encoding="utf-8"))
        markers = data["markers"]
        self.assertIn("shell", markers)
        self.assertIn("overlay", markers)
        for set_name, keys in data["required"].items():
            for key in keys:
                self.assertIn(key, markers, f"{set_name}: {key} has no literal")

    def test_manual_record_write_markers_stay_removed(self) -> None:
        # 2.2.24 removed every operator record-write control: the AI saves records through MCP.
        data = json.loads(TABLE.read_text(encoding="utf-8"))
        markers = data["markers"]
        for key in ("save_record", "record_preset", "record_saved", "record_saved_open"):
            self.assertNotIn(key, markers, f"{key} was removed in 2.2.24")
        self.assertEqual(markers.get("related_auto"), "data-lf-related-auto")
        self.assertIn("related_auto", data["required"]["all"])
        self.assertIn("task_record_count", data["required"]["all"])
        self.assertIn("related_records", data["required"]["all"])

    def test_a_matching_page_passes_and_missing_markers_are_named(self) -> None:
        data = json.loads(TABLE.read_text(encoding="utf-8"))
        markers = data["markers"]
        keys = data["required"]["home"] + data["required"]["access"] + data["required"]["update"]
        html = "\n".join(markers[key] for key in keys)
        with tempfile.TemporaryDirectory() as tmp:
            page = Path(tmp) / "index.html"
            page.write_text(html, encoding="utf-8")
            ok = self.run_cli("--html", str(page), "--require", "home,access,update", "--json")
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
            result = json.loads(ok.stdout)
            self.assertTrue(result["ok"])
            self.assertEqual(result["missing"], [])

            page.write_text(html.replace(markers["recent_tasks"], "", 1), encoding="utf-8")
            bad = self.run_cli("--html", str(page), "--require", "home", "--json")
            self.assertEqual(bad.returncode, 1)
            result = json.loads(bad.stdout)
            self.assertFalse(result["ok"])
            self.assertIn("recent_tasks", result["missing"])

    def test_unknown_sets_and_keys_are_refused_or_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            page = Path(tmp) / "index.html"
            page.write_text("", encoding="utf-8")
            bad_set = self.run_cli("--html", str(page), "--require", "nope")
            self.assertEqual(bad_set.returncode, 1)
            self.assertIn("unknown marker set", bad_set.stderr)

            table = Path(tmp) / "markers.json"
            table.write_text(
                json.dumps(
                    {
                        "version": "x",
                        "markers": {"a": "literal-a"},
                        "required": {"all": ["a", "b"]},
                    }
                ),
                encoding="utf-8",
            )
            page.write_text("literal-a", encoding="utf-8")
            bad_key = self.run_cli("--html", str(page), "--markers", str(table), "--json")
            self.assertEqual(bad_key.returncode, 1)
            result = json.loads(bad_key.stdout)
            self.assertEqual(result["unknown"], ["b"])


if __name__ == "__main__":
    unittest.main()
