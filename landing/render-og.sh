#!/usr/bin/env bash
# Render the social card from `og.html` at the exact size the platforms crop to.
#   ./render-og.sh          # writes public/assets/og.e72552478f.png
#   CHROME=chromium ./render-og.sh
set -euo pipefail
cd "$(dirname "$0")"
chrome="${CHROME:-google-chrome}"
command -v "$chrome" >/dev/null || { echo "render-og: $chrome not found (set CHROME=)" >&2; exit 2; }
# An isolated profile: other agents' headless Chrome instances hold the default one.
profile=$(mktemp -d)
trap 'rm -rf "$profile"' EXIT
# Chrome's --screenshot will not overwrite an existing file; start with a clean path.
rm -f public/assets/og.e72552478f.png
"$chrome" --headless=new --disable-gpu --no-sandbox --disable-dev-shm-usage \
    --no-first-run --no-default-browser-check --user-data-dir="$profile" --hide-scrollbars \
    --force-device-scale-factor=1 --window-size=1200,630 \
    --screenshot="$PWD/public/assets/og.e72552478f.png" "file://$PWD/og.html" >/dev/null 2>&1
echo "render-og: wrote public/assets/og.e72552478f.png"
