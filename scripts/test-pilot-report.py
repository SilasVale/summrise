#!/usr/bin/env python3
"""Tests for scripts/pilot-report (the pilot evidence reader / report filler).

Run: python3 scripts/test-pilot-report.py
"""

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "pilot-report"


def run(*args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args], capture_output=True, text=True, check=False
    )


def make_sample(directory):
    result = run("--sample", str(directory))
    assert result.returncode == 0, result.stderr
    return directory


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def save(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


class PilotReportTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)

    def test_sample_generates_a_complete_report(self):
        evidence = make_sample(self.root / "pilot-sample")
        for name in (
            "versions.json",
            "timings.json",
            "calls.json",
            "checks.json",
            "feedback.json",
            "evidence/README.md",
        ):
            self.assertTrue((evidence / name).is_file(), name)
        self.assertTrue(load(evidence / "versions.json")["sample"])

        dry = run(str(evidence), "--dry-run")
        self.assertEqual(dry.returncode, 0, dry.stderr)
        self.assertIn("SAMPLE DATA", dry.stdout)
        self.assertIn("Evidence completeness:** complete", dry.stdout)
        self.assertIn("| Pilot / baseline | pilot `2.2.15` (from 2.2.14); rollback target `2.2.13` |", dry.stdout)
        self.assertIn("| Install / upgrade | 2.2.14 → 2.2.15; ok; 96.0 s (1m 36s); data preserved: ok |", dry.stdout)
        self.assertIn("| Time to first successful task | 34.0 s", dry.stdout)
        self.assertIn("| Calls | 7 total — 5 success, 1 failure, 1 refusal, 0 error |", dry.stdout)
        self.assertIn("| Group create / join | ok (join) |", dry.stdout)
        self.assertIn("| Disconnect recovery | ok (7.0 s) |", dry.stdout)
        self.assertIn("| Break-glass stop / resume | stop ok (1.0 s) / resume ok (1.0 s) |", dry.stdout)
        self.assertIn("| Rollback | readiness ok; drill not attempted (readiness check only) |", dry.stdout)
        self.assertIn("| Operator confidence | 4 / 5 |", dry.stdout)
        self.assertIn("| Stop condition hit | no |", dry.stdout)
        self.assertIn("| `install_ok` | ok |", dry.stdout)
        self.assertNotIn("| `sample` |", dry.stdout)
        self.assertIn("| `rollback_drill` | not attempted |", dry.stdout)
        self.assertFalse((evidence / "PILOT-REPORT.md").exists(), "--dry-run must not write")

        written = run(str(evidence))
        self.assertEqual(written.returncode, 0, written.stderr)
        report_path = evidence / "PILOT-REPORT.md"
        self.assertTrue(report_path.is_file())
        self.assertIn("report written to", written.stderr)
        report = report_path.read_text(encoding="utf-8")
        self.assertIn("| Time to first successful task | 34.0 s", report)
        self.assertIn("**First task and time to first success** (`first_task`)", report)

    def test_missing_evidence_warns_and_strict_fails(self):
        evidence = self.root / "pilot-empty"
        evidence.mkdir()
        lazy = run(str(evidence), "--dry-run")
        self.assertEqual(lazy.returncode, 0, lazy.stderr)
        self.assertIn("Evidence completeness:** incomplete", lazy.stdout)
        self.assertIn("missing evidence file: versions.json", lazy.stdout)
        self.assertIn("Warnings:", lazy.stdout)

        strict = run(str(evidence), "--dry-run", "--strict")
        self.assertEqual(strict.returncode, 1)
        self.assertIn("required evidence is missing", strict.stderr)

    def test_missing_required_key_is_reported(self):
        evidence = make_sample(self.root / "pilot-key")
        checks = load(evidence / "checks.json")
        del checks["first_task_ok"]
        save(evidence / "checks.json", checks)
        lazy = run(str(evidence), "--dry-run")
        self.assertEqual(lazy.returncode, 0, lazy.stderr)
        self.assertIn("missing required key: checks.json: first_task_ok", lazy.stdout)
        self.assertIn("Evidence completeness:** incomplete", lazy.stdout)
        self.assertEqual(run(str(evidence), "--dry-run", "--strict").returncode, 1)

    def test_failed_check_and_stop_condition(self):
        evidence = make_sample(self.root / "pilot-stop")
        checks = load(evidence / "checks.json")
        checks["break_glass_stop_ok"] = False
        save(evidence / "checks.json", checks)
        feedback = load(evidence / "feedback.json")
        feedback["stop_condition_hit"] = True
        save(evidence / "feedback.json", feedback)

        result = run(str(evidence), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("failed check: break_glass_stop_ok", result.stdout)
        self.assertIn("| Break-glass stop / resume | stop FAILED (1.0 s) / resume ok (1.0 s) |", result.stdout)
        self.assertIn("| Stop condition hit | **YES** — see the feedback and notes |", result.stdout)
        self.assertIn("stop_condition_hit is true", result.stdout)
        strict = run(str(evidence), "--dry-run", "--strict")
        self.assertEqual(strict.returncode, 1)
        self.assertIn("a stop condition was hit", strict.stderr)

    def test_secret_tripwires_warn_without_printing_the_value(self):
        evidence = make_sample(self.root / "pilot-secret")
        versions = load(evidence / "versions.json")
        token = "srm_" + "ab" * 20
        versions["token"] = token
        save(evidence / "versions.json", versions)
        feedback = load(evidence / "feedback.json")
        header_value = "Bearer abcdefghijklmnop123456"
        feedback["notes"] = "client config used " + header_value
        save(evidence / "feedback.json", feedback)
        hex64 = "0123456789abcdef" * 4
        (evidence / "transcript-redacted.jsonl").write_text(
            '{"jsonrpc":"2.0","id":1,"result":{"token":"' + hex64 + '"}}\n', encoding="utf-8"
        )

        result = run(str(evidence), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("possible secret (secret-like key) in versions.json at token", result.stdout)
        self.assertIn("possible secret (srm token) in versions.json at token", result.stdout)
        self.assertIn("possible secret (bearer value) in feedback.json at notes", result.stdout)
        self.assertIn("possible secret (64-hex value) in transcript-redacted.jsonl at (file text)", result.stdout)
        self.assertNotIn(token, result.stdout)
        self.assertNotIn(header_value, result.stdout)
        self.assertNotIn(hex64, result.stdout)
        self.assertIn("<redacted>", result.stdout)

    def test_inconsistent_timing_is_ignored_with_a_warning(self):
        evidence = make_sample(self.root / "pilot-time")
        timings = load(evidence / "timings.json")
        timings["first_success"] = "2026-12-27T10:13:00+08:00"
        save(evidence / "timings.json", timings)
        result = run(str(evidence), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("first_success is before task_begin", result.stdout)
        self.assertIn("| Time to first successful task | — |", result.stdout)

    def test_standalone_group_is_honest_not_a_failure(self):
        evidence = make_sample(self.root / "pilot-solo")
        checks = load(evidence / "checks.json")
        checks["group_mode"] = "standalone"
        checks.pop("group_ok", None)
        save(evidence / "checks.json", checks)
        result = run(str(evidence), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("| Group create / join | not covered (standalone) |", result.stdout)
        self.assertIn("group not covered: group_mode is standalone", result.stdout)
        self.assertNotIn("failed check: group_ok", result.stdout)

    def test_custom_out_path_and_bad_usage(self):
        evidence = make_sample(self.root / "pilot-out")
        out = self.root / "reports" / "pilot.md"
        out.parent.mkdir()
        result = run(str(evidence), "--out", str(out))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(out.is_file())
        self.assertFalse((evidence / "PILOT-REPORT.md").exists())

        self.assertEqual(run().returncode, 2)
        self.assertEqual(run(str(self.root / "does-not-exist")).returncode, 2)
        self.assertEqual(run("--sample", str(evidence)).returncode, 2)  # not empty
        self.assertEqual(run("--sample", str(self.root / "s2"), "--dry-run").returncode, 2)

    def test_evidence_without_extras_is_flagged(self):
        evidence = make_sample(self.root / "pilot-bare")
        shutil.rmtree(evidence / "evidence")
        result = run(str(evidence), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No screenshots, transcript or audit excerpt are in the directory", result.stdout)


if __name__ == "__main__":
    unittest.main()
