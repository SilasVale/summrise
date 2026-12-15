#!/usr/bin/env bash
# The console's tool snapshot is FROZEN. Refresh is retired.
#
#   bash scripts/device-tools-snapshot.sh <device-id-or-name> [release]
#
# `device/console-page/web/src/device-tools.snapshot.json` was measured on 2026-11-12 from the
# then-live `GET /fleet/<id>/tools` route against release 0.3.292. S5 P1 / D1 / O21 retired that
# route on 2026-12-16: the page's catalogue is now the console's static `GET /tools` (plus the
# embedded fallback), and no per-machine catalogue is read. The census is kept unchanged — the
# vocabulary test in `device/console-page/web/src/toolNames.test.ts` still checks called tool names
# against it — but it is no longer refreshed from a device.
#
# This script exits non-zero rather than pretend the retired route still answers.
set -euo pipefail

DEVICE="${1:?usage: device-tools-snapshot.sh <device-id-or-name> [release]}"
cat >&2 <<EOF
device-tools-snapshot: refresh is retired (D1/O21); /fleet/$DEVICE/tools no longer exists.
device-tools.snapshot.json is frozen as the measured 0.3.292 census. Do not rewrite it from a device.
EOF
exit 1
