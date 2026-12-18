#!/usr/bin/env python3
"""Read-only candidate-before-pointer gate for a 2.2.0 canary candidate asset directory.

Checks a candidate bundle/draft asset directory **before** any pointer advance or GitHub release publication:

  - the expected asset set for the chosen roles (default 8 roles / 22 assets; `--expected-roles`
    parameterizes the fallback shape, 6 roles / 18 assets = launch,device,setup,hub,broker,relay),
    with the canonical release names and sidecar convention: sidecar replaces the release
    extension (`.exe`/`.zip`/`.json`, i.e. `Path(artifact).with_suffix('.sidecar.json')`) and is
    appended for the extensionless Linux names (e.g. `SummriseSetup-2.2.0-canary.sidecar.json`,
    `inventory.sidecar.json`, `summrise-hub-2.2.0-canary-linux-x86_64.sidecar.json`);
  - `SHA256SUMS` covers every asset (except itself and READY) and every listed hash matches;
  - `READY` is present; `inventory.json` decodes and names the expected assets (or roles);
  - `release-<v>-<ch>.json` names the Windows device artifact, whose sha256 matches the file;
  - every `.sidecar.json` decodes (and its version/channel, when present, matches);
  - per-role signing keys (release-impl-taskbook §1.2): Windows artifacts
    (`launch`,`device`,`helper`,`desktop`,`setup`) are verified with the **launcher** public key;
    Linux artifacts (`hub`,`broker`,`relay`) with the **release** public key; the release document
    and `inventory.json` sidecars with the **release** key and the release document's internal
    signatures with `verify-document` (release key). Invocations recorded in the evidence:
      summrise-release verify-artifact --artifact A --sidecar S --public-key <launcher|release>
          --version V --channel C
      summrise-release verify-document --document release-<v>-<ch>.json --public-key <release>
          --version V --channel C
    `--skip-signature-check` is an offline-review escape hatch only (recorded SKIPPED; not acceptance
    evidence);
  - no `summrise-console*` / `summrise-shell*` asset exists anywhere;
  - the public pointer is still at the previous release (`--previous-version`, default 2.0.50) with
    the optional `--previous-pointer-sha`; the candidate is NOT the published pointer yet.
    The 2.2.0 release may be published and then move the pointer: point `--pointer-file` at the
    recorded previous pointer snapshot (or pass `--pointer-url` against the approved origin);
    `--skip-pointer-check` is an offline-rehearsal escape hatch only, never acceptance.

This is a deploy-side precondition/evidence gate. It does not replace the release verifier
(`verify-release.py`) or the mirror/pointer check (`mirror-pointer.py`); candidate mode and the
role list are owned there (D3/D10/D16). Release R1 switches the release assets after P1/P2/C5e; both the
8-role/22-asset and 6-role/18-asset shapes are supported through `--expected-roles` (and asset names
are the canonical `release-impl-taskbook.md` §1.2 table). No network mutation; only GET on the
pointer URL (or `--pointer-file`).

Usage:
  candidate-check.py --candidate-dir DIR [--version 2.2.0] [--channel canary]
      [--expected-roles launch,device,helper,desktop,hub,broker,relay,setup]
      [--expected-count N]
      --launcher-public-key HEX --release-public-key HEX [--release-cmd summrise-release]
      (--pointer-url URL | --pointer-file FILE | --skip-pointer-check)
      [--previous-version 2.0.50] [--previous-pointer-sha HEX] [--out FILE]

Fallback example:
  --expected-roles launch,device,setup,hub,broker,relay --expected-count 18

Exit codes: 0 all checks PASS, 1 any FAIL, 2 usage/IO.
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

DEFAULT_ROLES = "launch,device,helper,desktop,hub,broker,relay,setup"
FALLBACK_ROLES = "launch,device,setup,hub,broker,relay"  # 6 roles / 18 assets
LAUNCHER_ROLES = {"launch", "device", "helper", "desktop", "setup"}
LINUX_ROLES = {"hub", "broker", "relay"}
WINDOWS_EXE_ROLES = {"launch", "device", "helper", "setup"}
ALL_ROLES = LAUNCHER_ROLES | LINUX_ROLES
FIXED = ["SHA256SUMS", "READY"]
HEX64 = re.compile(r"^[0-9a-f]{64}$")
ROLE_NAME = re.compile(r"^(?:summrise-([a-z0-9]+)-|Summrise(Setup|Desktop)-)")
SIGNATURE_DOC = "summrise-release verify-artifact --artifact A --sidecar S --public-key <launcher|release> --version V --channel C"
SIGNATURE_DOC_DOC = "summrise-release verify-document --document release-<v>-<ch>.json --public-key <release> --version V --channel C"


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def sidecar_name(artifact: str) -> str:
    """Canonical sidecar name: replace release extension for `.exe`/`.zip`/`.json`; else append.

    The extensionless Linux stems contain dots in the version (`...-2.2.0-canary-linux-x86_64`), so
    `Path.suffix` cannot be used to decide; the release extension table is explicit.
    """
    for ext in (".exe", ".zip", ".json"):
        if artifact.endswith(ext):
            return artifact[: -len(ext)] + ".sidecar.json"
    return artifact + ".sidecar.json"


def role_key(role: str) -> str:
    if role in LAUNCHER_ROLES:
        return "launcher"
    if role in LINUX_ROLES:
        return "release"
    raise ValueError(f"unknown role {role!r}; known roles: launch,device,helper,desktop,hub,broker,relay,setup")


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
    return [base, sidecar_name(base)]


def expected_assets(roles, version, channel):
    names = []
    for role in roles:
        names.extend(role_assets(role, version, channel))
    rel = f"release-{version}-{channel}.json"
    names.append(rel)
    names.append(sidecar_name(rel))
    names.append("inventory.json")
    names.append(sidecar_name("inventory.json"))
    names.extend(FIXED)
    return names


def verify_items(roles, version, channel):
    """Sidecar items to verify and the signing key each must use (release-impl-taskbook §1.2)."""
    items = []
    for role in roles:
        art, side = role_assets(role, version, channel)
        items.append({"artifact": art, "sidecar": side, "key": role_key(role), "what": f"role {role}"})
    rel = f"release-{version}-{channel}.json"
    items.append({"artifact": rel, "sidecar": sidecar_name(rel), "key": "release", "what": "release document"})
    items.append({"artifact": "inventory.json", "sidecar": sidecar_name("inventory.json"), "key": "release", "what": "inventory"})
    return items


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


def resolve_release_cmd(cmd: str) -> str:
    if "/" in cmd:
        p = Path(cmd)
        if not p.is_file() or not os.access(p, os.X_OK):
            raise RuntimeError(f"--release-cmd is not an executable file: {cmd}")
        return str(p)
    found = shutil.which(cmd)
    if not found:
        raise RuntimeError(f"--release-cmd not found on PATH: {cmd} (pass --release-cmd PATH; ordinarily summrise-release)")
    return found


def run_verifier(cmd: str, subcmd: str, args_list, timeout: float):
    try:
        proc = subprocess.run([cmd, subcmd, *args_list], capture_output=True, text=True, timeout=timeout)
    except Exception as exc:  # noqa: BLE001 - report, never traceback
        return 127, f"{type(exc).__name__}: {exc}"
    lines = [ln.strip() for ln in (proc.stdout + "\n" + proc.stderr).splitlines() if ln.strip()]
    return proc.returncode, (lines[0][:180] if lines else "")


def main(argv):
    ap = argparse.ArgumentParser(prog="candidate-check.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--candidate-dir", required=True)
    ap.add_argument("--version", default="2.2.0", help="release version (default 2.2.0)")
    ap.add_argument("--channel", default="canary", choices=["canary", "stable"])
    ap.add_argument("--expected-roles", default=DEFAULT_ROLES,
                    help=f"comma-separated roles (default 8 roles/22 assets; fallback 6 roles/18 assets: {FALLBACK_ROLES})")
    ap.add_argument("--expected-count", type=int, default=None)
    ap.add_argument("--launcher-public-key", default=None, help="64-hex launcher public key (Windows artifacts)")
    ap.add_argument("--release-public-key", default=None, help="64-hex release public key (Linux artifacts + release doc/inventory)")
    ap.add_argument("--release-cmd", default="summrise-release", help="summrise-release binary (default: PATH lookup)")
    ap.add_argument("--skip-signature-check", action="store_true",
                    help="offline review only: skip sidecar/document signature verification (recorded SKIPPED)")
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
    if not roles:
        print("candidate-check: --expected-roles is empty", file=sys.stderr)
        return 2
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

    launcher_key = (args.launcher_public_key or "").lower()
    release_key = (args.release_public_key or "").lower()
    release_cmd = None
    if not args.skip_signature_check:
        missing = []
        if not launcher_key:
            missing.append("--launcher-public-key")
        if not release_key:
            missing.append("--release-public-key")
        if missing:
            print(f"candidate-check: signature verification needs {' and '.join(missing)} (or --skip-signature-check for an offline review only)", file=sys.stderr)
            return 2
        if not HEX64.match(launcher_key):
            print("candidate-check: --launcher-public-key must be 64 hex", file=sys.stderr)
            return 2
        if not HEX64.match(release_key):
            print("candidate-check: --release-public-key must be 64 hex", file=sys.stderr)
            return 2
        try:
            release_cmd = resolve_release_cmd(args.release_cmd)
        except RuntimeError as exc:
            print(f"candidate-check: {exc}", file=sys.stderr)
            return 2

    checks = []
    summary = {"signature_check": "pending", "expected_assets": expected}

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

    legacy_sidecars = [
        n for n in files
        if n.endswith((".exe.sidecar.json", ".zip.sidecar.json"))
        or n == "inventory.json.sidecar.json"
        or (n.startswith("release-") and n.endswith(".json.sidecar.json"))
    ]
    add("canonical_sidecar_names", not legacy_sidecars,
        "sidecar names use with_suffix('.sidecar.json') (Linux extensionless names append)"
        if not legacy_sidecars else f"non-canonical appended sidecars: {', '.join(legacy_sidecars)}")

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

    # sidecar structure (canonical names are in asset_set; these decode and carry matching facts)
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

    # signature verification: Windows roles -> launcher key; Linux roles + release doc/inventory -> release key
    items = verify_items(roles, args.version, args.channel)
    if args.skip_signature_check:
        add("sidecar_signatures", True, "SKIPPED by --skip-signature-check (offline review only; not acceptance evidence)")
        add("release_doc_signatures", True, "SKIPPED by --skip-signature-check (offline review only; not acceptance evidence)")
        summary["signature_check"] = "skipped"
    else:
        keys = {"launcher": launcher_key, "release": release_key}
        bad = []
        for item in items:
            rc, out = run_verifier(release_cmd, "verify-artifact", [
                "--artifact", str(cdir / item["artifact"]),
                "--sidecar", str(cdir / item["sidecar"]),
                "--public-key", keys[item["key"]],
                "--version", args.version,
                "--channel", args.channel,
            ], args.timeout)
            if rc != 0:
                bad.append(f"{item['what']} {item['artifact']} ({item['key']} key) rc={rc}: {out}")
        win = [r for r in roles if r in LAUNCHER_ROLES]
        lin = [r for r in roles if r in LINUX_ROLES]
        map_detail = (f"Windows launcher key: {','.join(win) if win else 'none'}; "
                      f"Linux release key: {','.join(lin) if lin else 'none'}; release-doc+inventory release key")
        add("sidecar_signatures", not bad,
            f"{len(items)} sidecars verify with per-role keys ({map_detail}); invocation: {SIGNATURE_DOC}"
            if not bad else "; ".join(bad[:5]))
        rc, out = run_verifier(release_cmd, "verify-document", [
            "--document", str(cdir / rel_name),
            "--public-key", release_key,
            "--version", args.version,
            "--channel", args.channel,
        ], args.timeout)
        add("release_doc_signatures", rc == 0,
            f"{rel_name} internal signatures verify with the release key; invocation: {SIGNATURE_DOC_DOC}"
            if rc == 0 else f"verify-document failed for {rel_name} rc={rc}: {out}")
        summary["signature_check"] = "verified"
        summary["signature_policy"] = {
            "launcher_roles": win,
            "release_roles": lin,
            "release_doc_and_inventory": "release",
            "launcher_public_key": launcher_key,
            "release_public_key": release_key,
            "release_cmd": release_cmd,
            "sidecar_invocation": SIGNATURE_DOC,
            "document_invocation": SIGNATURE_DOC_DOC,
        }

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
    summary["fallback_roles"] = FALLBACK_ROLES
    summary["pointer"] = pointer_doc
    doc = {"schema": 1, "tool": "candidate-check", "at": utc_now(), "candidate_dir": str(cdir),
           "version": args.version, "channel": args.channel, "roles": roles,
           "expected_assets": expected, "checks": checks, "summary": summary, "ok": ok}
    try:
        write_out(args.out, doc)
    except OSError as exc:
        print(f"candidate-check: warning: could not write {args.out}: {exc}", file=sys.stderr)
    if ok:
        sig = "signatures skipped" if args.skip_signature_check else "signatures verified"
        print(f"candidate-check: CANDIDATE_OK {len(expected)} assets ({len(roles)} roles; {sig}); pointer untouched")
        return 0
    print("candidate-check: CANDIDATE_FAIL", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
