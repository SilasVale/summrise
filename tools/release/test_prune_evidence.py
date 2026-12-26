#!/usr/bin/env python3
"""Tests for tools/release/prune-evidence.

Run: python3 tools/release/test_prune_evidence.py
     python3 -m unittest discover -s tools/release -p 'test_*.py'
"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "prune-evidence"
REPO_ROOT = HERE.parents[1]

MIN_BYTES = 1024

# rel path -> size in bytes
FIXTURE = {
    "draft/SummriseSetup-1.0.exe": 4096,
    "draft/SummriseDesktop-1.0.zip": 4096,
    "draft/summrise-hub-1.0-linux-x86_64": 4096,
    "draft/SHA256SUMS": 100,
    "draft/READY": 10,
    "draft/inventory.json": 100,
    "draft/SummriseSetup-1.0.sidecar.json": 100,
    "draft/notes.txt": 100,
    "draft/small.zip": 100,
    "artifact-extracted/release-bundle/summrise-hub-1.0": 4096,
    "artifact-extracted/release-bundle/inventory.json": 100,
    "artifact-extracted/release-bundle/SHA256SUMS": 100,
    "artifact-extracted/release-authority-1/before-upload/tag.json": 100,
    "artifact-extracted/release-authority-1/draft-names.txt": 100,
    "artifact-extracted/release-authority-1/opaque-blob": 4096,
    "workflow-artifact.zip": 4096,
    "downloads/artifact.zip": 4096,
    "small.zip": 100,
    "mystery.dat": 4096,
    "large-unknown": 4096,
    "__pycache__/x.pyc": 100,
    "EVIDENCE.md": 100,
    "verify-release.json": 100,
    "run.log": 100,
    "shot.png": 100,
    "script.py": 100,
    "closeout-values.json": 100,
    "CLOSEOUT": 100,
    "README": 100,
    "release-notes.md": 100,
    "release-body.md": 100,
    "release.pub": 100,
    "70-group-host-1.0.conf": 100,
    "70-group-host-1.0.conf.before-1.0": 100,
    "investigate/result-9vh": 100,
    "investigate/cleanup-receiver.pid": 100,
    "monitor-and-recover.out": 100,
    "windows/9vh-final.json": 100,
    "gate-full/shot.png": 100,
    "gate-full/report.json": 100,
    "gate-full/gate.log": 100,
}

EXPECTED_PRUNE = {
    "draft/SummriseSetup-1.0.exe",
    "draft/SummriseDesktop-1.0.zip",
    "draft/summrise-hub-1.0-linux-x86_64",
    "artifact-extracted/release-bundle/summrise-hub-1.0",
    "workflow-artifact.zip",
    "downloads/artifact.zip",
    "__pycache__/x.pyc",
}
EXPECTED_PRUNE_BYTES = 24676


def run(*args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def make_fixture(root):
    for rel, size in FIXTURE.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x" * size)
    return root


class PruneEvidenceTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)

    def evidence(self, name="evidence"):
        return make_fixture(self.root / name)

    def test_dry_run_is_default_and_deletes_nothing(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("DRY RUN", result.stdout)
        self.assertIn("PRUNE PLAN", result.stdout)
        self.assertIn("draft/SummriseSetup-1.0.exe", result.stdout)
        self.assertIn("workflow-artifact.zip", result.stdout)
        self.assertIn("__pycache__/x.pyc", result.stdout)
        self.assertIn("prune bytes:", result.stdout)
        self.assertIn("keep bytes:", result.stdout)
        for rel in FIXTURE:
            self.assertTrue((evidence / rel).exists(), rel)

    def test_explicit_dry_run_deletes_nothing(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("DRY RUN", result.stdout)
        for rel in FIXTURE:
            self.assertTrue((evidence / rel).exists(), rel)

    def test_json_plan(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["mode"], "dry-run")
        self.assertEqual(data["min_bytes"], MIN_BYTES)
        self.assertEqual(data["summary"]["prune_files"], len(EXPECTED_PRUNE))
        self.assertEqual(data["summary"]["prune_bytes"], EXPECTED_PRUNE_BYTES)
        self.assertEqual(
            data["summary"]["keep_bytes"],
            sum(FIXTURE.values()) - EXPECTED_PRUNE_BYTES,
        )
        self.assertEqual({item["rel"] for item in data["prune"]}, EXPECTED_PRUNE)
        self.assertEqual(data["summary"]["prune_by_category"]["draft-asset"]["files"], 3)
        self.assertEqual(
            data["summary"]["prune_by_category"]["extracted-bundle"]["files"], 1
        )
        self.assertEqual(
            data["summary"]["prune_by_category"]["downloaded-artifact"]["files"], 2
        )
        self.assertEqual(data["summary"]["prune_by_category"]["pycache"]["files"], 1)

    def test_apply_deletes_only_safe_intermediates(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--apply")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("APPLIED", result.stdout)
        self.assertIn("deleted 7 files", result.stdout)
        self.assertIn("freed 24,676 B", result.stdout)

        for rel in EXPECTED_PRUNE:
            self.assertFalse((evidence / rel).exists(), rel)
        for rel in FIXTURE:
            if rel in EXPECTED_PRUNE:
                continue
            self.assertTrue((evidence / rel).exists(), rel)

        # Protected metadata stays; emptied intermediate directories are removed.
        self.assertFalse((evidence / "__pycache__").exists())
        self.assertFalse((evidence / "downloads").exists())
        self.assertTrue((evidence / "draft").is_dir())
        self.assertTrue((evidence / "draft" / "SHA256SUMS").exists())
        self.assertTrue((evidence / "draft" / "READY").exists())
        self.assertTrue((evidence / "draft" / "inventory.json").exists())
        self.assertTrue((evidence / "artifact-extracted" / "release-bundle").is_dir())
        self.assertTrue(
            (evidence / "artifact-extracted" / "release-bundle" / "inventory.json").exists()
        )
        self.assertTrue(
            (
                evidence
                / "artifact-extracted"
                / "release-authority-1"
                / "opaque-blob"
            ).exists()
        )

    def test_apply_is_idempotent(self):
        evidence = self.evidence()
        first = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--apply")
        self.assertEqual(first.returncode, 0, first.stderr)
        second = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--apply")
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("no safe intermediates found", second.stdout)
        self.assertIn("deleted 0 files", second.stdout)

    def test_json_apply(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--apply", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["mode"], "apply")
        self.assertEqual(data["applied"]["deleted_files"], len(EXPECTED_PRUNE))
        self.assertEqual(data["applied"]["deleted_bytes"], EXPECTED_PRUNE_BYTES)
        self.assertEqual(data["applied"]["errors"], [])

    def test_verbose_lists_kept_files(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--verbose")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("KEPT FILES", result.stdout)
        self.assertIn("EVIDENCE.md", result.stdout)
        self.assertIn("mystery.dat", result.stdout)

    def test_multiple_roots(self):
        first = self.root / "first"
        second = self.root / "second"
        first.mkdir()
        (second / "draft").mkdir(parents=True)
        (first / "workflow-artifact.zip").write_bytes(b"x" * 4096)
        (second / "draft" / "SummriseSetup-1.0.exe").write_bytes(b"x" * 4096)
        (second / "EVIDENCE.md").write_text("keep", encoding="utf-8")

        dry = run(str(first), str(second), "--min-bytes", str(MIN_BYTES), "--dry-run")
        self.assertEqual(dry.returncode, 0, dry.stderr)
        self.assertIn(f"{first}/workflow-artifact.zip", dry.stdout)
        self.assertIn(f"{second}/draft/SummriseSetup-1.0.exe", dry.stdout)

        applied = run(str(first), str(second), "--min-bytes", str(MIN_BYTES), "--apply")
        self.assertEqual(applied.returncode, 0, applied.stderr)
        self.assertFalse((first / "workflow-artifact.zip").exists())
        self.assertFalse((second / "draft" / "SummriseSetup-1.0.exe").exists())
        self.assertTrue((second / "EVIDENCE.md").exists())

    def test_protected_file_inside_pycache_is_kept(self):
        evidence = self.root / "pycache-protected"
        (evidence / "__pycache__").mkdir(parents=True)
        (evidence / "__pycache__" / "x.pyc").write_bytes(b"x" * 100)
        (evidence / "__pycache__" / "keep.json").write_bytes(b"{}")
        result = run(str(evidence), "--apply")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((evidence / "__pycache__" / "x.pyc").exists())
        self.assertTrue((evidence / "__pycache__" / "keep.json").exists())

    def test_min_bytes_zero_prunes_small_binary_but_not_text(self):
        evidence = self.root / "min-zero"
        evidence.mkdir()
        (evidence / "small.zip").write_bytes(b"x" * 10)
        (evidence / "small.txt").write_bytes(b"x" * 10)
        result = run(str(evidence), "--min-bytes", "0", "--apply")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((evidence / "small.zip").exists())
        self.assertTrue((evidence / "small.txt").exists())

    def test_negative_min_bytes_is_rejected(self):
        evidence = self.evidence()
        result = run(str(evidence), "--min-bytes", "-1")
        self.assertEqual(result.returncode, 2)
        self.assertIn("--min-bytes must be >= 0", result.stderr)

    def test_dangerous_roots_are_refused(self):
        dangerous = ["/", str(Path.home()), str(REPO_ROOT), "/tmp"]
        for path in ("/home", "/mnt", "/mnt/build", "/mnt/build/lanes24"):
            if Path(path).exists():
                dangerous.append(path)
        collection = Path.home() / "lf-evidence"
        if collection.exists():
            dangerous.append(str(collection))
        if Path("/mnt/build/lanes24/lf-evidence").exists():
            dangerous.append("/mnt/build/lanes24/lf-evidence")

        for raw in dangerous:
            result = run(raw, "--dry-run")
            self.assertEqual(result.returncode, 2, (raw, result.stdout, result.stderr))
            self.assertIn("refusing", result.stderr, raw)

    def test_root_inside_repository_is_refused(self):
        result = run(str(REPO_ROOT / "tools" / "release"), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("inside the repository", result.stderr)

    def test_evidence_collection_root_is_refused(self):
        collection = self.root / "lf-evidence"
        (collection / "2.2.15-hardening").mkdir(parents=True)
        result = run(str(collection), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("evidence collection root", result.stderr)

    def test_home_subdir_outside_evidence_collection_is_refused(self):
        try:
            with tempfile.TemporaryDirectory(dir=Path.home()) as tmp:
                result = run(tmp, "--dry-run")
        except OSError as exc:
            self.skipTest(f"cannot create a temp dir under home: {exc}")
        self.assertEqual(result.returncode, 2)
        self.assertIn("outside an lf-evidence", result.stderr)

    def test_lanes_subdir_outside_evidence_collection_is_refused(self):
        lanes = Path("/mnt/build/lanes24")
        if not lanes.is_dir():
            self.skipTest("lanes directory is not present")
        try:
            with tempfile.TemporaryDirectory(dir=lanes) as tmp:
                result = run(tmp, "--dry-run")
        except OSError as exc:
            self.skipTest(f"cannot create a temp dir under lanes: {exc}")
        self.assertEqual(result.returncode, 2)
        self.assertIn("outside the evidence collection", result.stderr)

    def test_hidden_root_is_refused(self):
        hidden = self.root / ".hidden-evidence"
        hidden.mkdir()
        result = run(str(hidden), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("hidden root path", result.stderr)

    def test_missing_root_is_rejected(self):
        result = run(str(self.root / "missing"), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("does not exist", result.stderr)

    def test_file_root_is_rejected(self):
        path = self.root / "file.txt"
        path.write_text("x", encoding="utf-8")
        result = run(str(path), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("not a directory", result.stderr)

    def test_overlapping_roots_are_rejected(self):
        evidence = self.evidence()
        (evidence / "sub").mkdir()
        result = run(str(evidence), str(evidence / "sub"), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("overlapping roots", result.stderr)

    def test_duplicate_roots_are_rejected(self):
        evidence = self.evidence()
        result = run(str(evidence), str(evidence), "--dry-run")
        self.assertEqual(result.returncode, 2)
        self.assertIn("duplicate root", result.stderr)

    def test_symlink_root_to_safe_directory_is_allowed(self):
        target = self.root / "real-evidence"
        target.mkdir()
        (target / "workflow-artifact.zip").write_bytes(b"x" * 4096)
        link = self.root / "link-evidence"
        link.symlink_to(target, target_is_directory=True)
        result = run(str(link), "--min-bytes", str(MIN_BYTES), "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("workflow-artifact.zip", result.stdout)

    def test_symlink_inside_evidence_is_not_followed_or_deleted(self):
        evidence = self.root / "symlink-evidence"
        (evidence / "draft").mkdir(parents=True)
        outside = self.root / "outside.txt"
        outside.write_text("keep me", encoding="utf-8")
        link = evidence / "draft" / "link.zip"
        link.symlink_to(outside)
        (evidence / "draft" / "real.exe").write_bytes(b"x" * 4096)
        result = run(str(evidence), "--min-bytes", str(MIN_BYTES), "--apply")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(outside.exists())
        self.assertTrue(link.is_symlink())
        self.assertFalse((evidence / "draft" / "real.exe").exists())

    def test_mutually_exclusive_modes(self):
        evidence = self.evidence()
        result = run(str(evidence), "--dry-run", "--apply")
        self.assertEqual(result.returncode, 2)

    def test_no_roots_is_usage_error(self):
        result = run()
        self.assertEqual(result.returncode, 2)
        self.assertIn("usage:", result.stderr)


if __name__ == "__main__":
    unittest.main()
