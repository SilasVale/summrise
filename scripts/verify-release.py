#!/usr/bin/env python3
"""Read-only release acceptance verifier (HTTP + git only; no MCP, no mutation).

Turns the acceptance matrix in
  .superpowers/sdd/round36-release/release-2.0.43-plan-v2.md
into one repeatable, idempotent check.

WHAT IT CHECKS
  A  pointer         optional, only with --pointer-url: GET of the channel pointer
                     (200 / expected bytes / raw sha256 / version / sha256 / artifactUrl,
                     and that the pointer advanced past --pointer-previous). A 2.2.0
                     canary is side-loaded from a private mirror and may have no public
                     pointer yet; omit --pointer-url for that mode (recorded as skipped).
  B  all leaves       HEAD 200 + Content-Length, then GET (IPv4, bounded retries) and
                     verify byte count and sha256; cross-check SHA256SUMS and READY.
                     Current default = 22 leaves for the 2.2.0 8-role set (launch, device,
                     helper, desktop, hub, broker, relay, setup); --expected-count, or a
                     manifest `expected_count` / `roles` count, overrides it. Legacy P2
                     4-role = 14 and legacy 2.0.x = 16 stay explicit. --forbid-retired-roles
                     rejects summrise-console* and summrise-shell*.
  C  git              ls-remote tag object + peeled v<version>^{} sha, annotated-tag
                     discrimination, peeled sha == expected source_sha, local
                     `git cat-file -t` for both objects.
  D  origin           optional, only with --hub-url/--origin-url or --console-url.
                     --hub-url (2.2.0 group host): /health must be status ok,
                     version == release, role hub, scope hub, and `/` must be closed
                     (404; no operator page or sign-in surface -- the local-first page
                     lives on each machine's loopback origin). For a 2.1.0 hub the page
                     meta is checked instead. --console-url remains the legacy 2.0.x
                     deployment mode (C5e retired the console service itself). With
                     neither flag the origin check is skipped (side-load/private mirror).
  F  rollback         optional --previous-version + --previous-sha256sums FILE: the
                     previous versioned directory still serves its exact SHA256SUMS,
                     every listed leaf hashes to it, and READY pins SHA256SUMS.

INPUTS
  --version VERSION       default 2.2.0. With 2.0.42 and no --manifest, the built-in
                          2.0.42 expected values are used for self-testing the logic.
  --tag TAG               default v<version>.
  --manifest PATH         JSON for any other version (see MANIFEST below).
  --expected-count N      expected asset count; default 22 for the 8-role 2.2.0 set
                          (14 for the legacy P2 4-role set, 16 for legacy 2.0.x).
  --forbid-retired-roles  fail if summrise-console* or summrise-shell* appears in assets.
  --source-sha SHA        override expected peeled commit sha.
  --pointer-sha SHA       override expected raw pointer sha256.
  --pointer-bytes N       override expected pointer size (default 605).
  --pointer-previous SHA  record of the previous pointer's raw sha; current pointer
                          must differ (pointer actually advanced).
  --base-url URL          versioned mirror base to verify (required; e.g. a loopback or
                          private canary mirror; the public console origin is retired).
  --pointer-url URL       optional channel-pointer URL to check (omitted = side-load/private
                          candidate with no pointer advance yet).
  --console-url URL | --hub-url URL / --origin-url URL
                          optional origin check; omitted = skipped for a private/side-load
                          candidate. --hub-url/--origin-url and --console-url are exclusive.
  --git-remote / --channel
  --previous-version V --previous-sha256sums FILE [--previous-base-url URL]
  --out PATH              evidence JSON (default verify-release-<version>-evidence.json).
  --retries N             bounded retries per HTTP request / ls-remote (default 3).
  --timeout N             per-request curl --max-time seconds (default 120).

MANIFEST (all expected values for one release; 22 for the 8-role 2.2.0 set, 14 for the
legacy P2 4-role set, 16 for the legacy 2.0.x set)
  {"version":"2.0.43","tag":"v2.0.43","channel":"canary",
   "source_sha":"<40-hex>","pointer_sha256":"<64-hex>","pointer_bytes":605,
   "device_asset":"summrise-device-2.0.43-canary.exe",
   "assets":[{"name":"...","bytes":123,"sha256":"..."}, ... 22 rows]}
  Optional: "expected_count":22 or "roles":[...] (count = 2*len(roles)+6).
  In private/side-load mode (no --pointer-url) the three pointer fields are optional.

READ-ONLY: only GET/HEAD and git ls-remote/cat-file are issued. No fetch, tag, push,
config change, pointer/lock/file mutation. The single file written is --out.
Downloads go to a TemporaryDirectory that is removed on exit.
Exit 0 = every check PASS; 1 = at least one FAIL.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

# 2.2.0 canary defaults to a side-load/private mirror: the public console origin is retired
# (D1), so there is no implicit pointer or origin URL. Callers name --base-url and, when the
# release is published or a private origin answers, --pointer-url and/or --hub-url /
# --console-url. Publishing/promotion still needs the Lead's D1 distribution-origin ruling.
# R1/2.2.0 set: 8 roles / 22 assets (launch, device, helper, desktop, hub, broker, relay,
# setup). Shell and console are retired; legacy 14 (P2 interim) and 16 (2.0.x) stay explicit.
DEFAULT_EXPECTED_COUNT = 22

# Built-in expected values for the live 2.0.42 release, used only by the self-test
# (--version 2.0.42 with no --manifest). Sources: draft-2.0.42-inventory.json,
# draft-2.0.42-SHA256SUMS, draft-2.0.42-READY, tag-2.0.42-verify.log,
# finalize-config-2.0.42.json, and the public pointer/health console probes.
BUILTIN_2042 = {
    "version": "2.0.42",
    "tag": "v2.0.42",
    "channel": "canary",
    "source_sha": "be3b2697ae81b0bf76f68648e8304fdd1d430153",
    "pointer_sha256": "4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a",
    "pointer_bytes": 605,
    "device_asset": "summrise-device-2.0.42-canary.exe",
    # The historical 2.0.42 release really shipped 16 assets (console + shell); pin its count so
    # the self-test manifest is not judged against the current 22-asset default.
    "expected_count": 16,
    "assets": [
        {"name": "SummriseSetup-2.0.42-canary.exe", "bytes": 187174165,
         "sha256": "b3f89023caf669ebc65325f512e3785fe32010be25b949d8f4daf170344f93d0"},
        {"name": "SummriseSetup-2.0.42-canary.sidecar.json", "bytes": 276,
         "sha256": "e1d3eafddc80cb7f1940d82ac18837f0273bb04628917e2b880cee8904692def"},
        {"name": "inventory.json", "bytes": 3133,
         "sha256": "295a227740bd91567aaa757d7a304311878e6e299e72b7b73ffa13da1713fcaf"},
        {"name": "inventory.sidecar.json", "bytes": 276,
         "sha256": "259397ea4a89627e5bd7ee820474a8149b6011bce268a2c2a3bc1eb5e284fce2"},
        {"name": "release-2.0.42-canary.json", "bytes": 605,
         "sha256": "4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a"},
        {"name": "release-2.0.42-canary.sidecar.json", "bytes": 276,
         "sha256": "6c12e4ade287535743a64fec0b0fdf9fbb72a7e0fe674526b2fb983664cc4cc7"},
        {"name": "summrise-console-2.0.42-canary.exe", "bytes": 9005056,
         "sha256": "445c8beaec6edaaf2b56df124880f7de40f45ed9be469b9721107c12282a62a6"},
        {"name": "summrise-console-2.0.42-canary.sidecar.json", "bytes": 276,
         "sha256": "c115c9488dc84d0f83662dea3a6cde73cd87f50dbae7b6579ffcdb483f8a25e3"},
        {"name": "summrise-device-2.0.42-canary.exe", "bytes": 26105344,
         "sha256": "c6bef6719f12dc918a1af858e96df4bb269072ecef88205f1de1848c80d931da"},
        {"name": "summrise-device-2.0.42-canary.sidecar.json", "bytes": 276,
         "sha256": "334ba96d0f1e32c68638bec8e14877edaacca28f4a41387676f67caf8bd1749f"},
        {"name": "summrise-launch-2.0.42-canary.exe", "bytes": 1134592,
         "sha256": "a78ecb6e5fcce4747ee96255e6e2ccbd77d2dd89abaf13943cc35d5a4ecd77cb"},
        {"name": "summrise-launch-2.0.42-canary.sidecar.json", "bytes": 276,
         "sha256": "9a7ac0dd8248e83aaa9b313ec5b843fcacb20b49a5fab97872804e94325ecf43"},
        {"name": "summrise-shell-2.0.42-canary.exe", "bytes": 1782272,
         "sha256": "18c42b39c752f7322ef68b244c3bbd2c661b5e636362d7ab5e89a32c6aa69e39"},
        {"name": "summrise-shell-2.0.42-canary.sidecar.json", "bytes": 276,
         "sha256": "c6a8f9cd6567db6bb859e8f65bae350ef4b53744273a5201d81e2072b6461c4a"},
        {"name": "SHA256SUMS", "bytes": 1405,
         "sha256": "5503af0a1623d6a6523de9e00f34f726b8446a172ad23b325e26ae449b0d0ffb"},
        {"name": "READY", "bytes": 65,
         "sha256": "b0066a48660019c430ec1da4e208931d17cebdabe5c5712e7eaaa7c95d6cc166"},
    ],
}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def http_fetch(url: str, method: str, header_path: Path, body_path: Path,
               retries: int, timeout: int) -> dict:
    """curl -4 with bounded retries; returns status/content-length/body sha256."""
    cmd = [
        "curl", "-4", "-sS", "--http1.1",
        "--retry", str(retries), "--retry-all-errors", "--retry-delay", "1",
        "--connect-timeout", "10", "--max-time", str(timeout),
        "-D", str(header_path), "-o", str(body_path),
    ]
    if method == "HEAD":
        cmd.append("-I")
    cmd.append(url)
    rec = {"url": url, "method": method, "status": 0, "bytes": None,
           "sha256": None, "content_length": None, "error": None}
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout + 15)
    except subprocess.TimeoutExpired:
        rec["error"] = "curl process timed out"
        return rec
    raw_headers = ""
    try:
        raw_headers = header_path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        pass
    for line in raw_headers.splitlines():
        m = re.match(r"^HTTP/\S+\s+(\d{3})", line.strip())
        if m:
            rec["status"] = int(m.group(1))
        if line.lower().startswith("content-length:"):
            try:
                rec["content_length"] = int(line.split(":", 1)[1].strip())
            except ValueError:
                pass
    if proc.returncode != 0:
        rec["error"] = (proc.stderr or "curl failed").strip()[:400]
        return rec
    if method == "GET":
        rec["bytes"] = body_path.stat().st_size if body_path.exists() else 0
        rec["sha256"] = sha256_file(body_path) if body_path.exists() else None
    else:  # HEAD: no body; advertised size is the byte count for this URL
        rec["bytes"] = rec["content_length"]
    return rec


def git_ls_remote(remote: str, tag: str, retries: int) -> tuple[dict, str | None]:
    refs = [f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}"]
    # Never block on an interactive credential prompt; bounded per-attempt time.
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0")
    err = None
    for attempt in range(retries + 1):
        try:
            proc = subprocess.run(["git", "ls-remote", remote, *refs],
                                  capture_output=True, text=True, timeout=30, env=env)
        except subprocess.TimeoutExpired:
            err = "git ls-remote timed out"
        else:
            if proc.returncode == 0:
                out = {}
                for line in proc.stdout.splitlines():
                    parts = line.split("\t")
                    if len(parts) == 2:
                        out[parts[1]] = parts[0].strip()
                return out, None
            err = (proc.stderr or "git ls-remote failed").strip()[:400]
        if attempt < retries:
            time.sleep(2 ** attempt)
    return {}, err


def git_cat_file_type(sha: str) -> tuple[str | None, str | None]:
    try:
        proc = subprocess.run(["git", "cat-file", "-t", sha],
                              capture_output=True, text=True, timeout=30,
                              env=dict(os.environ, GIT_TERMINAL_PROMPT="0"))
    except subprocess.TimeoutExpired:
        return None, "git cat-file timed out"
    if proc.returncode == 0:
        return proc.stdout.strip(), None
    return None, (proc.stderr or "git cat-file failed").strip()[:300]


class Report:
    def __init__(self, version: str, tag: str, inputs: dict):
        self.checks: list[dict] = []
        self.urls: list[dict] = []
        self.version = version
        self.tag = tag
        self.inputs = inputs

    def check(self, cid: str, group: str, ok: bool, expected, actual, detail: str = "") -> None:
        self.checks.append({
            "id": cid, "group": group, "result": "PASS" if ok else "FAIL",
            "expected": expected, "actual": actual, "detail": detail,
        })

    @property
    def verdict(self) -> str:
        return "FAIL" if any(c["result"] == "FAIL" for c in self.checks) else "PASS"

    def json(self, out_path: str) -> dict:
        return {
            "schema": 1,
            "tool": "scripts/verify-release.py",
            "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            "version": self.version,
            "tag": self.tag,
            "verdict": self.verdict,
            "inputs": self.inputs,
            "summary": {
                "total": len(self.checks),
                "pass": sum(c["result"] == "PASS" for c in self.checks),
                "fail": sum(c["result"] == "FAIL" for c in self.checks),
            },
            "checks": self.checks,
            "urls": self.urls,
            "out": out_path,
        }


def parse_args(argv: list[str]) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--version", default="2.2.0")
    ap.add_argument("--tag", default=None)
    ap.add_argument("--manifest", default=None)
    ap.add_argument("--expected-count", type=int, default=None)
    ap.add_argument("--forbid-retired-roles", action="store_true")
    ap.add_argument("--source-sha", default=None)
    ap.add_argument("--pointer-sha", default=None)
    ap.add_argument("--pointer-bytes", type=int, default=None)
    ap.add_argument("--pointer-previous", default=None)
    ap.add_argument("--channel", default="canary")
    ap.add_argument("--base-url", default=None,
                    help="versioned mirror base (required; private/side-load or approved origin)")
    ap.add_argument("--pointer-url", default=None,
                    help="optional channel-pointer URL; omit for a side-load/private candidate")
    ap.add_argument("--console-url", default=None,
                    help="legacy 2.0.x console origin check (only when explicitly given)")
    ap.add_argument("--hub-url", "--origin-url", dest="hub_url", default=None)
    ap.add_argument("--previous-version", default=None)
    ap.add_argument("--previous-sha256sums", default=None)
    ap.add_argument("--previous-base-url", default=None)
    ap.add_argument("--git-remote", default="origin")
    ap.add_argument("--out", default=None)
    ap.add_argument("--retries", type=int, default=3)
    ap.add_argument("--timeout", type=int, default=120)
    return ap.parse_args(argv)


def version_tuple(version: str) -> tuple[int, int, int]:
    """Numeric X.Y.Z tuple for the 2.2.0 group-host shape checks; 0.0.0 when non-numeric."""
    m = re.match(r"^(0|[1-9][0-9]*)\.([0-9]+)\.([0-9]+)", version or "")
    return (int(m.group(1)), int(m.group(2)), int(m.group(3))) if m else (0, 0, 0)


def resolve_manifest(args: argparse.Namespace) -> dict:
    if args.manifest:
        m = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    elif args.version == "2.0.42":
        m = dict(BUILTIN_2042)
    else:
        raise SystemExit(
            "no expected values for version %s: pass --manifest (self-test data is "
            "built in only for --version 2.0.42)" % args.version)
    m["version"] = args.version
    m["tag"] = args.tag or m.get("tag") or ("v" + args.version)
    if args.source_sha:
        m["source_sha"] = args.source_sha
    if args.pointer_sha:
        m["pointer_sha256"] = args.pointer_sha
    if args.pointer_bytes is not None:
        m["pointer_bytes"] = args.pointer_bytes
    m.setdefault("channel", args.channel)
    assets = m.get("assets") or []
    roles = m.get("roles")
    if args.expected_count is not None:
        expected_count = args.expected_count
    elif m.get("expected_count") is not None:
        expected_count = int(m["expected_count"])
    elif isinstance(roles, list) and roles:
        expected_count = 2 * len(roles) + 6
    else:
        expected_count = DEFAULT_EXPECTED_COUNT
    if expected_count < 1:
        raise SystemExit("--expected-count must be positive")
    if len(assets) != expected_count:
        raise SystemExit("manifest must carry exactly %d assets, got %d"
                         % (expected_count, len(assets)))
    names = [a.get("name") for a in assets]
    if any(not isinstance(n, str) or not n for n in names) or len(set(names)) != len(names):
        raise SystemExit("manifest asset names must be unique non-empty strings")
    m["expected_count"] = expected_count
    if isinstance(roles, list):
        m["roles"] = roles
    return m


def parse_sums(raw: bytes, path: str) -> dict[str, str]:
    """Parse a recorded SHA256SUMS file into {name: sha256}, refusing malformed lines."""
    rows: dict[str, str] = {}
    for lineno, line in enumerate(raw.decode("utf-8", "replace").splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        m = re.match(r"^([0-9a-fA-F]{64})\s+\*?(.+)$", line)
        if not m:
            raise SystemExit("previous SHA256SUMS line %d is not '<sha256>  <name>'" % lineno)
        name = m.group(2).strip()
        if "/" in name or "\\" in name or name in (".", ".."):
            raise SystemExit("previous SHA256SUMS line %d names a path" % lineno)
        if name in rows:
            raise SystemExit("previous SHA256SUMS lists a file twice: %s" % name)
        rows[name] = m.group(1).lower()
    if not rows:
        raise SystemExit("previous SHA256SUMS lists no files")
    return rows


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    if args.hub_url and args.console_url:
        raise SystemExit("--hub-url/--origin-url and --console-url are mutually exclusive")
    if not args.base_url:
        raise SystemExit(
            "--base-url is required: the 2.2.0 canary is side-loaded from a private mirror; "
            "the public console origin is retired (no implicit origin default)")
    if args.pointer_previous and not args.pointer_url:
        raise SystemExit("--pointer-previous needs --pointer-url")
    if args.console_url and not args.hub_url and version_tuple(args.version) >= (2, 2, 0):
        raise SystemExit(
            "--console-url is the legacy 2.0.x console check; a 2.2.0 canary has no console "
            "origin (use --hub-url for a group-host origin or omit origin checks for side-load)")
    previous_rows = None
    previous_raw = b""
    if args.previous_version or args.previous_sha256sums:
        if not (args.previous_version and args.previous_sha256sums):
            raise SystemExit("--previous-version and --previous-sha256sums go together")
        if not re.fullmatch(r"(?:0|[1-9][0-9]*)\.[0-9]+\.[0-9]+", args.previous_version):
            raise SystemExit("--previous-version must be X.Y.Z")
        sums_file = Path(args.previous_sha256sums)
        if not sums_file.is_file():
            raise SystemExit("previous SHA256SUMS is not a regular file: %s" % sums_file)
        previous_raw = sums_file.read_bytes()
        previous_rows = parse_sums(previous_raw, str(sums_file))
    m = resolve_manifest(args)
    version, tag = m["version"], m["tag"]
    base_url = args.base_url.rstrip("/")
    out_path = args.out or ("verify-release-%s-evidence.json" % version)
    report = Report(version, tag, {
        "version": version, "tag": tag, "channel": m.get("channel", args.channel),
        "source_sha": m["source_sha"], "pointer_url": args.pointer_url,
        "base_url": base_url,
        "console_url": None if args.hub_url else args.console_url,
        "hub_url": args.hub_url,
        "pointer_check": "requested" if args.pointer_url else
                         "skipped (no --pointer-url; side-load/private candidate)",
        "origin_check": "hub" if args.hub_url else ("console-legacy" if args.console_url else
                        "skipped (no --hub-url/--console-url; side-load/private mirror)"),
        "expected_count": m["expected_count"], "roles": m.get("roles"),
        "forbid_retired_roles": args.forbid_retired_roles,
        "previous_version": args.previous_version,
        "git_remote": args.git_remote, "pointer_previous": args.pointer_previous,
        "retries": args.retries, "timeout": args.timeout,
        "manifest": args.manifest or "built-in 2.0.42 self-test profile",
    })

    with tempfile.TemporaryDirectory(prefix="verify-release-") as tmpdir:
        tmp = Path(tmpdir)
        counter = [0]
        body_paths: dict[str, Path] = {}

        def fetch(url: str, method: str, label: str) -> dict:
            counter[0] += 1
            stem = "%03d" % counter[0]
            body = tmp / (stem + ".b")
            rec = http_fetch(url, method, tmp / (stem + ".h"),
                             body, args.retries, args.timeout)
            rec["label"] = label
            body_paths[label] = body
            report.urls.append(rec)
            return rec

        if args.forbid_retired_roles:
            # Shell retired in P2; console retired in C5e. Both stay rejected.
            retired = [a["name"] for a in m["assets"]
                       if a["name"].startswith(("summrise-shell", "summrise-console"))]
            report.check("assets.retired_roles_absent", "B-roles", not retired,
                         "no summrise-console* or summrise-shell*", retired)

        # ---- A) optional channel pointer --------------------------------------
        # A 2.2.0 canary is side-loaded/private by default; the public pointer may still name
        # the previous release (2.0.50). Only verify the pointer when --pointer-url is given.
        if args.pointer_url:
            p = fetch(args.pointer_url, "GET", "public-pointer")
            report.check("pointer.status", "A-pointer", p["status"] == 200, 200, p["status"])
            report.check("pointer.bytes", "A-pointer", p["bytes"] == m["pointer_bytes"],
                         m["pointer_bytes"], p["bytes"])
            report.check("pointer.sha256", "A-pointer",
                         p["sha256"] == m["pointer_sha256"], m["pointer_sha256"], p["sha256"])
            pj = None
            try:
                pj = json.loads(body_paths["public-pointer"].read_text(encoding="utf-8"))
            except Exception as exc:  # noqa: BLE001
                report.check("pointer.json", "A-pointer", False, "parseable JSON", str(exc))
            if pj is not None:
                report.check("pointer.json", "A-pointer", True, "parseable JSON", "ok")
                report.check("pointer.version", "A-pointer",
                             pj.get("version") == version, version, pj.get("version"))
                report.check("pointer.channel", "A-pointer",
                             pj.get("channel") == m.get("channel", args.channel),
                             m.get("channel", args.channel), pj.get("channel"))
                device_sha = next((a["sha256"] for a in m["assets"]
                                   if a["name"] == m["device_asset"]), None)
                report.check("pointer.sha256_field", "A-pointer",
                             pj.get("sha256") == device_sha, device_sha, pj.get("sha256"))
                expected_url = "%s/%s" % (base_url, m["device_asset"])
                report.check("pointer.artifactUrl", "A-pointer",
                             pj.get("artifactUrl") == expected_url, expected_url,
                             pj.get("artifactUrl"))
            if args.pointer_previous:
                report.check("pointer.advanced", "A-pointer",
                             p["sha256"] != args.pointer_previous,
                             "current raw sha != pointer_previous", p["sha256"])

        # ---- B) all leaves -----------------------------------------------------
        bodies: dict[str, Path] = {}
        for idx, asset in enumerate(m["assets"], start=1):
            name, eb, es = asset["name"], asset["bytes"], asset["sha256"]
            url = "%s/%s" % (base_url, name)
            head = fetch(url, "HEAD", "asset-head:" + name)
            get = fetch(url, "GET", "asset-get:" + name)
            bodies[name] = body_paths["asset-get:" + name]
            ok = (head["status"] == 200 and head["content_length"] == eb
                  and get["status"] == 200 and get["bytes"] == eb and get["sha256"] == es)
            report.check("asset.%02d.%s" % (idx, name), "B-assets", ok,
                         "HEAD200/%d/GET200/%d/%s" % (eb, eb, es),
                         "HEAD%s/%s/GET%s/%s/%s" % (
                             head["status"], head["content_length"], get["status"],
                             get["bytes"], get["sha256"]),
                         url)
            report.urls[-2]["expected_bytes"] = eb
            report.urls[-1]["expected_bytes"] = eb
            report.urls[-1]["expected_sha256"] = es
            report.urls[-2]["ok"] = (head["status"] == 200 and head["content_length"] == eb)
            report.urls[-1]["ok"] = (get["status"] == 200 and get["bytes"] == eb
                                     and get["sha256"] == es)

        # cross-check inventory.json / SHA256SUMS / READY using downloaded bytes
        inv_path = bodies.get("inventory.json")
        inv = None
        if inv_path:
            try:
                inv = json.loads(inv_path.read_text(encoding="utf-8"))
            except Exception as exc:  # noqa: BLE001
                report.check("inventory.json_parse", "B-cross", False,
                             "parseable JSON", str(exc))
        if inv is not None:
            report.check("inventory.version", "B-cross",
                         inv.get("version") == version, version, inv.get("version"))
            report.check("inventory.sourceSha", "B-cross",
                         inv.get("sourceSha") == m["source_sha"], m["source_sha"],
                         inv.get("sourceSha"))
            report.check("inventory.mirror", "B-cross",
                         inv.get("mirror") == base_url, base_url, inv.get("mirror"))
        sums_path, ready_path = bodies.get("SHA256SUMS"), bodies.get("READY")
        if sums_path:
            sums_raw = sums_path.read_bytes()
            listed = {}
            for line in sums_raw.decode("utf-8", "replace").splitlines():
                parts = line.split()
                if len(parts) == 2:
                    listed[parts[1]] = parts[0]
            expected_map = {a["name"]: a["sha256"] for a in m["assets"]
                            if a["name"] not in ("SHA256SUMS", "READY")}
            report.check("SHA256SUMS.entries", "B-cross",
                         listed == expected_map, "%d entries" % len(expected_map),
                         "%d entries; equal=%s" % (len(listed), listed == expected_map))
            if ready_path:
                report.check("READY.equals_sha256_of_SHA256SUMS", "B-cross",
                             ready_path.read_bytes().strip().decode("utf-8", "replace")
                             == hashlib.sha256(sums_raw).hexdigest(),
                             hashlib.sha256(sums_raw).hexdigest(),
                             ready_path.read_bytes().strip().decode("utf-8", "replace"))

        # ---- C) git tag / peeled sha / cat-file --------------------------------
        refs, gerr = git_ls_remote(args.git_remote, tag, args.retries)
        tag_ref, peel_ref = "refs/tags/%s" % tag, "refs/tags/%s^{}" % tag
        tag_sha, peel_sha = refs.get(tag_ref), refs.get(peel_ref)
        hex40 = re.compile(r"^[0-9a-f]{40}$")
        report.check("git.ls_remote.tag_ref", "C-git",
                     bool(tag_sha and hex40.match(tag_sha)), "40-hex tag object", tag_sha,
                     gerr or "")
        report.check("git.ls_remote.peeled_ref", "C-git",
                     bool(peel_sha and hex40.match(peel_sha)), "40-hex peeled commit",
                     peel_sha, gerr or "")
        report.check("git.tag.is_annotated", "C-git",
                     bool(tag_sha and peel_sha and tag_sha != peel_sha),
                     "tag object sha != peeled sha",
                     "%s / %s" % (tag_sha, peel_sha))
        report.check("git.peeled_equals_source_sha", "C-git",
                     peel_sha == m["source_sha"], m["source_sha"], peel_sha)
        if tag_sha:
            t, terr = git_cat_file_type(tag_sha)
            report.check("git.cat_file.tag", "C-git", t == "tag", "tag", t, terr or "")
        if peel_sha:
            t, terr = git_cat_file_type(peel_sha)
            report.check("git.cat_file.commit", "C-git", t == "commit", "commit", t, terr or "")

        # ---- D) optional origin check -------------------------------------------
        # 2.2.0 group host: /health is the hub role; "/" is closed (no operator page -- the
        # local-first page is each machine's loopback page). A 2.1.0 hub still served an
        # embedded page, so its legacy page meta is checked for versions below 2.2.0.
        # Omit --hub-url/--console-url to verify a side-load/private mirror with no origin.
        if args.hub_url:
            hub_base = args.hub_url.rstrip("/")
            h = fetch("%s/health" % hub_base, "GET", "hub-health")
            report.check("hub.health.status", "D-hub", h["status"] == 200, 200, h["status"])
            hj = None
            try:
                hj = json.loads(body_paths["hub-health"].read_text(encoding="utf-8"))
            except Exception as exc:  # noqa: BLE001
                report.check("hub.health.json", "D-hub", False, "parseable JSON", str(exc))
            if hj is not None:
                report.check("hub.health.json", "D-hub", True, "parseable JSON", "ok")
                report.inputs["hub_health"] = hj
                report.check("hub.health.version", "D-hub",
                             hj.get("version") == version, version, hj.get("version"))
                report.check("hub.health.role", "D-hub",
                             hj.get("role") == "hub", "hub", hj.get("role"))
                report.check("hub.health.scope", "D-hub",
                             hj.get("scope") == "hub", "hub", hj.get("scope"))
                report.check("hub.health.ok", "D-hub",
                             hj.get("status") == "ok", "ok", hj.get("status"))
            page = fetch(hub_base + "/", "GET", "hub-page")
            html = (body_paths["hub-page"].read_text(encoding="utf-8", errors="replace")
                    if page["status"] == 200 else "")
            found = re.findall(r'<meta\s+name=["\']console-version["\']'
                               r'\s+content=["\']([^"\']+)["\']', html, re.I)
            meta = found[0] if found else None
            if version_tuple(version) >= (2, 2, 0):
                closed = page["status"] == 404 and meta is None
                report.check("hub.page.closed", "D-hub", closed, "404 (no operator page)",
                             "status=%s meta=%r" % (page["status"], meta))
            else:
                report.check("hub.page.status", "D-hub", page["status"] == 200, 200,
                             page["status"])
                report.check("hub.page.meta_version", "D-hub", meta == version,
                             version, meta)
        elif args.console_url:
            h = fetch("%s/health" % args.console_url.rstrip("/"), "GET", "console-health")
            report.check("console.health.status", "D-console", h["status"] == 200, 200, h["status"])
            hj = None
            try:
                hj = json.loads(body_paths["console-health"].read_text(encoding="utf-8"))
            except Exception as exc:  # noqa: BLE001
                report.check("console.health.json", "D-console", False, "parseable JSON", str(exc))
            if hj is not None:
                report.check("console.health.json", "D-console", True, "parseable JSON", "ok")
                report.check("console.health.version", "D-console",
                             hj.get("version") == version, version, hj.get("version"))
            page = fetch(args.console_url.rstrip("/") + "/", "GET", "console-page")
            report.check("console.page.status", "D-console", page["status"] == 200, 200,
                         page["status"])
            meta = None
            if page["status"] == 200:
                html = body_paths["console-page"].read_text(encoding="utf-8", errors="replace")
                found = re.findall(r'<meta\s+name=["\']console-version["\']'
                                   r'\s+content=["\']([^"\']+)["\']', html, re.I)
                meta = found[0] if found else None
            report.check("console.page.meta_version", "D-console", meta == version,
                         version, meta)

        # ---- F) optional previous-release rollback availability ----------------
        if previous_rows is not None:
            prev_base = args.previous_base_url
            if not prev_base:
                suffix = "/v%s/%s" % (version, m.get("channel", args.channel))
                if not base_url.endswith(suffix):
                    raise SystemExit(
                        "--previous-base-url is required when --base-url does not end in %s" % suffix)
                prev_base = base_url[:-len(suffix)] + "/v%s/%s" % (
                    args.previous_version, m.get("channel", args.channel))
            prev_base = prev_base.rstrip("/")
            report.inputs["previous_base_url"] = prev_base
            report.inputs["previous_sha256sums"] = {
                "sha256": hashlib.sha256(previous_raw).hexdigest(),
                "bytes": len(previous_raw), "entries": len(previous_rows),
            }
            ps = fetch(prev_base + "/SHA256SUMS", "GET", "previous-SHA256SUMS")
            report.check("rollback.manifest.status", "F-rollback",
                         ps["status"] == 200, 200, ps["status"])
            report.check("rollback.manifest.sha256", "F-rollback",
                         ps["sha256"] == hashlib.sha256(previous_raw).hexdigest(),
                         hashlib.sha256(previous_raw).hexdigest(), ps["sha256"])
            report.check("rollback.manifest.bytes", "F-rollback",
                         ps["bytes"] == len(previous_raw), len(previous_raw), ps["bytes"])
            for name, sha in sorted(previous_rows.items()):
                rec = fetch("%s/%s" % (prev_base, quote(name)), "GET", "previous-asset:" + name)
                report.check("rollback.asset.%s" % name, "F-rollback",
                             rec["status"] == 200 and rec["sha256"] == sha,
                             "GET200/%s" % sha,
                             "GET%s/%s" % (rec["status"], rec["sha256"]))
            ready = fetch(prev_base + "/READY", "GET", "previous-READY")
            expected_ready = (hashlib.sha256(previous_raw).hexdigest() + "\n").encode()
            actual_ready = (body_paths["previous-READY"].read_bytes()
                            if ready["status"] == 200 else b"")
            report.check("rollback.READY", "F-rollback",
                         ready["status"] == 200 and actual_ready == expected_ready,
                         "GET200/sha256(SHA256SUMS)+newline",
                         "GET%s/%r" % (ready["status"], actual_ready[:80]))

    # ---- print PASS/FAIL table -------------------------------------------------
    data = report.json(out_path)
    print("Release acceptance verifier — version=%s tag=%s" % (version, tag))
    print("Generated (UTC): %s" % data["generated_at"])
    print("Base URL: %s" % base_url)
    if not args.pointer_url:
        print("Pointer: skipped (no --pointer-url; side-load/private candidate)")
    if not (args.hub_url or args.console_url):
        print("Origin:  skipped (no --hub-url/--console-url; side-load/private mirror)")
    print("-" * 100)
    print("%-52s %-6s %s" % ("CHECK", "RESULT", "DETAIL"))
    print("-" * 100)
    for c in report.checks:
        detail = str(c["actual"])
        if len(detail) > 40:
            detail = detail[:37] + "..."
        print("%-52s %-6s %s" % (c["id"], c["result"], detail))
    print("-" * 100)
    print("TOTAL  %d PASS / %d FAIL   VERDICT=%s" %
          (data["summary"]["pass"], data["summary"]["fail"], report.verdict))
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(data, fh, indent=2, sort_keys=True)
        fh.write("\n")
    print("EVIDENCE_JSON  %s" % os.path.abspath(out_path))
    return 0 if report.verdict == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
