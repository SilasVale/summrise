#!/usr/bin/env bash
# Watch one device after a canary publish; optionally withdraw the channel pointer explicitly.
#
#   canary-watch.sh <new-version> <device-name> [--hub URL | --console URL] [--timeout SECONDS]
#                   [--cookie-jar FILE | --fleet-json FILE]
#                   [--withdraw <previous-version>] [--yes] [--mirror-dir DIR]
#
# Watch mode (the default) polls `$ORIGIN/fleet` for the named device reporting <new-version>. It is
# read-only: on timeout or a non-matching version it exits 2 and never signs or writes anything.
# Withdrawal is only ever explicit: --withdraw <previous-version> reuses an already signed document
# for that version, and only --yes actually replaces the pointer. A 401/curl/parse failure never
# triggers a withdrawal. Pointer changes require an explicit publish; 2.x is forward-only.
#
# Hub mode (2.1.0): pass `--hub https://console.saisi.online` (or `--origin URL`). The hub origin's
# `/fleet` is a control route and requires an operator session, so supply either a curl cookie jar
# (`--cookie-jar FILE` or `CANARY_COOKIE_JAR`) or a saved `/fleet` JSON snapshot (`--fleet-json
# FILE`); without one the unauthenticated GET is tried and a 401/403 is a probe failure, never a
# pointer change. Withdrawal is deliberately retired in hub mode: the 2.1.0 pointer is forward-only;
# never hand-edit it (fix forward with a higher version). `--console` remains for legacy 2.0.x hosts.
set -euo pipefail

usage() {
    cat <<'EOF'
usage: canary-watch.sh <new-version> <device-name> [--hub URL | --console URL] [--timeout SECONDS]
                       [--cookie-jar FILE | --fleet-json FILE]
                       [--withdraw <previous-version>] [--yes] [--mirror-dir DIR]
Watch mode is read-only (exit 0 on match, 2 on timeout/non-match; no pointer writes).
Hub mode (--hub/--origin) watches the 2.1.0 hub origin: /fleet needs an operator session, so pass
--cookie-jar FILE (curl cookie jar) or --fleet-json FILE (saved /fleet JSON). Withdrawal is retired
in hub mode: the 2.1.0 pointer is forward-only; never hand-edit it.
--withdraw <previous-version> [--yes] reuses an existing signed document to point the canary
channel back to a known-good version; without --yes it is a dry run. Requires a successful
/fleet response and an existing signed release-<previous-version>.json in the mirror dir.
Legacy console mode only (--console or no --hub).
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

VERSION="${1:?usage: canary-watch.sh <new-version> <device-name> [--hub URL | --console URL] [--timeout SECONDS]}"
DEVICE_NAME="${2:?the device to watch, e.g. DESKTOP-CPH4KB2}"
CONSOLE="${CONSOLE:-https://console.saisi.online}"
hub=""
console_given=0
cookie_jar="${CANARY_COOKIE_JAR:-}"
fleet_json=""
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
        --console) require_value "$1" "$#"; CONSOLE="$2"; console_given=1; shift 2 ;;
        --hub|--origin) require_value "$1" "$#"; hub="$2"; shift 2 ;;
        --cookie-jar) require_value "$1" "$#"; cookie_jar="$2"; shift 2 ;;
        --fleet-json) require_value "$1" "$#"; fleet_json="$2"; shift 2 ;;
        --timeout) require_value "$1" "$#"; TIMEOUT="$2"; shift 2 ;;
        --withdraw) require_value "$1" "$#"; previous="$2"; withdraw=1; shift 2 ;;
        --yes) confirmed=1; shift ;;
        --mirror-dir) require_value "$1" "$#"; MIRROR_DIR="$2"; shift 2 ;;
        --help|-h) usage 0 ;;
        *) echo "canary-watch: unknown argument '$1'" >&2; exit 2 ;;
    esac
done

if [ -n "$hub" ] && [ "$console_given" -eq 1 ]; then
    echo "canary-watch: --hub/--origin and --console are mutually exclusive" >&2
    exit 2
fi
if [ -n "$fleet_json" ] && [ -z "$hub" ]; then
    echo "canary-watch: --fleet-json requires --hub/--origin (hub mode)" >&2
    exit 2
fi
if [ -n "$cookie_jar" ] && [ -n "$fleet_json" ]; then
    echo "canary-watch: --cookie-jar and --fleet-json are mutually exclusive" >&2
    exit 2
fi
if [ -n "$hub" ]; then
    origin="$hub"
    mode="hub"
    if [ "$withdraw" -eq 1 ]; then
        echo "canary-watch: withdrawal is retired in hub mode: the 2.1.0 pointer is forward-only and must never be hand-edited; fix forward with a higher version" >&2
        exit 2
    fi
else
    origin="$CONSOLE"
    mode="console"
fi

# Guard the arithmetic below: a non-numeric --timeout must be a usage error, not a
# `set -e` arithmetic failure.
if ! [[ "$TIMEOUT" =~ ^[0-9]+$ ]]; then
    echo "canary-watch: --timeout must be a non-negative integer, not '$TIMEOUT'" >&2
    usage 2
fi

# Print the named device's reported version from a /fleet JSON array (empty when absent/offline).
parse_fleet() {
    DEVICE_NAME="$DEVICE_NAME" python3 -c '
import json, os, sys
try:
    rows = json.load(sys.stdin)
    name = os.environ["DEVICE_NAME"].upper()
    hit = [x for x in rows if isinstance(x, dict) and str(x.get("name", "")).upper() == name]
    print(hit[0].get("version", "") if hit and hit[0].get("online") else "")
except Exception:
    sys.exit(1)
'
}

# Return 0 only for HTTP 200 with parseable JSON; print the device's reported version (empty when
# the device is absent or offline). A 401/curl/parse failure returns nonzero and prints nothing.
# Hub mode can read a saved snapshot (--fleet-json) or send a curl cookie jar (--cookie-jar);
# legacy console mode keeps the unauthenticated GET.
fleet_probe() {
    local response status body
    if [ -n "$fleet_json" ]; then
        parse_fleet < "$fleet_json" || return 1
        return 0
    fi
    local curl_args=(-sS --max-time 10 -w $'\n%{http_code}')
    if [ -n "$cookie_jar" ]; then
        curl_args+=(-b "$cookie_jar")
    fi
    response="$(curl "${curl_args[@]}" "$origin/fleet")" || return 1
    status="${response##*$'\n'}"
    body="${response%$'\n'*}"
    [ "$status" = "200" ] || return 1
    printf '%s' "$body" | parse_fleet || return 1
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
    remaining=$(( deadline - $(date +%s) ))
    [ "$remaining" -gt 0 ] || break
    sleep $(( remaining < 15 ? remaining : 15 ))
done

if [ "$mode" = "hub" ]; then
    echo "canary-watch: $DEVICE_NAME did not report $VERSION; no pointer change; the 2.1.0 pointer is forward-only (fix forward; never hand-edit it)" >&2
else
    echo "canary-watch: $DEVICE_NAME did not report $VERSION; no pointer change; to withdraw use --withdraw <previous-version> --yes" >&2
fi
exit 2
