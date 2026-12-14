#!/usr/bin/env bash
# Build the console for Linux and stage the P6-D2 console-staging bundle on the mirror.
#
#   scripts/stage-console-linux.bash 2.0.49 --mirror-dir /tmp/console-linux-staging
#   scripts/stage-console-linux.bash 2.0.49 --check          # validate and print the plan, write nothing
#   scripts/stage-console-linux.bash 2.0.49 --binary /tmp/summrise-console
#
# STAGING ONLY. This stages a second console instance for the passive mirror proof: a spare loopback
# port, a separate data directory, a systemd unit named summrise-console-staging.service. It does
# not touch the Windows task SummriseConsole, its SUMMRISE_CONSOLE_PAGE_DIR, or the live port. The
# flip to a Linux default is a separate operator-gated step (Lead ruling: stage this release).
#
# What it publishes to --mirror-dir (all fetched by the host from --base-url):
#
#   summrise-console-<version>               the Linux binary
#   console-page-<version>.tar.gz           a deterministic bundle of the page files
#   deploy-console-<version>.manifest.json   G1: the exe digest and every page file digest
#   summrise-console-staging.service        the staging unit, rendered with the chosen paths/port
#   deploy-console-linux-<version>.sh       the GATED host-side installer (G1-G4)
#   mirror-proof-console.sh                 the read-only page/health/MCP comparison
#   planned-deploy-<version>.json           G4: the planned facts the soak can attribute
#
# The host needs no Rust toolchain: the binary is built here and fetched over the mirror.
set -euo pipefail
cd "$(dirname "$0")/.."

version=""
mirror_dir="/tmp/console-linux-staging"
page_dir="device/console-page/web/dist"
icon="device/console-page/assets/icon.png"
binary=""
host_triple=""
port=17736
install_dir="/opt/summrise-console-staging"
data_dir="/var/lib/summrise-console-staging"
service_user="summrise"
service_group="summrise"
base_url="http://100.85.163.159:18100"
check_only=0

while [ $# -gt 0 ]; do
    case "$1" in
        --mirror-dir) [ $# -ge 2 ] || { echo "stage-console-linux: --mirror-dir needs a value" >&2; exit 2; }; mirror_dir="$2"; shift 2 ;;
        --page-dir) [ $# -ge 2 ] || { echo "stage-console-linux: --page-dir needs a value" >&2; exit 2; }; page_dir="$2"; shift 2 ;;
        --icon) [ $# -ge 2 ] || { echo "stage-console-linux: --icon needs a value" >&2; exit 2; }; icon="$2"; shift 2 ;;
        --binary) [ $# -ge 2 ] || { echo "stage-console-linux: --binary needs a value" >&2; exit 2; }; binary="$2"; shift 2 ;;
        --target) [ $# -ge 2 ] || { echo "stage-console-linux: --target needs a value" >&2; exit 2; }; host_triple="$2"; shift 2 ;;
        --port) [ $# -ge 2 ] || { echo "stage-console-linux: --port needs a value" >&2; exit 2; }; port="$2"; shift 2 ;;
        --install-dir) [ $# -ge 2 ] || { echo "stage-console-linux: --install-dir needs a value" >&2; exit 2; }; install_dir="$2"; shift 2 ;;
        --data-dir) [ $# -ge 2 ] || { echo "stage-console-linux: --data-dir needs a value" >&2; exit 2; }; data_dir="$2"; shift 2 ;;
        --service-user) [ $# -ge 2 ] || { echo "stage-console-linux: --service-user needs a value" >&2; exit 2; }; service_user="$2"; service_group="$2"; shift 2 ;;
        --base-url) [ $# -ge 2 ] || { echo "stage-console-linux: --base-url needs a value" >&2; exit 2; }; base_url="${2%/}"; shift 2 ;;
        --check | --preflight-only) check_only=1; shift ;;
        -h | --help) sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        -*) echo "stage-console-linux: unknown argument $1" >&2; exit 2 ;;
        *) [ -z "$version" ] || { echo "stage-console-linux: one version, got $version and $1" >&2; exit 2; }; version="$1"; shift ;;
    esac
done

[ -n "$version" ] || { echo "usage: scripts/stage-console-linux.bash <version> [--mirror-dir DIR] [--check] [--binary FILE] [--page-dir DIR] [--icon FILE] [--target TRIPLE] [--port PORT] [--install-dir DIR] [--data-dir DIR] [--service-user USER] [--base-url URL]" >&2; exit 2; }
case "$version" in
    *[!0-9.]* | "") echo "stage-console-linux: version must be digits and dots: $version" >&2; exit 2 ;;
