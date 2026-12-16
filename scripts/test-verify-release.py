#!/usr/bin/env python3
"""Fixture tests for scripts/verify-release.py and verify-release.sh.

Runs entirely against a loopback HTTP server and a throwaway git repository: no public
network, no host mutation, no secrets. Covers the 22-asset default role set (R1), the retired
C5e 12-asset interim only with an explicit count, the explicit legacy P2 14-asset set, the
legacy 16-asset set, hub health/page checks, retired-role rejection, missing Linux assets,
rollback (previous version) checking, and the shell wrapper's --hub mode.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VERIFY_PY = ROOT / "scripts" / "verify-release.py"
VERIFY_SH = ROOT / "scripts" / "verify-release.sh"
ROLES_8 = ["launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup"]
# Retired C5e 3-role interim: no longer the default; accepted only with an explicit count.
ROLES_12 = ["launch", "device", "setup"]
# Legacy P2 set: shell retired, console still shipped (explicit --expected-count 14).
ROLES_14 = ["launch", "device", "console", "setup"]
# Historical 2.0.x set: console + shell shipped.
ROLES_16 = ["launch", "device", "console", "shell", "setup"]


def sha(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def sidecar_name(name: str) -> str:
    # Canonical contract: Linux role names are extensionless in intent (the version dots
    # must not be mistaken for a suffix): append. Every other artifact keeps
    # Path.with_suffix('.sidecar.json').
    if name.endswith("-linux-x86_64"):
        return name + ".sidecar.json"
    return str(Path(name).with_suffix(".sidecar.json"))


def role_base(role: str, version: str, channel: str) -> str:
    if role == "setup":
        return f"SummriseSetup-{version}-{channel}.exe"
    if role == "desktop":
        return f"SummriseDesktop-{version}-{channel}.zip"
    if role in ("hub", "broker", "relay"):
        return f"summrise-{role}-{version}-{channel}-linux-x86_64"
    return f"summrise-{role}-{version}-{channel}.exe"


def build_bundle(version: str, channel: str, roles: list[str], base_url: str,
                 source_sha: str) -> tuple[dict[str, bytes], bytes, bytes, dict]:
    """Build a minimal hash-consistent release bundle and manifest (no signatures)."""
    assets: dict[str, bytes] = {}
    device_asset = role_base("device", version, channel)
    for role in roles:
        base = role_base(role, version, channel)
        assets[base] = f"{role} fixture payload {version} {channel}\n".encode()
        assets[sidecar_name(base)] = json.dumps(
            {"version": version, "channel": channel, "artifact": base}).encode() + b"\n"
    doc_name = f"release-{version}-{channel}.json"
    doc = {
        "version": version, "channel": channel, "sha256": sha(assets[device_asset]),
        "artifactUrl": f"{base_url}/{device_asset}", "minVersion": "2.0.0",
    }
    assets[doc_name] = json.dumps(doc, sort_keys=True).encode() + b"\n"
    assets[sidecar_name(doc_name)] = json.dumps(
        {"version": version, "channel": channel, "artifact": doc_name}).encode() + b"\n"
    assets["inventory.json"] = json.dumps(
        {"version": version, "channel": channel, "sourceSha": source_sha,
         "mirror": base_url}, sort_keys=True).encode() + b"\n"
    assets["inventory.json".replace(".json", ".sidecar.json")] = json.dumps(
        {"version": version, "channel": channel}).encode() + b"\n"
    covered = sorted(name for name in assets if name not in ("SHA256SUMS", "READY"))
    sums = "".join(f"{sha(assets[name])}  {name}\n" for name in covered).encode()
    assets["SHA256SUMS"] = sums
    assets["READY"] = (sha(sums) + "\n").encode()
    pointer = assets[doc_name]
    manifest = {
        "version": version, "tag": "v" + version, "channel": channel,
        "source_sha": source_sha, "pointer_sha256": sha(pointer),
        "pointer_bytes": len(pointer), "device_asset": device_asset,
        "roles": roles,
        "assets": [{"name": name, "bytes": len(assets[name]), "sha256": sha(assets[name])}
                   for name in sorted(assets)],
    }
    return assets, pointer, sums, manifest


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):  # silence the test output
        pass

    def _respond(self, send_body: bool) -> None:
        fixture = self.server.fixture
        if self.path in fixture.dynamic:
            status, body, ctype = fixture.dynamic[self.path]()
        else:
            status, body, ctype = fixture.routes.get(
                self.path, (404, b"not found\n", "text/plain"))
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if send_body:
            self.wfile.write(body)

    def do_GET(self):  # noqa: N802
        self._respond(True)

    def do_HEAD(self):  # noqa: N802
        self._respond(False)


class Fixture:
    def __init__(self, version="2.1.0", roles=None, channel="canary"):
        self.version = version
        self.channel = channel
        self.roles = roles or ROLES_8
        self.tmp = Path(tempfile.mkdtemp(prefix="verify-release-fixture-"))
        self.routes: dict[str, tuple[int, bytes, str]] = {}
        self.dynamic: dict[str, object] = {}
        self.hub_health_status = 200
        self.hub_health = {"status": "ok", "version": version, "role": "hub",
                           "scope": "hub", "entry": True}
        self.hub_page = f'<html><head><meta name="console-version" content="{version}" /></head></html>'
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.fixture = self
        self.port = self.server.server_address[1]
        self.base = f"http://127.0.0.1:{self.port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.repo = self.tmp / "repo"
        self.repo.mkdir()
        self.source_sha = self.git_annotated_tag("v" + version)
        self.base_url = f"{self.base}/releases/v{version}/{channel}"
        self.assets, self.pointer, self.sums, self.manifest = build_bundle(
            version, channel, self.roles, self.base_url, self.source_sha)
        for name, raw in self.assets.items():
            self.routes[f"/releases/v{version}/{channel}/{name}"] = (
                200, raw, "application/octet-stream")
        self.routes["/pointer/release-canary.json"] = (
            200, self.pointer, "application/json")
        self.routes["/mirror/release-canary.json"] = (
            200, self.pointer, "application/json")
        self.routes["/hub/health"] = (200, b"", "application/json")
        self.dynamic["/hub/health"] = self._hub_health
        self.dynamic["/hub/"] = lambda: (200, self.hub_page.encode(), "text/html")
        self.routes["/hub/"] = (200, self.hub_page.encode(), "text/html")
        self.routes["/console/health"] = (
            200, json.dumps({"version": version, "status": "ok", "devices": 2}).encode(),
            "application/json")
        self.routes["/console/"] = (
            200, f'<meta name="console-version" content="{version}" />'.encode(), "text/html")
        self.manifest_path = self.tmp / "manifest.json"
        self.manifest_path.write_text(json.dumps(self.manifest, sort_keys=True) + "\n")

    def _hub_health(self):
        body = json.dumps(self.hub_health).encode() if self.hub_health is not None else b"{}"
        return self.hub_health_status, body, "application/json"

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        shutil.rmtree(self.tmp, ignore_errors=True)

    def git(self, *args: str) -> str:
        env = dict(os.environ, GIT_TERMINAL_PROMPT="0")
        proc = subprocess.run(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", *args],
            cwd=self.repo, env=env, capture_output=True, text=True)
        if proc.returncode != 0:
            raise AssertionError(f"git {args} failed: {proc.stderr}")
        return proc.stdout.strip()

    def git_annotated_tag(self, tag: str) -> str:
        self.git("init", "-q")
        (self.repo / "manifest.txt").write_text("fixture\n")
        self.git("add", "manifest.txt")
        self.git("commit", "-q", "-m", "fixture source")
        self.git("tag", "-a", tag, "-m", "fixture " + tag)
        return self.git("rev-parse", "HEAD")

    def out_path(self, tag="out"):
        return self.tmp / f"evidence-{tag}.json"

    def run_verifier(self, extra=(), manifest=None, out_tag="out"):
        out = self.out_path(out_tag)
        if out.exists():
            out.unlink()
        cmd = [
            sys.executable, str(VERIFY_PY),
            "--version", self.version, "--manifest", str(manifest or self.manifest_path),
            "--pointer-url", f"{self.base}/pointer/release-canary.json",
            "--base-url", self.base_url,
            "--git-remote", ".", "--out", str(out),
            "--retries", "1", "--timeout", "15", *extra,
        ]
        proc = subprocess.run(cmd, cwd=self.repo, capture_output=True, text=True)
        evidence = json.loads(out.read_text()) if out.is_file() else None
        return proc, evidence

    def checks(self, evidence) -> dict[str, dict]:
        return {c["id"]: c for c in (evidence or {}).get("checks", [])}


class VerifyTest(unittest.TestCase):
    def fixture(self, **kwargs) -> Fixture:
        fixture = Fixture(**kwargs)
        self.addCleanup(fixture.close)
        return fixture

    def assert_pass(self, proc, evidence):
        self.assertEqual(proc.returncode, 0,
                         f"expected PASS\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
        self.assertEqual(evidence["verdict"], "PASS")
        self.assertEqual(evidence["summary"]["fail"], 0)

    def assert_fail(self, proc, evidence, check_id):
        self.assertNotEqual(proc.returncode, 0,
                            f"expected FAIL\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
        self.assertEqual(evidence["verdict"], "FAIL")
        checks = {c["id"]: c for c in evidence["checks"]}
        self.assertIn(check_id, checks)
        self.assertEqual(checks[check_id]["result"], "FAIL")

    def test_22_asset_hub_release_passes(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        proc, evidence = f.run_verifier(["--hub-url", f"{f.base}/hub",
                                         "--forbid-retired-roles",
                                         "--pointer-previous", "0" * 64])
        self.assert_pass(proc, evidence)
        checks = f.checks(evidence)
        self.assertEqual(evidence["inputs"]["expected_count"], 22)
        self.assertEqual(len([cid for cid in checks if cid.startswith("asset.")]), 22)
        self.assertTrue(any(cid.startswith("asset.22.") for cid in checks))
        for cid in ("hub.health.status", "hub.health.json", "hub.health.version",
                    "hub.health.role", "hub.health.scope", "hub.health.ok",
                    "hub.page.status", "hub.page.meta_version",
                    "assets.retired_roles_absent", "pointer.advanced"):
            self.assertEqual(checks[cid]["result"], "PASS", cid)
        self.assertEqual(evidence["inputs"]["hub_health"]["version"], "2.1.0")
        self.assertEqual(evidence["inputs"]["hub_health"]["role"], "hub")
        self.assertNotIn("console.health.version", checks)
        self.assertIn("TOTAL", proc.stdout)
        self.assertIn("VERDICT=PASS", proc.stdout)

    def test_legacy_16_asset_console_manifest_still_verifies(self):
        f = self.fixture(version="2.0.50", roles=ROLES_16)
        self.assertEqual(len(f.manifest["assets"]), 16)
        proc, evidence = f.run_verifier(["--console-url", f"{f.base}/console"])
        self.assert_pass(proc, evidence)
        checks = f.checks(evidence)
        self.assertEqual(evidence["inputs"]["expected_count"], 16)
        self.assertEqual(checks["console.health.version"]["result"], "PASS")
        self.assertEqual(checks["console.page.meta_version"]["result"], "PASS")
        self.assertNotIn("assets.retired_roles_absent", checks)
        self.assertEqual(len([cid for cid in checks if cid.startswith("asset.")]), 16)
        self.assertTrue(any(cid.startswith("asset.16.") for cid in checks))
        self.assertNotIn("D-hub", {c["group"] for c in evidence["checks"]})

    def test_default_count_is_22_and_the_retired_12_asset_interim_needs_an_explicit_count(self):
        # The 22-asset 2.1.0 set is the default; a C5e 12-asset manifest without an explicit
        # roles/expected_count is refused, and accepted only with an explicit count.
        f = self.fixture(version="2.0.51", roles=ROLES_12)
        self.assertEqual(len(f.manifest["assets"]), 12)
        manifest = dict(f.manifest)
        manifest.pop("roles")
        no_roles = f.tmp / "manifest-no-roles.json"
        no_roles.write_text(json.dumps(manifest))
        proc, evidence = f.run_verifier(["--console-url", f"{f.base}/console"], manifest=no_roles)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("must carry exactly 22 assets, got 12", proc.stderr)
        self.assertIsNone(evidence)
        proc, evidence = f.run_verifier(
            ["--console-url", f"{f.base}/console", "--expected-count", "12"],
            manifest=no_roles)
        self.assert_pass(proc, evidence)
        checks = f.checks(evidence)
        self.assertEqual(evidence["inputs"]["expected_count"], 12)
        self.assertEqual(len([cid for cid in checks if cid.startswith("asset.")]), 12)
        self.assertNotIn("assets.retired_roles_absent", checks)

    def test_legacy_p2_14_asset_set_verifies_explicitly(self):
        # The P2 4-role set stays verifiable with an explicit expected count; it is no
        # longer the default after C5e.
        f = self.fixture(version="2.0.51", roles=ROLES_14)
        self.assertEqual(len(f.manifest["assets"]), 14)
        manifest = dict(f.manifest)
        manifest.pop("roles")
        no_roles = f.tmp / "manifest-no-roles.json"
        no_roles.write_text(json.dumps(manifest))
        proc, evidence = f.run_verifier(
            ["--console-url", f"{f.base}/console", "--expected-count", "14"],
            manifest=no_roles)
        self.assert_pass(proc, evidence)
        checks = f.checks(evidence)
        self.assertEqual(evidence["inputs"]["expected_count"], 14)
        self.assertEqual(len([cid for cid in checks if cid.startswith("asset.")]), 14)
        self.assertTrue(any(cid.startswith("asset.14.") for cid in checks))
        self.assertNotIn("assets.retired_roles_absent", checks)

    def test_missing_linux_asset_fails_the_leaf_check(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        hub = role_base("hub", "2.1.0", "canary")
        del f.routes[f"/releases/v2.1.0/canary/{hub}"]
        proc, evidence = f.run_verifier(["--hub-url", f"{f.base}/hub",
                                         "--forbid-retired-roles"])
        checks = f.checks(evidence)
        failed = [cid for cid, row in checks.items()
                  if cid.startswith("asset.") and row["result"] == "FAIL"]
        self.assertEqual(len(failed), 1, failed)
        self.assertIn(hub, failed[0])
        self.assertEqual(evidence["verdict"], "FAIL")

    def test_expected_count_is_configurable_and_checked(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        manifest = dict(f.manifest)
        manifest.pop("roles")
        no_roles = f.tmp / "manifest-no-roles.json"
        no_roles.write_text(json.dumps(manifest))
        proc, evidence = f.run_verifier(
            ["--hub-url", f"{f.base}/hub", "--expected-count", "22"],
            manifest=no_roles)
        self.assert_pass(proc, evidence)
        self.assertEqual(evidence["inputs"]["expected_count"], 22)
        proc, evidence = f.run_verifier(
            ["--hub-url", f"{f.base}/hub", "--expected-count", "16"],
            manifest=no_roles)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("must carry exactly 16 assets, got 22", proc.stderr)
        self.assertIsNone(evidence)

    def test_forbid_retired_roles_rejects_legacy_assets(self):
        f = self.fixture(version="2.0.50", roles=ROLES_16)
        proc, evidence = f.run_verifier(
            ["--console-url", f"{f.base}/console", "--forbid-retired-roles"])
        self.assert_fail(proc, evidence, "assets.retired_roles_absent")
        self.assertEqual(evidence["summary"]["fail"], 1)
        # A console-only legacy set is rejected too: C5e retired console*.
        g = self.fixture(version="2.0.51", roles=ROLES_14)
        proc, evidence = g.run_verifier(
            ["--console-url", f"{g.base}/console", "--expected-count", "14",
             "--forbid-retired-roles"])
        self.assert_fail(proc, evidence, "assets.retired_roles_absent")
        self.assertEqual(evidence["summary"]["fail"], 1)

    def test_hub_health_and_page_checks_fail_closed(self):
        cases = [
            ("hub.health.version", {"hub_health": {"status": "ok", "version": "2.0.50",
                                                   "role": "hub", "scope": "hub"}}),
            ("hub.health.role", {"hub_health": {"status": "ok", "version": "2.1.0",
                                                "scope": "hub"}}),
            ("hub.health.scope", {"hub_health": {"status": "ok", "version": "2.1.0",
                                                 "role": "hub", "scope": "local"}}),
            ("hub.health.ok", {"hub_health": {"status": "degraded", "version": "2.1.0",
                                              "role": "hub", "scope": "hub"}}),
            ("hub.health.status", {"hub_health_status": 500, "hub_health": None}),
            ("hub.page.meta_version", {"hub_page": '<meta name="console-version" content="2.0.50" />'}),
        ]
        for check_id, change in cases:
            with self.subTest(check=check_id):
                f = self.fixture(version="2.1.0", roles=ROLES_8)
                for attr, value in change.items():
                    setattr(f, attr, value)
                proc, evidence = f.run_verifier(["--hub-url", f"{f.base}/hub"])
                self.assert_fail(proc, evidence, check_id)

    def test_missing_or_tampered_asset_fails(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        hub = "summrise-hub-2.1.0-canary-linux-x86_64"
        path = f"/releases/v2.1.0/canary/{hub}"
        f.routes[path] = (404, b"not found\n", "text/plain")
        proc, evidence = f.run_verifier(["--hub-url", f"{f.base}/hub"])
        self.assertEqual(proc.returncode, 1)
        checks = f.checks(evidence)
        hub_check = next(cid for cid in checks
                         if cid.startswith("asset.") and cid.endswith("." + hub))
        self.assertEqual(checks[hub_check]["result"], "FAIL")
        self.assertEqual(evidence["verdict"], "FAIL")

        f2 = self.fixture(version="2.1.0", roles=ROLES_8)
        tampered = dict(f2.assets)
        tampered[hub] = b"tampered linux payload\n"
        f2.routes[f"/releases/v2.1.0/canary/{hub}"] = (
            200, tampered[hub], "application/octet-stream")
        proc, evidence = f2.run_verifier(["--hub-url", f"{f2.base}/hub"])
        self.assertEqual(proc.returncode, 1)
        checks2 = f2.checks(evidence)
        hub_check2 = next(cid for cid in checks2
                          if cid.startswith("asset.") and cid.endswith("." + hub))
        self.assertEqual(checks2[hub_check2]["result"], "FAIL")

    def test_hub_and_console_flags_are_mutually_exclusive(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        proc, _ = f.run_verifier(["--hub-url", f"{f.base}/hub",
                                  "--console-url", f"{f.base}/console"])
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("mutually exclusive", proc.stderr)

    def test_rollback_previous_version_is_verified(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        prev_version = "2.0.50"
        prev_base = f"{f.base}/releases/v{prev_version}/canary"
        prev_assets, _pointer, prev_sums, _prev_manifest = build_bundle(
            prev_version, "canary", ROLES_16, prev_base, f.source_sha)
        for name, raw in prev_assets.items():
            f.routes[f"/releases/v{prev_version}/canary/{name}"] = (
                200, raw, "application/octet-stream")
        sums_file = f.tmp / f"previous-{prev_version}-SHA256SUMS"
        sums_file.write_bytes(prev_sums)
        proc, evidence = f.run_verifier([
            "--hub-url", f"{f.base}/hub",
            "--previous-version", prev_version,
            "--previous-sha256sums", str(sums_file),
            "--previous-base-url", prev_base,
        ])
        self.assert_pass(proc, evidence)
        checks = f.checks(evidence)
        self.assertEqual(checks["rollback.manifest.sha256"]["result"], "PASS")
        self.assertEqual(checks["rollback.READY"]["result"], "PASS")
        rollback_checks = [cid for cid in checks if cid.startswith("rollback.")]
        self.assertEqual(len(rollback_checks), 3 + (len(prev_assets) - 2) + 1)

        f.routes[f"/releases/v{prev_version}/canary/summrise-console-2.0.50-canary.exe"] = (
            200, b"tampered previous console\n", "application/octet-stream")
        proc, evidence = f.run_verifier([
            "--hub-url", f"{f.base}/hub",
            "--previous-version", prev_version,
            "--previous-sha256sums", str(sums_file),
            "--previous-base-url", prev_base,
        ])
        self.assert_fail(proc, evidence,
                         "rollback.asset.summrise-console-2.0.50-canary.exe")

        bad = f.tmp / "bad-SHA256SUMS"
        bad.write_text("not-a-checksum-file\n")
        proc, _ = f.run_verifier([
            "--hub-url", f"{f.base}/hub",
            "--previous-version", prev_version,
            "--previous-sha256sums", str(bad),
            "--previous-base-url", prev_base,
        ])
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("not '<sha256>  <name>'", proc.stderr)

    def test_verify_release_sh_hub_mode(self):
        f = self.fixture(version="2.1.0", roles=ROLES_8)
        cmd = [
            "bash", str(VERIFY_SH), "2.1.0",
            "--mirror", f"{f.base}/mirror",
            "--hub", f"{f.base}/hub",
            "--channel", "canary",
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("verify-release: ok", proc.stdout)
        self.assertIn("ok       hub health version", proc.stdout)
        self.assertIn("ok       the hub page meta is 2.1.0", proc.stdout)

        f.hub_health = {"status": "ok", "version": "2.1.0", "role": "node", "scope": "hub"}
        proc = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL     hub health role", proc.stdout)
        self.assertIn("verify-release: 1 check(s) failed", proc.stderr)

        proc = subprocess.run(cmd + ["--console", f"{f.base}/console"],
                              capture_output=True, text=True)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("mutually exclusive", proc.stderr)

    def test_verify_release_sh_legacy_console_mode(self):
        f = self.fixture(version="2.0.50", roles=ROLES_16)
        cmd = [
            "bash", str(VERIFY_SH), "2.0.50",
            "--mirror", f"{f.base}/mirror",
            "--console", f"{f.base}/console",
            "--channel", "canary",
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("the console answers, running 2.0.50", proc.stdout)
        self.assertIn("verify-release: ok", proc.stdout)


if __name__ == "__main__":
    unittest.main(verbosity=2)
