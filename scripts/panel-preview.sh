#!/usr/bin/env bash
# Render the device's local panel without a device and serve the pages.
#
# The panel is compiled into `summrise-device` and rendered by the running app, so a change to it can
# only be looked at on a machine that runs the binary — or after a signed release, which is the step
# that needs keys. `render_panel_for_review` writes the same pages to a directory instead; this script
# runs it and serves the result, so a panel change can be reviewed, screenshotted and diffed while it
# is still only a commit.
#
# Six pages cover the normal, empty and first-run screens plus a working Session, Machine work and
# the bounded long-content workspace. The workspace script copied below carries the Files preview
# lifecycle (per-file action, bounded token-gated fetch and focus return), so this preview serves the
# same client code the device does; no separate fixture copy is needed.
#
# Usage: scripts/panel-preview.sh [port]     (default 8098; cargo must be on PATH)
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
port=${1:-8098}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

cd "$root/device"
SUMMRISE_PANEL_DIR="$dir" cargo test -p summrise-device --bin summrise-device -- --ignored \
  render_panel_for_review >/dev/null
mkdir -p "$dir/panel"
cp device/assets/* "$dir/panel/"
if [ -f device/assets/panel-workspace.js ]; then
  cp device/assets/panel-workspace.js "$dir/panel/"
fi

echo "panel preview on port $port:"
for page in panel.html panel-empty.html panel-fresh.html panel-workspace-working.html panel-workspace-machine.html panel-workspace-bounded-long.html; do
  echo "  http://127.0.0.1:$port/$page"
done
echo "Ctrl-C stops the server and deletes the rendered pages."

( cd "$dir" && python3 -m http.server "$port" --bind 0.0.0.0 )
