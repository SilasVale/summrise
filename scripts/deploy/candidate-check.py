#!/usr/bin/env python3
"""Read-only candidate-before-pointer gate for a 2.1.0 candidate asset directory.

Checks a candidate bundle/draft asset directory **before** any pointer advance or S4 finalize:

  - the expected asset set for the chosen roles (default 8 roles / 22 assets; `--expected-roles`
    parameterizes the fallback shape), with the documented names/suffixes;
  - `SHA256SUMS` covers every asset (except itself and READY) and every listed hash matches;
  - `READY` is present; `inventory.json` decodes and names the expected assets (or roles);
  - `release-<v>-<ch>.json` names the Windows device artifact, whose sha256 matches the file;
  - every `.sidecar.json` decodes (and its version/channel, when present, matches);
  - no `summrise-console*` / `summrise-shell*` asset exists anywhere;
  - the public pointer is still at the previous release (`--previous-version`, default 2.0.50) with
    the optional `--previous-pointer-sha`; the candidate is NOT the published pointer yet.

This is a deploy-side precondition/evidence gate. It does not replace the release lane's finalizer
or verifier (`finalize-release.py` / `verify-release.py` / S4/S6); candidate mode and the role list
are owned there (D3/D10). No network mutation; only GET on the pointer URL (or `--pointer-file`).

Usage:
  candidate-check.py --candidate-dir DIR --version 2.1.0 [--channel canary]
      [--expected-roles launch,device,helper,desktop,hub,broker,relay,setup]
      (--pointer-url URL | --pointer-file FILE | --skip-pointer-check)
      [--previous-version 2.0.50] [--previous-pointer-sha HEX] [--out FILE]

Exit codes: 0 all checks PASS, 1 any FAIL, 2 usage/IO.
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
import urllib.error
import urllib.request
from pathlib import Path

DEFAULT_ROLES = "launch,device,helper,desktop,hub,broker,relay,setup"
WINDOWS_EXE_ROLES = {"launch", "device", "helper", "setup"}
LINUX_ROLES = {"hub", "broker", "relay"}
FIXED = ["SHA256SUMS", "READY"]
HEX64 = re.compile(r"^[0-9a-f]{64}$")
ROLE_NAME = re.compile(r"^(?:summrise-([a-z0-9]+)-|Summrise(Setup|Desktop)-)")


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def role_assets(role: str, version: str, channel: str):
    if role == "desktop":
        base = f"SummriseDesktop-{version}-{channel}.zip"
    elif role == "setup":
        base = f"SummriseSetup-{version}-{channel}.exe"
    elif role in LINUX_ROLES:
        base = f"summrise-{role}-{version}-{channel}-linux-x86_64"
    elif role in WINDOWS_EXE_ROLES:
        base = f"summrise-{role}-{version}-{channel}.exe"
    else:
        raise ValueError(f"unknown role {role!r}; known roles: launch,device,helper,desktop,hub,broker,relay,setup")
    return [base, base + ".sidecar.json"]


def expected_assets(roles, version, channel):
    names = []
    for role in roles:
        names.extend(role_assets(role, version, channel))
    names.append(f"release-{version}-{channel}.json")
    names.append(f"release-{version}-{channel}.json.sidecar.json")
    names.append("inventory.json")
    names.append("inventory.json.sidecar.json")
    names.extend(FIXED)
    return names


def parse_sums(text):
    rows = []
    for lineno, line in enumerate(text.splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        m = re.match(r"^([0-9a-fA-F]{64})\s+\*?(.+)$", line)
        if not m:
            raise ValueError(f"SHA256SUMS line {lineno} is not '<sha256>  <name>': {line[:80]!r}")
        rows.append((m.group(1).lower(), m.group(2).strip().replace("\\", "/")))
    return rows


def write_out(path, doc):
    if not path:
        return
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = tempfile.mkstemp(prefix=".candidate-check.", dir=str(p.parent))
    os.write(fd, (json.dumps(doc, indent=2) + "\n").encode("utf-8"))
    os.fchmod(fd, 0o600)
    os.close(fd)
    os.replace(tmp, p)


def fetch_pointer(args):
    if args.pointer_file:
        p = Path(args.pointer_file)
        return p.read_bytes(), str(p)
    req = urllib.request.Request(args.pointer_url, headers={"Accept": "application/json"}, method="GET")
    with urllib.request.urlopen(req, timeout=args.timeout) as resp:
        return resp.read(1 << 20), args.pointer_url


def main(argv):
    ap = argparse.ArgumentParser(prog="candidate-check.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--candidate-dir", required=True)
    ap.add_argument("--version", required=True)
    ap.add_argument("--channel", default="canary", choices=["canary", "stable"])
    ap.add_argument("--expected-roles", default=DEFAULT_ROLES)
    ap.add_argument("--expected-count", type=int, default=None)
    ap.add_argument("--pointer-url", default=None)
    ap.add_argument("--pointer-file", default=None)
    ap.add_argument("--skip-pointer-check", action="store_true")
    ap.add_argument("--previous-version", default="2.0.50")
    ap.add_argument("--previous-pointer-sha", default=None)
    ap.add_argument("--timeout", type=float, default=30.0)
    ap.add_argument("--out", default=None)
    args = ap.parse_args(argv)

    if not re.match(r"^[0-9]+\.[0-9]+\.[0-9]+$", args.version):
        print("candidate-check: --version must be X.Y.Z", file=sys.stderr)
        return 2
    if not args.skip_pointer_check and not (args.pointer_url or args.pointer_file):
        print("candidate-check: provide --pointer-url or --pointer-file (or --skip-pointer-check for an offline review)", file=sys.stderr)
        return 2
    if args.pointer_url and args.pointer_file:
        print("candidate-check: --pointer-url and --pointer-file are mutually exclusive", file=sys.stderr)
        return 2
    roles = [r.strip() for r in args.expected_roles.split(",") if r.strip()]
    try:
        expected = expected_assets(roles, args.version, args.channel)
    except ValueError as exc:
        print(f"candidate-check: {exc}", file=sys.stderr)
        return 2
    if args.expected_count is not None and args.expected_count != len(expected):
        print(f"candidate-check: --expected-count {args.expected_count} != {len(expected)} assets for roles {roles}", file=sys.stderr)
        return 2
    cdir = Path(args.candidate_dir)
    if not cdir.is_dir():
        print(f"candidate-check: candidate dir does not exist: {cdir}", file=sys.stderr)
        return 2

    checks = []
    summary = {}

    def add(name, ok, detail):
        checks.append({"name": name, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {name}: {detail}")

    files = sorted(p.name for p in cdir.iterdir() if p.is_file())
    present = set(files)
    missing = [n for n in expected if n not in present]
    add("asset_set", not missing, f"{len(expected)} expected assets present" if not missing else f"missing: {', '.join(missing)}; expected roles {roles}")

    forbidden = [n for n in files if n.startswith("summrise-console") or n.startswith("summrise-shell")]
    add("no_console_or_shell", not forbidden, "no console/shell asset in the candidate" if not forbidden else f"forbidden assets: {', '.join(forbidden)}")

    expected_roles = set(roles)
    unexpected = []
    for n in files:
        m = ROLE_NAME.match(n)
        if not m:
            continue
        if m.group(1):
            role = m.group(1)
        elif m.group(2):
            role = m.group(2).lower()
        else:
            continue
        if role not in expected_roles and role not in ("console", "shell"):
            unexpected.append(n)
    add("no_unexpected_role_assets", not unexpected, "no extra role assets" if not unexpected else f"unexpected role assets: {', '.join(unexpected)}")
    summary["asset_count"] = len(files)
    summary["expected_assets"] = expected

    # SHA256SUMS
    sums_path = cdir / "SHA256SUMS"
    sums_rows = []
    if sums_path.is_file():
        try:
            sums_rows = parse_sums(sums_path.read_text(encoding="utf-8"))
            bad = []
            for sha, name in sums_rows:
                p = cdir / name
                if not p.is_file():
                    bad.append(f"missing {name}")
                elif sha256_file(p) != sha:
                    bad.append(f"sha mismatch {name}")
                if name.startswith("summrise-console") or name.startswith("summrise-shell"):
                    bad.append(f"forbidden {name}")
            listed = {name for _, name in sums_rows}
            must_be_listed = [n for n in expected if n not in ("SHA256SUMS", "READY")]
            absent = [n for n in must_be_listed if n not in listed]
            if absent:
                bad.append("not covered: " + ", ".join(absent))
            add("sha256sums", not bad, f"{len(sums_rows)} entries verify and cover the candidate" if not bad else "; ".join(bad[:6]))
        except ValueError as exc:
            add("sha256sums", False, str(exc))
    else:
        add("sha256sums", False, "SHA256SUMS missing")
    summary["sha256sums_entries"] = len(sums_rows)

    # READY
    ready = cdir / "READY"
    ready_ok = ready.is_file() and ready.stat().st_size > 0
    add("ready", ready_ok, f"READY present ({ready.stat().st_size} bytes)" if ready_ok else "READY missing or empty")

    # inventory.json
    inv_ok = False
    inv_detail = "inventory.json missing"
    if (cdir / "inventory.json").is_file():
        try:
            inv_raw = (cdir / "inventory.json").read_text(encoding="utf-8")
            inv = json.loads(inv_raw)
            inv_ok = True
            inv_detail = "inventory.json decodes"
            missing_names = [n for n in expected if n not in inv_raw]
            if missing_names:
                roles_present = all(r in inv_raw for r in roles)
                if roles_present:
                    inv_detail += f"; names absent but all {len(roles)} role names present"
                else:
                    inv_ok = False
                    inv_detail += f"; does not name assets ({', '.join(missing_names[:5])}) nor all roles"
            if isinstance(inv, dict) and "version" in inv and inv["version"] != args.version:
                inv_ok = False
                inv_detail += f"; version {inv['version']!r} != {args.version}"
        except Exception as exc:
            inv_ok = False
            inv_detail = f"inventory.json invalid: {exc}"
    add("inventory", inv_ok, inv_detail)

    # release-<v>-<ch>.json
    rel_name = f"release-{args.version}-{args.channel}.json"
    rel_ok = False
    rel_detail = f"{rel_name} missing"
    if (cdir / rel_name).is_file():
        try:
            rel = json.loads((cdir / rel_name).read_text(encoding="utf-8"))
            device_asset = f"summrise-device-{args.version}-{args.channel}.exe"
            problems = []
            if not isinstance(rel, dict):
                problems.append("not an object")
            else:
                if rel.get("version") != args.version:
                    problems.append(f"version {rel.get('version')!r} != {args.version}")
                if rel.get("channel") not in (None, args.channel):
                    problems.append(f"channel {rel.get('channel')!r} != {args.channel}")
                artifact_url = rel.get("artifactUrl")
                if artifact_url is not None and not str(artifact_url).endswith("/" + device_asset):
                    problems.append(f"artifactUrl does not end with {device_asset}")
                sha = str(rel.get("sha256", "")).lower()
                dp = cdir / device_asset
                if not dp.is_file():
                    problems.append(f"{device_asset} missing")
                elif not HEX64.match(sha) or sha256_file(dp) != sha:
                    problems.append(f"sha256 does not match {device_asset}")
            rel_ok = not problems
            rel_detail = f"{rel_name} names {device_asset} with matching sha" if rel_ok else "; ".join(problems)
        except Exception as exc:
            rel_ok = False
            rel_detail = f"{rel_name} invalid: {exc}"
    add("release_json", rel_ok, rel_detail)

    # sidecars decode; version/channel match when present
    sidecar_bad = []
    sidecar_count = 0
    for name in expected:
        if not name.endswith(".sidecar.json"):
            continue
        p = cdir / name
        if not p.is_file():
            sidecar_bad.append(f"missing {name}")
            continue
        sidecar_count += 1
        try:
            sc = json.loads(p.read_text(encoding="utf-8"))
            if not isinstance(sc, dict):
                sidecar_bad.append(f"{name}: not an object")
                continue
            if "version" in sc and sc["version"] != args.version:
                sidecar_bad.append(f"{name}: version {sc['version']!r}")
            if "channel" in sc and sc["channel"] != args.channel:
                sidecar_bad.append(f"{name}: channel {sc['channel']!r}")
        except Exception as exc:
            sidecar_bad.append(f"{name}: invalid JSON ({exc})")
    add("sidecars", not sidecar_bad, f"{sidecar_count} sidecars decode with matching version/channel" if not sidecar_bad else "; ".join(sidecar_bad[:6]))

    # pointer untouched
    pointer_doc = {"checked": False}
    if args.skip_pointer_check:
        add("pointer_untouched", True, "SKIPPED by --skip-pointer-check (not acceptance evidence)")
    else:
        try:
            raw, source = fetch_pointer(args)
            raw_sha = hashlib.sha256(raw).hexdigest()
            pdoc = json.loads(raw.decode("utf-8"))
            pver = pdoc.get("version") if isinstance(pdoc, dict) else None
            problems = []
            if pver == args.version:
                problems.append(f"pointer is already {args.version} (candidate-before-pointer violated)")
            elif pver != args.previous_version:
                problems.append(f"pointer version {pver!r} is neither previous {args.previous_version!r} nor candidate {args.version!r}")
            if args.previous_pointer_sha and raw_sha != args.previous_pointer_sha.lower():
                problems.append(f"pointer sha {raw_sha} != expected previous sha {args.previous_pointer_sha.lower()}")
            pointer_doc = {"checked": True, "source": source, "version": pver, "sha256": raw_sha,
                           "bytes": len(raw), "previous_version": args.previous_version, "ok": not problems}
            add("pointer_untouched", not problems, f"pointer still {pver} (sha {raw_sha[:16]}…, {len(raw)} bytes)" if not problems else "; ".join(problems))
        except Exception as exc:
            pointer_doc = {"checked": True, "ok": False, "error": str(exc)}
            add("pointer_untouched", False, f"could not read/verify the pointer: {exc}")

    ok = all(c["ok"] for c in checks)
    summary["candidate_dir"] = str(cdir)
    summary["version"] = args.version
    summary["channel"] = args.channel
    summary["expected_roles"] = roles
    summary["pointer"] = pointer_doc
    doc = {"schema": 1, "tool": "candidate-check", "at": utc_now(), "candidate_dir": str(cdir),
           "version": args.version, "channel": args.channel, "roles": roles,
           "expected_assets": expected, "checks": checks, "summary": summary, "ok": ok}
    try:
        write_out(args.out, doc)
    except OSError as exc:
        print(f"candidate-check: warning: could not write {args.out}: {exc}", file=sys.stderr)
    if ok:
        print(f"candidate-check: CANDIDATE_OK {len(expected)} assets ({len(roles)} roles); pointer untouched")
        return 0
    print("candidate-check: CANDIDATE_FAIL", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
