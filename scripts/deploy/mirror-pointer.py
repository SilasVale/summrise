#!/usr/bin/env python3
"""Read-only mirror / static release pointer check for the hub cutover and rollback window.

The mirror on `vm2` (`/var/lib/summrise`) is served by nginx (`/installers/...`). A 2.2.0 canary is
side-loaded/private by default, so the local mirror tree is the primary object; `--origin` is only
for an approved private/public distribution origin (D1):

  - the pointer `channels/release-<ch>.json` (version, channel, device sha256, artifactUrl) points
    at the expected version (`--version`, default 2.2.0) and is internally consistent with the
    release document, `SHA256SUMS` and the device artifact;
  - the version directory `releases/v<v>/<ch>/` holds exactly the expected asset set for the role
    list (default 8 roles / 22 assets; parameterize for the C5e interim 3 roles / 12 assets or the
    D3 fallback 6 roles / 18 assets), every listed file exists and hashes to `SHA256SUMS`, and
    `READY` pins `SHA256SUMS` (sha256 + newline, as the release finalizer writes it);
  - no console/shell leaf exists in the current version (C5e/final architecture), while the
    previous release directory (default `2.0.50`, 16 assets = 5 roles + 6 fixed) is still intact
    for rollback (`--previous-version ""` skips this once the rollback window closes);
  - with `--origin URL`, the approved origin serves the pointer as `no-store`, the leaves as
    `immutable`, the previous `SHA256SUMS`, and answers 404 for an unknown version leaf and for a
    retiring console leaf in the current version. Omit `--origin` for a private/side-loaded
    candidate with no served mirror.

It never edits the pointer, the mirror, the nginx config or DNS; it only reads files and does GET
requests. Release-lane `verify-release.py` remains the post-publish verifier; `candidate-check.py`
is the pre-publish candidate gate.

Usage:
  mirror-pointer.py [--mirror-root /var/lib/summrise] [--channel canary] [--version 2.2.0]
      [--pointer-version V] [--previous-version 2.0.50] [--previous-assets 16]
      [--roles launch,device,helper,desktop,hub,broker,relay,setup] [--expect-assets 22]
      [--origin https://<approved-mirror-origin>] [--out FILE]

Exit codes: 0 all checks pass, 1 any FAIL, 2 usage/IO error.
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import importlib.util
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_ROLES = "launch,device,helper,desktop,hub,broker,relay,setup"
HEX64 = re.compile(r"^[0-9a-f]{64}$")


def load_candidate_mod():
    """Reuse candidate-check.py's role -> asset-name contract so the two tools cannot drift."""
    spec = importlib.util.spec_from_file_location("candidate_check", str(HERE / "candidate-check.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


class Report:
    def __init__(self):
        self.rows = []
        self.failed = 0

    def check(self, rid: str, ok: bool, detail: str, expected="", actual=""):
        status = "PASS" if ok else "FAIL"
        if not ok:
            self.failed += 1
        self.rows.append({"id": rid, "status": status, "detail": detail,
                          "expected": expected, "actual": actual})
        print(f"{status} {rid}: {detail}")
        return ok


def parse_sums(text: str):
    rows = {}
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        m = re.match(r"^([0-9a-fA-F]{64})\s+\*?(.+)$", line.strip())
        if not m:
            raise ValueError(f"SHA256SUMS line {lineno} is not '<sha256>  <name>'")
        name = m.group(2).strip().replace("\\", "/")
        if "/" in name or ".." in name:
            raise ValueError(f"SHA256SUMS line {lineno} names a path: {name}")
        if name in rows:
            raise ValueError(f"SHA256SUMS lists {name} twice")
        rows[name] = m.group(1).lower()
    if not rows:
        raise ValueError("SHA256SUMS lists no files")
    return rows


def check_version_dir(rep: Report, root: Path, version: str, channel: str, roles, expect_assets,
                      must_be_role_exact: bool, expect_prev: bool = False):
    """Verify one `releases/v<v>/<ch>/` directory. Returns (sums, device_sha, release_doc) or None."""
    tag = "previous" if expect_prev else "current"
    d = root / "releases" / f"v{version}" / channel
    if not rep.check(f"{tag}.dir", d.is_dir(), f"{tag} version dir {'exists' if d.is_dir() else 'missing'}: {d}"):
        return None
    sums_path, ready_path, doc_name = d / "SHA256SUMS", d / "READY", f"release-{version}-{channel}.json"
    for name, p in (("SHA256SUMS", sums_path), ("READY", ready_path), (doc_name, d / doc_name)):
        rep.check(f"{tag}.{name}", p.is_file(), f"{tag} {name} {'present' if p.is_file() else 'missing'}")
    if not sums_path.is_file():
        return None
    sums_raw = sums_path.read_bytes()
    try:
        sums = parse_sums(sums_raw.decode("utf-8"))
    except Exception as exc:
        rep.check(f"{tag}.sums-parse", False, f"{tag} SHA256SUMS unparseable: {exc}")
        return None
    rep.check(f"{tag}.sums-parse", True, f"{tag} SHA256SUMS lists {len(sums)} leaves")
    if ready_path.is_file():
        ready = ready_path.read_bytes().strip().decode("utf-8", "replace")
        want = sha256_bytes(sums_raw)
        rep.check(f"{tag}.ready-pin", ready == want,
                  f"{tag} READY == sha256(SHA256SUMS)" if ready == want else f"{tag} READY does not pin SHA256SUMS (got {ready[:16]}…, expected {want[:16]}…)",
                  want, ready)
    missing, bad = [], []
    for name, want_sha in sorted(sums.items()):
        p = d / name
        if not p.is_file():
            missing.append(name)
        elif sha256_file(p) != want_sha:
            bad.append(name)
    rep.check(f"{tag}.leaves-hash", not missing and not bad,
              f"{tag} {len(sums)} listed leaves {'exist and match' if not missing and not bad else 'mismatch'}"
              + (f"; missing={missing[:4]}" if missing else "") + (f"; bad={bad[:4]}" if bad else ""))
    doc = None
    if (d / doc_name).is_file():
        try:
            doc = json.loads((d / doc_name).read_text(encoding="utf-8"))
            rep.check(f"{tag}.release-doc", isinstance(doc, dict), f"{tag} release document decodes")
        except Exception as exc:
            rep.check(f"{tag}.release-doc", False, f"{tag} release document unreadable: {exc}")
    if must_be_role_exact:
        mod = load_candidate_mod()
        expected = set(mod.expected_assets(list(roles), version, channel))
        listed_all = set(sums) | {"SHA256SUMS", "READY"}
        extra = sorted(listed_all - expected)
        lacking = sorted(expected - listed_all)
        want_n = expect_assets if expect_assets is not None else len(expected)
        rep.check(f"{tag}.asset-set", not extra and not lacking and len(listed_all) == want_n and len(expected) == want_n,
                  f"{tag} asset set {len(listed_all)}/{want_n} leaves (roles: {','.join(roles)})"
                  + (f"; missing={lacking[:4]}" if lacking else "") + (f"; extra={extra[:4]}" if extra else ""),
                  want_n, len(listed_all))
        console_like = sorted(n for n in listed_all if re.search(r"(?:^|[^a-z])(console|shell)(?:[^a-z]|$)", n.lower()))
        rep.check(f"{tag}.no-console-shell", not console_like,
                  f"{tag} no console/shell leaves" + (f"; found {console_like[:4]}" if console_like else ""))
        if d.is_dir():
            on_disk = {p.name for p in d.iterdir() if p.is_file()}
            unexpected = sorted(on_disk - listed_all - {"READY"})
            rep.check(f"{tag}.no-extra-files", not unexpected,
                      f"{tag} version dir has no unlisted files" + (f"; extra={unexpected[:4]}" if unexpected else ""))
    else:
        want_n = expect_assets
        listed_all = set(sums) | {"SHA256SUMS", "READY"}
        rep.check(f"{tag}.asset-count", want_n is None or len(listed_all) == want_n,
                  f"{tag} asset count {len(listed_all)}" + (f" (expected {want_n})" if want_n is not None else ""),
                  want_n if want_n is not None else "any", len(listed_all))
    return {"sums": sums, "doc": doc, "dir": d, "doc_name": doc_name}


# A release leaf can be hundreds of MiB (the 2.2.0 Setup is ~216 MiB and the 2.2.0 device is
# ~37 MiB). Reading a fixed 8 MiB prefix used to make origin.device-sha hash only the first 8 MiB of
# the device and fail a correct mirror; read the whole leaf (bounded well above the largest asset).
MAX_ORIGIN_BODY_BYTES = 512 << 20


def origin_get(url: str, timeout: float):
    req = urllib.request.Request(url, method="GET", headers={"Accept": "*/*"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, dict(resp.headers.items()), resp.read(MAX_ORIGIN_BODY_BYTES)
    except urllib.error.HTTPError as exc:
        return exc.code, dict(exc.headers.items()), exc.read(1 << 20)
    except Exception as exc:
        return 0, {}, str(exc).encode()


def header(headers: dict, name: str) -> str:
    for k, v in headers.items():
        if k.lower() == name.lower():
            return v
    return ""


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Read-only mirror/pointer check (local mirror + optional origin).",
                                 formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    ap.add_argument("--mirror-root", default="/var/lib/summrise")
    ap.add_argument("--channel", default="canary")
    ap.add_argument("--version", default="2.2.0", help="release whose leaves must be complete")
    ap.add_argument("--pointer-version", default=None,
                    help="version the pointer must name (default: --version; pass the previous version pre-publish)")
    ap.add_argument("--previous-version", default="2.0.50", help="rollback release that must stay servable (empty to skip)")
    ap.add_argument("--previous-assets", type=int, default=16, help="expected asset count in the previous version dir (0 to skip count)")
    ap.add_argument("--roles", default=DEFAULT_ROLES)
    ap.add_argument("--expect-assets", type=int, default=22)
    ap.add_argument("--origin", default="",
                    help="optional approved origin URL to probe over HTTP(S); omit for a side-load/private candidate")
    ap.add_argument("--timeout", type=float, default=10.0)
    ap.add_argument("--out", default="")
    args = ap.parse_args(argv)

    root = Path(args.mirror_root)
    channel = args.channel
    version = args.version
    pointer_version = args.pointer_version or version
    roles = [r.strip() for r in args.roles.split(",") if r.strip()]
    if not roles:
        print("mirror-pointer: --roles is empty", file=sys.stderr)
        return 2
    if not re.fullmatch(r"[a-z0-9]+", channel):
        print("mirror-pointer: bad --channel", file=sys.stderr)
        return 2

    rep = Report()
    pointer_path = root / "channels" / f"release-{channel}.json"
    pointer = None
    if not root.is_dir():
        rep.check("mirror.root", False, f"mirror root not found: {root}")
    else:
        rep.check("mirror.root", True, f"mirror root {root}")
    if rep.check("pointer.file", pointer_path.is_file(), f"pointer {'present' if pointer_path.is_file() else 'missing'}: {pointer_path}"):
        raw = pointer_path.read_bytes()
        try:
            pointer = json.loads(raw.decode("utf-8"))
            rep.check("pointer.json", isinstance(pointer, dict), f"pointer decodes ({len(raw)} bytes)")
        except Exception as exc:
            rep.check("pointer.json", False, f"pointer unreadable: {exc}")
    raw_pointer = pointer_path.read_bytes() if pointer_path.is_file() else b""
    pointer_sha = sha256_bytes(raw_pointer) if raw_pointer else ""

    current = None
    pointer_ver = pointer_version
    if isinstance(pointer, dict):
        pv, pc, ps, pa = (pointer.get(k) for k in ("version", "channel", "sha256", "artifactUrl"))
        rep.check("pointer.version-match", pv == pointer_version,
                  f"pointer version {pv!r} == expected {pointer_version!r}", pointer_version, pv)
        rep.check("pointer.channel-match", pc == channel,
                  f"pointer channel {pc!r} == {channel!r}", channel, pc)
        rep.check("pointer.sha256-shape", isinstance(ps, str) and bool(HEX64.fullmatch(ps or "")),
                  "pointer sha256 is 64 lowercase hex")
        is_current = pointer_ver == version
        target_roles = roles if is_current else []
        target_count = args.expect_assets if is_current else (args.previous_assets or None)
        current = check_version_dir(rep, root, pointer_ver, channel, target_roles, target_count,
                                    must_be_role_exact=is_current, expect_prev=not is_current)
        if current is not None:
            device = f"summrise-device-{pointer_ver}-{channel}.exe"
            dev_sha = current["sums"].get(device)
            rep.check("pointer.sha256-device", bool(dev_sha) and ps == dev_sha,
                      "pointer sha256 == release-device leaf in SHA256SUMS", dev_sha, ps)
            want_tail = f"/releases/v{pointer_ver}/{channel}/{device}"
            rep.check("pointer.artifactUrl", isinstance(pa, str) and pa.endswith(want_tail),
                      f"pointer artifactUrl targets {want_tail}", want_tail, pa)
            doc = current.get("doc")
            if isinstance(doc, dict):
                rep.check("doc.version", doc.get("version") in (None, pointer_ver),
                          f"release document version {doc.get('version')!r} == {pointer_ver!r}" if doc.get("version") is not None else "release document carries no version field (artifactUrl/sha256 checked)")
                rep.check("doc.channel", doc.get("channel") in (None, channel),
                          f"release document channel {doc.get('channel')!r} == {channel!r}")
                rep.check("doc.sha256-device", doc.get("sha256") == dev_sha,
                          "release document sha256 == device leaf", dev_sha, doc.get("sha256"))
                rep.check("doc.artifactUrl", doc.get("artifactUrl") == pa,
                          "release document artifactUrl == pointer artifactUrl")
            if is_current:
                inv_path = current["dir"] / "inventory.json"
                if rep.check("current.inventory", inv_path.is_file(), f"inventory.json {'present' if inv_path.is_file() else 'missing'}"):
                    try:
                        inv = json.loads(inv_path.read_text(encoding="utf-8"))
                        rep.check("current.inventory-json", isinstance(inv, dict), "inventory.json decodes")
                    except Exception as exc:
                        inv = None
                        rep.check("current.inventory-json", False, f"inventory.json unreadable: {exc}")
                    if isinstance(inv, dict):
                        arts = inv.get("artifacts")
                        if isinstance(arts, dict):
                            mod = load_candidate_mod()
                            want = {r: mod.role_assets(r, version, channel)[0] for r in roles}
                            rep.check("current.inventory-roles", arts == want,
                                      f"inventory artifacts map covers the expected roles ({len(roles)})",
                                      sorted(want), sorted(arts) if isinstance(arts, dict) else arts)
                        elif "artifacts" in inv:
                            rep.check("current.inventory-roles", False, "inventory artifacts is not an object")
                        if "version" in inv:
                            rep.check("current.inventory-version", inv.get("version") == version,
                                      f"inventory version {inv.get('version')!r} == {version!r}")
            else:
                rep.check("current.not-required", True,
                          f"--version {version} leaves not checked while pointer names {pointer_ver} (pre-publish/rollback mode)")
    # Previous release directory retained for rollback (rollback window) when it is not the pointer target.
    prev = current if pointer_ver == args.previous_version and current is not None else None
    if args.previous_version and pointer_ver != args.previous_version:
        prev = check_version_dir(rep, root, args.previous_version, channel, [], args.previous_assets or None, False, expect_prev=True)
    if args.previous_version and prev is not None:
        dev_prev = f"summrise-device-{args.previous_version}-{channel}.exe"
        rep.check("previous.device", dev_prev in prev["sums"], f"previous device leaf present ({dev_prev})")
        setup_prev = f"SummriseSetup-{args.previous_version}-{channel}.exe"
        rep.check("previous.setup", setup_prev in prev["sums"], f"previous setup leaf present ({setup_prev})")

    # Optional origin probes.
    origin = args.origin.rstrip("/")
    if origin:
        base = f"{origin}/installers"
        ptr_url = f"{base}/release-{channel}.json"
        status, headers, body = origin_get(ptr_url, args.timeout)
        rep.check("origin.pointer-status", status == 200, f"GET {ptr_url} -> {status}", 200, status)
        if status == 200:
            rep.check("origin.pointer-bytes", body == raw_pointer,
                      f"origin pointer bytes == local pointer ({len(body)} B, sha {sha256_bytes(body)[:16]}…)")
            cc = header(headers, "Cache-Control")
            rep.check("origin.pointer-cache", "no-store" in cc.lower(),
                      f"origin pointer Cache-Control includes no-store (got {cc!r})", "no-store", cc)
        vdir_url = f"{base}/releases/v{pointer_ver}/{channel}"
        if current is not None:
            dev = f"summrise-device-{pointer_ver}-{channel}.exe"
            dev_sha = current["sums"].get(dev)
            status, headers, body = origin_get(f"{vdir_url}/{dev}", args.timeout)
            rep.check("origin.device-status", status == 200, f"GET {vdir_url}/{dev} -> {status}", 200, status)
            if status == 200:
                got = sha256_bytes(body)
                rep.check("origin.device-sha", got == dev_sha,
                          f"origin device leaf sha {got[:16]}… == SHA256SUMS {str(dev_sha)[:16]}…", dev_sha, got)
                cc = header(headers, "Cache-Control")
                rep.check("origin.device-cache", "immutable" in cc.lower(),
                          f"origin leaf Cache-Control includes immutable (got {cc!r})", "immutable", cc)
            rel_doc = f"release-{pointer_ver}-{channel}.json"
            status, _, body = origin_get(f"{vdir_url}/{rel_doc}", args.timeout)
            local_doc = (current["dir"] / rel_doc).read_bytes() if (current["dir"] / rel_doc).is_file() else b""
            rep.check("origin.release-doc", status == 200 and body == local_doc,
                      f"GET {vdir_url}/{rel_doc} -> {status}; bytes == local" if status == 200 else f"GET {vdir_url}/{rel_doc} -> {status}", 200, status)
        # A retiring console leaf in the final version must not be served (404); the previous
        # 2.0.50 console leaf legitimately remains during the rollback window.
        if pointer_ver == version:
            console_leaf = f"summrise-console-{pointer_ver}-{channel}.exe"
            status, _, _ = origin_get(f"{vdir_url}/{console_leaf}", args.timeout)
            rep.check("origin.current-no-console", status == 404,
                      f"GET console leaf in v{pointer_ver} -> {status} (expected 404)", 404, status)
        status, _, _ = origin_get(f"{base}/releases/v9.9.9/{channel}/SHA256SUMS", args.timeout)
        rep.check("origin.unknown-404", status == 404,
                  f"GET unknown version leaf -> {status} (expected 404)", 404, status)
        if prev is not None:
            status, _, body = origin_get(f"{base}/releases/v{args.previous_version}/{channel}/SHA256SUMS", args.timeout)
            local_sums = (prev["dir"] / "SHA256SUMS").read_bytes()
            rep.check("origin.previous-sums", status == 200 and body == local_sums,
                      f"GET previous SHA256SUMS -> {status}; bytes == local" if status == 200 else f"GET previous SHA256SUMS -> {status}", 200, status)

    pointer_info = None
    if isinstance(pointer, dict):
        pointer_info = {"path": str(pointer_path), "sha256": pointer_sha, "bytes": len(raw_pointer),
                        "version": pointer.get("version"), "channel": pointer.get("channel"),
                        "device_sha256": pointer.get("sha256"), "artifactUrl": pointer.get("artifactUrl")}
    report = {"schema": "mirror-pointer.v1", "at": utc_now(), "mirror_root": str(root),
              "channel": channel, "version": version, "pointer": pointer_info,
              "previous_version": args.previous_version or None,
              "origin": origin or None, "ok": rep.failed == 0,
              "rows": rep.rows, "failed": rep.failed, "passed": len(rep.rows) - rep.failed}
    if args.out:
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        try:
            os.chmod(args.out, 0o600)
        except OSError:
            pass
    if rep.failed:
        print(f"mirror-pointer: MIRROR_POINTER_FAIL ({rep.failed} FAIL of {len(rep.rows)})")
        return 1
    print(f"mirror-pointer: MIRROR_POINTER_OK ({len(rep.rows)} checks; pointer={pointer_info['version'] if pointer_info else '?'} "
          f"{channel} sha={pointer_sha[:16]}…; previous={args.previous_version or 'skipped'})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
