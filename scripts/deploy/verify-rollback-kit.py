#!/usr/bin/env python3
r"""Verify a seed-free 9VH console rollback kit or state-only snapshot kit (D0/Drill A/F3).

Real 9VH layout (survey 2026-12-16): the console store root is `C:/SummriseConsole` itself (the
`run-console.cmd --data` value; the live file sets `DIR=C:\SummriseConsole` and passes `--data %DIR%`,
`%DIR%\grant.seed`, `%DIR%\operator.token`), **not** `C:/SummriseConsole/data`; state files sit beside
the exe. `parse_cmd` expands `%VAR%` from the file's own `set` lines, so the real `%DIR%` file resolves
and an unknown `%VAR%` fails clearly.
`backup-console-host.ps1` produces one of two seed-free kit shapes:

  full kit (default):
    <kit>/console/summrise-console.exe     live 2.0.50 bytes (not the mirror asset)
    <kit>/console/run-console.cmd          service definition (flags are the data/seed identity)
    <kit>/console/operator.token           config secret; presence/size only, never printed
    <kit>/console/<state files>            present allowlist files (real layout: at console root)
    <kit>/console.sha256                   manifest: "<sha256>  console/<path>" over console/
    <kit>/snapshot/data/                   STATE-ONLY snapshot: present allowlist state files +
                                           sessions.json/operator.token/audit.db*/console-token.json
    <kit>/snapshot.sha256                  manifest over snapshot/data (kit-relative paths)
    <kit>/audit/audit-export.jsonl         audit export (optional here; required with --require-audit)
    <kit>/audit/audit-export.meta.json     export route/bounds/bytes/sha256/lines/headers + ACL facts
    <kit>/backup.json                      receipt (mode=full, hashes, data_dir, excluded seeds,
                                           audit route/bounds/sha/lines, ACL facts, ...)

  state-only kit (`-StateOnly`, migration snapshot; NOT restorable):
    <kit>/snapshot/data/                   as above
    <kit>/snapshot.sha256
    <kit>/audit/audit-export.jsonl         optional
    <kit>/backup.json                      receipt (mode=state-only, recorded live console sha, ...)
    (no console/ tree, no console.sha256)

Checks: mode + layout, console exe sha (or recorded live sha for state-only), manifest(s) and every
hash, no seed/custody file anywhere (including the seed basename named by run-console.cmd), cmd flags
expanded and absolute (data/seed/token; an unresolved `%VAR%` fails), operator token present non-empty,
state-only snapshot allowlist + JSON decode + legacy workspace defaults (absent grant_epoch = 1;
absent fields defaulted), audit export non-empty with route `from`/`to` bounds matching receipt + meta
(bare `/audit/export` is HTTP 400 invalid_range), receipt `acl_secured` + SYSTEM/Administrators SIDs
(Windows ACLs themselves are checked natively by `-VerifyOnly` on 9VH; this verifier runs on vm2),
receipt consistency.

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
STATE_FILES = ("workspace.json", "tokens.json", "devices.json", "codes.json",
               "join-codes.json", "connections.json", "peer-revocations.json")
STATE_AUX = {"sessions.json", "operator.token", "console-token.json"}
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
    return (low in SEED_BASENAMES or low.endswith(SEED_SUFFIXES)
            or low.startswith("grant.seed") or low.startswith("grant.key")
            or low.startswith("subkey.") or low.startswith("root.seed"))


def is_allowed_snapshot_name(name: str) -> bool:
    return name in STATE_FILES or name in STATE_AUX or name.startswith("audit.db")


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


def verify_manifest(manifest_path: Path, kit: Path, root: Path, must_cover=()):
    """Return (rows, bad, listed). Paths are kit-relative (or legacy base-relative)."""
    rows = parse_manifest(manifest_path.read_text(encoding="utf-8", errors="replace"))
    bad = []
    listed = set()
    for sha, rel in rows:
        listed.add(rel)
        candidates = [kit / rel]
        if root is not None and not rel.startswith(root.name + "/"):
            candidates.append(root / rel)
        found = next((p for p in candidates if p.is_file()), None)
        if found is None:
            bad.append(f"missing {rel}")
        elif sha256_file(found) != sha:
            bad.append(f"sha mismatch {rel}")
    names = {r.split("/")[-1] for r in listed}
    for need in must_cover:
        if need not in names:
            bad.append(f"manifest does not cover {need}")
    return rows, bad, listed


def expand_cmd_vars(text: str) -> str:
    """Expand %VAR% from the file's own `set VAR=value` / `set "VAR=value"` lines.

    The real 9VH run-console.cmd sets DIR=C:\\SummriseConsole and passes --data %DIR% (plus
    %DIR%\\grant.seed, %DIR%\\operator.token). Nested set values are expanded iteratively; unknown
    %VAR% is left literal so cmd_detail fails clearly. Only the cmd file is consulted (no host env).
    """
    vars_ = {}
    for line in re.split(r"\r?\n", text):
        m = re.match(r'^\s*@?set\s+(?:"([^=]+)=(.*)"|([^=\s/][^=\s]*)=(.*))\s*$', line, re.IGNORECASE)
        if not m:
            continue
        name = m.group(1) if m.group(1) is not None else m.group(3)
        value = m.group(2) if m.group(1) is not None else m.group(4)
        if name and name.strip():
            vars_[name.strip().lower()] = value.strip()
    out = text
    for _ in range(8):
        changed = False

        def repl(m):
            nonlocal changed
            key = m.group(1).lower()
            if key in vars_:
                changed = True
                return vars_[key]
            return m.group(0)

        out = re.sub(r"%([A-Za-z_][A-Za-z0-9_]*)%", repl, out)
        if not changed:
            break
    return out


def parse_cmd(text: str):
    text = expand_cmd_vars(text)
    flags = {}
    for flag in ("--data", "--grant-key-file", "--grant-seed-file", "--operator-token-file", "--bind", "--port"):
        m = re.search(rf"{re.escape(flag)}\s+(?:\"([^\"\r\n]+)\"|([^\s\"\r\n]+))", text, re.IGNORECASE)
        if m:
            flags[flag] = (m.group(1) if m.group(1) is not None else m.group(2)).strip()
    return flags


def receipt_cmd_flags(rc):
    """Accept the backup receipt's parsed run-console.cmd fields (main shape) or a raw flag map."""
    if not isinstance(rc, dict):
        return None
    flags = {k: str(v) for k, v in rc.items() if k.startswith("--") and v is not None and str(v) != ""}
    if flags:
        return flags
    out = {}
    if rc.get("data_dir"):
        out["--data"] = str(rc["data_dir"])
    seed_flag = rc.get("seed_flag")
    seed_path = rc.get("seed_path")
    if seed_flag and seed_path:
        out[str(seed_flag)] = str(seed_path)
    elif rc.get("seed_basename"):
        out["--grant-key-file"] = str(rc["seed_basename"])
    if rc.get("operator_token_file"):
        out["--operator-token-file"] = str(rc["operator_token_file"])
    if rc.get("bind"):
        out["--bind"] = str(rc["bind"])
    if rc.get("port"):
        out["--port"] = str(rc["port"])
    return out or None


