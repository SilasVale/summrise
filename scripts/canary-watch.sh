#!/usr/bin/env bash
# Watch one device after a canary publish; optionally withdraw the channel pointer explicitly.
#
#   canary-watch.sh <new-version> <device-name> [--console URL] [--timeout SECONDS]
#                   [--withdraw <previous-version>] [--yes] [--mirror-dir DIR]
#
# Watch mode (the default) polls `$CONSOLE/fleet` for the named device reporting <new-version>. It is
# read-only: on timeout or a non-matching version it exits 2 and never signs or writes anything.
# Withdrawal is only ever explicit: --withdraw <previous-version> reuses an already signed document
# for that version, and only --yes actually replaces the pointer. A 401/curl/parse failure never
# triggers a withdrawal. Pointer changes require an explicit publish; 2.x is forward-only.
set -euo pipefail

usage() {
    cat <<'EOF'
usage: canary-watch.sh <new-version> <device-name> [--console URL] [--timeout SECONDS]
                       [--withdraw <previous-version>] [--yes] [--mirror-dir DIR]
Watch mode is read-only (exit 0 on match, 2 on timeout/non-match; no pointer writes).
--withdraw <previous-version> [--yes] reuses an existing signed document to point the canary
channel back to a known-good version; without --yes it is a dry run. Requires a successful
/fleet response and an existing signed release-<previous-version>.json in the mirror dir.
EOF
    exit "${1:-0}"
}

case "${1:-}" in --help|-h) usage 0 ;; esac

# A missing option value must be a documented usage error (exit 2), not bash's
# "unbound variable" failure under `set -u`.
require_value() {
    local opt="$1" argc="$2"
    if [ "$argc" -lt 2 ]; then
        echo "canary-watch: option $opt requires a value" >&2
        usage 2
    fi
}

VERSION="${1:?usage: canary-watch.sh <new-version> <device-name> [--console URL] [--timeout SECONDS]}"
DEVICE_NAME="${2:?the device to watch, e.g. DESKTOP-CPH4KB2}"
CONSOLE="${CONSOLE:-https://console.saisi.online}"
TIMEOUT="${TIMEOUT:-600}"
MIRROR="${MIRROR:-http://100.85.163.159:18100}"
MIRROR_DIR="${MIRROR_DIR:-/home/zss/canary-mirror}"
KEYS="${KEYS:-/home/zss/canary-kit-archive-2026-10-22/keys}"
previous=""
withdraw=0
confirmed=0
shift 2
while [ $# -gt 0 ]; do
    case "$1" in
        --console) require_value "$1" "$#"; CONSOLE="$2"; shift 2 ;;
        --timeout) require_value "$1" "$#"; TIMEOUT="$2"; shift 2 ;;
        --withdraw) require_value "$1" "$#"; previous="$2"; withdraw=1; shift 2 ;;
        --yes) confirmed=1; shift ;;
        --mirror-dir) require_value "$1" "$#"; MIRROR_DIR="$2"; shift 2 ;;
        --help|-h) usage 0 ;;
        *) echo "canary-watch: unknown argument '$1'" >&2; exit 2 ;;
    esac
done

# Guard the arithmetic below: a non-numeric --timeout must be a usage error, not a
# `set -e` arithmetic failure.
if ! [[ "$TIMEOUT" =~ ^[0-9]+$ ]]; then
    echo "canary-watch: --timeout must be a non-negative integer, not '$TIMEOUT'" >&2
    usage 2
fi

# Return 0 only for HTTP 200 with parseable JSON; print the device's reported version (empty when
# the device is absent or offline). A 401/curl/parse failure returns nonzero and prints nothing.
fleet_probe() {
    local response status body
    response="$(curl -sS --max-time 10 -w $'\n%{http_code}' "$CONSOLE/fleet")" || return 1
    status="${response##*$'\n'}"
    body="${response%$'\n'*}"
    [ "$status" = "200" ] || return 1
    printf '%s' "$body" | DEVICE_NAME="$DEVICE_NAME" python3 -c '
import json, os, sys
try:
    rows = json.load(sys.stdin)
    name = os.environ["DEVICE_NAME"].upper()
    hit = [x for x in rows if isinstance(x, dict) and str(x.get("name", "")).upper() == name]
    print(hit[0].get("version", "") if hit and hit[0].get("online") else "")
except Exception:
    sys.exit(1)
' || return 1
}

