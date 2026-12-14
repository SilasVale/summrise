#!/usr/bin/env python3
"""Stage the console page directory in lockstep with the console binary (G1-G4).

This is the page half of scripts/stage-console-deploy.bash. It never talks to a host: it builds the
page bundle, writes ONE manifest carrying the binary's hash and every page file's hash, renders the
host-side swap script, and (with --cmd) extends the generated deploy command so the binary and the
page travel together.

G1 lockstep:   the page bytes must be embedded in the very exe being staged (the page is compiled
               into the binary with include_str!/include_bytes!), the manifest carries both hashes,
               and every staged artifact is re-hashed and compared before this exits 0.
G2 ACL:        the rendered swap script sets and verifies a SYSTEM/Administrators-only ACL.
G3 atomicity:  the rendered swap script extracts to a temp directory, hash-verifies every file,
               then swaps the live directory with Move-Item (never a half-written page).
G4 record:     a planned-deploy marker is written on the mirror, and the host-side script writes
               one before the page swap, so a soak can attribute a restart instead of scoring it
               as an incident.

Usage (normally called by scripts/stage-console-deploy.bash):

    scripts/stage-console-page-dir.py --exe <staged.exe> --page-dir device/console-page/web/dist \
        --out /tmp/canary-mirror --version 2.0.50 --cmd /tmp/canary-mirror/deploy-console-2.0.50.cmd \
        --base-url http://100.85.163.159:18100 --console-origin http://127.0.0.1:7736

It prints KEY=value lines for the caller and a human summary on stderr. Exit 2 is a refusal: a
mismatch between the page and the binary, a missing file, or an unreadable artifact.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
import tempfile
import zipfile
from datetime import datetime, timezone
from pathlib import Path

PAGE_FILES = ("index.html", "icon.png")
NAME = "stage-console-page-dir"


def die(message: str) -> "None":
    print(f"{NAME}: {message}", file=sys.stderr)
    raise SystemExit(2)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_atomic(path: Path, data: bytes) -> None:
    """Write through a temporary file in the same directory, then rename."""
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(handle, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        os.chmod(temp, 0o644)
        os.replace(temp, path)
    except BaseException:
        try:
            os.unlink(temp)
        except FileNotFoundError:
            pass
        raise


def deterministic_zip(destination: Path, entries: list[tuple[str, bytes]]) -> None:
    """One zip whose bytes depend only on the entries (fixed timestamps and attributes)."""
    handle, temp = tempfile.mkstemp(dir=destination.parent, prefix=".page-zip.")
    os.close(handle)
    try:
        with zipfile.ZipFile(temp, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
            for name, data in entries:
                info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                info.create_system = 3  # Unix: the external_attr below is a Unix mode.
                info.external_attr = 0o644 << 16
                archive.writestr(info, data)
        os.chmod(temp, 0o644)
        os.replace(temp, destination)
    except BaseException:
        try:
            os.unlink(temp)
        except FileNotFoundError:
            pass
        raise


def read_manifest(path: Path) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        die(f"cannot read the manifest {path}: {error}")


def page_hash(manifest: dict, name: str) -> "str | None":
    files = manifest.get("page", {}).get("files", {})
    return files.get(name)


def annotate_cmd(path: Path, *, version: str, exe_sha: str, manifest_sha: str, ps1_sha: str,
                 base_url: str, console_data: str) -> None:
    """Add the page steps to a deploy cmd rendered from scripts/deploy-console.cmd.template.

    The no-page path never calls this, so its generated cmd stays byte-identical. Every anchor is
    required: if the template changed shape, this refuses rather than publish a cmd whose page step
    would be skipped or would run before the binary is healthy.
    """
    text = path.read_text(encoding="utf-8")
    if "PAGE_PS1" in text or ":pagefail" in text:
        die(f"{path.name} already carries the page deploy steps")

    health = 'set "HEALTH='
    start = text.find(health)
    if start < 0:
        die(f"{path.name}: cannot find the HEALTH line to add the page variables after")
    end = text.find("\n", start)
    if end < 0:
        die(f"{path.name}: the HEALTH line is not terminated")
    page_vars = (
        f'\nset "PAGE_PS1=C:\\Windows\\Temp\\deploy-console-page-{version}.ps1"'
        f'\nset "PAGE_PS1_SHA={ps1_sha}"'
        f'\nset "PAGE_MANIFEST_SHA={manifest_sha}"'
        f'\nset "DEPLOYS={console_data}\\deploys"'
    )
    text = text[: end + 1] + page_vars[len("\n"):] + "\n" + text[end + 1:]

    stop = "echo === STOP ==="
    if text.count(stop) != 1:
        die(f"{path.name}: expected exactly one '{stop}' anchor")
    planned = (
        "echo === PLANNED DEPLOY RECORD ===\n"
        'if not exist "%DEPLOYS%" mkdir "%DEPLOYS%"\n'
        "for /f \"tokens=*\" %%T in ('powershell -NoProfile -Command \"(Get-Date).ToUniversalTime().ToString('o')\"')"
        ' do set "NOW=%%T"\n'
        f'> "%DEPLOYS%\\planned-{version}.json" echo {{"version":"{version}","kind":"console-binary+page",'
        '"planned":true,"started_utc":"%NOW%","previous_version":"%PREV%",'
        f'"exe_sha256":"{exe_sha}","page_manifest_sha256":"{manifest_sha}"}}\n'
        f'>> "%DEPLOYS%\\deploy.log" echo %NOW% planned {version} prev=%PREV%\n'
    )
    text = text.replace(stop, planned + stop, 1)

    success = "\necho.\ngoto :eof\n"
    if text.count(success) != 1:
        die(f"{path.name}: expected exactly one successful-health tail ('echo.' + 'goto :eof')")
    page_block = (
        "\necho === PAGE DIRECTORY ===\n"
        f'curl -f -sS -o "%PAGE_PS1%" "{base_url}/deploy-console-page-{version}.ps1" || goto :pagefail\n'
        "for /f \"tokens=*\" %%H in ('certutil -hashfile \"%PAGE_PS1%\" SHA256 ^| findstr /R /V \":\"')"
        ' do set "PAGE_PS1_GOT=%%H"\n'
        'if /I not "%PAGE_PS1_GOT%"=="%PAGE_PS1_SHA%" goto :pagefail\n'
        'powershell -NoProfile -ExecutionPolicy Bypass -File "%PAGE_PS1%"\n'
        "if errorlevel 1 goto :pagefail\n"
        f'>> "%DEPLOYS%\\deploy.log" echo %NOW% page-ok {version}\n'
    )
    text = text.replace(success, "\necho.\n" + page_block + "goto :eof\n", 1)

    text += (
        "\n:pagefail\n"
        f'>> "%DEPLOYS%\\deploy.log" echo %NOW% page-failed {version}\n'
        "echo ABORT: the page directory deploy failed; the console binary is deployed and the page"
        " directory was left unchanged or rolled back\n"
        "exit /b 5\n"
    )
    write_atomic(path, text.encode("utf-8"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--exe", required=True, help="the staged console exe the page must belong to")
    parser.add_argument("--page-dir", required=True, help="the page source directory (index.html)")
    parser.add_argument("--out", required=True, help="the mirror directory to publish into")
    parser.add_argument("--version", required=True, help="the console version being staged")
    parser.add_argument("--icon", default="", help="icon.png to publish when the page dir has none")
    parser.add_argument("--cmd", default="", help="the generated deploy cmd to extend with page steps")
    parser.add_argument("--base-url", default="http://100.85.163.159:18100")
    parser.add_argument("--console-origin", default="http://127.0.0.1:7736")
    parser.add_argument("--console-data", default="C:\\SummriseConsole")
    args = parser.parse_args()

    exe = Path(args.exe)
    page_dir = Path(args.page_dir)
    out = Path(args.out)
    if not exe.is_file():
        die(f"the console binary does not exist: {exe}")
    if not page_dir.is_dir():
        die(f"the page directory does not exist: {page_dir}")
    if not re.fullmatch(r"[0-9.]+", args.version):
        die(f"the version must be digits and dots: {args.version}")

    index = page_dir / "index.html"
    if not index.is_file():
        die(f"the page directory has no index.html: {page_dir}")
    icon = page_dir / "icon.png"
    if not icon.is_file():
        icon = Path(args.icon) if args.icon else Path(__file__).resolve().parent.parent / "device/console-page/assets/icon.png"
        if not icon.is_file():
            die(f"no icon.png in {page_dir} and no --icon file: {icon}")

    index_bytes = index.read_bytes()
    icon_bytes = icon.read_bytes()
    exe_bytes = exe.read_bytes()

    # G1: THE PAGE MUST BE THE ONE COMPILED INTO THIS EXE. include_str!/include_bytes! put the raw
    # bytes in the binary, so a page from another commit is a substring miss - the exact version
    # skew that made the r48 page-dir decision NO-GO before these guardrails existed.
    for name, data in (("index.html", index_bytes), ("icon.png", icon_bytes)):
        if data not in exe_bytes:
            die(f"{name} is not embedded in {exe.name}: the page and the console binary are from different builds; "
                "rebuild the page from the binary's commit (scripts/build-web.sh) or stage the exe built with this page")

    version = args.version
    zip_name = f"console-page-{version}.zip"
    manifest_name = f"deploy-console-{version}.manifest.json"
    ps1_name = f"deploy-console-page-{version}.ps1"
    planned_name = f"planned-deploy-{version}.json"
    out.mkdir(parents=True, exist_ok=True)

    deterministic_zip(out / zip_name, [("index.html", index_bytes), ("icon.png", icon_bytes)])
    zip_sha = sha256_file(out / zip_name)
    exe_sha = sha256_file(exe)
    file_shas = {"index.html": sha256_bytes(index_bytes), "icon.png": sha256_bytes(icon_bytes)}

    manifest = {
        "schema": 1,
        "version": version,
        "exe": {"name": exe.name, "sha256": exe_sha},
        "page": {"zip": zip_name, "zip_sha256": zip_sha, "files": file_shas},
    }
    manifest_bytes = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")
    write_atomic(out / manifest_name, manifest_bytes)
    manifest_sha = sha256_bytes(manifest_bytes)

    template = Path(__file__).resolve().parent / "deploy-console-page.ps1.template"
    try:
        ps1 = template.read_text(encoding="utf-8")
    except OSError as error:
        die(f"cannot read the PowerShell template {template}: {error}")
    replacements = {
        "__VERSION__": version,
        "__BASE_URL__": args.base_url.rstrip("/"),
        "__CONSOLE_ORIGIN__": args.console_origin.rstrip("/"),
        "__CONSOLE_DATA__": args.console_data.rstrip("\\/"),
        "__MANIFEST__": manifest_name,
        "__MANIFEST_SHA256__": manifest_sha,
        "__ZIP__": zip_name,
        "__ZIP_SHA256__": zip_sha,
        "__INDEX_SHA256__": file_shas["index.html"],
        "__ICON_SHA256__": file_shas["icon.png"],
        "__EXE_SHA256__": exe_sha,
    }
    for token, value in replacements.items():
        ps1 = ps1.replace(token, value)
    leftover = sorted(set(re.findall(r"__[A-Z0-9_]+__", ps1)))
    if leftover:
        die(f"the PowerShell template still has placeholders after substitution: {', '.join(leftover)}")
    write_atomic(out / ps1_name, ps1.encode("utf-8"))
    ps1_sha = sha256_file(out / ps1_name)

    planned = {
        "schema": 1,
        "version": version,
        "kind": "console-binary+page",
        "planned": True,
        "staged_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "exe_sha256": exe_sha,
        "page_zip_sha256": zip_sha,
        "manifest_sha256": manifest_sha,
        "note": ("A console deploy with the page directory was staged. The host-side record "
                 f"{args.console_data}\\deploys\\planned-{version}.json carries the actual restart time; "
                 "this mirror copy only says the deploy was planned."),
    }
    write_atomic(out / planned_name, (json.dumps(planned, indent=2, sort_keys=True) + "\n").encode("utf-8"))

    # G1, second half: RE-READ every published artifact and compare it with the manifest. A copy
    # truncated by a full disk or a stale file left from an earlier run is refused here, not on the
    # host after the console has already restarted.
    if sha256_file(out / zip_name) != zip_sha:
        die(f"the staged {zip_name} changed after it was written")
    if sha256_file(out / manifest_name) != manifest_sha:
        die(f"the staged {manifest_name} changed after it was written")
    with zipfile.ZipFile(out / zip_name) as archive:
        if sorted(archive.namelist()) != sorted(PAGE_FILES):
            die(f"the staged {zip_name} does not carry exactly {', '.join(PAGE_FILES)}")
        for name in PAGE_FILES:
            if sha256_bytes(archive.read(name)) != file_shas[name]:
                die(f"the staged {zip_name} carries a different {name} than the manifest")

    if args.cmd:
        annotate_cmd(Path(args.cmd), version=version, exe_sha=exe_sha, manifest_sha=manifest_sha,
                     ps1_sha=ps1_sha, base_url=args.base_url.rstrip("/"), console_data=args.console_data)

    print(f"{NAME}: the page is the one embedded in {exe.name} (exe sha256 {exe_sha})", file=sys.stderr)
    print(f"{NAME}: staged {zip_name} ({len(index_bytes) + len(icon_bytes)} raw bytes, sha256 {zip_sha})", file=sys.stderr)
    print(f"{NAME}: staged {manifest_name} (sha256 {manifest_sha})", file=sys.stderr)
    print(f"{NAME}: staged {ps1_name} (sha256 {ps1_sha})", file=sys.stderr)
    print(f"{NAME}: the host-side swap enforces the ACL, the atomic swap and the planned-deploy record", file=sys.stderr)
    print(f"PAGE_ZIP={zip_name}")
    print(f"PAGE_ZIP_SHA256={zip_sha}")
    print(f"PAGE_MANIFEST={manifest_name}")
    print(f"PAGE_MANIFEST_SHA256={manifest_sha}")
    print(f"PAGE_PS1={ps1_name}")
    print(f"PAGE_PS1_SHA256={ps1_sha}")
    print(f"PAGE_PLANNED_RECORD={planned_name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