UNRESOLVED_VAR = re.compile(r"%[A-Za-z_][A-Za-z0-9_]*%")


def _abs_path(value: str) -> bool:
    return bool(re.match(r"^(?:[A-Za-z]:[\\/]|/)", value))


def cmd_detail(flags):
    seed_flag = "--grant-key-file" if "--grant-key-file" in flags else ("--grant-seed-file" if "--grant-seed-file" in flags else None)
    seed_path = flags.get(seed_flag, "") if seed_flag else ""
    detail = []
    ok = True
    data_path = flags.get("--data", "")
    for label, path in (("--data", data_path),
                        (seed_flag or "--grant-key-file", seed_path),
                        ("--operator-token-file", flags.get("--operator-token-file", ""))):
        if path and UNRESOLVED_VAR.search(path):
            ok = False
            detail.append(f"unresolved cmd variable in {label}={path} (add set lines or expand run-console.cmd)")
        elif path and not _abs_path(path):
            ok = False
            detail.append(f"{label}={path} is not an absolute path")
    if not flags.get("--data"):
        ok = False
        detail.append("no --data flag")
    else:
        detail.append(f"--data={data_path}")
    if not seed_flag:
        ok = False
        detail.append("no --grant-key-file/--grant-seed-file flag (holder seed injection path unknown)")
    else:
        detail.append(f"seed flag {seed_flag} -> {Path(seed_path.replace(chr(92), '/')).name}")
    if flags.get("--operator-token-file"):
        detail.append(f"--operator-token-file={Path(flags['--operator-token-file'].replace(chr(92), '/')).name}")
    else:
        ok = False
        detail.append("no --operator-token-file flag")
    if flags.get("--port"):
        detail.append(f"--port={flags['--port']}")
    if flags.get("--bind"):
        detail.append(f"--bind={flags['--bind']}")
    return ok, detail, seed_flag, seed_path


