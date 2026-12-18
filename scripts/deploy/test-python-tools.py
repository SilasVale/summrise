#!/usr/bin/env python3
"""Offline fixture tests for the Python deploy tools (no host, no external network).

Covers: migrate-control-state.py (inventory/import/dry-run/designate/compare), hub-token-proof.py
(loopback fixture server), verify-rollback-kit.py (seed-free kit + tampering), candidate-check.py
(22-asset default / 18-asset D3 fallback candidate sets, canonical sidecar names, per-role
launcher/release signature verification + document signatures, pointer-untouched). Run:

    python3 scripts/deploy/test-python-tools.py -v
"""
from __future__ import annotations

import fcntl
import hashlib
import http.server
import json
import os
import re
import select
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEPLOY = HERE
FIXTURE = DEPLOY / "tests" / "fixture_http.py"
MIGRATE = DEPLOY / "migrate-control-state.py"
TOKEN_PROOF = DEPLOY / "hub-token-proof.py"
KIT_VERIFY = DEPLOY / "verify-rollback-kit.py"
CANDIDATE = DEPLOY / "candidate-check.py"
RUN_CONSOLE_FIXTURE = DEPLOY / "tests" / "fixtures" / "run-console-real.cmd"
RECEIVER = DEPLOY / "snapshot-receiver.py"
HUB_STATE = DEPLOY / "hub-state.py"
MIRROR_POINTER = DEPLOY / "mirror-pointer.py"
NOW_MS = 1_700_000_000_000
FUTURE_MS = 2_000_000_000_000
PAST_MS = 1_000
WSID = "0" * 63 + "1"
DEV1 = "a" * 64
DEV2 = "b" * 64
HUBID = "c" * 64


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def run(script, *args, env=None, timeout=60):
    proc = subprocess.run([sys.executable, str(script), *[str(a) for a in args]],
                          capture_output=True, text=True, timeout=timeout, env=env)
    return proc


class FixtureServer:
    def __init__(self, tmp: Path, *args):
        self.port_file = tmp / f"fixture-{time.time_ns()}.port"
        self.log = tmp / f"fixture-{time.time_ns()}.log"
        log_f = open(self.log, "w")
        try:
            self.proc = subprocess.Popen(
                [sys.executable, str(FIXTURE), "--port-file", str(self.port_file), *args],
                stdout=log_f, stderr=subprocess.STDOUT)
        finally:
            log_f.close()
        for _ in range(200):
            if self.port_file.is_file():
                break
            time.sleep(0.02)
        if not self.port_file.is_file():
            self.stop()
            raise RuntimeError("fixture did not start: " + (self.log.read_text() if self.log.exists() else ""))
        self.port = int(self.port_file.read_text().strip())
        self.url = f"http://127.0.0.1:{self.port}"

    def stop(self):
        if getattr(self, "proc", None) is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
            self.proc = None

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.stop()


def write_console_store(root: Path, *, epoch=1, with_hub=None):
    root.mkdir(parents=True, exist_ok=True)
    workspace = {
        "id": WSID,
        "name": "operator-workspace",
        "policy": {"mode": "strict"},
        "principals": 2,
        "granted": [DEV1],
        "grant_epoch": epoch,
        "members": [{"id": "m1", "role": "admin"}, {"id": "m2", "role": "member"}],
        "service_grants": [{"device_id": DEV1, "service": "files"}, {"device_id": DEV2, "service": "terminal"}],
        "shares": [{"workspace": "other", "device_id": DEV1, "service": "files"}],
        "mesh": {"broker": "https://100.85.163.159:8443", "pins": ["d" * 64]},
    }
    if with_hub:
        workspace["hub"] = with_hub
    tokens = [
        {"id": "t-legacy", "name": "legacy token", "device_id": DEV1, "tools": ["host.facts"],
         "allow_destructive": False, "created_at_ms": 1, "hash": "1" * 64, "owner_hex": WSID},
        {"id": "t-device", "name": "device token", "kind": "device", "device_id": DEV1,
         "tools": ["host.facts"], "allow_destructive": False, "created_at_ms": 2, "hash": "2" * 64,
         "owner_hex": WSID, "grant_epoch": epoch, "role": "operator"},
        {"id": "t-fleet", "name": "fleet token", "kind": "fleet", "device_id": "", "device_ids": [DEV1, DEV2],
         "tools": ["host.facts"], "allow_destructive": False, "created_at_ms": 3, "hash": "3" * 64,
         "owner_hex": WSID, "grant_epoch": epoch, "role": "member"},
        {"id": "t-expired", "name": "expired token", "kind": "device", "device_id": DEV2,
         "tools": [], "allow_destructive": False, "created_at_ms": 4, "expires_at_ms": PAST_MS,
         "hash": "4" * 64, "owner_hex": WSID, "grant_epoch": epoch, "role": "operator"},
    ]
    devices = [
        {"id": DEV1, "owner": WSID, "name": "vm2", "public_key": "e" * 64, "registered_at_ms": 1, "seen_at_ms": 2},
        {"id": DEV2, "owner": WSID, "name": "9vh", "public_key": "f" * 64, "registered_at_ms": 1, "seen_at_ms": 2},
    ]
    codes = [
        {"code_hash": "5" * 64, "expires_at_ms": FUTURE_MS, "workspace": WSID},
        {"code_hash": "6" * 64, "expires_at_ms": PAST_MS, "workspace": WSID},
    ]
    joins = [
        {"code_hash": "7" * 64, "role": "member", "expires_at_ms": FUTURE_MS, "workspace": WSID, "spent": False},
        {"code_hash": "8" * 64, "role": "operator", "expires_at_ms": FUTURE_MS, "workspace": WSID, "spent": True},
    ]
    connections = {DEV1: [{"id": "c1", "name": "local", "kind": "pty"}]}
    revocations = {"revocation_epoch": 3, "revocations": [{"id": "r1"}], "subkey": None}
    files = {
        "workspace.json": workspace,
        "tokens.json": tokens,
        "devices.json": devices,
        "codes.json": codes,
        "join-codes.json": joins,
        "connections.json": connections,
        "peer-revocations.json": revocations,
    }
    for name, obj in files.items():
        (root / name).write_text(json.dumps(obj, indent=2) + "\n", encoding="utf-8")
    # excluded / non-control material
    (root / "sessions.json").write_text(json.dumps([{"hash": "s" * 64}]) + "\n", encoding="utf-8")
    (root / "audit.db").write_bytes(b"SQLite format 3\x00audit")
    (root / "denials.db").write_bytes(b"SQLite format 3\x00denials")
    (root / "p3-migration.json").write_text('{"done":true}\n', encoding="utf-8")
    (root / "login.code").write_text("one-time-login-code\n", encoding="utf-8")
    (root / "operator.token").write_text("op-token-SECRET-value\n", encoding="utf-8")
    (root / "grant.key").write_text("seed-SECRET-value\n", encoding="utf-8")
    (root / "console.log").write_text("console log\n", encoding="utf-8")
    (root / "tokens.json.bak").write_text("backup\n", encoding="utf-8")
    (root / "page").mkdir(exist_ok=True)
    (root / "page" / "index.html").write_text("<html></html>\n", encoding="utf-8")
    (root / "installer").mkdir(exist_ok=True)
    (root / "installer" / "SummriseSetup.exe").write_bytes(b"setup")
    return root


def write_real_console_store(root: Path):
    """Fixture of the surveyed 9VH console root: state files beside the exe in `C:\\SummriseConsole`.

    Only 5/7 allowlisted state files exist (join-codes/peer-revocations are absent), the workspace
    row is the legacy `{"id","name"}` shape, codes/connections are `[]`, and the directory carries
    the exe, cmd, logs, audit db, seed (and a seed backup), page/installer dirs, backups and a
    deploy-canary dir. Token rows are legacy (no epoch/role); 10 expired / 4 live.
    """
    root.mkdir(parents=True, exist_ok=True)
    (root / "workspace.json").write_text(json.dumps({"id": WSID, "name": "Local"}) + "\n", encoding="utf-8")
    tokens = []
    for i in range(14):
        tok = {
            "id": f"legacy-{i}", "name": f"legacy token {i}",
            "kind": "device" if i == 0 else "fleet", "device_id": "",
            "device_ids": [DEV1] if i == 0 else [DEV1, DEV2],
            "tools": ["host.facts"], "allow_destructive": False,
            "created_at_ms": 1000 + i, "expires_at_ms": PAST_MS if i < 10 else FUTURE_MS,
            "hash": f"{i + 1:064x}", "owner_hex": WSID,
        }
        tokens.append(tok)
    (root / "tokens.json").write_text(json.dumps(tokens, indent=1) + "\n", encoding="utf-8")
    devices = []
    for i in range(4):
        did = "a" * 62 + f"{i:02x}"
        devices.append({
            "id": did, "public_key": did, "name": f"HOST-{i}",
            "registered_at_ms": 1000 + i, "last_seen_ms": 2000 + i,
            "last_version": "2.0.49", "owner": WSID,
            "token_hash": f"{100 + i:064x}",
        })
    (root / "devices.json").write_text(json.dumps(devices, indent=1) + "\n", encoding="utf-8")
    (root / "codes.json").write_text("[]\n", encoding="utf-8")
    (root / "connections.json").write_text("[]\n", encoding="utf-8")
    # Real console-root extras (never state, never copied)
    (root / "summrise-console.exe").write_bytes(b"MZ-console-live-2.0.50-bytes")
    (root / "summrise-console.exe.bak-2.0.49").write_bytes(b"MZ-old-console")
    (root / "run-console.cmd").write_text(
        '@echo off\r\n'
        '"C:\\SummriseConsole\\summrise-console.exe" ^\r\n'
        '  --operator-token-file C:\\SummriseConsole\\operator.token ^\r\n'
        '  --grant-key-file C:\\SummriseConsole\\grant.seed ^\r\n'
        '  --data C:\\SummriseConsole ^\r\n'
        '  --bind 0.0.0.0 ^\r\n'
        '  --port 7736\r\n', encoding="utf-8")
    (root / "operator.token").write_text("op-token-SECRET-value\n", encoding="utf-8")
    (root / "grant.seed").write_text("seed-SECRET-value\n", encoding="utf-8")
    (root / "grant.seed.bak-24b2472b").write_text("seed-backup-SECRET-value\n", encoding="utf-8")
    (root / "sessions.json").write_text(json.dumps([{"token_hash": "s" * 64}]) + "\n", encoding="utf-8")
    (root / "audit.db").write_bytes(b"SQLite format 3\x00audit")
    (root / "audit.db-wal").write_bytes(b"wal")
    (root / "console.log").write_text("console log\n", encoding="utf-8")
    (root / "tokens.json.bak").write_text("backup\n", encoding="utf-8")
    (root / "console.json").write_text('{"url":"https://console.saisi.online"}\n', encoding="utf-8")
    (root / "console-token.json").write_text('{"id":"x","token":"y"}\n', encoding="utf-8")
    (root / "access-jwks.json").write_text("{}\n", encoding="utf-8")
    for sub in ("page", "page.bak-2.0.49", "installer", "deploy-canary-20261125-r2"):
        (root / sub).mkdir(exist_ok=True)
    (root / "page" / "index.html").write_text("<html></html>\n", encoding="utf-8")
    (root / "page.bak-2.0.49" / "index.html").write_text("<html>old</html>\n", encoding="utf-8")
    (root / "installer" / "SummriseSetup.exe").write_bytes(b"setup")
    (root / "deploy-canary-20261125-r2" / "grant.seed").write_text("deployed-seed-SECRET\n", encoding="utf-8")
    return root


def tree_digest(root: Path):
    out = {}
    for p in sorted(root.rglob("*")):
        if p.is_file():
            out[str(p.relative_to(root))] = hashlib.sha256(p.read_bytes()).hexdigest()
    return out


class MigrationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-migrate-"))
        self.src = write_console_store(self.tmp / "source")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def inventory(self, *extra):
        report = self.tmp / "inventory.json"
        proc = run(MIGRATE, "inventory", "--source", self.src, "--report", report, "--now-ms", NOW_MS, *extra)
        return proc, report

    def test_inventory_counts_and_no_secrets(self):
        before = tree_digest(self.src)
        proc, report = self.inventory()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("OK (read-only", proc.stdout)
        self.assertEqual(tree_digest(self.src), before, "inventory modified the source")
        doc = json.loads(report.read_text())
        self.assertEqual(doc["kind"], "console-control-inventory")
        self.assertEqual(doc["schema"], 1)
        w = doc["workspace"]
        self.assertEqual(w["grant_epoch"], 1)
        self.assertEqual(w["id_sha256"], sha(WSID.encode()))
        self.assertEqual(w["members_count"], 2)
        self.assertEqual(w["service_grants_count"], 2)
        self.assertEqual(w["shares_count"], 1)
        self.assertTrue(w["mesh_present"])
        self.assertFalse(w["hub_present"])
        t = doc["tokens"]
        self.assertEqual(t["total"], 4)
        self.assertEqual(t["epoch_present"], 3)
        self.assertEqual(t["epoch_absent"], 1)
        self.assertEqual(t["expired"], 1)
        self.assertEqual(t["live"], 3)
        self.assertEqual(t["by_kind"], {"(absent)": 1, "device": 2, "fleet": 1})
        self.assertEqual(t["by_role"], {"(absent)": 1, "member": 1, "operator": 2})
        self.assertFalse(t["hash_values_included"])
        self.assertEqual(doc["devices"]["count"], 2)
        self.assertEqual(doc["devices"]["ids"], sorted([DEV1, DEV2]))
        self.assertEqual(doc["codes"]["total"], 2)
        self.assertEqual(doc["codes"]["unspent"], 1)
        self.assertEqual(doc["codes"]["expired"], 1)
        self.assertEqual(doc["joins"]["total"], 2)
        self.assertEqual(doc["joins"]["outstanding"], 1)
        self.assertEqual(doc["joins"]["spent"], 1)
        self.assertEqual(doc["revocations"]["revocation_epoch"], 3)
        self.assertEqual(doc["revocations"]["count"], 1)
        self.assertEqual(doc["connections"]["count"], 1)
        skipped = {row["name"] for row in doc["excluded"]["skipped"]}
        for name in ("sessions.json", "audit.db", "denials.db", "p3-migration.json", "login.code",
                     "console.log", "tokens.json.bak", "page", "installer"):
            self.assertIn(name, skipped)
        custody = {row["name"] for row in doc["excluded"]["custody"]}
        self.assertEqual(custody, {"grant.key"})
        self.assertTrue(doc["operator_token"]["present"])
        self.assertNotIn("operator.token", doc["files"]["present"])
        self.assertNotIn("grant.key", doc["files"]["present"])
        self.assertIn("grant.key", doc["warnings"][-1])
        raw = report.read_text()
        for secret in ("1" * 64, "2" * 64, "3" * 64, "4" * 64, "5" * 64, "6" * 64,
                       "op-token-SECRET-value", "seed-SECRET-value", WSID, "t-legacy", "legacy token"):
            self.assertNotIn(secret, raw, f"secret/raw value leaked into report: {secret}")
        self.assertIn("manifest_sha256", doc["source"])

    def test_non_state_files_are_ignored_but_malformed_or_missing_state_fails(self):
        (self.src / "mystery.dat").write_text("x", encoding="utf-8")
        proc, report = self.inventory()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(json.loads(report.read_text())["excluded"]["unknown"], ["mystery.dat"])
        self.assertIn("non-state file(s)/dir(s) in the source ignored", json.loads(report.read_text())["warnings"][-1])
        # --allow-unknown remains accepted for compatibility and changes nothing
        proc, report = self.inventory("--allow-unknown")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(json.loads(report.read_text())["excluded"]["unknown"], ["mystery.dat"])
        (self.src / "mystery.dat").unlink()
        (self.src / "tokens.json").write_text("{not json", encoding="utf-8")
        proc, _ = self.inventory()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("tokens.json", proc.stderr)
        (self.src / "tokens.json").unlink()
        (self.src / "workspace.json").unlink()
        proc, _ = self.inventory()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("workspace.json", proc.stderr)

    def test_real_console_root_inventory_defaults_counts_and_ignores_extras(self):
        src = write_real_console_store(self.tmp / "real-root")
        before = tree_digest(src)
        report = self.tmp / "real-inventory.json"
        proc = run(MIGRATE, "inventory", "--source", src, "--report", report, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("epoch=1", proc.stdout)
        self.assertIn("tokens=14", proc.stdout)
        self.assertIn("devices=4", proc.stdout)
        self.assertIn("codes=0", proc.stdout)
        self.assertIn("joins=0", proc.stdout)
        self.assertIn("revocations=0", proc.stdout)
        self.assertIn("connections=0", proc.stdout)
        self.assertEqual(tree_digest(src), before, "inventory modified the real-root source")
        doc = json.loads(report.read_text())
        w = doc["workspace"]
        self.assertEqual(w["grant_epoch"], 1, "legacy workspace without grant_epoch must read as epoch 1")
        self.assertFalse(w["grant_epoch_present"])
        self.assertIsNone(w["policy"])
        self.assertEqual(w["policy_effective"], "open", "absent policy + 1 principal defaults to open")
        self.assertFalse(w["policy_present"])
        self.assertIsNone(w["principals"])
        self.assertEqual(w["principals_effective"], 1)
        self.assertFalse(w["principals_present"])
        self.assertEqual(w["defaults_applied"], ["grant_epoch", "policy", "principals", "granted",
                                                "members", "service_grants", "shares", "mesh"])
        self.assertEqual((w["members_count"], w["service_grants_count"], w["shares_count"]), (0, 0, 0))
        self.assertFalse(w["mesh_present"])
        self.assertFalse(w["hub_present"])
        t = doc["tokens"]
        self.assertEqual(t["total"], 14)
        self.assertEqual(t["expired"], 10)
        self.assertEqual(t["live"], 4)
        self.assertEqual(t["by_kind"], {"device": 1, "fleet": 13})
        self.assertEqual(t["by_role"], {"(absent)": 14})
        self.assertEqual((t["epoch_present"], t["epoch_absent"]), (0, 14))
        self.assertEqual(doc["devices"]["count"], 4)
        self.assertEqual(len(doc["devices"]["ids"]), 4)
        self.assertEqual(doc["codes"]["total"], 0)
        self.assertEqual(doc["codes"]["unspent"], 0)
        self.assertEqual(doc["joins"]["total"], 0)
        self.assertTrue(doc["joins"]["absent"])
        self.assertEqual(doc["revocations"]["count"], 0)
        self.assertFalse(doc["revocations"]["present"])
        self.assertEqual(doc["connections"]["count"], 0)
        self.assertTrue(doc["connections"]["present"])
        self.assertEqual(doc["files"]["absent"], ["join-codes.json", "peer-revocations.json"])
        self.assertEqual(len(doc["files"]["present"]), 5)
        skipped = {row["name"] for row in doc["excluded"]["skipped"]}
        for name in ("sessions.json", "operator.token", "audit.db", "audit.db-wal", "console.log",
                     "tokens.json.bak", "page", "installer"):
            self.assertIn(name, skipped)
        custody = {row["name"] for row in doc["excluded"]["custody"]}
        self.assertIn("grant.seed", custody)
        self.assertIn("grant.seed.bak-24b2472b", custody)
        unknown = set(doc["excluded"]["unknown"])
        for name in ("summrise-console.exe", "summrise-console.exe.bak-2.0.49", "run-console.cmd",
                     "access-jwks.json", "console.json", "console-token.json",
                     "page.bak-2.0.49", "deploy-canary-20261125-r2"):
            self.assertIn(name, unknown)
        self.assertTrue(doc["operator_token"]["present"])
        warnings = doc["warnings"]
        self.assertTrue(any("legacy/minimal row" in x and "grant_epoch" in x for x in warnings), warnings)
        self.assertTrue(any("join-codes.json absent" in x for x in warnings), warnings)
        self.assertTrue(any("non-state file(s)/dir(s) in the source ignored" in x for x in warnings), warnings)
        raw = report.read_text()
        for secret in ("op-token-SECRET-value", "seed-SECRET-value", "seed-backup-SECRET-value",
                       "deployed-seed-SECRET", "1" * 64, "14" + "0" * 62, "legacy-0",
                       "legacy token 0", WSID):
            self.assertNotIn(secret, raw, f"secret/raw value leaked into report: {secret}")

    def test_real_console_root_import_copies_only_present_allowlist_and_compares(self):
        src = write_real_console_store(self.tmp / "real-root")
        hub_data = self.tmp / "real-hub"
        inv = self.tmp / "real-inv.json"
        imp = self.tmp / "real-import.json"
        tok_dest = self.tmp / "secrets" / "operator.token"
        self.assertEqual(run(MIGRATE, "inventory", "--source", src, "--report", inv, "--now-ms", NOW_MS).returncode, 0)
        proc = run(MIGRATE, "import", "--source", src, "--hub-data", hub_data,
                   "--operator-token-dest", tok_dest, "--report", imp, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        dest = hub_data / "control"
        got = sorted(p.name for p in dest.iterdir())
        self.assertEqual(got, ["codes.json", "connections.json", "devices.json", "tokens.json", "workspace.json"])
        self.assertEqual(json.loads((dest / "workspace.json").read_text()), {"id": WSID, "name": "Local"})
        for name in ("tokens.json", "devices.json", "codes.json", "connections.json"):
            self.assertEqual((dest / name).read_bytes(), (src / name).read_bytes(), name)
        for forbidden in ("sessions.json", "operator.token", "audit.db", "grant.seed", "page",
                          "installer", "summrise-console.exe", "run-console.cmd", "console.json"):
            self.assertFalse((dest / forbidden).exists(), forbidden)
        self.assertEqual(tok_dest.read_text(), "op-token-SECRET-value\n")
        self.assertEqual(stat.S_IMODE(tok_dest.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(dest.stat().st_mode), 0o700)
        doc = json.loads(imp.read_text())
        self.assertTrue(doc["comparison"]["ok"], doc["comparison"])
        self.assertEqual(doc["after"]["workspace"]["grant_epoch"], 1)
        self.assertEqual(doc["after"]["workspace"]["policy_effective"], "open")
        self.assertEqual(doc["after"]["tokens"]["total"], 14)
        self.assertEqual(doc["after"]["files"]["absent"], ["join-codes.json", "peer-revocations.json"])
        self.assertEqual([row["path"] for row in doc["dest"]["planned_files"]],
                         ["workspace.json", "tokens.json", "devices.json", "codes.json", "connections.json"])
        proc = run(MIGRATE, "compare", "--before", inv, "--after", imp)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("compare OK", proc.stdout)
        combined = proc.stdout + proc.stderr + imp.read_text()
        for secret in ("op-token-SECRET-value", "seed-SECRET-value", "seed-backup-SECRET-value",
                       "deployed-seed-SECRET", "legacy-0", "legacy token 0"):
            self.assertNotIn(secret, combined)

    def test_state_only_snapshot_imports_and_compares_with_full_root(self):
        src = write_real_console_store(self.tmp / "real-root")
        snap = self.tmp / "state-only"
        snap.mkdir()
        for name in ("workspace.json", "tokens.json", "devices.json", "codes.json", "connections.json",
                     "sessions.json", "operator.token", "audit.db", "console-token.json"):
            shutil.copy2(src / name, snap / name)
        inv_full = self.tmp / "full-inv.json"
        inv_snap = self.tmp / "snap-inv.json"
        imp = self.tmp / "snap-import.json"
        self.assertEqual(run(MIGRATE, "inventory", "--source", src, "--report", inv_full, "--now-ms", NOW_MS).returncode, 0)
        self.assertEqual(run(MIGRATE, "inventory", "--source", snap, "--report", inv_snap, "--now-ms", NOW_MS).returncode, 0)
        snap_doc = json.loads(inv_snap.read_text())
        self.assertEqual(snap_doc["excluded"]["unknown"], ["console-token.json"])
        self.assertEqual(snap_doc["files"]["present"], ["codes.json", "connections.json", "devices.json",
                                                        "tokens.json", "workspace.json"])
        hub_data = self.tmp / "snap-hub"
        proc = run(MIGRATE, "import", "--source", snap, "--hub-data", hub_data, "--report", imp, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        proc = run(MIGRATE, "compare", "--before", inv_full, "--after", imp)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("compare OK", proc.stdout)
        self.assertEqual(sorted(p.name for p in (hub_data / "control").iterdir()),
                         ["codes.json", "connections.json", "devices.json", "tokens.json", "workspace.json"])

    def test_import_default_leaves_hub_unset_and_preserves_everything(self):
        hub_data = self.tmp / "hub-data"
        report = self.tmp / "import.json"
        before = tree_digest(self.src)
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--report", report, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(tree_digest(self.src), before, "import modified the source")
        dest = hub_data / "control"
        self.assertEqual(sorted(p.name for p in dest.iterdir()), sorted([
            "workspace.json", "tokens.json", "devices.json", "codes.json", "join-codes.json",
            "connections.json", "peer-revocations.json"]))
        self.assertEqual(stat.S_IMODE(dest.stat().st_mode), 0o700)
        for p in dest.iterdir():
            self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600, p.name)
        ws = json.loads((dest / "workspace.json").read_text())
        self.assertNotIn("hub", ws, "production import must NOT set workspace.hub")
        for name in ("tokens.json", "devices.json", "codes.json", "join-codes.json", "connections.json", "peer-revocations.json"):
            self.assertEqual((dest / name).read_bytes(), (self.src / name).read_bytes(), name)
        self.assertFalse((dest / "sessions.json").exists())
        self.assertFalse((dest / "operator.token").exists())
        self.assertFalse((dest / "grant.key").exists())
        self.assertFalse((dest / "audit.db").exists())
        doc = json.loads(report.read_text())
        self.assertEqual(doc["kind"], "console-control-import")
        self.assertFalse(doc["dry_run"])
        self.assertEqual(doc["dest"]["hub_binding"]["mode"], "none")
        self.assertFalse(doc["dest"]["hub_binding"]["hub_after_present"])
        self.assertTrue(doc["comparison"]["ok"], doc["comparison"])
        self.assertTrue(doc["ok"])
        self.assertEqual(doc["after"]["tokens"]["total"], 4)
        self.assertEqual(doc["after"]["workspace"]["grant_epoch"], 1)
        self.assertEqual(len(doc["after"]["excluded"]["skipped"]), 0)
        raw = report.read_text()
        for secret in ("op-token-SECRET-value", "seed-SECRET-value", "1" * 64, "2" * 64):
            self.assertNotIn(secret, raw)
        self.assertIn("still UNSET", proc.stdout)

    def test_dry_run_writes_only_the_report(self):
        hub_data = self.tmp / "hub-data"
        report = self.tmp / "dry.json"
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--report", report, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("DRY-RUN_OK", proc.stdout)
        self.assertFalse(hub_data.exists(), "dry-run created the destination")
        doc = json.loads(report.read_text())
        self.assertTrue(doc["dry_run"])
        self.assertIsNone(doc["after"])
        self.assertIsNone(doc["comparison"])
        self.assertEqual(len(doc["dest"]["planned_files"]), 7)

    def test_non_empty_destination_is_refused_without_force(self):
        hub_data = self.tmp / "hub-data"
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("not empty", proc.stderr)
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--force", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        # a foreign file in the destination is never silently overwritten
        (hub_data / "control" / "foreign.json").write_text("{}")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--force", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("non-state entries", proc.stderr)

    def test_refresh_store_and_login_code_are_never_migrated(self):
        (self.src / "refresh.json").write_text(json.dumps(refresh_doc()) + "\n")
        proc, report = self.inventory()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        doc = json.loads(report.read_text())
        skipped = {row["name"] for row in doc["excluded"]["skipped"]}
        self.assertIn("refresh.json", skipped)
        self.assertIn("login.code", skipped)
        self.assertNotIn("refresh.json", doc["files"]["present"])
        self.assertNotIn("refresh.json", {row["path"] for row in doc["files"]["manifest"]})
        self.assertNotIn(refresh_doc()["rows"][0]["refresh_hash"], report.read_text())
        hub_data = self.tmp / "hub-data"
        report = self.tmp / "import.json"
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--report", report, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertFalse((hub_data / "control" / "refresh.json").exists())
        self.assertFalse((hub_data / "control" / "login.code").exists())
        after = json.loads(report.read_text())["after"]
        self.assertNotIn("refresh.json", {row["path"] for row in after["files"]["manifest"]})
        # a hub-only refresh store already at the destination is never written over by a migration
        (hub_data / "control" / "refresh.json").write_text(json.dumps(refresh_doc()) + "\n")
        os.chmod(hub_data / "control" / "refresh.json", 0o600)
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data, "--force", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("non-state entries", proc.stderr)
        self.assertIn("refresh.json", proc.stderr)

    def test_operator_token_destination(self):
        hub_data = self.tmp / "hub-data"
        tok_dest = self.tmp / "secrets" / "operator.token"
        report = self.tmp / "import.json"
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--operator-token-dest", tok_dest, "--report", report, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(tok_dest.read_text(), "op-token-SECRET-value\n")
        self.assertEqual(stat.S_IMODE(tok_dest.stat().st_mode), 0o600)
        self.assertFalse((hub_data / "control" / "operator.token").exists())
        self.assertNotIn("op-token-SECRET-value", proc.stdout + proc.stderr + report.read_text())
        doc = json.loads(report.read_text())
        self.assertTrue(doc["dest"]["operator_token"]["copied"])
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", self.tmp / "h2",
                   "--operator-token-dest", self.tmp / "h2" / "control" / "operator.token", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("outside the control store", proc.stderr)

    def test_hub_node_id_transform_is_explicit_and_fixture_only(self):
        hub_data = self.tmp / "hub-data"
        report = self.tmp / "import.json"
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--hub-node-id", HUBID, "--report", report, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        ws = json.loads((hub_data / "control" / "workspace.json").read_text())
        self.assertEqual(ws["hub"], HUBID)
        for name in ("tokens.json", "devices.json", "codes.json", "join-codes.json"):
            self.assertEqual((hub_data / "control" / name).read_bytes(), (self.src / name).read_bytes())
        doc = json.loads(report.read_text())
        self.assertEqual(doc["dest"]["hub_binding"]["mode"], "transform")
        self.assertTrue(doc["dest"]["hub_binding"]["hub_after_present"])
        self.assertTrue(doc["comparison"]["ok"], doc["comparison"])
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", self.tmp / "h2",
                   "--hub-node-id", "not-hex", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("64 lowercase hex", proc.stderr)

    def _role_fixture(self, epoch=1):
        hub_data = self.tmp / "hub-data"
        (hub_data / "secrets").mkdir(parents=True, exist_ok=True)
        (hub_data / "secrets" / "epoch-1.seed").write_text("seed-SECRET\n")
        os.chmod(hub_data / "secrets" / "epoch-1.seed", 0o600)
        (hub_data / "secrets" / "epoch-1.cert.json").write_text('{"epoch":1}\n')
        os.chmod(hub_data / "secrets" / "epoch-1.cert.json", 0o600)
        role = {
            "role": "hub",
            "entry": {"bind": "127.0.0.1:7736", "allowed_hosts": ["console.saisi.online"], "trusted_proxy": "127.0.0.1"},
            "control": {"store_dir": "control", "subkey_key_file": "secrets/epoch-1.seed",
                        "subkey_certificate_file": "secrets/epoch-1.cert.json", "min_epoch": epoch},
        }
        role_path = hub_data / "role.json"
        role_path.write_text(json.dumps(role, indent=2) + "\n")
        os.chmod(role_path, 0o600)
        fake_device = self.tmp / "fake-summrise-device"
        fake_device.write_text(f"""#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
log = os.environ.get("FAKE_DESIGNATE_LOG")
if log:
    open(log, "a").write(" ".join(args) + "\\n")
if "--designate-hub" not in args:
    sys.exit(9)
if os.environ.get("FAKE_DESIGNATE_FAIL") == "1":
    print("designate refused: chain broken", file=sys.stderr)
    sys.exit(3)
data = args[args.index("--data") + 1]
path = os.path.join(data, "control", "workspace.json")
doc = json.load(open(path))
doc["hub"] = os.environ["FAKE_HUB_ID"]
open(path, "w").write(json.dumps(doc, indent=2) + "\\n")
print("designated hub " + os.environ["FAKE_HUB_ID"])
""")
        os.chmod(fake_device, 0o755)
        return hub_data, role_path, fake_device

    def test_designate_hub_is_production_binding(self):
        hub_data, role_path, fake_device = self._role_fixture()
        report = self.tmp / "import.json"
        env = dict(os.environ, FAKE_DESIGNATE_LOG=str(self.tmp / "designate.log"), FAKE_HUB_ID=HUBID)
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--designate-hub", "--device-binary", fake_device,
                   "--report", report, "--now-ms", NOW_MS, env=env)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("--designate-hub --data", (self.tmp / "designate.log").read_text())
        self.assertTrue(str(hub_data) in (self.tmp / "designate.log").read_text())
        ws = json.loads((hub_data / "control" / "workspace.json").read_text())
        self.assertEqual(ws["hub"], HUBID)
        doc = json.loads(report.read_text())
        self.assertEqual(doc["dest"]["hub_binding"]["mode"], "designate")
        self.assertTrue(doc["dest"]["hub_binding"]["designated"])
        self.assertTrue(doc["dest"]["hub_binding"]["hub_after_present"])
        self.assertTrue(doc["comparison"]["ok"], doc["comparison"])
        self.assertEqual(doc["dest"]["custody"]["min_epoch"], 1)

        # designate failure: exit 1, informative, hub remains unbound, no false report ok
        hub2 = self.tmp / "hub-data-2"
        shutil.copytree(hub_data, hub2)
        shutil.rmtree(hub2 / "control")
        (hub2 / "secrets").mkdir(exist_ok=True)
        shutil.copy(hub_data / "secrets" / "epoch-1.seed", hub2 / "secrets" / "epoch-1.seed")
        shutil.copy(hub_data / "secrets" / "epoch-1.cert.json", hub2 / "secrets" / "epoch-1.cert.json")
        role2 = json.loads(role_path.read_text())
        (hub2 / "role.json").write_text(json.dumps(role2, indent=2) + "\n")
        env2 = dict(os.environ, FAKE_HUB_ID=HUBID, FAKE_DESIGNATE_FAIL="1")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub2,
                   "--role-json", hub2 / "role.json", "--designate-hub", "--device-binary", fake_device,
                   "--report", self.tmp / "import-fail.json", "--now-ms", NOW_MS, env=env2)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("designate-hub failed", proc.stderr)
        self.assertNotIn("hub", json.loads((hub2 / "control" / "workspace.json").read_text()))

    def test_real_designate_normalizes_workspace_and_adds_the_hub_device_row(self):
        """The real 9VH shape: minimal workspace plus the hub's own device row.

        A fake designate that only writes `workspace.hub` hid the real binary's two extra effects:
        it makes the console's implicit defaults explicit (`grant_epoch: 1`, `principals: 1`) and
        registers the hub's node id in devices.json.  The import compare must accept exactly those
        changes and still reject a rogue second device row.
        """
        source = write_real_console_store(self.tmp / "real-source")
        hub_data, role_path, _ = self._role_fixture()
        fake = self.tmp / "fake-real-designate"
        fake.write_text(f"""#!/usr/bin/env python3
import json, os, shutil, sys
args = sys.argv[1:]
if "--designate-hub" not in args:
    sys.exit(9)
hub_id = os.environ["FAKE_HUB_ID"]
data = args[args.index("--data") + 1]
ws_path = os.path.join(data, "control", "workspace.json")
ws = json.load(open(ws_path))
ws.setdefault("grant_epoch", 1)
ws.setdefault("principals", 1)
ws["hub"] = hub_id
open(ws_path, "w").write(json.dumps(ws, indent=2) + "\\n")
dev_path = os.path.join(data, "control", "devices.json")
rows = json.load(open(dev_path))
owner = ws["id"]
if os.environ.get("FAKE_EXTRA_DEVICE") == "1":
    rows.append({{"id": "e" * 64, "public_key": "e" * 64, "name": "rogue",
                 "registered_at_ms": 1, "last_seen_ms": 2, "last_version": "2.1.0",
                 "owner": owner, "token_hash": "f" * 64}})
rows.append({{"id": hub_id, "public_key": hub_id, "name": "hub",
             "registered_at_ms": 3, "last_seen_ms": 4, "last_version": None,
             "owner": owner, "token_hash": "0" * 64}})
shutil.copyfile(dev_path, dev_path + ".bak")
open(dev_path, "w").write(json.dumps(rows, indent=1) + "\\n")
print("designated hub " + hub_id + " devices=" + str(len(rows)))
""")
        os.chmod(fake, 0o755)
        env = dict(os.environ, FAKE_HUB_ID=HUBID)
        inv = self.tmp / "real-inventory.json"
        proc = run(MIGRATE, "inventory", "--source", source, "--report", inv, "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = self.tmp / "real-import.json"
        proc = run(MIGRATE, "import", "--source", source, "--hub-data", hub_data,
                   "--role-json", role_path, "--designate-hub", "--device-binary", fake,
                   "--report", report, "--now-ms", NOW_MS, env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        doc = json.loads(report.read_text())
        self.assertTrue(doc["comparison"]["ok"], doc["comparison"])
        self.assertTrue(doc["after"]["workspace"]["grant_epoch_present"])
        self.assertEqual(doc["after"]["workspace"]["principals"], 1)
        self.assertEqual(doc["after"]["devices"]["count"], 5)
        self.assertIn(HUBID, doc["after"]["devices"]["ids"])
        proc = run(MIGRATE, "compare", "--before", inv, "--after", report)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("compare OK", proc.stdout)
        self.assertTrue((hub_data / "control" / "devices.json.bak").is_file())

        # A second, non-hub device row must still fail both the inventory compare and the
        # byte-level devices.json check; the hub allowance must not become a blanket bypass.
        hub2 = self.tmp / "hub-data-rogue"
        (hub2 / "secrets").mkdir(parents=True)
        for name in ("epoch-1.seed", "epoch-1.cert.json"):
            shutil.copy(hub_data / "secrets" / name, hub2 / "secrets" / name)
            os.chmod(hub2 / "secrets" / name, 0o600)
        shutil.copy(role_path, hub2 / "role.json")
        env_rogue = dict(env, FAKE_EXTRA_DEVICE="1")
        proc = run(MIGRATE, "import", "--source", source, "--hub-data", hub2,
                   "--role-json", hub2 / "role.json", "--designate-hub", "--device-binary", fake,
                   "--report", self.tmp / "real-import-rogue.json", "--now-ms", NOW_MS, env=env_rogue)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("DIFF devices", proc.stderr)
        self.assertIn("DIFF file.devices.json.bytes", proc.stderr)

    def test_role_json_custody_checks(self):
        hub_data, role_path, fake_device = self._role_fixture()
        # missing custody file
        (hub_data / "secrets" / "epoch-1.cert.json").unlink()
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("does not exist", proc.stderr)
        (hub_data / "secrets" / "epoch-1.cert.json").write_text('{"epoch":1}\n')
        os.chmod(hub_data / "secrets" / "epoch-1.cert.json", 0o600)
        # min_epoch > workspace epoch
        role2 = json.loads(role_path.read_text()); role2["control"]["min_epoch"] = 2
        role_path.write_text(json.dumps(role2, indent=2) + "\n")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("min_epoch 2 > workspace grant_epoch 1", proc.stderr)
        # wrong store dir
        role2["control"]["min_epoch"] = 1
        role2["control"]["store_dir"] = "store"
        role_path.write_text(json.dumps(role2, indent=2) + "\n")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("store_dir", proc.stderr)
        # world-readable seed
        role2["control"]["store_dir"] = "control"
        role_path.write_text(json.dumps(role2, indent=2) + "\n")
        os.chmod(hub_data / "secrets" / "epoch-1.seed", 0o644)
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("owner-only", proc.stderr)
        os.chmod(hub_data / "secrets" / "epoch-1.seed", 0o600)
        # M4a root anchor, when named, must exist and be one 64-lowercase-hex public key
        role2["control"]["root_public_key_file"] = "secrets/root.pub"
        role_path.write_text(json.dumps(role2, indent=2) + "\n")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("root anchor file for control.root_public_key_file does not exist", proc.stderr)
        (hub_data / "secrets" / "root.pub").write_text("not-a-public-key\n")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("must hold one 64-lowercase-hex", proc.stderr)
        (hub_data / "secrets" / "root.pub").write_text("d" * 64 + "\n")
        proc = run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                   "--role-json", role_path, "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("root_public_key_file", json.loads((hub_data / "role.json").read_text())["control"])

    def test_epoch_zero_requires_explicit_override(self):
        src = write_console_store(self.tmp / "source-epoch0", epoch=0)
        proc = run(MIGRATE, "import", "--source", src, "--hub-data", self.tmp / "h0", "--dry-run", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("grant_epoch is 0", proc.stderr)
        proc = run(MIGRATE, "import", "--source", src, "--hub-data", self.tmp / "h0", "--dry-run",
                   "--allow-epoch-0", "--now-ms", NOW_MS)
        self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_compare_detects_differences(self):
        hub_data = self.tmp / "hub-data"
        inv = self.tmp / "inv.json"
        imp = self.tmp / "imp.json"
        self.assertEqual(run(MIGRATE, "inventory", "--source", self.src, "--report", inv, "--now-ms", NOW_MS).returncode, 0)
        self.assertEqual(run(MIGRATE, "import", "--source", self.src, "--hub-data", hub_data,
                             "--report", imp, "--now-ms", NOW_MS).returncode, 0)
        proc = run(MIGRATE, "compare", "--before", inv, "--after", imp)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("compare OK", proc.stdout)
        doc = json.loads(inv.read_text())
        doc["tokens"]["total"] = 3
        bad = self.tmp / "inv-bad.json"
        bad.write_text(json.dumps(doc))
        proc = run(MIGRATE, "compare", "--before", bad, "--after", imp)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("DIFF tokens:", proc.stdout)
        self.assertIn("'total': 3", proc.stdout)
        self.assertIn("compare FAIL", proc.stdout)


class TokenProofTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-token-"))
        self.token = "srm_test_token_SECRET_abc123"
        self.token_file = self.tmp / "token"
        self.token_file.write_text(self.token + "\n")
        os.chmod(self.token_file, 0o600)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_existing_token_proof_and_no_token_leak(self):
        with FixtureServer(self.tmp, "--mode", "hub", "--allowed-hosts", "console.saisi.online,127.0.0.1",
                           "--mcp-auth-token-file", str(self.token_file)) as srv:
            out = self.tmp / "proof.json"
            proc = run(TOKEN_PROOF, "--origin", srv.url, "--token-file", self.token_file,
                       "--device-id", DEV1, "--out", out, "--host-header", "console.saisi.online")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("OK token accepted", proc.stdout)
            self.assertNotIn(self.token, proc.stdout + proc.stderr + out.read_text())
            doc = json.loads(out.read_text())
            self.assertTrue(doc["ok"])
            self.assertEqual(doc["http_status"], 200)
            self.assertEqual(doc["route"], "/mcp/" + DEV1)
            self.assertFalse(doc["result_summary"]["is_error"])
            self.assertNotIn("srm_", out.read_text())
            # env token source
            env = dict(os.environ, SUMMRISE_TOKEN=self.token)
            proc = run(TOKEN_PROOF, "--origin", srv.url, "--token-env", "SUMMRISE_TOKEN",
                       "--device-id", DEV1, env=env)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertNotIn(self.token, proc.stdout + proc.stderr)
            # aggregate route
            proc = run(TOKEN_PROOF, "--origin", srv.url, "--token-file", self.token_file, "--aggregate")
            self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_refused_token_and_missing_inputs(self):
        with FixtureServer(self.tmp, "--mode", "hub", "--allowed-hosts", "console.saisi.online,127.0.0.1",
                           "--mcp-auth-token-file", str(self.token_file)) as srv:
            wrong = self.tmp / "wrong.token"
            wrong.write_text("srm_wrong_token\n")
            out = self.tmp / "proof.json"
            proc = run(TOKEN_PROOF, "--origin", srv.url, "--token-file", wrong,
                       "--device-id", DEV1, "--out", out)
            self.assertEqual(proc.returncode, 1)
            self.assertIn("HTTP 401", proc.stderr)
            self.assertNotIn("srm_wrong_token", proc.stdout + proc.stderr + out.read_text())
            doc = json.loads(out.read_text())
            self.assertFalse(doc["ok"])
            self.assertEqual(doc["http_status"], 401)
            # missing token file -> usage error (2)
            proc = run(TOKEN_PROOF, "--origin", srv.url, "--token-file", self.tmp / "nope", "--device-id", DEV1)
            self.assertEqual(proc.returncode, 2)
            # token never accepted as an argv flag
            proc = run(TOKEN_PROOF, "--origin", srv.url, "--token", self.token, "--device-id", DEV1)
            self.assertEqual(proc.returncode, 2)


REAL_STATE_PRESENT = ("workspace.json", "tokens.json", "devices.json", "codes.json", "connections.json")
REAL_STATE_ABSENT = ["join-codes.json", "peer-revocations.json"]


def manifest_lines(root: Path, base: str):
    lines = []
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = base + "/" + str(p.relative_to(root)).replace(os.sep, "/")
            lines.append(f"{sha(p.read_bytes())}  {rel}")
    return lines


def write_kit(root: Path, expected_sha=None, state_only=False):
    """Write a real-layout seed-free kit (full) or a state-only snapshot kit."""
    (root / "audit").mkdir(parents=True, exist_ok=True)
    audit_bytes = b'{"kind":"audit"}\n'
    (root / "audit" / "audit-export.jsonl").write_bytes(audit_bytes)
    audit_sha = sha(audit_bytes)
    audit_route = "/audit/export?from=0&to=4102444800000"
    audit_meta = {
        "schema": 1, "tool": "backup-console-host.ps1", "kind": "audit-export",
        "source": "live", "status": "live", "route": audit_route,
        "from_ms": 0, "to_ms": 4102444800000,
        "bytes": len(audit_bytes), "sha256": audit_sha, "lines": 1,
        "headers": {"x-audit-range": "from=0; to=4102444800000"},
        "acl_secured": True,
    }
    (root / "audit" / "audit-export.meta.json").write_text(json.dumps(audit_meta) + "\n")
    state_blobs = {
        "workspace.json": json.dumps({"id": WSID, "name": "Local"}) + "\n",
        "tokens.json": json.dumps([
            {"id": "t1", "name": "tok-one", "kind": "fleet", "hash": "9" * 64, "owner_hex": WSID},
            {"id": "t2", "name": "tok-two", "kind": "device", "hash": "8" * 64, "owner_hex": WSID,
             "expires_at_ms": PAST_MS},
        ]) + "\n",
        "devices.json": json.dumps([{"id": DEV1, "name": "9vh", "owner": WSID}]) + "\n",
        "codes.json": "[]\n",
        "connections.json": "[]\n",
    }
    exe = root / "console" / "summrise-console.exe"
    if not state_only:
        (root / "console").mkdir(parents=True, exist_ok=True)
        exe.write_bytes(b"MZ-console-live-2.0.50-bytes")
        (root / "console" / "run-console.cmd").write_bytes(RUN_CONSOLE_FIXTURE.read_bytes())
        (root / "console" / "operator.token").write_text("operator-token-KIT-SECRET\n", encoding="utf-8")
        for name, text in state_blobs.items():
            (root / "console" / name).write_text(text, encoding="utf-8")
        (root / "console.sha256").write_text("\n".join(manifest_lines(root / "console", "console")) + "\n")
        exe_sha = sha(exe.read_bytes())
    else:
        exe_sha = expected_sha or "b" * 64
    # state-only snapshot: present allowlist state + sessions/token/audit db/console-token
    snap = root / "snapshot" / "data"
    snap.mkdir(parents=True, exist_ok=True)
    for name, text in state_blobs.items():
        (snap / name).write_text(text, encoding="utf-8")
    (snap / "sessions.json").write_text(json.dumps([{"token_hash": "s" * 64}]) + "\n", encoding="utf-8")
    (snap / "operator.token").write_text("operator-token-KIT-SECRET\n", encoding="utf-8")
    (snap / "audit.db").write_bytes(b"SQLite format 3\x00audit")
    (snap / "console-token.json").write_text('{"id":"x","token":"y"}\n', encoding="utf-8")
    (root / "snapshot.sha256").write_text("\n".join(manifest_lines(snap, "snapshot/data")) + "\n")
    receipt = {
        "tool": "backup-console-host.ps1", "at": "2026-12-16T00:00:00Z",
        "mode": "state-only" if state_only else "full",
        "data_dir": "C:\\SummriseConsole",
        "live_console_sha256": exe_sha, "expected_console_sha256": exe_sha,
        "excluded_seed_files": ["grant.seed"],
        "snapshot_manifest_sha256": sha((root / "snapshot.sha256").read_bytes()),
        "snapshot_files": sorted(p.name for p in snap.iterdir() if p.is_file()),
        "state_files_present": list(REAL_STATE_PRESENT),
        "state_files_absent": list(REAL_STATE_ABSENT),
        "run_console_cmd": {
            "data_dir": "C:\\SummriseConsole",
            "seed_flag": "--grant-key-file",
            "seed_path": "C:\\SummriseConsole\\grant.seed",
            "seed_basename": "grant.seed",
            "operator_token_file": "C:\\SummriseConsole\\operator.token",
            "bind": "0.0.0.0", "port": "7736",
        },
        "audit_export_status": "pre-exported",
        "audit_export_source": "pre-exported",
        "audit_export_path": "audit\\audit-export.jsonl",
        "audit_export_bytes": len(audit_bytes),
        "audit_export_route": audit_route,
        "audit_from_ms": 0,
        "audit_to_ms": 4102444800000,
        "audit_export_sha256": audit_sha,
        "audit_export_lines": 1,
        "audit_export_headers": {"x-audit-range": "from=0; to=4102444800000"},
        "audit_export_meta_path": "audit\\audit-export.meta.json",
        "acl_secured": True,
        "acl_principals": ["SYSTEM", "BUILTIN\\Administrators"],
        "acl_allowed_sids": ["S-1-5-18", "S-1-5-32-544"],
        "acl_icacls_command": 'icacls.exe "<kit>" /inheritance:r /grant:r "SYSTEM:(OI)(CI)F" "BUILTIN\\Administrators:(OI)(CI)F"',
        "acl_icacls": ["kit NT AUTHORITY\\SYSTEM:(OI)(CI)(F)", "kit BUILTIN\\Administrators:(OI)(CI)(F)"],
        "acl_checked_paths": 9,
        "acl_inheritance_protected": True,
    }
    if not state_only:
        receipt["console_manifest_sha256"] = sha((root / "console.sha256").read_bytes())
    (root / "backup.json").write_text(json.dumps(receipt, indent=2) + "\n")
    return exe_sha


class RollbackKitTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-kit-"))
        self.kit = self.tmp / "kit"
        self.exe = self.kit / "console" / "summrise-console.exe"
        self.exe_sha = write_kit(self.kit)
        os.chmod(self.kit / "console" / "operator.token", 0o600)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def verify(self, *extra, kit=None, sha_value=None):
        out = self.tmp / "kit-verify.json"
        proc = run(KIT_VERIFY, "--kit", kit or self.kit,
                   "--expected-console-sha", sha_value or self.exe_sha, "--out", out, *extra)
        return proc, out

    def test_valid_real_layout_kit_passes_without_printing_secrets(self):
        self.assertFalse((self.kit / "console" / "data").exists(), "real layout has no console/data/")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("KIT_OK", proc.stdout)
        doc = json.loads(out.read_text())
        self.assertTrue(doc["ok"])
        self.assertEqual(doc["mode"], "full")
        self.assertTrue(all(c["ok"] for c in doc["checks"]))
        summary = doc["summary"]
        self.assertEqual(summary["console_exe"]["sha256"], self.exe_sha)
        self.assertEqual(summary["data"]["tokens"], 2)
        self.assertEqual(summary["data"]["devices"], 1)
        self.assertEqual(summary["data"]["workspace_epoch"], 1)
        self.assertFalse(summary["data"]["workspace_epoch_present"])
        self.assertEqual(summary["data"]["workspace_policy_effective"], "open")
        self.assertEqual(summary["data"]["workspace_principals"], 1)
        self.assertIn("grant_epoch", summary["data"]["workspace_defaults_applied"])
        self.assertEqual(summary["snapshot_files"], 9)
        self.assertGreater(summary["manifest_entries"], 0)
        checks = {c["name"]: c for c in doc["checks"]}
        self.assertTrue(checks["snapshot_manifest"]["ok"])
        self.assertTrue(checks["manifest"]["ok"])
        self.assertIn("C:\\SummriseConsole", checks["run_console_cmd"]["detail"])
        self.assertIn("--data=C:\\SummriseConsole", checks["run_console_cmd"]["detail"])
        self.assertIn("--grant-key-file -> grant.seed", checks["run_console_cmd"]["detail"])
        self.assertIn("--operator-token-file=operator.token", checks["run_console_cmd"]["detail"])
        self.assertIn("audit/audit-export.jsonl", checks["audit_export"]["detail"])
        self.assertIn("ACL secured", checks["backup_json"]["detail"])
        self.assertTrue(doc["summary"]["audit_export_meta_present"])
        combined = proc.stdout + proc.stderr + out.read_text()
        for secret in ("operator-token-KIT-SECRET", "9" * 64, "8" * 64, "s" * 64):
            self.assertNotIn(secret, combined)

    def test_seed_in_kit_fails(self):
        (self.kit / "snapshot" / "data" / "grant.seed").write_text("seed-SECRET\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("SEED FILE(S) IN KIT", proc.stdout)
        self.assertIn("grant.seed", proc.stdout)
        self.assertNotIn("seed-SECRET", proc.stdout + proc.stderr)
        doc = json.loads(out.read_text())
        seed_check = next(c for c in doc["checks"] if c["name"] == "seed_free")
        self.assertFalse(seed_check["ok"])
        self.assertFalse(next(c for c in doc["checks"] if c["name"] == "snapshot_manifest")["ok"])
        # a copy of the parsed run-console seed basename inside console/ is also caught
        (self.kit / "console" / "grant.seed").write_text("seed2\n")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("console/grant.seed", proc.stdout)

    def test_real_cmd_vars_audit_route_meta_and_acl(self):
        # Real cmd fixture sets DIR=C:\SummriseConsole and EXE=%DIR%\...; %DIR% expands in all flags.
        cmd_path = self.kit / "console" / "run-console.cmd"
        original_cmd = cmd_path.read_text()
        nested = (
            "@echo off\r\nsetlocal\r\nset BASE=C:\\SummriseConsole\r\nset DIR=%BASE%\r\n"
            "set EXE=%DIR%\\summrise-console.exe\r\n\"%EXE%\" ^\r\n"
            "  --operator-token-file %DIR%\\operator.token ^\r\n"
            "  --grant-key-file %DIR%\\grant.seed ^\r\n"
            "  --data %DIR% ^\r\n  --bind 0.0.0.0 ^\r\n  --port 7736\r\n"
        )
        cmd_path.write_text(nested)
        # console.sha256 still matches? The cmd changed, so expected manifest/sha mismatch unless
        # we only assert run_console_cmd; rebuild the manifest/receipt hashes for a clean pass.
        (self.kit / "console.sha256").write_text("\n".join(manifest_lines(self.kit / "console", "console")) + "\n")
        rc = json.loads((self.kit / "backup.json").read_text())
        rc["console_manifest_sha256"] = sha((self.kit / "console.sha256").read_bytes())
        (self.kit / "backup.json").write_text(json.dumps(rc, indent=2) + "\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        doc = json.loads(out.read_text())
        cmd_check = next(c for c in doc["checks"] if c["name"] == "run_console_cmd")
        self.assertIn("--data=C:\\SummriseConsole", cmd_check["detail"])
        self.assertIn("--grant-key-file -> grant.seed", cmd_check["detail"])
        # an unknown %VAR% is a failure, not a literal path
        cmd_path.write_text(original_cmd.replace("--data %DIR%", "--data %MISSING%"))
        (self.kit / "console.sha256").write_text("\n".join(manifest_lines(self.kit / "console", "console")) + "\n")
        rc["console_manifest_sha256"] = sha((self.kit / "console.sha256").read_bytes())
        (self.kit / "backup.json").write_text(json.dumps(rc, indent=2) + "\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        doc = json.loads(out.read_text())
        cmd_check = next(c for c in doc["checks"] if c["name"] == "run_console_cmd")
        self.assertFalse(cmd_check["ok"])
        self.assertIn("unresolved cmd variable", cmd_check["detail"])

        # restore the real cmd and clean manifest/receipt
        cmd_path.write_text(original_cmd)
        (self.kit / "console.sha256").write_text("\n".join(manifest_lines(self.kit / "console", "console")) + "\n")
        rc = json.loads((self.kit / "backup.json").read_text())
        rc["console_manifest_sha256"] = sha((self.kit / "console.sha256").read_bytes())
        (self.kit / "backup.json").write_text(json.dumps(rc, indent=2) + "\n")

        # bare audit route (invalid_range on the console) fails
        bad = dict(rc)
        bad["audit_export_route"] = "/audit/export"
        (self.kit / "backup.json").write_text(json.dumps(bad, indent=2) + "\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("audit_export_route", proc.stdout)
        # meta route mismatch / sha mismatch fails too
        (self.kit / "backup.json").write_text(json.dumps(rc, indent=2) + "\n")
        meta_path = self.kit / "audit" / "audit-export.meta.json"
        orig_meta = meta_path.read_text()
        am = json.loads(orig_meta)
        am["route"] = "/audit/export"
        meta_path.write_text(json.dumps(am))
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("audit-export.meta.json route", proc.stdout)
        am = json.loads(orig_meta)
        am["sha256"] = "0" * 64
        meta_path.write_text(json.dumps(am))
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("audit-export.meta.json sha256", proc.stdout)
        meta_path.write_text(orig_meta)

        # tampered audit export body fails (sha/lines vs receipt/meta)
        audit_path = self.kit / "audit" / "audit-export.jsonl"
        orig_audit = audit_path.read_bytes()
        audit_path.write_bytes(orig_audit + b'{"kind":"tampered"}\n')
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("audit sha256 mismatch", proc.stdout)
        audit_path.write_bytes(orig_audit)

        # ACL receipt must say secured
        bad = dict(rc)
        bad["acl_secured"] = False
        (self.kit / "backup.json").write_text(json.dumps(bad, indent=2) + "\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("acl_secured", proc.stdout)
        (self.kit / "backup.json").write_text(json.dumps(rc, indent=2) + "\n")

    def test_wrong_expected_sha_and_manifest_tampering(self):
        proc = run(KIT_VERIFY, "--kit", self.kit, "--expected-console-sha", "1" * 64)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("console_exe_sha256", proc.stdout)
        self.assertIn("!= expected", proc.stdout)
        # tamper the exe: console manifest must now fail
        self.exe.write_bytes(self.exe.read_bytes() + b"X")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        doc = json.loads(out.read_text())
        self.assertFalse(next(c for c in doc["checks"] if c["name"] == "manifest")["ok"])
        self.assertFalse(next(c for c in doc["checks"] if c["name"] == "console_exe_sha256")["ok"])
        # tamper a snapshot state file: snapshot manifest must fail (and the receipt manifest hash)
        write_kit(self.kit)
        (self.kit / "snapshot" / "data" / "tokens.json").write_text("[]\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("snapshot_manifest", proc.stdout)
        self.assertIn("sha mismatch snapshot/data/tokens.json", proc.stdout)
        # tampering the manifest bytes (append a blank line) also trips the receipt hash check
        with open(self.kit / "snapshot.sha256", "a", encoding="utf-8") as fh:
            fh.write("\n")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("snapshot.sha256 does not match backup.json snapshot_manifest_sha256", proc.stdout)

    def test_missing_or_bad_pieces_fail(self):
        # operator token missing (both console tree and snapshot state)
        (self.kit / "console" / "operator.token").unlink()
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("operator_token", proc.stdout)
        # invalid snapshot state JSON
        (self.kit / "snapshot" / "data" / "tokens.json").write_text("{bad")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("data_json", proc.stdout)
        self.assertIn("tokens.json: invalid JSON", proc.stdout)
        # backup receipt mismatch
        (self.kit / "backup.json").write_text(json.dumps({"mode": "full", "live_console_sha256": "2" * 64}))
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("backup_json", proc.stdout)
        # empty audit export fails
        (self.kit / "audit" / "audit-export.jsonl").write_text("")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("audit export is empty", proc.stdout)
        # absent audit: warning by default, failure with --require-audit
        (self.kit / "audit" / "audit-export.jsonl").unlink()
        proc, _ = self.verify()
        self.assertIn("absent", proc.stdout)
        self.assertEqual(proc.returncode, 1)  # other failures above remain; check the audit row specifically
        proc = run(KIT_VERIFY, "--kit", self.kit, "--expected-console-sha", self.exe_sha, "--require-audit")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("--require-audit", proc.stdout)
        # a non-state file in the snapshot is rejected
        write_kit(self.kit)
        (self.kit / "snapshot" / "data" / "summrise-console.exe").write_bytes(b"exe")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("non-state file(s)", proc.stdout)
        self.assertIn("data_json", proc.stdout)

    def test_state_only_kit_passes_without_console_tree(self):
        state_sha = "b" * 64
        state_kit = self.tmp / "state-only-kit"
        write_kit(state_kit, expected_sha=state_sha, state_only=True)
        self.assertFalse((state_kit / "console").exists())
        self.assertFalse((state_kit / "console.sha256").exists())
        proc, out = self.verify(kit=state_kit, sha_value=state_sha)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("KIT_OK", proc.stdout)
        doc = json.loads(out.read_text())
        self.assertEqual(doc["mode"], "state-only")
        self.assertTrue(all(c["ok"] for c in doc["checks"]))
        checks = {c["name"]: c for c in doc["checks"]}
        self.assertIn("state-only", checks["console_exe_sha256"]["detail"])
        self.assertIn("state-only", checks["manifest"]["detail"])
        self.assertIn("receipt-recorded", checks["run_console_cmd"]["detail"])
        self.assertEqual(doc["summary"]["data"]["tokens"], 2)
        self.assertEqual(doc["summary"]["data"]["workspace_epoch"], 1)
        # a raw flag-map run_console_cmd receipt is accepted as well as the parsed-field shape
        bpath = state_kit / "backup.json"
        original_receipt = bpath.read_text()
        rc = json.loads(original_receipt)
        rc["run_console_cmd"] = {
            "--data": "C:\\SummriseConsole",
            "--grant-key-file": "C:\\SummriseConsole\\grant.seed",
            "--operator-token-file": "C:\\SummriseConsole\\operator.token",
        }
        bpath.write_text(json.dumps(rc))
        proc, _ = self.verify(kit=state_kit, sha_value=state_sha)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        bpath.write_text(original_receipt)
        # wrong expected sha fails against the recorded live sha
        proc, _ = self.verify(kit=state_kit, sha_value="c" * 64)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("recorded live console sha", proc.stdout)
        # tampered snapshot fails
        (state_kit / "snapshot" / "data" / "devices.json").write_text("[]\n")
        proc, _ = self.verify(kit=state_kit, sha_value=state_sha)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("snapshot_manifest", proc.stdout)


LAUNCHER_KEY = "1" * 64
RELEASE_KEY = "2" * 64
DEFAULT_ROLES = ("launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup")
FALLBACK_ROLES = ("launch", "device", "setup", "hub", "broker", "relay")

FAKE_RELEASE = """#!__PY__
import hashlib, json, os, sys

args = sys.argv[1:]
if not args:
    print("fake-summrise-release: missing subcommand", file=sys.stderr)
    sys.exit(2)
sub = args[0]


def opt(name):
    if name not in args:
        print(f"fake-summrise-release: missing {name}", file=sys.stderr)
        sys.exit(2)
    return args[args.index(name) + 1]


def die(msg):
    print("fake-summrise-release: " + msg, file=sys.stderr)
    sys.exit(1)


key = opt("--public-key").lower()
version = opt("--version")
channel = opt("--channel")
launcher = os.environ.get("FAKE_LAUNCHER_PUBKEY", "").lower()
release = os.environ.get("FAKE_RELEASE_PUBKEY", "").lower()
label = "launcher" if key == launcher else ("release" if key == release else "unknown")
if label == "unknown":
    die("unknown public key")
if sub == "verify-artifact":
    art = open(opt("--artifact"), "rb").read()
    sc = json.load(open(opt("--sidecar"), encoding="utf-8"))
    if sc.get("key_label") != label:
        die(f"sidecar signed with {sc.get('key_label')!r} key, not {label}")
    if sc.get("sha256") != hashlib.sha256(art).hexdigest():
        die("artifact sha mismatch")
    if sc.get("version") != version or sc.get("channel") != channel:
        die("sidecar version/channel mismatch")
    if not sc.get("signature"):
        die("missing signature")
    print(f"verified artifact ({label} key)")
    sys.exit(0)
if sub == "verify-document":
    if label != "release":
        die("release document must verify with the release key")
    doc = json.load(open(opt("--document"), encoding="utf-8"))
    if doc.get("version") != version or doc.get("channel") != channel:
        die("document version/channel mismatch")
    if not doc.get("signature") or not doc.get("artifactSignature"):
        die("missing document signatures")
    print("verified release document (release key)")
    sys.exit(0)
die(f"unknown subcommand {sub}")
"""


class SnapshotReceiverTests(unittest.TestCase):
    """Tailnet upload receiver used to move the 9VH snapshot to vm2 (no SSH/Python on 9VH)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-recv-"))
        self.token = "0123456789abcdef0123456789abcdef"
        self.token_file = self.tmp / "upload.token"
        self.token_file.write_text(self.token + "\n")
        os.chmod(self.token_file, 0o600)
        self.dest = self.tmp / "dest"
        self.proc = None
        self.port = None
        self.ready = ""

    def tearDown(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.kill()
            try:
                self.proc.wait(timeout=5)
            except Exception:
                pass
        for stream in (getattr(self.proc, "stdout", None), getattr(self.proc, "stderr", None)):
            try:
                if stream:
                    stream.close()
            except Exception:
                pass
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _readline(self, timeout=8.0):
        ready, _, _ = select.select([self.proc.stdout], [], [], timeout)
        if not ready:
            rc = self.proc.poll()
            err = self.proc.stderr.read() if (rc is not None and self.proc.stderr) else ""
            self.fail(f"receiver produced no line in {timeout}s (rc={rc}): {err}")
        return self.proc.stdout.readline().strip()

    def start(self, *extra, bind="127.0.0.1", token_file=None, dest=None):
        args = [sys.executable, str(RECEIVER), "--bind", bind, "--port", "0",
                "--dest", str(dest or self.dest), "--token-file", str(token_file or self.token_file),
                "--max-seconds", "30", *[str(x) for x in extra]]
        self.proc = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        line = self._readline()
        m = re.match(r"RECEIVER_READY bind=.*:(\d+) ", line)
        if not m:
            err = self.proc.stderr.read() if self.proc.poll() is not None else ""
            self.fail(f"unexpected receiver line: {line!r} {err}")
        self.ready = line
        self.port = int(m.group(1))
        return line

    def request(self, method, path, data=None, token=None, headers=None):
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}/{path.lstrip('/')}", data=data, method=method)
        req.add_header("X-Upload-Token", self.token if token is None else token)
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req, timeout=10) as resp:
                return resp.status, json.loads(resp.read().decode())
        except urllib.error.HTTPError as exc:
            raw = exc.read().decode()
            exc.close()
            try:
                return exc.code, json.loads(raw)
            except Exception:
                return exc.code, {"raw": raw}

    def finish(self):
        code, obj = self.request("POST", "done", data=b"")
        self.assertEqual(code, 200, obj)
        lines = []
        while True:
            line = self._readline()
            if not line:
                break
            lines.append(line)
            if line.startswith("RECEIVER_STOPPED"):
                break
        self.assertTrue(lines and lines[-1].startswith("RECEIVER_STOPPED"), lines)
        rc = self.proc.wait(timeout=10)
        self.assertEqual(rc, 0)
        lines.append(self.proc.stdout.read())
        combined = self.ready + "\n" + "\n".join(lines) + "\n" + self.proc.stderr.read()
        self.assertNotIn(self.token, combined)
        return obj, combined

    def test_authorized_upload_allowlist_and_done(self):
        self.start()
        self.assertEqual(stat.S_IMODE(self.dest.stat().st_mode), 0o700)
        # wrong token is refused and writes nothing
        code, obj = self.request("PUT", "snapshot/data/tokens.json", data=b"[]", token="wrong-token-000000")
        self.assertEqual(code, 403, obj)
        self.assertFalse((self.dest / "snapshot/data/tokens.json").exists())
        # only the snapshot allowlist is writable; no traversal, seed, exe, console tree or audit export
        for rel in ("snapshot/data/grant.seed", "snapshot/data/../workspace.json",
                    "snapshot/data/%2e%2e/workspace.json", "console/run-console.cmd",
                    "snapshot/data/summrise-console.exe", "snapshot/data/unknown.json",
                    "audit/audit-export.jsonl", "snapshot/data/"):
            code, obj = self.request("PUT", rel, data=b"x")
            self.assertEqual(code, 400, (rel, obj))
        self.assertFalse((self.dest / "snapshot/data/grant.seed").exists())
        self.assertFalse((self.dest / "snapshot/workspace.json").exists())
        self.assertFalse((self.dest / "console").exists())
        # read/GET is not a receiver verb
        code, _ = self.request("GET", "snapshot.sha256")
        self.assertEqual(code, 405)
        payload = b"[]\n"
        code, obj = self.request("PUT", "snapshot/data/tokens.json", data=payload)
        self.assertEqual(code, 201, obj)
        self.assertEqual(obj["bytes"], len(payload))
        self.assertEqual(obj["sha256"], sha(payload))
        for name, data in (("audit.db", b"SQLite format 3\x00"), ("audit.db-wal", b"wal"), ("audit.db-shm", b"shm")):
            code, obj = self.request("PUT", f"snapshot/data/{name}", data=data)
            self.assertEqual(code, 201, (name, obj))
        for rel, data in (("snapshot.sha256", b"0" * 64 + b"  snapshot/data/tokens.json\n"),
                          ("backup.json", b"{}\n")):
            code, obj = self.request("PUT", rel, data=data)
            self.assertEqual(code, 201, (rel, obj))
        self.assertEqual(stat.S_IMODE((self.dest / "snapshot/data/tokens.json").stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((self.dest / "snapshot").stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((self.dest / "snapshot/data").stat().st_mode), 0o700)
        self.assertEqual(list(self.dest.rglob("*.part")), [])
        code, _ = self.request("POST", "not-done", data=b"")
        self.assertEqual(code, 404)
        summary, combined = self.finish()
        self.assertTrue(summary["done"])
        self.assertEqual(summary["files"], 6)
        self.assertIn("DONE files=6", combined)
        self.assertIn("tokens.json", combined)

    def test_size_caps_and_config_refusals(self):
        # per-file cap
        self.dest = self.tmp / "caps"
        self.start("--max-file-bytes", "8", "--max-total-bytes", "12")
        code, obj = self.request("PUT", "snapshot/data/tokens.json", data=b"123456789")
        self.assertEqual(code, 413, obj)
        self.assertFalse((self.dest / "snapshot/data/tokens.json").exists())
        code, obj = self.request("PUT", "snapshot/data/tokens.json", data=b"1234567")
        self.assertEqual(code, 201, obj)
        # total cap (7 + 7 > 12)
        code, obj = self.request("PUT", "backup.json", data=b"abcdefg")
        self.assertEqual(code, 413, obj)
        self.assertFalse((self.dest / "backup.json").exists())
        code, obj = self.request("PUT", "snapshot.sha256", data=b"abcd")
        self.assertEqual(code, 201, obj)
        summary, combined = self.finish()
        self.assertEqual(summary["files"], 2)
        self.assertEqual(summary["bytes"], 11)
        # token file must be owner-only and long enough
        loose = self.tmp / "loose.token"
        loose.write_text("0123456789abcdef0123456789abcdef\n")
        os.chmod(loose, 0o644)
        proc = subprocess.run([sys.executable, str(RECEIVER), "--bind", "127.0.0.1", "--port", "0",
                               "--dest", str(self.tmp / "cfg"), "--token-file", str(loose)],
                              capture_output=True, text=True, timeout=10)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("owner-only", proc.stderr)
        short = self.tmp / "short.token"
        short.write_text("short\n")
        os.chmod(short, 0o600)
        proc = subprocess.run([sys.executable, str(RECEIVER), "--bind", "127.0.0.1", "--port", "0",
                               "--dest", str(self.tmp / "cfg2"), "--token-file", str(short)],
                              capture_output=True, text=True, timeout=10)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("at least", proc.stderr)
        # wildcard bind refused before any listener starts
        proc = subprocess.run([sys.executable, str(RECEIVER), "--bind", "0.0.0.0", "--port", "0",
                               "--dest", str(self.tmp / "cfg3"), "--token-file", str(self.token_file)],
                              capture_output=True, text=True, timeout=10)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("wildcard", proc.stderr)

    def test_deadline_stops_receiver(self):
        self.dest = self.tmp / "deadline"
        self.start("--max-seconds", "1")
        lines = []
        while True:
            line = self._readline()
            if not line:
                break
            lines.append(line)
            if line.startswith("RECEIVER_STOPPED"):
                break
        self.assertTrue(lines and lines[-1].startswith("RECEIVER_STOPPED"), lines)
        self.assertEqual(self.proc.wait(timeout=10), 0)
        self.assertIn("deadline reached", self.proc.stderr.read())


def write_candidate(root: Path, version="2.1.0", channel="canary", roles=DEFAULT_ROLES):
    """Write a fixture candidate with canonical sidecar names and per-role key labels."""
    root.mkdir(parents=True, exist_ok=True)
    import importlib.util
    spec = importlib.util.spec_from_file_location("candidate_check", str(CANDIDATE))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    names = mod.expected_assets(list(roles), version, channel)
    rel_name = f"release-{version}-{channel}.json"
    role_by_artifact = {}
    for role in roles:
        art, side = mod.role_assets(role, version, channel)
        role_by_artifact[art] = (role, side)
    blobs = {}
    for name in names:
        if name.endswith(".sidecar.json") or name in ("SHA256SUMS", "READY") or name == rel_name:
            continue
        if name == "inventory.json":
            content = json.dumps({"version": version, "channel": channel, "assets": names}) + "\n"
        else:
            content = f"payload {name}\n"
        blobs[name] = content.encode()
    # release document + inventory hashes/signatures (release key inside the document)
    dev_name = f"summrise-device-{version}-{channel}.exe"
    blobs[rel_name] = (json.dumps({
        "version": version, "channel": channel, "sha256": sha(blobs[dev_name]),
        "artifactUrl": f"https://console.saisi.online/installers/releases/v{version}/{channel}/{dev_name}",
        "minVersion": "2.0.50", "issuedAtMs": 1700000000000,
        "artifactSignature": "test-artifact-signature", "signature": "test-release-signature",
    }) + "\n").encode()
    # sidecars: canonical name; Windows roles -> launcher key, Linux roles + release doc/inventory -> release key
    for side in [n for n in names if n.endswith(".sidecar.json")]:
        if side == mod.sidecar_name(rel_name):
            art, key = rel_name, "release"
        elif side == mod.sidecar_name("inventory.json"):
            art, key = "inventory.json", "release"
        else:
            art = next((a for a, (r, s) in role_by_artifact.items() if s == side), None)
            assert art is not None, side
            key = mod.role_key(role_by_artifact[art][0])
        blobs[side] = (json.dumps({
            "version": version, "channel": channel, "sha256": sha(blobs[art]),
            "signature": f"test-signature-{key}", "key_label": key,
        }) + "\n").encode()
    lines = []
    for name in names:
        if name in ("SHA256SUMS", "READY"):
            continue
        (root / name).write_bytes(blobs[name])
        lines.append(f"{sha(blobs[name])}  {name}")
    (root / "SHA256SUMS").write_text("\n".join(lines) + "\n")
    (root / "READY").write_text(f"READY {version} {channel}\n")
    return root


class CandidateCheckTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-candidate-"))
        self.cand = write_candidate(self.tmp / "candidate")
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        self.fake = self.bin / "summrise-release"
        self.fake.write_text(FAKE_RELEASE.replace("__PY__", sys.executable))
        self.fake.chmod(0o755)
        self.env = dict(os.environ, FAKE_LAUNCHER_PUBKEY=LAUNCHER_KEY, FAKE_RELEASE_PUBKEY=RELEASE_KEY)
        self.pointer = self.tmp / "pointer.json"
        self.pointer.write_text(json.dumps({"version": "2.0.50", "sha256": "0" * 64}) + "\n")
        self.pointer_sha = sha(self.pointer.read_bytes())

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def check_cand(self, cand=None, *extra, roles=None, pointer=True, keys=True,
                   skip_signature=False, launcher_key=LAUNCHER_KEY, release_key=RELEASE_KEY,
                   release_cmd="fake", env=None, out=None):
        cand = self.cand if cand is None else cand
        args = ["--candidate-dir", str(cand), "--version", "2.1.0"]
        if pointer:
            args += ["--pointer-file", str(self.pointer)]
        if roles:
            args += ["--expected-roles", ",".join(roles) if isinstance(roles, (list, tuple)) else roles]
        if keys:
            if launcher_key is not None:
                args += ["--launcher-public-key", launcher_key]
            if release_key is not None:
                args += ["--release-public-key", release_key]
        if release_cmd == "fake":
            args += ["--release-cmd", str(self.fake)]
        elif release_cmd:
            args += ["--release-cmd", str(release_cmd)]
        if skip_signature:
            args += ["--skip-signature-check"]
        args += [str(x) for x in extra]
        if out is not None:
            args += ["--out", str(out)]
        return run(CANDIDATE, *args, env=self.env if env is None else env)

    def check(self, *extra):
        out = self.tmp / "candidate-check.json"
        proc = self.check_cand(self.cand, *extra, out=out)
        return proc, out

    def test_valid_22_asset_candidate_with_pointer_still_previous(self):
        proc, out = self.check("--previous-pointer-sha", self.pointer_sha)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("CANDIDATE_OK 22 assets", proc.stdout)
        self.assertIn("8 roles", proc.stdout)
        self.assertIn("signatures verified", proc.stdout)
        doc = json.loads(out.read_text())
        self.assertTrue(doc["ok"])
        self.assertTrue(all(c["ok"] for c in doc["checks"]))
        self.assertEqual(len(doc["expected_assets"]), 22)
        self.assertEqual(doc["summary"]["asset_count"], 22)
        self.assertEqual(doc["summary"]["pointer"]["version"], "2.0.50")
        self.assertEqual(doc["summary"]["pointer"]["sha256"], self.pointer_sha)
        self.assertEqual(doc["summary"]["fallback_roles"], "launch,device,setup,hub,broker,relay")
        self.assertEqual(doc["summary"]["signature_check"], "verified")

    def test_fallback_6_roles_18_assets(self):
        fallback = list(FALLBACK_ROLES)
        cand = write_candidate(self.tmp / "candidate-fallback", roles=fallback)
        out = self.tmp / "fallback.json"
        proc = self.check_cand(cand, "--expected-count", "18", roles=fallback, out=out)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("CANDIDATE_OK 18 assets", proc.stdout)
        self.assertIn("6 roles", proc.stdout)
        doc = json.loads(out.read_text())
        self.assertEqual(len(doc["expected_assets"]), 18)
        self.assertEqual(doc["roles"], fallback)
        self.assertIn("SummriseSetup-2.1.0-canary.sidecar.json", doc["expected_assets"])
        self.assertIn("summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json", doc["expected_assets"])
        for absent in ("helper", "desktop"):
            self.assertFalse(any(absent in n for n in doc["expected_assets"]), absent)
        # the default 8-role shape does not silently pass a 6-role fallback bundle
        proc = self.check_cand(cand, out=self.tmp / "fallback-as-default.json")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("asset_set", proc.stdout)

    def test_canonical_sidecar_names(self):
        proc, out = self.check()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        names = json.loads(out.read_text())["expected_assets"]
        for name in ("summrise-launch-2.1.0-canary.sidecar.json",
                     "SummriseSetup-2.1.0-canary.sidecar.json",
                     "SummriseDesktop-2.1.0-canary.sidecar.json",
                     "summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json",
                     "release-2.1.0-canary.sidecar.json",
                     "inventory.sidecar.json"):
            self.assertIn(name, names)
        for old in ("summrise-launch-2.1.0-canary.exe.sidecar.json",
                    "SummriseSetup-2.1.0-canary.exe.sidecar.json",
                    "SummriseDesktop-2.1.0-canary.zip.sidecar.json",
                    "release-2.1.0-canary.json.sidecar.json",
                    "inventory.json.sidecar.json"):
            self.assertNotIn(old, names)
        for legacy in ("SummriseSetup-2.1.0-canary.exe.sidecar.json",
                       "release-2.1.0-canary.json.sidecar.json",
                       "inventory.json.sidecar.json"):
            p = self.cand / legacy
            p.write_text("{}\n")
            proc, _ = self.check()
            self.assertEqual(proc.returncode, 1, legacy)
            self.assertIn("canonical_sidecar_names", proc.stdout)
            p.unlink()

    def test_missing_asset_and_console_or_shell_assets_fail(self):
        (self.cand / "SummriseDesktop-2.1.0-canary.sidecar.json").unlink()
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("asset_set", proc.stdout)
        self.assertIn("SummriseDesktop-2.1.0-canary.sidecar.json", proc.stdout)
        (self.cand / "summrise-console-2.1.0-canary.exe").write_bytes(b"console")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("no_console_or_shell", proc.stdout)
        (self.cand / "summrise-console-2.1.0-canary.exe").unlink()
        (self.cand / "summrise-shell-2.1.0-canary.exe").write_bytes(b"shell")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("summrise-shell", proc.stdout)

    def test_hash_and_release_and_pointer_failures(self):
        # tamper a payload after SHA256SUMS: sums, release doc and sidecar signature fail
        dev = self.cand / "summrise-device-2.1.0-canary.exe"
        orig = dev.read_bytes()
        dev.write_bytes(orig + b"tampered")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sha256sums", proc.stdout)
        self.assertIn("release_json", proc.stdout)
        self.assertIn("sidecar_signatures", proc.stdout)
        dev.write_bytes(orig)
        # pointer already candidate
        self.pointer.write_text(json.dumps({"version": "2.1.0"}) + "\n")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("candidate-before-pointer violated", proc.stdout)
        # pointer unexpected version
        self.pointer.write_text(json.dumps({"version": "2.0.49"}) + "\n")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("neither previous", proc.stdout)
        # previous sha mismatch
        self.pointer.write_text(json.dumps({"version": "2.0.50"}) + "\n")
        proc, _ = self.check("--previous-pointer-sha", "f" * 64)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("pointer sha", proc.stdout)

    def test_ready_inventory_and_sidecar_checks(self):
        (self.cand / "READY").write_text("")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("READY missing or empty", proc.stdout)
        (self.cand / "READY").write_text("READY\n")
        (self.cand / "inventory.json").write_text("{bad")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("inventory.json invalid", proc.stdout)
        write_candidate(self.cand)
        hub_side = self.cand / "summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json"
        hub_side.write_text(json.dumps({"version": "2.0.0", "channel": "canary"}))
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sidecars", proc.stdout)
        proc = self.check_cand(self.cand, "--expected-count", "21")
        self.assertEqual(proc.returncode, 2)

    def test_signature_keys_by_role(self):
        proc, out = self.check()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        doc = json.loads(out.read_text())
        policy = doc["summary"]["signature_policy"]
        self.assertEqual(policy["launcher_roles"], ["launch", "device", "helper", "desktop", "setup"])
        self.assertEqual(policy["release_roles"], ["hub", "broker", "relay"])
        self.assertEqual(policy["release_doc_and_inventory"], "release")
        self.assertEqual(policy["launcher_public_key"], LAUNCHER_KEY)
        self.assertEqual(policy["release_public_key"], RELEASE_KEY)
        self.assertIn("verify-artifact", policy["sidecar_invocation"])
        self.assertIn("verify-document", policy["document_invocation"])
        checks = {c["name"]: c for c in doc["checks"]}
        self.assertTrue(checks["sidecar_signatures"]["ok"])
        self.assertTrue(checks["release_doc_signatures"]["ok"])
        self.assertIn("launcher key", checks["sidecar_signatures"]["detail"])
        self.assertIn("release key", checks["sidecar_signatures"]["detail"])

    def test_wrong_signing_key_fails_sidecar_signatures(self):
        def relabel(name, label):
            p = self.cand / name
            doc = json.loads(p.read_text())
            doc["key_label"] = label
            p.write_text(json.dumps(doc))

        relabel("summrise-launch-2.1.0-canary.sidecar.json", "release")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sidecar_signatures", proc.stdout)
        self.assertIn("launcher key", proc.stdout)
        write_candidate(self.cand)

        relabel("summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json", "launcher")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sidecar_signatures", proc.stdout)
        self.assertIn("release key", proc.stdout)
        write_candidate(self.cand)

        relabel("release-2.1.0-canary.sidecar.json", "launcher")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("release document", proc.stdout)
        write_candidate(self.cand)

        relabel("inventory.sidecar.json", "launcher")
        proc, _ = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("inventory", proc.stdout)
        write_candidate(self.cand)

        # swapped public-key flags fail both artifact and document checks
        proc = self.check_cand(launcher_key=RELEASE_KEY, release_key=LAUNCHER_KEY)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sidecar_signatures", proc.stdout)
        self.assertIn("release_doc_signatures", proc.stdout)

    def test_release_document_signature_failure(self):
        rel = self.cand / "release-2.1.0-canary.json"
        doc = json.loads(rel.read_text())
        doc["signature"] = ""
        rel.write_text(json.dumps(doc))
        proc, out = self.check()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("release_doc_signatures", proc.stdout)
        self.assertIn("verify-document failed", proc.stdout)
        checks = {c["name"]: c for c in json.loads(out.read_text())["checks"]}
        self.assertFalse(checks["release_doc_signatures"]["ok"])
        # the release document sidecar hash now also disagrees with the tampered document
        self.assertFalse(checks["sidecar_signatures"]["ok"])

    def test_skip_pointer_check_is_marked(self):
        proc = self.check_cand(self.cand, "--skip-pointer-check", pointer=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("SKIPPED by --skip-pointer-check", proc.stdout)
        self.assertNotIn("SKIPPED by --skip-signature-check", proc.stdout)

    def test_skip_signature_check_is_marked(self):
        out = self.tmp / "skip-sig.json"
        proc = self.check_cand(self.cand, skip_signature=True, keys=False, out=out)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("SKIPPED by --skip-signature-check", proc.stdout)
        self.assertIn("signatures skipped", proc.stdout)
        doc = json.loads(out.read_text())
        self.assertEqual(doc["summary"]["signature_check"], "skipped")
        checks = {c["name"]: c for c in doc["checks"]}
        for name in ("sidecar_signatures", "release_doc_signatures"):
            self.assertTrue(checks[name]["ok"])
            self.assertIn("SKIPPED", checks[name]["detail"])
        # structural sidecar checks still run when signatures are skipped
        (self.cand / "summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json").write_text(
            json.dumps({"version": "2.0.0", "channel": "canary"}))
        proc = self.check_cand(self.cand, skip_signature=True, keys=False)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sidecars", proc.stdout)

    def test_missing_keys_and_bad_release_cmd_are_usage_errors(self):
        proc = self.check_cand(keys=False)
        self.assertEqual(proc.returncode, 2)
        msg = proc.stdout + proc.stderr
        self.assertIn("--launcher-public-key", msg)
        self.assertIn("--release-public-key", msg)
        proc = self.check_cand(release_key=None)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("--release-public-key", proc.stdout + proc.stderr)
        proc = self.check_cand(launcher_key="f" * 63)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("64 hex", proc.stdout + proc.stderr)
        proc = self.check_cand(release_key="0" * 63)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("64 hex", proc.stdout + proc.stderr)
        # default summrise-release not found on an empty PATH
        proc = self.check_cand(release_cmd=False, env=dict(self.env, PATH="/nonexistent"))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("not found on PATH", proc.stdout + proc.stderr)
        proc = self.check_cand(release_cmd=str(self.tmp / "missing-release"))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("not an executable file", proc.stdout + proc.stderr)
        not_exec = self.tmp / "not-executable-release"
        not_exec.write_text("#!/bin/sh\nexit 0\n")
        not_exec.chmod(0o644)
        proc = self.check_cand(release_cmd=str(not_exec))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("not an executable file", proc.stdout + proc.stderr)




# ---------------------------------------------------------------------------
# hub-state.py (backup / verify / restore of control/workspace/role/refresh/certs)
# ---------------------------------------------------------------------------
def make_hub_state(base: Path, epoch: int = 1, cert_age_h: float = 1.0):
    """Create a realistic /var/lib/summrise-hub layout for hub-state tests."""
    hub = base / "hub"
    for d in (hub / "control", hub / "secrets", hub / "mesh", hub / "workspace" / "notes",
              hub / "import", hub / "evidence"):
        d.mkdir(parents=True, exist_ok=True)
    os.chmod(hub, 0o700)
    for d in (hub / "control", hub / "secrets", hub / "mesh", hub / "workspace", hub / "import", hub / "evidence"):
        os.chmod(d, 0o700)
    ws = {"id": "ws-hubstate", "name": "Fixture", "grant_epoch": epoch, "hub": "f" * 64,
          "tokens": [], "service_grants": [], "shares": [], "mesh": {"broker": "https://100.85.163.159:8443", "pins": ["a" * 64]}}
    (hub / "control" / "workspace.json").write_text(json.dumps(ws, indent=2) + "\n")
    (hub / "control" / "tokens.json").write_text(json.dumps([{"id": "t1", "hash": "h" * 64}]) + "\n")
    (hub / "control" / "devices.json").write_text(json.dumps([{"id": "d1"}]) + "\n")
    (hub / "control" / "codes.json").write_text("[]\n")
    (hub / "control" / "connections.json").write_text("[]\n")
    (hub / "control" / "control.lock").write_text("1234\n")
    for name in ("workspace.json", "tokens.json", "devices.json", "codes.json", "connections.json", "control.lock"):
        os.chmod(hub / "control" / name, 0o600)
    seed = hub / "secrets" / f"epoch-{epoch}.seed"
    seed.write_text("subkey-seed-material-SECRET\n"); os.chmod(seed, 0o600)
    cert = {"epoch": epoch, "public_key": "e" * 64,
            "issued_at_ms": int(time.time() * 1000) - int(cert_age_h * 3600_000), "signature": "f" * 128}
    cert_path = hub / "secrets" / f"epoch-{epoch}.cert.json"
    cert_path.write_text(json.dumps(cert) + "\n"); os.chmod(cert_path, 0o600)
    (hub / "secrets" / "root.pub").write_text("c" * 64 + "\n"); os.chmod(hub / "secrets" / "root.pub", 0o600)
    (hub / "secrets" / "operator.token").write_text("operator-token-SECRET\n"); os.chmod(hub / "secrets" / "operator.token", 0o600)
    (hub / "identity.key").write_text("d" * 64 + "\n"); os.chmod(hub / "identity.key", 0o600)
    (hub / "entry-sessions.json").write_text(json.dumps({"schema": "entry.sessions.v1", "rows": [{"hash": "s" * 64}]}) + "\n")
    os.chmod(hub / "entry-sessions.json", 0o600)
    (hub / "events.jsonl").write_text('{"type":"hub.start"}\n'); os.chmod(hub / "events.jsonl", 0o600)
    (hub / "state.json").write_text('{"version":1}\n'); os.chmod(hub / "state.json", 0o600)
    (hub / "mesh" / "broker.key").write_text("broker-key-material\n"); os.chmod(hub / "mesh" / "broker.key", 0o600)
    (hub / "workspace" / "notes" / "hello.txt").write_text("hub workspace file\n"); os.chmod(hub / "workspace" / "notes" / "hello.txt", 0o640)
    (hub / "import" / "console-snapshot.json").write_text("{}\n")
    (hub / "evidence" / "install.json").write_text("{}\n")
    (hub / "mystery.txt").write_text("unmanaged root file\n")
    role = {"role": "hub",
            "entry": {"bind": "127.0.0.1:7736", "allowed_hosts": ["console.saisi.online"], "trusted_proxy": "127.0.0.1"},
            "control": {"store_dir": "control", "subkey_key_file": f"secrets/epoch-{epoch}.seed",
                        "subkey_certificate_file": f"secrets/epoch-{epoch}.cert.json",
                        "root_public_key_file": "secrets/root.pub", "min_epoch": epoch}}
    (hub / "role.json").write_text(json.dumps(role, indent=2) + "\n"); os.chmod(hub / "role.json", 0o600)
    return hub


def refresh_doc(**row_overrides):
    """A valid C5c-1 control/refresh.json document (one hash-only row)."""
    row = {"refresh_hash": hashlib.sha256(b"browser-refresh-credential").hexdigest(),
           "principal_id": "a1" * 16, "workspace": "b2" * 16, "role": "admin",
           "created_at_ms": 1_700_000_000_000,
           "expires_at_ms": 1_700_000_000_000 + 30 * 24 * 60 * 60 * 1000}
    row.update(row_overrides)
    return {"schema": "control.refresh.v1", "rows": [row]}


def write_refresh(hub: Path, doc: dict, mode: int = 0o600) -> Path:
    path = hub / "control" / "refresh.json"
    path.write_text(json.dumps(doc) + "\n", encoding="utf-8")
    os.chmod(path, mode)
    return path


class HubStateTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-hubstate-"))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def backup(self, hub, kit, *extra):
        return run(HUB_STATE, "backup", "--hub-data", hub, "--kit", kit, *extra)

    def verify(self, kit, *extra):
        return run(HUB_STATE, "verify", "--kit", kit, *extra)

    def restore(self, kit, dest, *extra):
        return run(HUB_STATE, "restore", "--kit", kit, "--hub-data", dest, *extra)

    def test_backup_verify_restore_roundtrip(self):
        hub = make_hub_state(self.tmp)
        kit = self.tmp / "kit"
        report = self.tmp / "backup-report.json"
        proc = self.backup(hub, kit, "--out", report)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("BACKUP_OK", proc.stdout)
        self.assertIn("grant_epoch=1", proc.stdout)
        self.assertIn("refresh_store=True", proc.stdout)
        self.assertEqual(stat.S_IMODE(kit.stat().st_mode), 0o700)
        manifest = json.loads((kit / "manifest.json").read_text())
        self.assertEqual(manifest["schema"], "hub-state.v1")
        paths = {e["path"] for e in manifest["files"]}
        for expected in ("role.json", "identity.key", "entry-sessions.json", "events.jsonl", "state.json",
                         "control/workspace.json", "control/tokens.json", "secrets/epoch-1.seed",
                         "secrets/epoch-1.cert.json", "secrets/root.pub", "secrets/operator.token",
                         "mesh/broker.key", "workspace/notes/hello.txt"):
            self.assertIn(expected, paths)
        self.assertNotIn("control/control.lock", paths)
        self.assertFalse(any(p.startswith(("import/", "evidence/")) for p in paths))
        self.assertIn("mystery.txt", manifest["excluded_unknown"])
        # no secret value in the manifest or output
        blob = (kit / "manifest.json").read_text() + proc.stdout + proc.stderr
        for secret in ("subkey-seed-material-SECRET", "operator-token-SECRET", "broker-key-material", "d" * 64):
            self.assertNotIn(secret, blob)
        # every kit file is 0600 and only managed paths exist
        for p in kit.rglob("*"):
            if p.is_file():
                self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600, str(p))
        self.assertEqual(stat.S_IMODE((kit / "secrets").stat().st_mode), 0o700)

        proc = self.verify(kit, "--out", str(self.tmp / "verify-report.json"))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("VERIFY_OK", proc.stdout)
        self.assertIn("cert_epoch=1", proc.stdout)

        dest = self.tmp / "restored"
        proc = self.restore(kit, dest)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("RESTORE_DRY_RUN", proc.stdout)
        self.assertFalse(dest.exists(), "dry-run created the destination")
        proc = self.restore(kit, dest, "--apply")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("RESTORE_OK", proc.stdout)
        for rel in paths:
            self.assertEqual((kit / rel).read_bytes(), (dest / rel).read_bytes(), rel)
        self.assertEqual(stat.S_IMODE((dest / "secrets" / "epoch-1.seed").stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((dest / "secrets" / "root.pub").stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((dest / "role.json").stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((dest / "workspace" / "notes" / "hello.txt").stat().st_mode), 0o640)
        self.assertFalse((dest / "import").exists())
        self.assertFalse((dest / "mystery.txt").exists())
        self.assertFalse((dest / "control" / "control.lock").exists())
        # restored tree passes verify as a kit-independent state check
        proc = self.verify(kit)
        self.assertEqual(proc.returncode, 0)

    def test_atomic_write_bak_files_are_preserved_and_unknown_bak_still_refused(self):
        hub = make_hub_state(self.tmp)
        for name, text in (("devices.json.bak", '[{"id":"d0"}]\n'),
                           ("tokens.json.bak", "[]\n")):
            path = hub / "control" / name
            path.write_text(text)
            os.chmod(path, 0o600)
        kit = self.tmp / "kit-bak"
        proc = self.backup(hub, kit)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        manifest = json.loads((kit / "manifest.json").read_text())
        paths = {e["path"] for e in manifest["files"]}
        self.assertIn("control/devices.json.bak", paths)
        self.assertIn("control/tokens.json.bak", paths)
        self.assertIn("control/devices.json", paths)
        proc = self.verify(kit)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        dest = self.tmp / "restored-bak"
        proc = self.restore(kit, dest, "--apply")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        for name in ("devices.json.bak", "tokens.json.bak"):
            self.assertEqual((kit / "control" / name).read_bytes(),
                             (dest / "control" / name).read_bytes(), name)

        # A .bak whose base name is not managed state is still an unknown file, not a silent drop.
        (hub / "control" / "mystery.json.bak").write_text("{}\n")
        proc = self.backup(hub, self.tmp / "kit-unknown-bak")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("unrecognized control-store file", proc.stderr)
        self.assertIn("mystery.json.bak", proc.stderr)

    def test_backup_refuses_live_hub_root_seed_and_unknown_custody(self):
        hub = make_hub_state(self.tmp)
        kit = self.tmp / "kit"
        lock = open(hub / "control" / "control.lock", "r+b")
        try:
            fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            proc = self.backup(hub, kit)
            self.assertEqual(proc.returncode, 1)
            self.assertIn("hub is running (control.lock is held)", proc.stderr)
            self.assertFalse(kit.exists())
        finally:
            fcntl.flock(lock.fileno(), fcntl.LOCK_UN)
            lock.close()
        # root seed anywhere under the hub data is a custody stop
        (hub / "grant.seed").write_text("root-seed-SECRET\n")
        proc = self.backup(hub, kit)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("root/foreign seed material", proc.stderr)
        self.assertNotIn("root-seed-SECRET", proc.stdout + proc.stderr)
        (hub / "grant.seed").unlink()
        # unknown file under secrets/ or control/ is a stop, not a silent drop
        (hub / "secrets" / "mystery.txt").write_text("x\n")
        proc = self.backup(hub, kit)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("unrecognized file under secrets/", proc.stderr)
        (hub / "secrets" / "mystery.txt").unlink()
        (hub / "control" / "mystery.json").write_text("{}\n")
        proc = self.backup(hub, kit)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("unrecognized control-store file", proc.stderr)
        (hub / "control" / "mystery.json").unlink()
        # existing non-empty kit dir is never overwritten
        kit.mkdir(); (kit / "keep").write_text("x")
        proc = self.backup(hub, kit)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("not empty", proc.stderr)

    def test_restore_refuses_nonempty_and_archives_with_force(self):
        hub = make_hub_state(self.tmp)
        kit = self.tmp / "kit"
        self.assertEqual(self.backup(hub, kit).returncode, 0)
        dest = self.tmp / "restored"
        (dest / "control").mkdir(parents=True)
        (dest / "role.json").write_text('{"old":"role"}\n')
        (dest / "control" / "workspace.json").write_text('{"old":"workspace"}\n')
        os.chmod(dest / "role.json", 0o600); os.chmod(dest / "control" / "workspace.json", 0o600)
        proc = self.restore(kit, dest, "--apply")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("destination already holds hub state", proc.stderr)
        self.assertEqual((dest / "role.json").read_text(), '{"old":"role"}\n')
        proc = self.restore(kit, dest, "--apply", "--force")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("RESTORE_OK", proc.stdout)
        archives = list(self.tmp.glob("restored.pre-restore-*"))
        self.assertEqual(len(archives), 1, archives)
        self.assertEqual(stat.S_IMODE(archives[0].stat().st_mode), 0o700)
        self.assertEqual((archives[0] / "role.json").read_text(), '{"old":"role"}\n')
        self.assertEqual((archives[0] / "control" / "workspace.json").read_text(), '{"old":"workspace"}\n')
        self.assertIn('"grant_epoch": 1', (dest / "control" / "workspace.json").read_text())
        # a dry-run with --force plans the archive without writing anything
        dest2 = self.tmp / "planned"
        (dest2).mkdir()
        (dest2 / "role.json").write_text("{}\n")
        proc = self.restore(kit, dest2, "--force")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("RESTORE_DRY_RUN", proc.stdout)
        self.assertIn("would archive", proc.stdout)
        self.assertEqual((dest2 / "role.json").read_text(), "{}\n")

    def test_tampered_kit_and_stale_certificate(self):
        hub = make_hub_state(self.tmp, cert_age_h=8 * 24 + 1)
        kit = self.tmp / "stale-kit"
        proc = self.backup(hub, kit)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("MAX_SUBKEY_CERT_AGE_MS", proc.stderr)
        self.assertFalse(kit.exists())
        proc = self.backup(hub, kit, "--allow-stale-cert")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("WARNING certificate", proc.stderr)
        proc = self.verify(kit)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("MAX_SUBKEY_CERT_AGE_MS", proc.stderr)
        proc = self.verify(kit, "--allow-stale-cert")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("WARNING certificate", proc.stderr)
        # tampered file hash
        bad = self.tmp / "tamper-kit"
        hub2 = make_hub_state(self.tmp / "b")
        self.assertEqual(self.backup(hub2, bad).returncode, 0)
        tampered = bytearray((bad / "control" / "tokens.json").read_bytes())
        tampered[0] = ord(" ") if tampered[0] != ord(" ") else ord("[")
        (bad / "control" / "tokens.json").write_bytes(bytes(tampered))
        proc = self.verify(bad)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("sha256 mismatch", proc.stderr)
        # unlisted extra file
        bad2 = self.tmp / "extra-kit"
        self.assertEqual(self.backup(hub2, bad2).returncode, 0)
        (bad2 / "extra.txt").write_text("x")
        proc = self.verify(bad2)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("unlisted files", proc.stderr)
        # loosened kit mode
        bad3 = self.tmp / "mode-kit"
        self.assertEqual(self.backup(hub2, bad3).returncode, 0)
        os.chmod(bad3 / "role.json", 0o644)
        proc = self.verify(bad3)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("expected 0600", proc.stderr)
        # restore refuses a tampered kit before writing anything
        dest = self.tmp / "restore-tampered"
        proc = self.restore(bad, dest, "--apply")
        self.assertEqual(proc.returncode, 1)
        self.assertFalse(dest.exists())
        # cert epoch not matching workspace grant_epoch
        hub3 = make_hub_state(self.tmp / "c", epoch=1)
        cert = json.loads((hub3 / "secrets" / "epoch-1.cert.json").read_text())
        cert["epoch"] = 2
        (hub3 / "secrets" / "epoch-1.cert.json").write_text(json.dumps(cert) + "\n")
        proc = self.backup(hub3, self.tmp / "epoch-kit")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("epoch 2 != workspace grant_epoch 1", proc.stderr)
        # restore into a symlinked data dir is refused before writes
        target = self.tmp / "real-data"; target.mkdir()
        link = self.tmp / "link-data"; link.symlink_to(target)
        proc = self.restore(bad2, link, "--apply")
        self.assertEqual(proc.returncode, 1)

    def test_refresh_store_backup_verify_restore_signed_in(self):
        hub = make_hub_state(self.tmp)
        refresh = write_refresh(hub, refresh_doc())
        (hub / "control" / "login.code").write_text("login-code-SECRET-value\n", encoding="utf-8")
        os.chmod(hub / "control" / "login.code", 0o600)
        kit = self.tmp / "kit"
        proc = self.backup(hub, kit, "--out", str(self.tmp / "backup-report.json"))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("BACKUP_OK", proc.stdout)
        self.assertIn("control_refresh_rows=1", proc.stdout)
        self.assertIn("transient skipped: login.code", proc.stdout)
        manifest = json.loads((kit / "manifest.json").read_text())
        paths = {e["path"] for e in manifest["files"]}
        self.assertIn("control/refresh.json", paths)
        self.assertNotIn("control/login.code", paths)
        self.assertNotIn("control/control.lock", paths)
        self.assertEqual(manifest["state"]["control"]["refresh"], {"schema": "control.refresh.v1", "rows": 1})
        self.assertEqual(manifest["state"]["control"]["transient"], ["login.code"])
        blob = (kit / "manifest.json").read_text() + proc.stdout + proc.stderr
        self.assertNotIn(refresh_doc()["rows"][0]["refresh_hash"], blob)
        self.assertNotIn("login-code-SECRET-value", blob)
        self.assertNotIn("browser-refresh-credential", blob)
        self.assertEqual(stat.S_IMODE((kit / "control" / "refresh.json").stat().st_mode), 0o600)
        self.assertFalse((kit / "control" / "login.code").exists())
        proc = self.verify(kit)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("VERIFY_OK", proc.stdout)
        self.assertIn("control_refresh_rows=1", proc.stdout)
        # round-trip: refresh.json restored byte-identical 0600; login.code is never restored
        dest = self.tmp / "restored"
        proc = self.restore(kit, dest, "--apply")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("RESTORE_OK", proc.stdout)
        self.assertIn("control/login.code is transient", proc.stdout)
        self.assertIn("--login-link", proc.stdout)
        self.assertEqual((dest / "control" / "refresh.json").read_bytes(), refresh.read_bytes())
        self.assertEqual(stat.S_IMODE((dest / "control" / "refresh.json").stat().st_mode), 0o600)
        self.assertFalse((dest / "control" / "login.code").exists())
        # restoring over a destination that still holds a transient login.code archives it (never restores it)
        dest2 = self.tmp / "restored-with-login"
        (dest2 / "control").mkdir(parents=True)
        (dest2 / "role.json").write_text("{}\n")
        (dest2 / "control" / "login.code").write_text("stale-login-code-SECRET\n")
        proc = self.restore(kit, dest2, "--apply", "--force")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertFalse((dest2 / "control" / "login.code").exists())
        archives = list(self.tmp.glob("restored-with-login.pre-restore-*"))
        self.assertEqual(len(archives), 1, archives)
        self.assertTrue((archives[0] / "control" / "login.code").exists())
        self.assertNotIn("stale-login-code-SECRET", proc.stdout + proc.stderr)

    def test_refresh_store_shape_mode_and_transient_are_strict(self):
        hub = make_hub_state(self.tmp)
        base = refresh_doc()
        row = base["rows"][0]
        cases = [
            ("plaintext field", {"schema": "control.refresh.v1", "rows": [dict(row, refresh="refresh-SECRET-plaintext")]},
             0o600, "keys must be exactly", "refresh-SECRET-plaintext"),
            ("extra top key", {"schema": "control.refresh.v1", "rows": [row], "tokens": []}, 0o600, "keys must be exactly schema+rows", None),
            ("wrong schema", {"schema": "control.refresh.v2", "rows": [row]}, 0o600, "schema", None),
            ("plaintext hash", {"schema": "control.refresh.v1", "rows": [dict(row, refresh_hash="refresh-SECRET-token")]},
             0o600, "refresh_hash is not sha256 hex", "refresh-SECRET-token"),
            ("bad role", {"schema": "control.refresh.v1", "rows": [dict(row, role="owner")]}, 0o600, "role 'owner'", None),
            ("bad principal", {"schema": "control.refresh.v1", "rows": [dict(row, principal_id="NOT-HEX")]},
             0o600, "principal_id is not 32 lowercase hex", None),
            ("empty window", {"schema": "control.refresh.v1", "rows": [dict(row, expires_at_ms=row["created_at_ms"])]},
             0o600, "expires_at_ms must be after", None),
            ("rows cap", {"schema": "control.refresh.v1", "rows": [row] * 257}, 0o600, "caps live rows at 256", None),
            ("loose mode", base, 0o644, "expected 0600", None),
        ]
        for i, (label, doc, mode, needle, secret) in enumerate(cases):
            write_refresh(hub, doc, mode)
            kit = self.tmp / f"strict-kit-{i}"
            proc = self.backup(hub, kit)
            self.assertEqual(proc.returncode, 1, f"{label}: {proc.stdout}{proc.stderr}")
            self.assertIn(needle, proc.stderr, label)
            self.assertFalse(kit.exists(), f"{label}: an invalid refresh store created a kit")
            if secret:
                self.assertNotIn(secret, proc.stdout + proc.stderr, f"{label}: leaked refresh material")
        # a symlinked refresh.json is refused, never followed
        target = self.tmp / "refresh-target.json"
        write_refresh(hub, base)
        target.write_bytes((hub / "control" / "refresh.json").read_bytes())
        (hub / "control" / "refresh.json").unlink()
        (hub / "control" / "refresh.json").symlink_to(target)
        proc = self.backup(hub, self.tmp / "symlink-kit")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("not a regular file", proc.stderr)
        (hub / "control" / "refresh.json").unlink()
        # transient entries must be regular files: a directory (or symlink) named login.code is a stop
        (hub / "control" / "login.code").mkdir()
        proc = self.backup(hub, self.tmp / "dir-login-kit")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("login.code is not a regular file", proc.stderr)
        (hub / "control" / "login.code").rmdir()
        write_refresh(hub, base)
        kit = self.tmp / "good-kit"
        self.assertEqual(self.backup(hub, kit).returncode, 0)
        # a kit that carries login.code (even with a matching manifest entry) is refused
        bad = self.tmp / "login-kit"
        shutil.copytree(kit, bad)
        (bad / "control" / "login.code").write_text("one-time-code\n")
        os.chmod(bad / "control" / "login.code", 0o600)
        mf = json.loads((bad / "manifest.json").read_text())
        mf["files"].append({"path": "control/login.code", "bytes": 15, "sha256": sha(b"one-time-code\n"), "source_mode": "0600"})
        mf["total_files"] += 1
        (bad / "manifest.json").write_text(json.dumps(mf, indent=2, sort_keys=True) + "\n")
        proc = self.verify(bad)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("kit must not carry login.code", proc.stderr)
        # an unlisted login.code directory in a kit is refused too
        bad2 = self.tmp / "login-dir-kit"
        shutil.copytree(kit, bad2)
        (bad2 / "control" / "login.code").mkdir()
        proc = self.verify(bad2)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("must not carry control/login.code", proc.stderr)
        # verify validates the refresh shape even when the manifest hash matches the tampered file
        bad3 = self.tmp / "shape-kit"
        shutil.copytree(kit, bad3)
        tampered = json.dumps({"schema": "control.refresh.v1", "rows": [dict(row, refresh_hash="refresh-SECRET-token")]}) + "\n"
        (bad3 / "control" / "refresh.json").write_text(tampered)
        os.chmod(bad3 / "control" / "refresh.json", 0o600)
        mf = json.loads((bad3 / "manifest.json").read_text())
        for entry in mf["files"]:
            if entry["path"] == "control/refresh.json":
                entry["bytes"] = len(tampered.encode())
                entry["sha256"] = sha(tampered.encode())
        (bad3 / "manifest.json").write_text(json.dumps(mf, indent=2, sort_keys=True) + "\n")
        proc = self.verify(bad3)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("refresh_hash is not sha256 hex", proc.stderr)
        self.assertNotIn("refresh-SECRET-token", proc.stdout + proc.stderr)


# ---------------------------------------------------------------------------
# mirror-pointer.py (local mirror + origin; current 8/22, previous fallback, 3/12 C5e interim)
# ---------------------------------------------------------------------------
def _candidate_mod():
    import importlib.util
    spec = importlib.util.spec_from_file_location("candidate_check", str(CANDIDATE))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def write_mirror_version(root: Path, version: str, channel: str, roles, expect_assets: int, pointer: bool = False):
    mod = _candidate_mod()
    d = root / "releases" / f"v{version}" / channel
    d.mkdir(parents=True, exist_ok=True)
    names = mod.expected_assets(list(roles), version, channel)
    assert len(names) == expect_assets, (len(names), expect_assets)
    dev = f"summrise-device-{version}-{channel}.exe"
    rel_name = f"release-{version}-{channel}.json"
    docs_url = f"https://console.saisi.online/installers/releases/v{version}/{channel}/{dev}"
    for name in names:
        if name in ("SHA256SUMS", "READY"):
            continue
        if name == rel_name:
            # device sha is filled after its payload is written
            continue
        if name == "inventory.json":
            data = {"version": version, "channel": channel,
                    "artifacts": {r: mod.role_assets(r, version, channel)[0] for r in roles}}
            (d / name).write_text(json.dumps(data, indent=2) + "\n")
        else:
            (d / name).write_text(f"payload {name}\n")
    dev_sha = sha((d / dev).read_bytes())
    (d / rel_name).write_text(json.dumps({"version": version, "channel": channel, "sha256": dev_sha,
                                          "artifactUrl": docs_url}) + "\n")
    lines = []
    for name in names:
        if name in ("SHA256SUMS", "READY"):
            continue
        lines.append(f"{sha((d / name).read_bytes())}  {name}")
    sums = ("\n".join(lines) + "\n").encode()
    (d / "SHA256SUMS").write_bytes(sums)
    (d / "READY").write_bytes((sha(sums) + "\n").encode())
    if pointer:
        (root / "channels").mkdir(parents=True, exist_ok=True)
        ptr = {"version": version, "channel": channel, "sha256": dev_sha, "artifactUrl": docs_url}
        (root / "channels" / f"release-{channel}.json").write_text(json.dumps(ptr, indent=2) + "\n")
    return dev_sha


def write_previous_mirror(root: Path, version: str = "2.0.50", channel: str = "canary"):
    d = root / "releases" / f"v{version}" / channel
    d.mkdir(parents=True, exist_ok=True)
    names = []
    for stem in ("summrise-launch", "summrise-device", "summrise-console", "summrise-shell"):
        names += [f"{stem}-{version}-{channel}.exe", f"{stem}-{version}-{channel}.exe.sidecar.json"]
    names += [f"SummriseSetup-{version}-{channel}.exe", f"SummriseSetup-{version}-{channel}.exe.sidecar.json"]
    rel_name = f"release-{version}-{channel}.json"
    names += [rel_name, f"{rel_name}.sidecar.json", "inventory.json", "inventory.json.sidecar.json"]
    assert len(names) + 2 == 16, len(names)
    for name in names:
        if name in (rel_name, "inventory.json"):
            continue
        (d / name).write_text(f"old payload {name}\n")
    dev = f"summrise-device-{version}-{channel}.exe"
    dev_sha = sha((d / dev).read_bytes())
    (d / rel_name).write_text(json.dumps({"version": version, "channel": channel, "sha256": dev_sha,
                                          "artifactUrl": f"https://console.saisi.online/installers/releases/v{version}/{channel}/{dev}"}) + "\n")
    (d / "inventory.json").write_text(json.dumps({"version": version, "channel": channel}) + "\n")
    lines = [f"{sha((d / name).read_bytes())}  {name}" for name in names]
    sums = ("\n".join(lines) + "\n").encode()
    (d / "SHA256SUMS").write_bytes(sums)
    (d / "READY").write_bytes((sha(sums) + "\n").encode())


class _MirrorHandler(http.server.BaseHTTPRequestHandler):
    root: Path = None

    def log_message(self, *args):
        pass

    def do_GET(self):
        path = urllib.parse.urlparse(self.path).path
        headers = {}
        if path == "/installers/release-canary.json":
            f = self.root / "channels" / "release-canary.json"
            headers["Cache-Control"] = "no-store"
        elif path.startswith("/installers/releases/"):
            rel = path[len("/installers/"):]
            f = self.root / rel
            headers["Cache-Control"] = "public, max-age=31536000, immutable"
        else:
            self.send_response(404); self.end_headers(); return
        if not f.is_file():
            self.send_response(404); self.end_headers(); return
        data = f.read_bytes()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        for k, v in headers.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)


class MirrorPointerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-mirror-"))
        self.mirror = self.tmp / "mirror"

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def check(self, *extra):
        return run(MIRROR_POINTER, "--mirror-root", self.mirror, *extra)

    def make_final_mirror(self):
        write_mirror_version(self.mirror, "2.1.0", "canary",
                             ["launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup"], 22, pointer=True)
        write_previous_mirror(self.mirror)

    def test_final_mirror_local_and_origin_with_previous_retained(self):
        self.make_final_mirror()
        ptr = (self.mirror / "channels" / "release-canary.json").read_bytes()
        report = self.tmp / "mirror.json"
        proc = self.check("--version", "2.1.0", "--out", str(report))
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("MIRROR_POINTER_OK", proc.stdout)
        doc = json.loads(report.read_text())
        self.assertTrue(doc["ok"])
        rows = {r["id"]: r for r in doc["rows"]}
        self.assertEqual(rows["pointer.version-match"]["status"], "PASS")
        self.assertEqual(rows["current.asset-set"]["status"], "PASS")
        self.assertEqual(rows["previous.asset-count"]["status"], "PASS")
        self.assertEqual(rows["current.no-console-shell"]["status"], "PASS")
        self.assertEqual((self.mirror / "channels" / "release-canary.json").read_bytes(), ptr,
                         "mirror-pointer must be read-only")
        # origin probes over a loopback HTTP server serving the same mirror tree
        _MirrorHandler.root = self.mirror
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _MirrorHandler)
        t = threading.Thread(target=server.serve_forever, daemon=True)
        t.start()
        try:
            origin = f"http://127.0.0.1:{server.server_address[1]}"
            proc = self.check("--version", "2.1.0", "--origin", origin, "--out", str(self.tmp / "origin.json"))
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            self.assertIn("MIRROR_POINTER_OK", proc.stdout)
            rows = {r["id"]: r["status"] for r in json.loads((self.tmp / "origin.json").read_text())["rows"]}
            for rid in ("origin.pointer-status", "origin.pointer-bytes", "origin.pointer-cache",
                        "origin.device-status", "origin.device-sha", "origin.device-cache",
                        "origin.release-doc", "origin.current-no-console", "origin.unknown-404",
                        "origin.previous-sums"):
                self.assertEqual(rows.get(rid), "PASS", rid)
        finally:
            server.shutdown()
            server.server_close()

    def test_pre_publish_pointer_at_previous(self):
        write_previous_mirror(self.mirror, "2.0.50")
        ptr = {"version": "2.0.50", "channel": "canary", "sha256": sha((self.mirror / "releases/v2.0.50/canary/summrise-device-2.0.50-canary.exe").read_bytes()),
               "artifactUrl": "https://console.saisi.online/installers/releases/v2.0.50/canary/summrise-device-2.0.50-canary.exe"}
        (self.mirror / "channels").mkdir(parents=True, exist_ok=True)
        (self.mirror / "channels" / "release-canary.json").write_text(json.dumps(ptr) + "\n")
        pre = self.tmp / "pre.json"
        proc = run(MIRROR_POINTER, "--mirror-root", self.mirror, "--version", "2.1.0", "--pointer-version", "2.0.50",
                   "--previous-version", "2.0.50", "--previous-assets", "16", "--out", pre)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        rows = {r["id"]: r["status"] for r in json.loads(pre.read_text())["rows"]}
        self.assertEqual(rows["current.not-required"], "PASS")
        self.assertEqual(rows["pointer.version-match"], "PASS")
        self.assertEqual(rows["previous.device"], "PASS")
        self.assertEqual(rows["previous.setup"], "PASS")

    def test_origin_reads_device_leaf_larger_than_old_8mib_prefix(self):
        # 2.2.0's device leaf is ~37 MiB; the old origin_get read only 8 MiB, hashed a prefix
        # and failed origin.device-sha on a correct mirror. This leaf is 9 MiB + 17 bytes.
        self.make_final_mirror()
        d = self.mirror / "releases" / "v2.1.0" / "canary"
        dev = d / "summrise-device-2.1.0-canary.exe"
        dev.write_bytes(b"P" * ((9 << 20) + 17))
        new_sha = sha(dev.read_bytes())
        rel = d / "release-2.1.0-canary.json"
        doc = json.loads(rel.read_text())
        doc["sha256"] = new_sha
        rel.write_text(json.dumps(doc) + "\n")
        ptr = self.mirror / "channels" / "release-canary.json"
        pd = json.loads(ptr.read_text())
        pd["sha256"] = new_sha
        ptr.write_text(json.dumps(pd) + "\n")
        names = [line.split("  ", 1)[1] for line in (d / "SHA256SUMS").read_text().splitlines()]
        lines = [f"{sha((d / name).read_bytes())}  {name}" for name in names]
        sums = ("\n".join(lines) + "\n").encode()
        (d / "SHA256SUMS").write_bytes(sums)
        (d / "READY").write_bytes((sha(sums) + "\n").encode())
        _MirrorHandler.root = self.mirror
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _MirrorHandler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            origin = f"http://127.0.0.1:{server.server_address[1]}"
            out = self.tmp / "origin-large.json"
            proc = self.check("--version", "2.1.0", "--origin", origin, "--out", str(out))
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            self.assertIn("MIRROR_POINTER_OK", proc.stdout)
            rows = {r["id"]: r["status"] for r in json.loads(out.read_text())["rows"]}
            self.assertEqual(rows.get("origin.device-status"), "PASS")
            self.assertEqual(rows.get("origin.device-sha"), "PASS")
        finally:
            server.shutdown()
            server.server_close()

    def test_c5e_interim_three_roles_twelve_assets(self):
        write_mirror_version(self.mirror, "2.1.0", "canary", ["launch", "device", "setup"], 12, pointer=True)
        proc = self.check("--version", "2.1.0", "--roles", "launch,device,setup", "--expect-assets", "12",
                          "--previous-version", "")
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("MIRROR_POINTER_OK", proc.stdout)

    def test_failure_modes(self):
        self.make_final_mirror()
        # pointer sha does not match the device leaf
        ptr_path = self.mirror / "channels" / "release-canary.json"
        good_ptr = ptr_path.read_text()
        ptr = json.loads(good_ptr); ptr["sha256"] = "0" * 64; ptr_path.write_text(json.dumps(ptr))
        proc = self.check("--version", "2.1.0")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL pointer.sha256-device", proc.stdout)
        ptr_path.write_text(good_ptr)
        # pointer names a version other than --version
        proc = self.check("--version", "9.9.9")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL pointer.version-match", proc.stdout)
        # previous 2.0.50 directory missing (rollback window broken)
        shutil.rmtree(self.mirror / "releases" / "v2.0.50")
        proc = self.check("--version", "2.1.0")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL previous.dir", proc.stdout)
        write_previous_mirror(self.mirror)
        # READY no longer pins SHA256SUMS
        d = self.mirror / "releases" / "v2.1.0" / "canary"
        ready = (d / "READY").read_bytes()
        (d / "READY").write_text("0" * 64 + "\n")
        proc = self.check("--version", "2.1.0")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL current.ready-pin", proc.stdout)
        (d / "READY").write_bytes(ready)
        # console leaf added to the 2.1.0 set
        cons = d / "summrise-console-2.1.0-canary.exe"
        cons.write_text("console payload\n")
        sums = (d / "SHA256SUMS").read_bytes()
        new_sums = sums + f"{sha(cons.read_bytes())}  {cons.name}\n".encode()
        (d / "SHA256SUMS").write_bytes(new_sums)
        (d / "READY").write_bytes((sha(new_sums) + "\n").encode())
        proc = self.check("--version", "2.1.0")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL current.no-console-shell", proc.stdout)
        cons.unlink(); (d / "SHA256SUMS").write_bytes(sums); (d / "READY").write_bytes((sha(sums) + "\n").encode())
        # unlisted extra file in the version dir
        (d / "stray.bin").write_text("x")
        proc = self.check("--version", "2.1.0")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL current.no-extra-files", proc.stdout)
        (d / "stray.bin").unlink()
        # missing required Linux asset (hub, broker, relay are part of the final 8 roles)
        dev_sidecar = d / "summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json"
        orig = dev_sidecar.read_bytes()
        dev_sidecar.unlink()
        proc = self.check("--version", "2.1.0")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("FAIL current.leaves-hash", proc.stdout)
        dev_sidecar.write_bytes(orig)
        # origin pointer bytes differ from local -> origin.pointer-bytes FAIL
        _MirrorHandler.root = self.mirror
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _MirrorHandler)
        t = threading.Thread(target=server.serve_forever, daemon=True); t.start()
        try:
            origin = f"http://127.0.0.1:{server.server_address[1]}"
            badroot = self.tmp / "other-mirror"
            shutil.copytree(self.mirror, badroot)
            ptrp = badroot / "channels" / "release-canary.json"
            pj = json.loads(ptrp.read_text()); pj["sha256"] = "1" * 64; ptrp.write_text(json.dumps(pj, indent=2) + "\n")
            _MirrorHandler.root = badroot
            proc = self.check("--version", "2.1.0", "--origin", origin)
            self.assertEqual(proc.returncode, 1)
            self.assertIn("FAIL origin.pointer-bytes", proc.stdout)
        finally:
            server.shutdown(); server.server_close()
            _MirrorHandler.root = None


if __name__ == "__main__":
    unittest.main(verbosity=2)
