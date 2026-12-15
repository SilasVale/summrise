#!/usr/bin/env python3
"""Offline fixture tests for the Python deploy tools (no host, no external network).

Covers: migrate-control-state.py (inventory/import/dry-run/designate/compare), hub-token-proof.py
(loopback fixture server), verify-rollback-kit.py (seed-free kit + tampering), candidate-check.py
(22-asset default / 18-asset D3 fallback candidate sets, canonical sidecar names, per-role
launcher/release signature verification + document signatures, pointer-untouched). Run:

    python3 scripts/deploy/test-python-tools.py -v
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEPLOY = HERE
FIXTURE = DEPLOY / "tests" / "fixture_http.py"
MIGRATE = DEPLOY / "migrate-control-state.py"
TOKEN_PROOF = DEPLOY / "hub-token-proof.py"
KIT_VERIFY = DEPLOY / "verify-rollback-kit.py"
CANDIDATE = DEPLOY / "candidate-check.py"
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

    def test_inventory_fails_on_unknown_malformed_and_missing_workspace(self):
        (self.src / "mystery.dat").write_text("x", encoding="utf-8")
        proc, _ = self.inventory()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("mystery.dat", proc.stderr)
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


def write_kit(root: Path, expected_sha=None):
    (root / "console" / "data").mkdir(parents=True, exist_ok=True)
    (root / "audit").mkdir(parents=True, exist_ok=True)
    exe = root / "console" / "summrise-console.exe"
    exe.write_bytes(b"MZ-console-live-2.0.50-bytes")
    exe_sha = sha(exe.read_bytes())
    cmd = root / "console" / "run-console.cmd"
    cmd.write_text(
        '@echo off\r\n'
        '"C:\\SummriseConsole\\summrise-console.exe" ^\r\n'
        '  --operator-token-file C:\\SummriseConsole\\operator.token ^\r\n'
        '  --grant-key-file C:\\SummriseConsole\\grant.key ^\r\n'
        '  --data C:\\SummriseConsole\\data ^\r\n'
        '  --bind 0.0.0.0 ^\r\n'
        '  --port 7736\r\n', encoding="utf-8")
    (root / "console" / "operator.token").write_text("operator-token-KIT-SECRET\n")
    data = root / "console" / "data"
    (data / "workspace.json").write_text(json.dumps({"id": WSID, "grant_epoch": 1}))
    (data / "tokens.json").write_text(json.dumps([{"id": "t1", "hash": "9" * 64}]))
    (data / "devices.json").write_text(json.dumps([{"id": DEV1}]))
    (data / "codes.json").write_text(json.dumps([{"code_hash": "5" * 64, "expires_at_ms": FUTURE_MS}]))
    (data / "join-codes.json").write_text("[]")
    (data / "connections.json").write_text("{}")
    (data / "peer-revocations.json").write_text(json.dumps({"revocation_epoch": 2, "revocations": []}))
    lines = []
    for p in sorted((root / "console").rglob("*")):
        if p.is_file():
            rel = "console/" + str(p.relative_to(root / "console"))
            lines.append(f"{sha(p.read_bytes())}  {rel}")
    lines.append(f"{sha(exe.read_bytes())}  summrise-console.exe")  # console-relative spelling is accepted too
    (root / "console.sha256").write_text("\n".join(lines) + "\n")
    (root / "backup.json").write_text(json.dumps({
        "tool": "backup-console-host.ps1", "at": "2026-12-16T00:00:00Z",
        "live_console_sha256": exe_sha, "expected_console_sha256": exe_sha,
        "excluded_seed_files": ["grant.key"], "audit_export_bytes": 14,
    }) + "\n")
    (root / "audit" / "audit-export.jsonl").write_text('{"kind":"audit"}\n')
    (root / "snapshot" / "data").mkdir(parents=True, exist_ok=True)
    (root / "snapshot" / "data" / "tokens.json").write_text("[]")
    return root


class RollbackKitTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="deploy-kit-"))
        self.kit = self.tmp / "kit"
        self.exe = self.kit / "console" / "summrise-console.exe"
        write_kit(self.kit, "0" * 64)
        self.exe_sha = sha(self.exe.read_bytes())

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def verify(self, *extra):
        out = self.tmp / "kit-verify.json"
        proc = run(KIT_VERIFY, "--kit", self.kit, "--expected-console-sha", self.exe_sha, "--out", out, *extra)
        return proc, out

    def test_valid_kit_passes_without_printing_secrets(self):
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("KIT_OK", proc.stdout)
        doc = json.loads(out.read_text())
        self.assertTrue(doc["ok"])
        self.assertTrue(all(c["ok"] for c in doc["checks"]))
        self.assertEqual(doc["summary"]["console_exe"]["sha256"], self.exe_sha)
        self.assertEqual(doc["summary"]["data"]["tokens"], 1)
        self.assertEqual(doc["summary"]["data"]["devices"], 1)
        combined = proc.stdout + proc.stderr + out.read_text()
        self.assertNotIn("operator-token-KIT-SECRET", combined)
        self.assertNotIn("9" * 64, combined)

    def test_seed_in_kit_fails(self):
        (self.kit / "snapshot" / "data" / "grant.key").write_text("seed-SECRET\n")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("SEED FILE(S) IN KIT", proc.stdout)
        self.assertIn("grant.key", proc.stdout)
        self.assertNotIn("seed-SECRET", proc.stdout + proc.stderr)
        doc = json.loads(out.read_text())
        seed_check = next(c for c in doc["checks"] if c["name"] == "seed_free")
        self.assertFalse(seed_check["ok"])
        # a copy of the parsed run-console seed basename inside console/ is also caught
        (self.kit / "console" / "grant.key").write_text("seed2\n")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("console/grant.key", proc.stdout)

    def test_wrong_expected_sha_and_tampering(self):
        proc = run(KIT_VERIFY, "--kit", self.kit, "--expected-console-sha", "1" * 64)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("console_exe_sha256", proc.stdout)
        self.assertIn("!= expected", proc.stdout)
        # tamper the exe: manifest must now fail
        self.exe.write_bytes(self.exe.read_bytes() + b"X")
        proc, out = self.verify()
        self.assertEqual(proc.returncode, 1)
        doc = json.loads(out.read_text())
        self.assertFalse(next(c for c in doc["checks"] if c["name"] == "manifest")["ok"])
        self.assertFalse(next(c for c in doc["checks"] if c["name"] == "console_exe_sha256")["ok"])

    def test_missing_or_bad_pieces_fail(self):
        # operator token missing
        (self.kit / "console" / "operator.token").unlink()
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("operator_token", proc.stdout)
        # invalid data JSON
        (self.kit / "console" / "data" / "tokens.json").write_text("{bad")
        proc, _ = self.verify()
        self.assertEqual(proc.returncode, 1)
        self.assertIn("data_json", proc.stdout)
        # backup receipt mismatch
        (self.kit / "backup.json").write_text(json.dumps({"live_console_sha256": "2" * 64}))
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


if __name__ == "__main__":
    unittest.main(verbosity=2)
