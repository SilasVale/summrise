#!/usr/bin/env bash
# Produce the hero's product image from a REAL panel render, redacted, offline.
#
#   ./capture-hero.sh                 # writes public/assets/panel-hero-redacted.png
#   CHROME=/path/to/chrome ./capture-hero.sh
#
# Steps (all local; no device, no console login, no network beyond loopback):
#   1. the device's own render_panel_for_review test writes the panel pages — the same
#      renderer scripts/panel-preview.sh uses, so this is the real product UI;
#   2. redact-panel.mjs removes credential-shaped fixture values and applies the S5 skin;
#   3. a loopback server plus headless Chrome screenshots the overview at the hero's size.
# Requires: Rust toolchain on PATH (or ~/.cargo/bin), node, python3, Chrome/Chromium.
set -euo pipefail
cd "$(dirname "$0")"
root=$(cd .. && pwd)
work=$(mktemp -d)
port=$((8200 + $$ % 500))
server=""
cleanup() { [ -z "$server" ] || kill "$server" 2>/dev/null || true; rm -rf "$work"; }
trap cleanup EXIT

# 1. Real panel markup from the product renderer.
mkdir -p "$work/panel"
( cd "$root/device" && SUMMRISE_PANEL_DIR="$work" cargo test -p summrise-device --bin summrise-device \
    -- --ignored render_panel_for_review >/dev/null )
cp "$root"/device/device/assets/* "$work/panel/"

# 2. Redact, then skin to the landing page's tokens. Fails closed on secrets.
node redact-panel.mjs "$work/panel.html" "$work/panel/panel.html"

# 3. Screenshot the redacted page at the hero's native size.
( cd "$work" && python3 -m http.server "$port" --bind 127.0.0.1 >/dev/null 2>&1 ) &
server=$!
sleep 1

chrome="${CHROME:-}"
if [ -z "$chrome" ]; then
  for candidate in "$HOME"/.cache/ms-playwright/chromium-*/chrome-linux64/chrome google-chrome chromium; do
    [ -x "$candidate" ] || command -v "$candidate" >/dev/null 2>&1 || continue
    chrome=$candidate; break
  done
fi
[ -n "$chrome" ] || { echo "capture-hero: no Chrome/Chromium (set CHROME=)" >&2; exit 2; }

# Chromium will not overwrite an existing --screenshot path, and can linger after writing.
out="$PWD/public/assets/panel-hero-redacted.png"
rm -f "$out"
timeout 45 "$chrome" --headless=new --no-sandbox --disable-gpu --disable-dev-shm-usage \
  --no-proxy-server --no-first-run --user-data-dir="$work/chrome-profile" \
  --force-device-scale-factor=1 \
  --window-size=1155,778 --hide-scrollbars \
  --screenshot="$out" \
  "http://127.0.0.1:$port/panel/panel.html" >/dev/null 2>&1 || true

[ -s public/assets/panel-hero-redacted.png ] || { echo "capture-hero: no screenshot was written" >&2; exit 1; }
echo "capture-hero: wrote public/assets/panel-hero-redacted.png"
