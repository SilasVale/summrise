#!/usr/bin/env bash
# Bounded infrastructure retry for the CI device-UI acceptance gate.
#
# The Rust #[ignore] test owns a fresh loopback fixture per PROCESS. Its own in-process retry
# (scripts/device-ui-browser.mjs runWithInfraRetry) reused that fixture's seeded session/txn state,
# so an infra-only first attempt manufactured four real assertion failures on attempt 2. Here each
# attempt is a fresh cargo test process with fresh fixture state; the decision still comes from the
# driver's one signature classifier (infraRetryReason via --retry-reason), so a real assertion
# failure is never retried and always stays red. At most two attempts; no blanket rerun, no tag.
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_ROOT="${SUMMRISE_DEVICE_UI_OUT:-/tmp/device-ui-browser-acceptance}"
export SUMMRISE_DEVICE_UI_OUT="$OUT_ROOT"
mkdir -p "$OUT_ROOT"

attempt=1
while :; do
  out="$OUT_ROOT/attempt-$attempt"
  mkdir -p "$out"
  printf '\n=== device UI browser acceptance attempt %d ===\n' "$attempt"
  SUMMRISE_DEVICE_UI_OUT="$out" DEVICE_UI_BROWSER_NO_RETRY=1 \
    "${CARGO:-cargo}" test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device \
      device_ui_browser_acceptance -- --ignored --nocapture
  rc=$?
  if [ "$rc" -eq 0 ]; then
    printf 'device UI browser acceptance green on attempt %d; evidence: %s\n' "$attempt" "$out"
    exit 0
  fi
  if [ "$attempt" -ge 2 ]; then
    printf 'device UI browser gate failed (exit %d) after the one bounded retry; evidence: %s\n' "$rc" "$OUT_ROOT" >&2
    exit "$rc"
  fi
  reason="$(node "$ROOT_DIR/scripts/device-ui-browser.mjs" --retry-reason "$out" 2>/dev/null | tail -n 1)"
  if [ -z "$reason" ]; then
    printf 'device UI browser gate failed (exit %d); no named infrastructure signature, no retry; evidence: %s\n' "$rc" "$out" >&2
    exit "$rc"
  fi
  printf 'bounded infra retry (%s): the next attempt uses a fresh fixture process\n' "$reason"
  attempt=$((attempt + 1))
done