esac
case "$port" in
    *[!0-9]* | "") echo "stage-console-linux: --port must be a number: $port" >&2; exit 2 ;;
esac
[ "$port" -ge 1 ] && [ "$port" -le 65535 ] || { echo "stage-console-linux: --port must be 1..65535: $port" >&2; exit 2; }
[ "$port" != 7736 ] || { echo "stage-console-linux: 7736 is the live Windows console's port; the staging instance takes a spare port" >&2; exit 2; }

# These values are substituted into a systemd unit, a shell script and a JSON record. Reject
# shell/unit-sensitive characters instead of escaping them differently in three places.
python3 - "$base_url" "$install_dir" "$data_dir" "$page_dir" "$service_user" <<'PY'
import re
import sys
from urllib.parse import urlsplit

base, install, data, page, user = sys.argv[1:6]
try:
    parsed = urlsplit(base)
    if parsed.scheme not in ("http", "https") or not parsed.hostname or parsed.username or parsed.password \
            or parsed.query or parsed.fragment or parsed.path not in ("", "/"):
        raise ValueError("expected a plain http(s) origin, such as http://100.85.163.159:18100")
    if not re.fullmatch(r"[A-Za-z0-9:/._~\[\]-]+", base):
        raise ValueError("URL contains unsupported or command-sensitive characters")
except ValueError as error:
    raise SystemExit(f"stage-console-linux: invalid --base-url: {error}")
for name, value in (("--install-dir", install), ("--data-dir", data), ("--page-dir", page)):
    if not re.fullmatch(r"[A-Za-z0-9/._-]+", value) or ".." in value.split("/"):
        raise SystemExit(f"stage-console-linux: invalid {name}: {value} (letters, digits, / . _ - only)")
for name, value in (("--install-dir", install), ("--data-dir", data)):
    if not value.startswith("/"):
        raise SystemExit(f"stage-console-linux: {name} must be absolute: {value}")
if not re.fullmatch(r"[a-z_][a-z0-9_-]*", user):
    raise SystemExit(f"stage-console-linux: invalid --service-user: {user}")
PY

[ -d "$mirror_dir" ] || { echo "stage-console-linux: mirror dir does not exist: $mirror_dir" >&2; exit 2; }
[ -f "$page_dir/index.html" ] || { echo "stage-console-linux: no page at $page_dir/index.html (run scripts/build-web.sh)" >&2; exit 2; }
[ -f "$icon" ] || [ -f "$page_dir/icon.png" ] || { echo "stage-console-linux: no icon at $icon or $page_dir/icon.png" >&2; exit 2; }

# The cargo toolchain is commonly in ~/.cargo/bin, which a non-login shell does not have.
command -v cargo >/dev/null 2>&1 || export PATH="$HOME/.cargo/bin:$PATH"

if [ -n "$binary" ]; then
    [ -f "$binary" ] || { echo "stage-console-linux: no binary at $binary" >&2; exit 2; }
    echo "stage-console-linux: --binary given; skipping worktree provenance (the manifest records what was staged)" >&2
else
    command -v cargo >/dev/null 2>&1 || { echo "stage-console-linux: cargo is not on PATH" >&2; exit 2; }
    # THE PAGE IS EMBEDDED IN THE BINARY, SO A STALE TREE SHIPS YESTERDAY'S UI (the Windows
    # stager's measured failure). Refuse a dirty tree, a HEAD without the fetched main, and a page
    # that does not match the committed source - unless the operator named a prebuilt binary.
    if [ -n "$(git status --porcelain)" ]; then
        echo "stage-console-linux: the worktree is dirty; commit the page and source before staging" >&2
        git status --short >&2
        exit 2
    fi
    if git rev-parse --verify -q origin/main >/dev/null; then
        if ! git merge-base --is-ancestor origin/main HEAD; then
            echo "stage-console-linux: HEAD does not contain origin/main; fetch and merge/rebase before staging" >&2
            exit 2
        fi
    fi
    if [ "$page_dir" = "device/console-page/web/dist" ]; then
        scripts/build-web.sh --check >/dev/null
    else
        echo "stage-console-linux: a custom --page-dir is not checked against the page sources" >&2
    fi
fi

