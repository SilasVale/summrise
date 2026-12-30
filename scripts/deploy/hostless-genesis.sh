#!/usr/bin/env bash
# Hostless migration / offline recovery-anchor one-shot wrapper (slice 5).
#
# Runs `summrise-device hostless-genesis <subcommand> ...`: an offline or stopped-host command
# that never binds a listener. It never starts hostless group traffic and never touches the
# running 2.2.0 canary; cutover/flag-day steps remain operator actions (see
# the hostless migration/rollback runbook (git history)).
#
#   scripts/deploy/hostless-genesis.sh <subcommand> [options]
#   scripts/deploy/hostless-genesis.sh --help
#
# Environment:
#   SUMMRISE_DEVICE_BIN  path to the summrise-device binary (overrides discovery)
#   SUMMRISE_ROOT        repository root (defaults to this script's ../..)
#
# Discovery order: $SUMMRISE_DEVICE_BIN, $SUMMRISE_ROOT/device/target/release/summrise-device,
# $SUMMRISE_ROOT/device/target/debug/summrise-device, `summrise-device` on PATH.
#
# The anchor private key is used only through its owner-only seed file on the offline medium;
# never pass a seed inline or copy it into a runtime device data directory.
set -euo pipefail

usage() {
  cat <<'USAGE' >&2
usage: hostless-genesis.sh <subcommand> [options]
  subcommands: export-bundle verify-bundle prepare sign build verify import
               rollback-plan rollback-check inspect
               anchor-keygen anchor-inspect anchor-head anchor-sign anchor-verify
  run `hostless-genesis.sh --help` for the full option list
USAGE
}

if [[ $# -eq 0 ]]; then
  usage
  exit 2
fi

root="${SUMMRISE_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
bin="${SUMMRISE_DEVICE_BIN:-}"
if [[ -z "$bin" ]]; then
  for candidate in \
    "$root/device/target/release/summrise-device" \
    "$root/device/target/debug/summrise-device"; do
    if [[ -x "$candidate" ]]; then
      bin="$candidate"
      break
    fi
  done
fi
if [[ -z "$bin" ]]; then
  bin="$(command -v summrise-device 2>/dev/null || true)"
fi
if [[ -z "$bin" || ! -x "$bin" ]]; then
  echo "hostless-genesis.sh: no summrise-device binary found; set SUMMRISE_DEVICE_BIN or build device/target/{release,debug}/summrise-device" >&2
  exit 2
fi

# `--help` on the namespace itself has no side effects; every subcommand is one-shot.
exec "$bin" hostless-genesis "$@"