# A document is accepted only if the release CLI's native verify-document passes (when the CLI in
# use implements it), otherwise by checking the canonical signed-document structure. Either way the
# version inside the document must be the one the operator asked to withdraw to.
verify_signed_doc() {
    local doc="$1" expected="$2" cli pubkey
    cli="${RELEASE_CLI:-}"
    if [ -z "$cli" ]; then cli="$(command -v summrise-release 2>/dev/null || true)"; fi
    if [ -z "$cli" ] && [ -x /home/zss/summrise-product/device/target/release/summrise-release ]; then
        cli=/home/zss/summrise-product/device/target/release/summrise-release
    fi
    if [ -n "$cli" ] && "$cli" verify-document --help 2>&1 | grep -q 'usage: summrise-release verify-document'; then
        pubkey="${SUMMRISE_RELEASE_PUBKEY:-}"
        if [ -z "$pubkey" ] && [ -f "$KEYS/release.seed" ]; then
            pubkey="$("$cli" pubkey --key-file "$KEYS/release.seed" 2>/dev/null || true)"
        fi
        if [ -n "$pubkey" ]; then
            if "$cli" verify-document --document "$doc" --public-key "$pubkey" \
                --version "$expected" --channel canary >/dev/null 2>&1; then
                return 0
            fi
            return 1
        fi
    fi
    if python3 - "$doc" "$expected" <<'PY' >/dev/null 2>&1
import json, re, sys
path, expected = sys.argv[1], sys.argv[2]
with open(path, "r", encoding="utf-8") as fh:
    doc = json.load(fh)
if not isinstance(doc, dict):
    raise SystemExit(1)
if doc.get("version") != expected or doc.get("channel") != "canary":
    raise SystemExit(1)
if not re.fullmatch(r"[0-9a-f]{64}", str(doc.get("sha256", ""))):
    raise SystemExit(1)
for field in ("artifactSignature", "signature"):
    if not re.fullmatch(r"[0-9a-f]{128}", str(doc.get(field, ""))):
        raise SystemExit(1)
for field in ("artifactUrl", "minVersion", "issuedAtMs"):
    if not doc.get(field):
        raise SystemExit(1)
PY
    then
        return 0
    fi
    return 1
}

if [ "$withdraw" -eq 1 ]; then
    # Anchor the whole string: the value is interpolated into a mirror file path, so
    # traversal, shell, whitespace and extra-dot strings must all be refused.
    version_re='^[0-9]+\.[0-9]+\.[0-9]+$'
    if ! [[ "$previous" =~ $version_re ]]; then
        echo "canary-watch: --withdraw needs a plain X.Y.Z version, not '$previous'" >&2
        exit 2
    fi
    # No successful, authenticated fleet read means no pointer change — ever.
    if ! reported="$(fleet_probe 2>/dev/null)"; then
        echo "canary-watch: /fleet did not return HTTP 200 with parseable JSON; refusing to change the pointer (no pointer change)" >&2
        exit 2
    fi
    doc="$MIRROR_DIR/release-$previous.json"
    pointer="$MIRROR_DIR/release-canary.json"
    if [ ! -f "$doc" ]; then
        echo "canary-watch: no signed document for $previous at $doc; refusing to withdraw. Publish the fix-forward version instead (2.x is forward-only)" >&2
        exit 2
    fi
    if ! verify_signed_doc "$doc" "$previous"; then
        echo "canary-watch: $doc is not a valid signed document for $previous; refusing to withdraw" >&2
        exit 2
    fi
    if [ ! -f "$pointer" ]; then
        echo "canary-watch: no canary pointer at $pointer; refusing to withdraw" >&2
        exit 2
    fi
    # A symlink could redirect an in-place write to the live mirror; refuse it outright.
    if [ -L "$pointer" ]; then
        echo "canary-watch: canary pointer $pointer is a symlink; refusing to withdraw" >&2
        exit 2
    fi
    current="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version","<unknown>"))' "$pointer" 2>/dev/null || echo '<unknown>')"
    echo "canary-watch: $DEVICE_NAME currently reports ${reported:-<unknown>}"
    echo "canary-watch: withdraw canary pointer $current -> $previous using $doc"
    if [ "$confirmed" -ne 1 ]; then
        echo "canary-watch: dry run; no files changed. Re-run with --yes to apply."
        exit 0
    fi
    backup="$pointer.withdrawn-$(date +%Y%m%dT%H%M%S%N)"
    cp -p "$pointer" "$backup" || { echo "canary-watch: cannot back up $pointer" >&2; exit 2; }
    # Stage in the same directory and rename atomically; never truncate the pointer in
    # place. The backup above is retained before any replacement is attempted.
    tmp="$(mktemp "$MIRROR_DIR/.release-canary.json.XXXXXX")" || {
        echo "canary-watch: cannot create a temp file in $MIRROR_DIR" >&2; exit 2; }
    if ! cp -p "$doc" "$tmp" || ! mv -f "$tmp" "$pointer"; then
        rm -f "$tmp"
        echo "canary-watch: cannot replace $pointer with $doc (backup: $backup)" >&2
        exit 2
    fi
    echo "canary-watch: canary pointer now $previous (backup: $backup)"
    echo "canary-watch: restore with: cp '$backup' '$pointer'"
    exit 0
fi

echo "canary-watch: waiting for $DEVICE_NAME to report $VERSION (up to ${TIMEOUT}s)"
deadline=$(( $(date +%s) + TIMEOUT ))
while [ "$(date +%s)" -lt "$deadline" ]; do
    if seen="$(fleet_probe 2>/dev/null)"; then
        if [ "$seen" = "$VERSION" ]; then
            echo "canary-watch: $DEVICE_NAME is on $VERSION"
            exit 0
        fi
    fi
    sleep 15
done

echo "canary-watch: $DEVICE_NAME did not report $VERSION; no pointer change; to withdraw use --withdraw <previous-version> --yes" >&2
exit 2
