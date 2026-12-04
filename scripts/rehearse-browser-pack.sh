#!/usr/bin/env bash
# Rehearse the installer.yml "prepare browser pack" step locally (Linux) before a release.
#
#   scripts/rehearse-browser-pack.sh [--skip-download <zip>]
#
# CI keeps the real step; this is the dry run. It repeats the pinned download, the fail-closed
# SHA-256 gate, the extraction and the chrome-headless-shell.exe assertion. The three
# BROWSER_PACK_* pin constants below are compared with .github/workflows/installer.yml on every
# run, so a rehearsal can never silently validate a different pin than CI builds.
# --skip-download reuses a local copy of the pinned zip (still hash-gated, still extracted).
set -euo pipefail

VERSION="158.0.8120.0"
ZIP_NAME="chrome-headless-shell-win64.zip"
URL="https://registry.npmmirror.com/-/binary/chrome-for-testing/158.0.8120.0/win64/chrome-headless-shell-win64.zip"
SHA256="1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736"
EXE_NAME="chrome-headless-shell.exe"
MIN_EXE_BYTES="$((200 * 1024 * 1024))"
PINNED_ZIP_BYTES=129166143
PINNED_EXE_BYTES=224965632

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKFLOW="$ROOT/.github/workflows/installer.yml"
local_zip=""
work=""

die() { echo "rehearse-browser-pack: $*" >&2; exit 1; }
usage() { sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
while [ $# -gt 0 ]; do
    case "$1" in
        --skip-download)
            [ "$#" -ge 2 ] || die "--skip-download needs a zip path"
            local_zip="$2"; shift 2 ;;
        -h|--help) usage 0 ;;
        *) echo "rehearse-browser-pack: unknown argument '$1'" >&2; usage 2 ;;
    esac
done
for tool in curl sha256sum unzip; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is required on PATH"
done

cleanup() { [ -z "$work" ] || rm -rf "$work"; }
trap cleanup EXIT

# Fail if the script's embedded pins drift from the CI step (two sources of truth are one too many).
echo "== checking embedded pins against .github/workflows/installer.yml"
[ -f "$WORKFLOW" ] || die "workflow not found: $WORKFLOW"
grep -Fq -- "name: prepare browser pack" "$WORKFLOW" \
    || die "pin drift: installer.yml has no 'prepare browser pack' step"
grep -Fq -- "$EXE_NAME" "$WORKFLOW" \
    || die "pin drift: installer.yml no longer asserts $EXE_NAME"
pin_value() {
    grep -E "^[[:space:]]*$1:[[:space:]]" "$WORKFLOW" \
        | sed -n "1s/^[[:space:]]*$1:[[:space:]]*//p" | tr -d '[:space:]'
}
check_pin() {
    local got
    got="$(pin_value "$1")"
    [ -n "$got" ] || die "pin drift: installer.yml has no $1"
    [ "$got" = "$2" ] || die "pin drift: installer.yml $1=$got but this script pins $2"
}
check_pin BROWSER_PACK_VERSION "$VERSION"
check_pin BROWSER_PACK_URL "$URL"
check_pin BROWSER_PACK_SHA256 "$SHA256"
echo "  pins agree: version=$VERSION sha256=$SHA256"

work="$(mktemp -d "${TMPDIR:-/tmp}/browser-pack-rehearsal.XXXXXX")"
zip="$work/$ZIP_NAME"
if [ -n "$local_zip" ]; then
    [ -f "$local_zip" ] || die "no zip at $local_zip"
    case "$local_zip" in
        /*) ;;
        *) local_zip="$(cd "$(dirname "$local_zip")" && pwd)/$(basename "$local_zip")" ;;
    esac
    cp "$local_zip" "$zip"
    mode="offline (--skip-download $local_zip)"
else
    mode="online (curl -fL $URL)"
    echo "== downloading the pinned zip"
    curl -fL --connect-timeout 15 --max-time 900 -o "$zip" "$URL" \
        || die "download failed: curl -fL $URL"
fi

echo "== verifying SHA-256 (fail closed)"
actual="$(sha256sum "$zip" | awk '{print $1}')"
[ "$actual" = "$SHA256" ] \
    || die "browser pack SHA-256 is $actual, expected $SHA256 — refusing to extract an unverified pack"
zip_bytes="$(wc -c < "$zip" | tr -d '[:space:]')"
echo "  verified $actual ($zip_bytes bytes)"

echo "== extracting and checking the executable"
mkdir -p "$work/unpack"
unzip -q "$zip" -d "$work/unpack" || die "unzip -q failed for $zip"
exe="$(find "$work/unpack" -type f -name "$EXE_NAME" -print -quit)"
[ -n "$exe" ] || die "the browser pack is missing $EXE_NAME"
exe_bytes="$(wc -c < "$exe" | tr -d '[:space:]')"
[ "$exe_bytes" -gt "$MIN_EXE_BYTES" ] \
    || die "$EXE_NAME is $exe_bytes bytes, not greater than $MIN_EXE_BYTES (200 MiB)"
version_dir="$(dirname "$exe")"

echo
echo "== browser-pack rehearsal summary"
printf '  mode:        %s\n' "$mode"
printf '  version:     %s\n' "$VERSION"
printf '  sha256:      %s (verified)\n' "$actual"
printf '  zip bytes:   %s (pinned %s)\n' "$zip_bytes" "$PINNED_ZIP_BYTES"
printf '  exe bytes:   %s (> %s minimum; pinned %s)\n' "$exe_bytes" "$MIN_EXE_BYTES" "$PINNED_EXE_BYTES"
printf '  version dir: %s\n' "$version_dir"
echo "PASS: browser-pack rehearsal matched the installer.yml pins"