if [ -z "$host_triple" ]; then
    host_triple="$(rustc -vV 2>/dev/null | sed -n 's/^host: //p')" || true
fi
[ -n "$host_triple" ] || host_triple="$(uname -m)-unknown-linux-gnu"

exe_name="summrise-console-$version"
bundle_name="console-page-$version.tar.gz"
manifest_name="deploy-console-$version.manifest.json"
unit_name="summrise-console-staging.service"
deploy_name="deploy-console-linux-$version.sh"
planned_name="planned-deploy-$version.json"

if [ "$check_only" = 1 ]; then
    echo "stage-console-linux: plan"
    echo "  target      $host_triple"
    echo "  page        $page_dir"
    echo "  mirror      $mirror_dir"
    echo "  unit        $unit_name (port $port, user $service_user)"
    echo "  install     $install_dir"
    echo "  data        $data_dir"
    echo "  artifacts   $exe_name $bundle_name $manifest_name $unit_name $deploy_name mirror-proof-console.sh $planned_name"
    echo "  nothing was written (--check)"
    exit 0
fi

if [ -n "$binary" ]; then
    built="$binary"
else
    echo "stage-console-linux: building $version for $host_triple"
    SUMMRISE_BUILD_VERSION="$version" cargo build --manifest-path device/Cargo.toml \
        --release -p summrise-console --target "$host_triple"
    built="device/target/$host_triple/release/summrise-console"
fi
[ -f "$built" ] || { echo "stage-console-linux: the build produced no $built" >&2; exit 2; }

# Everything is written into a private staging directory first: a refusal (a version missing
# from the bytes, a page the binary does not embed) must leave the mirror exactly as it was, not
# half a release beside last one's artifacts.
stage_dir="$mirror_dir/.staging-$version-$$"
mkdir -p "$stage_dir"
trap 'rm -rf "$stage_dir"' EXIT
staged="$stage_dir/$exe_name"
cp "$built" "$staged"

# The version must be in the bytes, not only in the variable: a build that ignored
# SUMMRISE_BUILD_VERSION would deploy a binary that reports yesterday's release. `grep -c`, not
# `grep -q`: with `set -o pipefail`, an early-exiting `grep -q` gives `strings` a SIGPIPE and the
# pipeline reports failure on a match - the check would fail exactly when it should pass.
if [ "$(strings -n 4 "$staged" | grep -cF "$version" || true)" -eq 0 ]; then
    echo "stage-console-linux: $staged does not contain the string $version - did the build ignore SUMMRISE_BUILD_VERSION?" >&2
    exit 2
fi

echo "stage-console-linux: G1 - the page files must be embedded in this binary"
python3 scripts/stage-console-linux.py lockstep \
    --exe "$staged" --page-dir "$page_dir" --icon "$icon" --version "$version" \
    --manifest "$stage_dir/$manifest_name" --bundle "$stage_dir/$bundle_name"

# The unit is installed from the rendered copy so the running service and the staged record cannot
# drift; the checked-in file carries the same defaults.
sed -e "s#/opt/summrise-console-staging#$install_dir#g" \
    -e "s#/var/lib/summrise-console-staging#$data_dir#g" \
    -e "s#--port 17736#--port $port#" \
    -e "s#^User=summrise#User=$service_user#" \
    -e "s#^Group=summrise#Group=$service_group#" \
    packaging/linux/summrise-console-staging.service >"$stage_dir/$unit_name"

page_dir_host="$data_dir/page"
exe_sha="$(sha256sum "$staged" | cut -d' ' -f1)"
bundle_sha="$(sha256sum "$stage_dir/$bundle_name" | cut -d' ' -f1)"
manifest_sha="$(sha256sum "$stage_dir/$manifest_name" | cut -d' ' -f1)"
unit_sha="$(sha256sum "$stage_dir/$unit_name" | cut -d' ' -f1)"
page_index_sha="$(sha256sum "$page_dir/index.html" | cut -d' ' -f1)"
if [ -f "$page_dir/icon.png" ]; then
    page_icon_sha="$(sha256sum "$page_dir/icon.png" | cut -d' ' -f1)"
else
    page_icon_sha="$(sha256sum "$icon" | cut -d' ' -f1)"
fi

