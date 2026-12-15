#!/usr/bin/env python3
"""Verify a seed-free 9VH console rollback kit (D0/Drill A/F3) without restoring or printing secrets.

Kit layout produced by `scripts/deploy/backup-console-host.ps1`:

  <kit>/console/summrise-console.exe     the LIVE 2.0.50 bytes (not the mirror asset)
  <kit>/console/run-console.cmd          the service definition (its flags are the data identity)
  <kit>/console/operator.token           config secret; presence/size only, never printed
  <kit>/console/data/                    workspace/tokens/devices/codes/joins/connections/revocations
  <kit>/console.sha256                   manifest lines: "<sha256>  <path>" (paths kit-relative or console-relative)
  <kit>/backup.json                      backup receipt (expected/live console sha, excluded seed names, ...)
  <kit>/audit/audit-export.jsonl         audit export (optional here; required with --require-audit)
  <kit>/snapshot/data/                   read-only migration snapshot (optional; seed-free)

Checks: required files, console exe sha == expected, manifest files match, no seed/custody file in the
kit (including the seed path named by run-console.cmd), run-console.cmd parses its data + seed flags,
operator token present non-empty, console data JSON decodes, audit export non-empty when present.

Usage:
  verify-rollback-kit.py --kit DIR --expected-console-sha HEX [--out FILE] [--require-audit]

Exit codes: 0 every check PASS, 1 at least one FAIL, 2 usage/IO.
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import re
import sys
import tempfile
from pathlib import Path

HEX64 = re.compile(r"^[0-9a-f]{64}$")
SEED_BASENAMES = {"grant.seed", "grant.key", "subkey.seed", "subkey.cert.json"}
SEED_SUFFIXES = (".seed",)
REQUIRED_DATA = ("workspace.json", "tokens.json", "devices.json")


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def is_seed_name(name: str) -> bool:
    low = name.lower()
    return low in SEED_BASENAMES or low.endswith(SEED_SUFFIXES) or low.startswith("grant.") and low.endswith(".key")


def parse_manifest(text: str):
    rows = []
    for lineno, line in enumerate(text.splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        m = re.match(r"^([0-9a-fA-F]{64})\s+\*?(.+)$", line)
        if not m:
            raise ValueError(f"line {lineno} is not '<sha256>  <path>': {line[:80]!r}")
        rows.append((m.group(1).lower(), m.group(2).strip().replace("\\", "/")))
    return rows


def parse_cmd(text: str):
    flags = {}
    for flag in ("--data", "--grant-key-file", "--grant-seed-file", "--operator-token-file", "--bind", "--port"):
        m = re.search(rf"{re.escape(flag)}\s+\"?([^\"\r\n]+?)\"?(?:\s|$)", text, re.IGNORECASE)
        if m:
            flags[flag] = m.group(1).strip()
    return flags


def main(argv):
    ap = argparse.ArgumentParser(prog="verify-rollback-kit.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--kit", required=True)
    ap.add_argument("--expected-console-sha", required=True)
    ap.add_argument("--out", default=None)
    ap.add_argument("--require-audit", action="store_true")
    args = ap.parse_args(argv)
    kit = Path(args.kit)
    expected = args.expected_console_sha.strip().lower()
    if not HEX64.match(expected):
        print("verify-rollback-kit: --expected-console-sha must be 64 hex", file=sys.stderr)
        return 2
    if not kit.is_dir():
        print(f"verify-rollback-kit: kit dir does not exist: {kit}", file=sys.stderr)
        return 2

    checks = []
    summary = {}

    def add(name, ok, detail):
        checks.append({"name": name, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {name}: {detail}")

    console = kit / "console"
    exe = console / "summrise-console.exe"
    cmd_path = console / "run-console.cmd"
    token_path = console / "operator.token"
    data_dir = console / "data"
    manifest_path = kit / "console.sha256"
    backup_path = kit / "backup.json"

    missing = [str(p.relative_to(kit)) for p in (exe, cmd_path, token_path, manifest_path, backup_path) if not p.is_file()]
    if not data_dir.is_dir():
        missing.append("console/data/")
    add("layout", not missing, "all required kit files present" if not missing else f"missing: {', '.join(missing)}")

    # console exe bytes
    exe_ok = False
    if exe.is_file():
        got = sha256_file(exe)
        summary["console_exe"] = {"sha256": got, "bytes": exe.stat().st_size}
        exe_ok = got == expected
        add("console_exe_sha256", exe_ok, f"sha256 {got} ({exe.stat().st_size} bytes) {'==' if exe_ok else '!='} expected {expected}")
    else:
        add("console_exe_sha256", False, "console/summrise-console.exe missing")

    # manifest
    manifest_ok = False
    if manifest_path.is_file():
        try:
            rows = parse_manifest(manifest_path.read_text(encoding="utf-8", errors="replace"))
        except ValueError as exc:
            add("manifest", False, str(exc))
            rows = []
        if rows:
            bad = []
            listed = set()
            for sha, rel in rows:
                listed.add(rel)
                candidates = [kit / rel, console / rel] if not rel.startswith("console/") else [kit / rel]
                found = next((p for p in candidates if p.is_file()), None)
                if found is None:
                    bad.append(f"missing {rel}")
                elif sha256_file(found) != sha:
                    bad.append(f"sha mismatch {rel}")
            names = {r.split("/")[-1] for r in listed}
            need = {"summrise-console.exe", "run-console.cmd", "operator.token"}
            absent = sorted(need - names)
            if absent:
                bad.append("manifest does not cover " + ", ".join(absent))
            manifest_ok = not bad
            add("manifest", manifest_ok, f"{len(rows)} entries match" if manifest_ok else "; ".join(bad[:6]))
    else:
        add("manifest", False, "console.sha256 missing")

    # seed-free scan + parsed seed path from run-console.cmd
    cmd_flags = {}
    if cmd_path.is_file():
        try:
            cmd_flags = parse_cmd(cmd_path.read_text(encoding="utf-8", errors="replace"))
        except Exception as exc:
            cmd_flags = {}
            add("run_console_cmd", False, f"unreadable: {exc}")
        else:
            seed_flag = "--grant-key-file" if "--grant-key-file" in cmd_flags else ("--grant-seed-file" if "--grant-seed-file" in cmd_flags else None)
            seed_path = cmd_flags.get(seed_flag, "") if seed_flag else ""
            cmd_ok = bool(cmd_flags.get("--data")) and bool(seed_flag) and bool(seed_path)
            detail = []
            if not cmd_flags.get("--data"):
                detail.append("no --data flag")
            if not seed_flag:
                detail.append("no --grant-key-file/--grant-seed-file flag (holder seed injection path unknown)")
            if cmd_flags.get("--data"):
                detail.append(f"--data={cmd_flags['--data']}")
            if seed_flag:
                detail.append(f"seed flag {seed_flag} -> {Path(seed_path.replace(chr(92), '/')).name}")
            if cmd_flags.get("--port"):
                detail.append(f"--port={cmd_flags['--port']}")
            if cmd_flags.get("--bind"):
                detail.append(f"--bind={cmd_flags['--bind']}")
            add("run_console_cmd", cmd_ok, "; ".join(detail) if detail else "parsed")
    else:
        add("run_console_cmd", False, "console/run-console.cmd missing")

    # seed free
    seed_hits = []
    scan_roots = [console, kit / "snapshot", kit / "audit"]
    for root in scan_roots:
        if not root.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(root):
            for name in filenames:
                if is_seed_name(name):
                    seed_hits.append(str((Path(dirpath) / name).relative_to(kit)))
    # A holder seed is never in the kit; the seed path named by run-console.cmd is outside the live
    # tree and must not exist anywhere in the kit either.
    for flag in ("--grant-key-file", "--grant-seed-file"):
        if flag in cmd_flags:
            base = Path(cmd_flags[flag].replace("\\", "/")).name
            if base:
                for hit in kit.rglob(base):
                    rel = str(hit.relative_to(kit))
                    if rel not in seed_hits:
                        seed_hits.append(rel)
    add("seed_free", not seed_hits, "no grant/subkey seed file in the kit" if not seed_hits else "SEED FILE(S) IN KIT: " + ", ".join(sorted(seed_hits)))

    # operator token: presence only
    tok_ok = False
    if token_path.is_file():
        size = token_path.stat().st_size
        tok_ok = size > 0
        summary["operator_token"] = {"present": True, "bytes": size}
        add("operator_token", tok_ok, f"present ({size} bytes; value never printed or hashed)")
    else:
        add("operator_token", False, "console/operator.token missing")

    # data JSON decode (no values/tokens printed)
    data_ok = False
    data_detail = []
    data_counts = {}
    if data_dir.is_dir():
        present = sorted(p.name for p in data_dir.iterdir() if p.is_file() and p.name.endswith(".json"))
        bad = []
        for name in present:
            try:
                obj = json.loads((data_dir / name).read_text(encoding="utf-8"))
            except Exception as exc:
                bad.append(f"{name}: invalid JSON ({exc})")
                continue
            if name == "tokens.json":
                n = len(obj) if isinstance(obj, list) else (len(obj.get("tokens", [])) if isinstance(obj, dict) else 0)
                data_counts["tokens"] = n
            elif name == "devices.json":
                n = len(obj) if isinstance(obj, list) else (len(obj.get("devices", [])) if isinstance(obj, dict) else 0)
                data_counts["devices"] = n
            elif name == "workspace.json":
                if not isinstance(obj, dict):
                    bad.append("workspace.json: not an object")
                else:
                    data_counts["workspace_epoch"] = obj.get("grant_epoch")
                    data_counts["workspace_id_sha256"] = hashlib.sha256(str(obj.get("id", "")).encode("utf-8")).hexdigest()
        absent = [n for n in REQUIRED_DATA if n not in present]
        if absent:
            bad.append("missing " + ", ".join(absent))
        data_ok = not bad
        data_detail = bad if bad else f"{len(present)} JSON files decode; " + ", ".join(f"{k}={v}" for k, v in sorted(data_counts.items()) if k != "workspace_id_sha256")
        summary["data"] = data_counts
    else:
        data_detail = ["console/data/ missing"]
    add("data_json", data_ok, "; ".join(data_detail) if isinstance(data_detail, list) and data_detail else (data_detail or "ok"))

    # audit export
    audit = kit / "audit" / "audit-export.jsonl"
    audit_ok = True
    if audit.is_file():
        size = audit.stat().st_size
        audit_ok = size > 0
        add("audit_export", audit_ok, f"audit/audit-export.jsonl present ({size} bytes)" if audit_ok else "audit export is empty")
    else:
        msg = "audit/audit-export.jsonl absent"
        if args.require_audit:
            audit_ok = False
            add("audit_export", False, msg + " (--require-audit)")
        else:
            add("audit_export", True, msg + " (warning only; pass --require-audit for the acceptance gate)")
    summary["audit_export_bytes"] = audit.stat().st_size if audit.is_file() else None

    # backup.json receipt
    backup_ok = False
    if backup_path.is_file():
        try:
            receipt = json.loads(backup_path.read_text(encoding="utf-8"))
            if not isinstance(receipt, dict):
                raise ValueError("not an object")
            got = receipt.get("live_console_sha256") or receipt.get("expected_console_sha256")
            backup_ok = isinstance(got, str) and got.lower() == expected
            summary["excluded_seed_files"] = receipt.get("excluded_seed_files", [])
            add("backup_json", backup_ok, f"receipt exe sha matches expected; excluded seeds recorded: {len(summary['excluded_seed_files'])}"
                if backup_ok else f"receipt console sha {got!r} != expected {expected}")
        except Exception as exc:
            add("backup_json", False, f"invalid backup.json: {exc}")
    else:
        add("backup_json", False, "backup.json missing")

    ok = all(c["ok"] for c in checks)
    doc = {"schema": 1, "tool": "verify-rollback-kit", "at": utc_now(), "kit": str(kit),
           "expected_console_sha256": expected, "checks": checks, "summary": summary, "ok": ok}
    if args.out:
        p = Path(args.out)
        p.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        fd, tmp = tempfile.mkstemp(prefix=".kit-verify.", dir=str(p.parent))
        os.write(fd, (json.dumps(doc, indent=2) + "\n").encode("utf-8"))
        os.fchmod(fd, 0o600)
        os.close(fd)
        os.replace(tmp, p)
        print(f"verify-rollback-kit: evidence {p}")
    if ok:
        print("verify-rollback-kit: KIT_OK")
        return 0
    print("verify-rollback-kit: KIT_FAIL", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