def parse_audit_bounds(route: str):
    """Return (from_ms, to_ms) from an audit export route, or None when either bound is absent."""
    mf = re.search(r"[?&]from=(\d+)", route or "")
    mt = re.search(r"[?&]to=(\d+)", route or "")
    if not mf or not mt:
        return None
    return int(mf.group(1)), int(mt.group(1))


def load_receipt(path: Path):
    try:
        obj = json.loads(path.read_text(encoding="utf-8"))
    except Exception as exc:  # noqa: BLE001 - reported as a check failure
        return None, str(exc)
    if not isinstance(obj, dict):
        return None, "not a JSON object"
    return obj, None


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
    summary = {"kit": str(kit), "expected_console_sha256": expected}

    def add(name, ok, detail):
        checks.append({"name": name, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {name}: {detail}")

    console = kit / "console"
    exe = console / "summrise-console.exe"
    cmd_path = console / "run-console.cmd"
    token_path = console / "operator.token"
    console_manifest = kit / "console.sha256"
    snapshot_dir = kit / "snapshot" / "data"
    snapshot_manifest_path = kit / "snapshot.sha256"
    backup_path = kit / "backup.json"
    audit = kit / "audit" / "audit-export.jsonl"

    # --- mode + layout --------------------------------------------------------
    backup, backup_err = (load_receipt(backup_path) if backup_path.is_file() else (None, None))
    has_console = console.is_dir()
    layout_mode = "full" if has_console else "state-only"
    receipt_mode = str(backup.get("mode") or "") if isinstance(backup, dict) else ""
    mode = receipt_mode or layout_mode
    mode_ok = mode in ("full", "state-only") and (not receipt_mode or receipt_mode == layout_mode)
    add("mode", mode_ok, f"mode={mode} (layout={layout_mode}, receipt={receipt_mode or 'absent'})" if mode_ok
        else f"mode mismatch: receipt={receipt_mode!r} layout={layout_mode!r}")
    summary["mode"] = mode

    required = [backup_path, snapshot_dir, snapshot_manifest_path]
    if mode == "full":
        required += [exe, cmd_path, token_path, console_manifest]
    else:
        required.append(snapshot_dir / "operator.token")
    missing = []
    for p in required:
        if p.is_dir():
            continue
        if not p.is_file():
            missing.append(str(p.relative_to(kit)) + ("/" if p == snapshot_dir else ""))
    # Use the directory spelling when the snapshot directory itself is absent.
    missing = [m for m in missing if not (m == "snapshot/data/" and snapshot_dir.is_dir())]
    add("layout", not missing, "all required kit files present" if not missing else f"missing: {', '.join(missing)}")

    # --- console exe sha (or recorded live sha for state-only) ----------------
    exe_ok = False
    if mode == "full":
        if exe.is_file():
            got = sha256_file(exe)
            summary["console_exe"] = {"sha256": got, "bytes": exe.stat().st_size}
            exe_ok = got == expected
            add("console_exe_sha256", exe_ok, f"sha256 {got} ({exe.stat().st_size} bytes) {'==' if exe_ok else '!='} expected {expected}")
        else:
            add("console_exe_sha256", False, "console/summrise-console.exe missing")
    else:
        rec_sha = ""
        if isinstance(backup, dict):
            rec_sha = str(backup.get("live_console_sha256") or backup.get("expected_console_sha256") or "").lower()
        exe_ok = rec_sha == expected
        summary["console_exe"] = {"sha256": rec_sha or None, "state_only_recorded": True}
        add("console_exe_sha256", exe_ok,
            f"state-only kit: recorded live console sha {rec_sha or '<missing>'} {'==' if exe_ok else '!='} expected {expected}")

    # --- snapshot manifest (state-only snapshot: required) --------------------
    snapshot_files = sorted(p.name for p in snapshot_dir.iterdir() if p.is_file()) if snapshot_dir.is_dir() else []
    snapshot_bad = []
    snapshot_rows = []
    if snapshot_manifest_path.is_file():
        try:
            snapshot_rows, snapshot_bad, snap_listed = verify_manifest(snapshot_manifest_path, kit, snapshot_dir)
            listed_names = {rel.split("/")[-1] for rel in snap_listed}
            for name in snapshot_files:
                if name not in listed_names:
                    snapshot_bad.append(f"not in snapshot.sha256: snapshot/data/{name}")
            for rel in snap_listed:
                if not rel.startswith("snapshot/data/"):
                    snapshot_bad.append(f"snapshot.sha256 entry outside snapshot/data: {rel}")
            if isinstance(backup, dict) and backup.get("snapshot_manifest_sha256"):
                if sha256_file(snapshot_manifest_path) != str(backup["snapshot_manifest_sha256"]).lower():
                    snapshot_bad.append("snapshot.sha256 does not match backup.json snapshot_manifest_sha256")
            add("snapshot_manifest", not snapshot_bad,
                f"{len(snapshot_rows)} entries match; covers {len(snapshot_files)} snapshot file(s)"
                if not snapshot_bad else "; ".join(snapshot_bad[:6]))
        except ValueError as exc:
            snapshot_bad.append(str(exc))
            add("snapshot_manifest", False, str(exc))
    else:
        snapshot_bad.append("snapshot.sha256 missing")
        add("snapshot_manifest", False, "snapshot.sha256 missing")
    summary["snapshot_files"] = len(snapshot_files)
    summary["snapshot_manifest_entries"] = len(snapshot_rows)

    # --- console manifest (full kit only) -------------------------------------
    if mode == "full":
        if console_manifest.is_file():
            try:
                rows, bad, _ = verify_manifest(console_manifest, kit, console,
                                               must_cover=("summrise-console.exe", "run-console.cmd", "operator.token"))
                if isinstance(backup, dict) and backup.get("console_manifest_sha256"):
                    if sha256_file(console_manifest) != str(backup["console_manifest_sha256"]).lower():
                        bad.append("console.sha256 does not match backup.json console_manifest_sha256")
                add("manifest", not bad, f"{len(rows)} entries match" if not bad else "; ".join(bad[:6]))
                summary["manifest_entries"] = len(rows)
            except ValueError as exc:
                add("manifest", False, str(exc))
        else:
            add("manifest", False, "console.sha256 missing")
    else:
        add("manifest", True, "state-only kit: no console tree (snapshot.sha256 is the manifest)")

    # --- run-console.cmd flags (or receipt-recorded flags for state-only) -----
    cmd_flags = {}
    cmd_ok = False
    seed_flag = None
    seed_path = ""
    receipt_cmd = backup.get("run_console_cmd") if isinstance(backup, dict) else None
    if mode == "full":
        if cmd_path.is_file():
            try:
                cmd_flags = parse_cmd(cmd_path.read_text(encoding="utf-8", errors="replace"))
            except Exception as exc:  # noqa: BLE001
                add("run_console_cmd", False, f"unreadable: {exc}")
            else:
                cmd_ok, detail, seed_flag, seed_path = cmd_detail(cmd_flags)
                add("run_console_cmd", cmd_ok, "; ".join(detail) if detail else "parsed")
        else:
            add("run_console_cmd", False, "console/run-console.cmd missing")
    else:
        rc_flags = receipt_cmd_flags(receipt_cmd)
        if rc_flags:
            cmd_flags = rc_flags
            cmd_ok, detail, seed_flag, seed_path = cmd_detail(cmd_flags)
            add("run_console_cmd", cmd_ok, "state-only kit (receipt-recorded): " + ("; ".join(detail) if detail else "parsed"))
        else:
            add("run_console_cmd", False, "receipt has no usable run_console_cmd data")

    # --- seed free ------------------------------------------------------------
    seed_hits = []
    scan_roots = [kit / "snapshot", kit / "audit"]
    if console.is_dir():
        scan_roots.insert(0, console)
    for root in scan_roots:
        if not root.is_dir():
            continue
        for dirpath, _dirnames, filenames in os.walk(root):
            for name in filenames:
                if is_seed_name(name):
                    seed_hits.append(str((Path(dirpath) / name).relative_to(kit)))
    for value in (seed_path, cmd_flags.get("--grant-key-file", ""), cmd_flags.get("--grant-seed-file", "")):
        base = Path(str(value).replace("\\", "/")).name
        if base:
            for hit in kit.rglob(base):
                rel = str(hit.relative_to(kit))
                if rel not in seed_hits:
                    seed_hits.append(rel)
    add("seed_free", not seed_hits,
        "no grant/subkey seed file in the kit" if not seed_hits else "SEED FILE(S) IN KIT: " + ", ".join(sorted(seed_hits)))

    # --- operator token: presence only ----------------------------------------
    tok_path = token_path if mode == "full" else snapshot_dir / "operator.token"
    tok_ok = False
    if tok_path.is_file():
        size = tok_path.stat().st_size
        tok_ok = size > 0
        summary["operator_token"] = {"present": True, "bytes": size}
        add("operator_token", tok_ok, f"present ({size} bytes; value never printed or hashed)")
    else:
        add("operator_token", False, f"{tok_path.relative_to(kit)} missing")

    # --- snapshot state allowlist + data JSON decode (no values/tokens printed) ---
    data_ok = False
    data_detail = []
    data_counts = {}
    if snapshot_dir.is_dir():
        present = sorted(p.name for p in snapshot_dir.iterdir() if p.is_file())
        bad = []
        non_state = [n for n in present if not is_allowed_snapshot_name(n)]
        if non_state:
            bad.append("snapshot/data contains non-state file(s): " + ", ".join(non_state))
        for name in present:
            if not name.endswith(".json") or name in ("console-token.json",):
                continue
            try:
                obj = json.loads((snapshot_dir / name).read_text(encoding="utf-8"))
            except Exception as exc:  # noqa: BLE001
                bad.append(f"{name}: invalid JSON ({exc})")
                continue
            if name == "tokens.json":
                data_counts["tokens"] = len(obj) if isinstance(obj, list) else (len(obj.get("tokens", [])) if isinstance(obj, dict) else 0)
            elif name == "devices.json":
                data_counts["devices"] = len(obj) if isinstance(obj, list) else (len(obj.get("devices", [])) if isinstance(obj, dict) else 0)
            elif name == "workspace.json":
                if not isinstance(obj, dict):
                    bad.append("workspace.json: not an object")
                else:
                    # Console read default: an absent grant_epoch is the first epoch (1); absent
                    # policy/principals default from the persisted principal count (1 -> open).
                    raw_epoch = obj.get("grant_epoch")
                    data_counts["workspace_epoch"] = raw_epoch if raw_epoch is not None else 1
                    data_counts["workspace_epoch_present"] = "grant_epoch" in obj
                    principals_raw = obj.get("principals")
                    principals = principals_raw if isinstance(principals_raw, int) and not isinstance(principals_raw, bool) else 1
                    data_counts["workspace_principals"] = max(1, principals)
                    data_counts["workspace_policy_present"] = "policy" in obj
                    data_counts["workspace_policy_effective"] = obj.get("policy") if "policy" in obj else ("open" if max(1, principals) <= 1 else "strict")
                    data_counts["workspace_defaults_applied"] = sorted(k for k in (
                        "grant_epoch", "policy", "principals", "granted", "members",
                        "service_grants", "shares", "mesh") if k not in obj)
                    data_counts["workspace_id_sha256"] = hashlib.sha256(str(obj.get("id", "")).encode("utf-8")).hexdigest()
        absent = [n for n in REQUIRED_DATA if n not in present]
        if absent:
            bad.append("missing " + ", ".join(absent))
        data_ok = not bad
        detail_bits = [f"{len(present)} snapshot file(s)"] + [f"{k}={v}" for k, v in sorted(data_counts.items()) if k != "workspace_id_sha256"]
        data_detail = bad if bad else detail_bits
        summary["data"] = data_counts
    else:
        data_detail = ["snapshot/data/ missing"]
    add("data_json", data_ok, "; ".join(data_detail))

    # --- audit export + route/bounds/meta -------------------------------------
    audit_meta = kit / "audit" / "audit-export.meta.json"
    audit_ok = True
    if audit.is_file():
        size = audit.stat().st_size
        audit_ok = size > 0
        bits = []
        if not audit_ok:
            bits.append("audit export is empty")
        else:
            a_sha = sha256_file(audit)
            with open(audit, "rb") as fh:
                a_lines = sum(1 for _ in fh)
            bits.append(f"audit/audit-export.jsonl present ({size} bytes, {a_lines} lines, sha256 {a_sha})")
            if isinstance(backup, dict):
                src = str(backup.get("audit_export_source") or "")
                route = str(backup.get("audit_export_route") or "")
                r_sha = str(backup.get("audit_export_sha256") or "").lower()
                r_lines = backup.get("audit_export_lines")
                if src in ("live", "pre-exported", "provided-file") and not r_sha:
                    audit_ok = False
                    bits.append("receipt has no audit_export_sha256 for the audit export")
                if r_sha and r_sha != a_sha:
                    audit_ok = False
                    bits.append(f"audit sha256 mismatch: receipt {r_sha} != file {a_sha}")
                if r_lines is not None and int(r_lines) != a_lines:
                    audit_ok = False
                    bits.append(f"audit line count mismatch: receipt {r_lines} != file {a_lines}")
                bounds = parse_audit_bounds(route) if route else None
                if route and bounds is None:
                    audit_ok = False
                    bits.append(f"receipt audit_export_route has no from/to epoch-ms bounds: {route}")
                if src and src != "provided-file" and bounds is None:
                    audit_ok = False
                    bits.append("receipt audit_export_route missing from/to bounds for a fetched audit (bare /audit/export is HTTP 400 invalid_range; re-run -ExportAuditOnly)")
                if src == "skipped":
                    audit_ok = False
                    bits.append("audit_export_source=skipped but audit/audit-export.jsonl exists")
                if bounds:
                    bf = backup.get("audit_from_ms")
                    bt = backup.get("audit_to_ms")
                    if bf is not None and int(bf) != bounds[0]:
                        audit_ok = False
                        bits.append(f"receipt audit_from_ms {bf} != route from={bounds[0]}")
                    if bt is not None and int(bt) != bounds[1]:
                        audit_ok = False
                        bits.append(f"receipt audit_to_ms {bt} != route to={bounds[1]}")
                if audit_meta.is_file():
                    try:
                        am = json.loads(audit_meta.read_text(encoding="utf-8"))
                    except Exception as exc:  # noqa: BLE001
                        am = None
                        audit_ok = False
                        bits.append(f"audit-export.meta.json is not valid JSON ({exc})")
                    if isinstance(am, dict):
                        m_sha = str(am.get("sha256") or "").lower()
                        m_bytes = am.get("bytes")
                        m_lines = am.get("lines")
                        m_route = str(am.get("route") or "")
                        m_bounds = parse_audit_bounds(m_route) if m_route else None
                        if m_sha and m_sha != a_sha:
                            audit_ok = False
                            bits.append("audit-export.meta.json sha256 does not match audit-export.jsonl")
                        if m_bytes is not None and int(m_bytes) != size:
                            audit_ok = False
                            bits.append("audit-export.meta.json bytes does not match audit-export.jsonl")
                        if m_lines is not None and int(m_lines) != a_lines:
                            audit_ok = False
                            bits.append("audit-export.meta.json lines does not match audit-export.jsonl")
                        if m_route and m_bounds is None:
                            audit_ok = False
                            bits.append("audit-export.meta.json route lacks from/to epoch-ms bounds")
                        if route and m_route and m_route != route:
                            audit_ok = False
                            bits.append("audit-export.meta.json route does not match backup.json audit_export_route")
                        if src and src != "provided-file" and (not m_route or m_bounds is None):
                            audit_ok = False
                            bits.append("audit-export.meta.json has no route/bounds for the fetched audit")
                    elif am is not None:
                        audit_ok = False
                        bits.append("audit-export.meta.json is not a JSON object")
                elif src and src not in ("provided-file", "skipped"):
                    audit_ok = False
                    bits.append("audit/audit-export.meta.json missing (needed to prove route/bounds; re-run -ExportAuditOnly)")
        add("audit_export", audit_ok, "; ".join(bits))
    else:
        msg = "audit/audit-export.jsonl absent"
        if audit_meta.is_file():
            audit_ok = False
            msg += " but audit-export.meta.json exists"
        if args.require_audit:
            audit_ok = False
            add("audit_export", False, msg + " (--require-audit)")
        else:
            add("audit_export", True, msg + " (warning only; pass --require-audit for the acceptance gate)")
    summary["audit_export_bytes"] = audit.stat().st_size if audit.is_file() else None
    summary["audit_export_meta_present"] = audit_meta.is_file()

    # --- backup.json receipt --------------------------------------------------
    backup_ok = False
    if backup_path.is_file():
        if backup is None:
            add("backup_json", False, f"invalid backup.json: {backup_err}")
        else:
            probs = []
            rs = ""
            if "live_console_sha256" in backup:
                rs = str(backup.get("live_console_sha256") or "").lower()
            if not rs and "expected_console_sha256" in backup:
                rs = str(backup.get("expected_console_sha256") or "").lower()
            if rs != expected:
                probs.append(f"receipt live/expected console sha {rs or '<missing>'} != expected {expected}")
            if "excluded_seed_files" not in backup:
                probs.append("backup.json has no excluded_seed_files")
            if not mode_ok:
                probs.append("receipt mode/layout mismatch")
            if isinstance(backup.get("snapshot_manifest_sha256"), str) and backup["snapshot_manifest_sha256"]:
                if not snapshot_manifest_path.is_file() or sha256_file(snapshot_manifest_path) != backup["snapshot_manifest_sha256"].lower():
                    probs.append("snapshot manifest sha mismatch")
            for key in ("snapshot_files", "state_files_present", "state_files_absent", "excluded_seed_files"):
                if key not in backup:
                    probs.append(f"receipt missing {key}")
            if backup.get("acl_secured") is not True:
                probs.append("receipt acl_secured is not true (kit dir ACL not verified; re-run the backup with the current script or secure the kit dir)")
            else:
                if backup.get("acl_inheritance_protected") is False:
                    probs.append("receipt acl_inheritance_protected is false")
                sids = backup.get("acl_allowed_sids")
                if not isinstance(sids, list) or "S-1-5-18" not in sids or "S-1-5-32-544" not in sids:
                    probs.append("receipt acl_allowed_sids does not name SYSTEM + BUILTIN\\Administrators")
                if not backup.get("acl_icacls_command"):
                    probs.append("receipt has no acl_icacls_command")
            backup_ok = not probs
            add("backup_json", backup_ok, "receipt valid (sha, seed exclusion, manifest hashes, snapshot + state file lists, ACL secured)" if backup_ok else "; ".join(probs[:6]))
    else:
        add("backup_json", False, "backup.json missing")

    summary["mode"] = mode
    ok = all(c["ok"] for c in checks)
    doc = {"schema": 1, "tool": "verify-rollback-kit", "at": utc_now(), "kit": str(kit),
           "expected_console_sha256": expected, "mode": mode, "checks": checks, "summary": summary, "ok": ok}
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