python3 scripts/stage-console-linux.py render \
    --template scripts/deploy-console-linux.sh.template \
    --out "$stage_dir/$deploy_name" \
    --set VERSION="$version" \
    --set BASE_URL="$base_url" \
    --set EXE="$exe_name" \
    --set EXE_SHA256="$exe_sha" \
    --set PAGE_BUNDLE="$bundle_name" \
    --set PAGE_BUNDLE_SHA256="$bundle_sha" \
    --set MANIFEST="$manifest_name" \
    --set MANIFEST_SHA256="$manifest_sha" \
    --set UNIT="$unit_name" \
    --set UNIT_SHA256="$unit_sha" \
    --set PAGE_INDEX_SHA256="$page_index_sha" \
    --set PAGE_ICON_SHA256="$page_icon_sha" \
    --set INSTALL_DIR="$install_dir" \
    --set DATA_DIR="$data_dir" \
    --set PAGE_DIR="$page_dir_host" \
    --set SERVICE_USER="$service_user" \
    --set SERVICE_GROUP="$service_group" \
    --set PORT="$port" \
    --set UNIT_NAME="$unit_name"
chmod 0755 "$stage_dir/$deploy_name"
bash -n "$stage_dir/$deploy_name" || { echo "stage-console-linux: the rendered $deploy_name does not parse" >&2; exit 2; }

cp scripts/mirror-proof-console.sh "$stage_dir/mirror-proof-console.sh"

# G4: the facts a soak attributes a restart to, written before any host action and fetchable from
# the mirror. The host writes its own record with the real restart time.
deploy_sha="$(sha256sum "$stage_dir/$deploy_name" | cut -d' ' -f1)"
python3 - "$stage_dir/$planned_name" "$version" "$unit_name" "$port" "$install_dir" "$data_dir" \
    "$exe_sha" "$bundle_sha" "$manifest_sha" "$unit_sha" "$deploy_sha" <<'PY'
import json
import sys
from datetime import datetime, timezone

path, version, unit, port, install, data, exe, bundle, manifest, unit_sha, deploy = sys.argv[1:12]
record = {
    "version": version,
    "mode": "staging",
    "unit": unit,
    "port": int(port),
    "install_dir": install,
    "data_dir": data,
    "expected_restart": "systemctl restart %s (staging instance only; the Windows console is not restarted)" % unit,
    "planned_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "rollback": {
        "unit": "systemctl stop %s" % unit,
        "binary": "%s/summrise-console.bak-<previous>-<timestamp>" % install,
        "page": "%s/page.bak-<timestamp>" % data,
        "windows_console": "untouched: task SummriseConsole and its page dir are not part of this staging",
    },
    "artifacts": {"exe_sha256": exe, "page_bundle_sha256": bundle, "manifest_sha256": manifest,
                  "unit_sha256": unit_sha, "deploy_sha256": deploy},
}
with open(path, "w") as handle:
    json.dump(record, handle, indent=2, sort_keys=True)
    handle.write("\n")
PY

# Publish only a complete, verified set.
for name in "$exe_name" "$bundle_name" "$manifest_name" "$unit_name" "$deploy_name" mirror-proof-console.sh "$planned_name"; do
    mv -f "$stage_dir/$name" "$mirror_dir/$name"
done
trap - EXIT
rmdir "$stage_dir"

echo
echo "staged in $mirror_dir:"
for name in "$exe_name" "$bundle_name" "$manifest_name" "$unit_name" "$deploy_name" mirror-proof-console.sh "$planned_name"; do
    printf '  %s  (%s bytes, sha256 %s)\n' "$name" "$(stat -c%s "$mirror_dir/$name")" "$(sha256sum "$mirror_dir/$name" | cut -d' ' -f1)"
done
echo
echo "GATED - on the Linux host, in an operator window (staging instance only; the Windows console is untouched):"
echo "  curl -f -sS -o /tmp/$deploy_name $base_url/$deploy_name"
echo "  bash /tmp/$deploy_name --dry-run"
echo "  sudo bash /tmp/$deploy_name --yes"
echo
echo "then the read-only mirror proof (no changes):"
echo "  curl -f -sS -o /tmp/mirror-proof-console.sh $base_url/mirror-proof-console.sh"
echo "  bash /tmp/mirror-proof-console.sh --mirror-origin http://127.0.0.1:$port --out /tmp/mirror-proof-$version.jsonl"
echo
echo "rollback of the staging instance: systemctl stop $unit_name; restore the .bak-* binary and page; systemctl start $unit_name"
echo "the Windows console (task SummriseConsole) is not touched by any command above."
