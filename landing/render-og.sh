#!/usr/bin/env bash
# Render the 1200x630 social card from `og.html`, then re-address the assets.
#
#   ./render-og.sh                 # writes public/assets/og.<sha256:10>.png, then runs fingerprint.mjs
#   CHROME=/path/to/chrome ./render-og.sh
#
# The card is deterministic: the same og.html produces the same PNG bytes, so a re-run with no
# edit renames nothing. The output path is the OG file the manifest currently names, so renamed
# bytes replace the old card instead of leaving two behind; fingerprint.mjs then rewrites
# index.html's og:image / twitter:image, README.md and the other references.
# Needs Chrome/Chromium. CHROME wins; otherwise the locked Playwright headless shell is preferred
# (the full Chrome --screenshot CLI can hang in a headless container), then a system
# Chrome/Chromium, then the binary scripts/chrome-path.mjs resolves.
set -euo pipefail
cd "$(dirname "$0")"
root=$(cd .. && pwd)

og=$(node -e 'const m=require("./public/assets/manifest.json");const v=Object.values(m).find(n=>/^og(?:\.[a-f0-9]{10})?\.png$/.test(n));process.stdout.write(v||("og"+".png"))')
out="public/assets/$og"
rm -f "$out"
profile=$(mktemp -d)
trap 'rm -rf "$profile"' EXIT

chrome="${CHROME:-}"
if [ -z "$chrome" ]; then
  cache="${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}"
  for candidate in "$cache"/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell \
                   "$cache"/chromium_headless_shell-*/chrome-headless-shell-mac*/chrome-headless-shell \
                   "$cache"/chromium_headless_shell-*/chrome-headless-shell-win64/chrome-headless-shell.exe; do
    if [ -x "$candidate" ]; then chrome=$candidate; break; fi
  done
fi
if [ -z "$chrome" ]; then
  for candidate in google-chrome google-chrome-stable chromium chromium-browser; do
    if command -v "$candidate" >/dev/null 2>&1 && "$candidate" --version 2>/dev/null | grep -qE 'Chrome|Chromium'; then
      chrome=$(command -v "$candidate"); break
    fi
  done
fi
if [ -z "$chrome" ]; then
  chrome=$(node "$root/scripts/chrome-path.mjs" 2>/dev/null || true)
fi
[ -n "$chrome" ] && [ -x "$chrome" ] || { echo "render-og: no Chrome/Chromium found (set CHROME=...)" >&2; exit 2; }

args=(--no-sandbox --disable-gpu --disable-dev-shm-usage --hide-scrollbars
      --force-device-scale-factor=1 --window-size=1200,630
      --user-data-dir="$profile" --screenshot="$PWD/$out")
case "$(basename "$chrome")" in
  chrome-headless-shell*) ;;
  *) args+=(--headless=new --no-first-run --no-default-browser-check --disable-breakpad) ;;
esac

timeout 90 "$chrome" "${args[@]}" "file://$PWD/og.html" >/dev/null 2>&1 || true
[ -s "$out" ] || { echo "render-og: no screenshot was written (Chrome failed or timed out)" >&2; exit 1; }
echo "render-og: wrote $out"
node fingerprint.mjs
