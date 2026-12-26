#!/usr/bin/env python3
"""Tests for tools/release/current-state.

Run: python3 tools/release/test_current_state.py
     python3 -m unittest discover -s tools/release -p 'test_*.py'
"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "current-state"
SAMPLE = HERE / "tests" / "sample-closeout-values.json"
SAMPLE_MARKER = HERE / "tests" / "sample-current-state.md"


def run(*args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def load_sample():
    return json.loads(SAMPLE.read_text(encoding="utf-8"))


class CurrentStateTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)

    def write_values(self, data, name="values.json"):
        path = self.root / name
        path.write_text(
            json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        return path

    def test_sample_renders_markdown(self):
        result = run(str(SAMPLE))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("### Current state — v2.2.15", result.stdout)
        self.assertIn("- **Release:** `v2.2.15`, tag `v2.2.15`", result.stdout)
        self.assertIn("rollback `2.2.14`", result.stdout)
        self.assertIn("`0123456789abcdef0123456789abcdef01234567`", result.stdout)
        self.assertIn("- **Acceptance:** accepted canary", result.stdout)
        self.assertIn(
            "- **Evidence:** `/home/zss/lf-evidence/2.2.15-hardening`", result.stdout
        )
        self.assertIn("- **Notes:** Sample fixture only", result.stdout)

    def test_sample_json(self):
        result = run(str(SAMPLE), "--format", "json")
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["version"], "2.2.15")
        self.assertEqual(data["rollback"], "2.2.14")
        self.assertEqual(data["source_short"], "01234567")
        self.assertEqual(data["pointer_bytes"], "605")
        self.assertEqual(data["notes"], "Sample fixture only; not a real release.")

    def test_check_sample_marker(self):
        before = SAMPLE_MARKER.read_bytes()
        result = run(str(SAMPLE), "--check", str(SAMPLE_MARKER))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("OK", result.stdout)
        self.assertEqual(SAMPLE_MARKER.read_bytes(), before)

    def test_check_mismatch(self):
        marker = self.root / "doc.md"
        text = SAMPLE_MARKER.read_text(encoding="utf-8").replace(
            "`v2.2.15`", "`v9.9.9`", 1
        )
        marker.write_text(text, encoding="utf-8")
        before = marker.read_bytes()
        result = run(str(SAMPLE), "--check", str(marker))
        self.assertEqual(result.returncode, 1)
        self.assertIn("MISMATCH", result.stderr)
        self.assertIn("v9.9.9", result.stderr)
        self.assertEqual(marker.read_bytes(), before)

    def test_check_missing_markers(self):
        marker = self.root / "doc.md"
        marker.write_text("# no markers here\n", encoding="utf-8")
        result = run(str(SAMPLE), "--check", str(marker))
        self.assertEqual(result.returncode, 2)
        self.assertIn("no CURRENT-STATE marker block", result.stderr)

    def test_check_multiple_markers(self):
        marker = self.root / "doc.md"
        block = (
            "<!-- BEGIN CURRENT-STATE -->\n"
            "x\n"
            "<!-- END CURRENT-STATE -->\n"
        )
        marker.write_text(block + block, encoding="utf-8")
        result = run(str(SAMPLE), "--check", str(marker))
        self.assertEqual(result.returncode, 2)
        self.assertIn("exactly one", result.stderr)

    def test_missing_required_key(self):
        data = load_sample()
        del data["pointer_prev"]
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("missing required key: pointer_prev", result.stderr)

    def test_bad_sha_shapes(self):
        data = load_sample()
        data["source_sha"] = "abc"
        data["pointer"] = "a" * 63
        data["pointer_prev"] = "z" * 64
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("source_sha: must be 40 lowercase hex characters", result.stderr)
        self.assertIn("pointer: must be 64 lowercase hex characters", result.stderr)
        self.assertIn("pointer_prev: must be 64 lowercase hex characters", result.stderr)

    def test_source_short_must_match(self):
        data = load_sample()
        data["source_short"] = "deadbeef"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            "source_short: must equal the first 8 hex characters", result.stderr
        )

    def test_bad_published_date(self):
        data = load_sample()
        data["published"] = "2026-12-27 10:00:00"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("published:", result.stderr)

    def test_published_cst_must_match_utc_plus_8(self):
        data = load_sample()
        data["published"] = "2026-12-27T10:00:00Z (18:00:01 CST 2026-12-27)"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("does not match UTC+8", result.stderr)

    def test_placeholder_rejected(self):
        data = load_sample()
        data["live_verify"] = "<TBD>"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("live_verify: placeholder or empty value", result.stderr)

    def test_bad_oracle_port(self):
        data = load_sample()
        data["oracle_after"] = "100.85.163.159:99999"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("oracle_after: port must be 1..65535", result.stderr)

    def test_bad_rollout_window(self):
        data = load_sample()
        data["rollout_9vh"] = "18:02:00–18:01:00 CST"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            "rollout_9vh: rollout end time is before start time", result.stderr
        )

    def test_version_derived_from_backup(self):
        data = load_sample()
        del data["version"]
        del data["rollback"]
        path = self.write_values(data)
        result = run(str(path))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("### Current state — v2.2.15", result.stdout)
        self.assertNotIn("rollback", result.stdout)
        json_result = run(str(path), "--format", "json")
        self.assertEqual(json_result.returncode, 0, json_result.stderr)
        parsed = json.loads(json_result.stdout)
        self.assertEqual(parsed["version"], "2.2.15")
        self.assertIsNone(parsed["rollback"])

    def test_version_must_match_backup(self):
        data = load_sample()
        data["version"] = "2.2.16"
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 1)
        self.assertIn("backup: version 2.2.15 does not match version 2.2.16", result.stderr)

    def test_optional_fields_omitted(self):
        data = load_sample()
        for key in ("acceptance", "evidence_root", "notes"):
            del data[key]
        result = run(str(self.write_values(data)))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("Acceptance", result.stdout)
        self.assertNotIn("Evidence", result.stdout)
        self.assertNotIn("Notes", result.stdout)

    def test_missing_file(self):
        result = run(str(self.root / "nope.json"))
        self.assertEqual(result.returncode, 2)
        self.assertIn("cannot read", result.stderr)

    def test_invalid_json(self):
        path = self.root / "bad.json"
        path.write_text("{not json", encoding="utf-8")
        result = run(str(path))
        self.assertEqual(result.returncode, 2)
        self.assertIn("invalid JSON", result.stderr)

    def test_not_an_object(self):
        path = self.root / "list.json"
        path.write_text("[]\n", encoding="utf-8")
        result = run(str(path))
        self.assertEqual(result.returncode, 1)
        self.assertIn("must be a JSON object", result.stderr)


if __name__ == "__main__":
    unittest.main()
