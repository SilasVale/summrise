#!/usr/bin/env bash
# A pack installer that copies the wrong directory is a browser that never starts. This builds a
# tiny archive with the Unix executable name and checks the layout the device resolves.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/source/chrome-headless-shell-linux64"
printf '#!/bin/sh\nexit 0\n' >"$WORK/source/chrome-headless-shell-linux64/chrome-headless-shell"
chmod +x "$WORK/source/chrome-headless-shell-linux64/chrome-headless-shell"
# Build the pack with python3's zipfile rather than the `zip` binary, so this test needs no
# zip on the host (the installer still requires unzip, and chmods the executable itself).
# ZipFile.write stores each file's unix mode, so the +x above survives into the archive the way
# `zip -r` would have carried it; directory entries are added to match `zip -r`'s layout.
python3 - "$WORK/source" "$WORK/pack.zip" <<'PYEOF'
import os
import sys
import zipfile

src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
    for root, dirs, files in os.walk(src):
        dirs.sort()
        for name in dirs:
            path = os.path.join(root, name)
            z.write(path, os.path.relpath(path, src) + "/")
        for name in sorted(files):
            path = os.path.join(root, name)
            z.write(path, os.path.relpath(path, src))
PYEOF

"$ROOT/scripts/install-browser-pack.sh" --archive "$WORK/pack.zip" --install-dir "$WORK/install"
test -x "$WORK/install/browser/current/chrome-headless-shell"
test -f "$WORK/install/browser/current/icudtl.dat" && exit 1 || true
echo "BROWSER_PACK_INSTALL_TEST_OK"
