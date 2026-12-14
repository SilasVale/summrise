#!/usr/bin/env bash
# Build summrise-console for Windows, stage it on the mirror, and write the deploy script.
#
#   scripts/stage-console-deploy.bash 0.3.153
#   scripts/stage-console-deploy.bash 0.3.153 --mirror-dir /tmp/canary-mirror \
#       --base-url http://100.85.163.159:18100 --console-origin http://127.0.0.1:7736
#   scripts/stage-console-deploy.bash 2.0.31 --console-origin http://127.0.0.1:7736 \
#       --installer-base https://console.saisi.online/installers/releases \
#       --installer-sha256 119382e869476451846e3c05ee6e2ccf7c2d66209df4ada7e662ca1563f4fb5f
#   scripts/stage-console-deploy.bash 2.0.49 --page-dir device/console-page/web/dist \
#       --console-origin http://127.0.0.1:7736
#
# --console-origin (or SUMMRISE_CONSOLE_ORIGIN) must match the existing Console's --bind/--port.
# The legacy default is http://127.0.0.1:19000 and warns; staging never changes run-console.cmd.
#
# Page-directory staging is OPT IN: with --page-dir the page is staged in lockstep with the exe
# (one manifest carries both hashes; the page must be the one embedded in that exe), the deploy
# cmd also swaps the page directory, and the generated PowerShell enforces the ACL, the atomic
# swap and the planned-deploy record (G1-G4 in docs/console-deploy.md). Without --page-dir the
# deploy is exactly the embedded-page one it was before.
#
# Installer staging is OPT IN: without --installer-base/--installer-url it warns and skips, so an
# existing console deploy is unchanged. --installer-base derives
# <base>/v<version>/canary/SummriseSetup-<version>-canary.exe; --installer-url takes a full URL.
# Installer URLs must use https (plain http is allowed only for a loopback test server, or with
# --allow-insecure-installer-url). The expected digest must come from --installer-sha256 or that
# channel's SHA256SUMS; if neither exists staging is FATAL — a download hash is never promoted to a
# "verified" expectation of itself. A download, digest or (for a known release) large-size anomaly
# ABORTS or warns as noted, so a stale setup is never shipped silently. A second generated
# stage-installer-<version>.cmd runs on the host AFTER the console swap; it copies the setup into
# <data>\installer\ and checks GET <console-origin>/installer names the new file. Old setup files
# are kept until the endpoint is verified, then remain as the newest-mtime fallback.
#
# After this, ONE command runs on the console host (it is printed at the end):
#
#   powershell -NoProfile -Command "Invoke-WebRequest -UseBasicParsing <base>/deploy-console-<version>.cmd
#       -OutFile C:\Windows\Temp\deploy.cmd; cmd /c C:\Windows\Temp\deploy.cmd"
#
# The host has no Rust toolchain (measured 2026-10-28: cargo, rustc and git are all absent), so the
# binary is built here and fetched by the host over the tailnet. The bytes never pass through an AI
# context, and the host opens nothing inbound.
#
# The address the host fetches from is the canary mirror the operator already runs for device
# artifacts; `--base-url` is the address that host can reach, not necessarily the one this host uses.
set -euo pipefail
cd "$(dirname "$0")/.."

version=""
mirror_dir="/tmp/canary-mirror"
base_url="http://100.85.163.159:18100"
console_origin="${SUMMRISE_CONSOLE_ORIGIN-http://127.0.0.1:19000}"
console_origin_explicit="${SUMMRISE_CONSOLE_ORIGIN+x}"
target="x86_64-pc-windows-msvc"
installer_base=""
installer_url=""
installer_sha256=""
allow_insecure_installer_url=0
console_data='C:\SummriseConsole'
page_dir=""

while [ $# -gt 0 ]; do
    case "$1" in
        --mirror-dir) mirror_dir="$2"; shift 2 ;;
        --base-url) base_url="${2%/}"; shift 2 ;;
        --console-origin)
            [ $# -ge 2 ] || { echo "stage-console-deploy: --console-origin needs a value" >&2; exit 2; }
            console_origin="${2%/}"; console_origin_explicit=x; shift 2 ;;
        --installer-base)
            [ $# -ge 2 ] || { echo "stage-console-deploy: --installer-base needs a value" >&2; exit 2; }
            installer_base="$2"; shift 2 ;;
        --installer-url)
            [ $# -ge 2 ] || { echo "stage-console-deploy: --installer-url needs a value" >&2; exit 2; }
            installer_url="$2"; shift 2 ;;
        --installer-sha256)
            [ $# -ge 2 ] || { echo "stage-console-deploy: --installer-sha256 needs a value" >&2; exit 2; }
            installer_sha256="${2,,}"; shift 2 ;;
        --allow-insecure-installer-url) allow_insecure_installer_url=1; shift ;;
        --console-data)
            [ $# -ge 2 ] || { echo "stage-console-deploy: --console-data needs a value" >&2; exit 2; }
            console_data="${2%/}"; shift 2 ;;
        --page-dir)
            [ $# -ge 2 ] || { echo "stage-console-deploy: --page-dir needs a value" >&2; exit 2; }
            page_dir="$2"; shift 2 ;;
        --target) target="$2"; shift 2 ;;
        --previous)
            # Accepted since 0.3.13 but never documented or read: silently ignoring it could stage
            # a release while the operator believed a specific previous version was pinned.
            echo "stage-console-deploy: --previous is not supported (undocumented and unused); the rollback line below always uses the newest .bak-<previous> on the console host" >&2
            exit 2 ;;
        -h | --help) sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        -*) echo "stage-console-deploy: unknown argument $1" >&2; exit 2 ;;
        *) version="$1"; shift ;;
    esac
done

[ -n "$version" ] || { echo "usage: scripts/stage-console-deploy.bash <version> [--mirror-dir DIR] [--base-url URL] [--console-origin http://HOST:PORT] [--page-dir DIR] [--installer-base URL|--installer-url URL] [--installer-sha256 HEX] [--allow-insecure-installer-url] [--console-data DIR]" >&2; exit 2; }
case "$version" in
    *[!0-9.]* | "") echo "stage-console-deploy: version must be digits and dots: $version" >&2; exit 2 ;;
esac
console_origin="${console_origin%/}"
# These URLs are rendered into CMD and PowerShell. Reject shell-sensitive characters rather than
# escaping them differently in sed, CMD and PowerShell; the health origin is the existing listener.
python3 - "$base_url" "$console_origin" "$installer_base" "$installer_url" "$installer_sha256" "$console_data" "$allow_insecure_installer_url" <<'PY'
import ipaddress
import re
import sys
from urllib.parse import urlsplit

allow_insecure = sys.argv[7] == "1"
loopback = {"127.0.0.1", "::1", "localhost"}

for name, value in zip(("base URL", "Console origin", "installer base", "installer URL"), sys.argv[1:5]):
    if not value:
        continue
    try:
        parsed = urlsplit(value)
        host, port = parsed.hostname, parsed.port
        if not re.fullmatch(r"[A-Za-z0-9:/._~\[\]-]+", value):
            raise ValueError("URL contains unsupported or command-sensitive characters")
        if parsed.scheme not in ("http", "https") or not host or parsed.username or parsed.password:
            raise ValueError("expected an http(s) address without credentials")
        if (name in ("installer base", "installer URL") and parsed.scheme == "http"
                and host not in loopback and not allow_insecure):
            raise ValueError("installer URLs must use https (loopback http is allowed, "
                             "or pass --allow-insecure-installer-url)")
        if parsed.query or parsed.fragment or (name == "Console origin" and parsed.path):
            raise ValueError("queries and fragments are unsupported; the Console origin cannot have a path")
        if (name == "Console origin" and port is None) or (port is not None and not 1 <= port <= 65535):
            raise ValueError("Console origin needs an explicit port in 1..65535")
        try:
            ipaddress.ip_address(host)
        except ValueError:
            labels = host.split(".")
            if len(host) > 253 or re.fullmatch(r"[0-9.]+", host) or any(
                not re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?", label)
                for label in labels
            ):
                raise ValueError("invalid IP address or host name")
    except ValueError as error:
        raise SystemExit(f"stage-console-deploy: invalid {name}: {error}")

installer_sha, console_data = sys.argv[5:7]
if installer_sha and not re.fullmatch(r"[0-9a-f]{64}", installer_sha):
    raise SystemExit("stage-console-deploy: --installer-sha256 must be 64 hex digits")
if not re.fullmatch(r"[A-Za-z]:[\\/](?:[-A-Za-z0-9._ ]+[\\/])*[-A-Za-z0-9._ ]*", console_data):
    raise SystemExit("stage-console-deploy: invalid --console-data: expected a simple Windows path such as C:\\SummriseConsole")
if any(part in (".", "..") for part in re.split(r"[\\/]", console_data)):
    raise SystemExit("stage-console-deploy: invalid --console-data: '.' and '..' path components are not allowed")
PY
if [ -n "$installer_base" ] && [ -n "$installer_url" ]; then
    echo "stage-console-deploy: --installer-base and --installer-url are mutually exclusive" >&2
    exit 2
fi
if [ -n "$page_dir" ]; then
    [ -d "$page_dir" ] || { echo "stage-console-deploy: --page-dir is not a directory: $page_dir" >&2; exit 2; }
    [ -f "$page_dir/index.html" ] || { echo "stage-console-deploy: --page-dir has no index.html: $page_dir" >&2; exit 2; }
fi
if [ -z "$console_origin_explicit" ]; then
    echo "stage-console-deploy: using legacy Console origin $console_origin; pass --console-origin matching the existing --bind/--port" >&2
fi
command -v cargo >/dev/null 2>&1 || export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo-xwin >/dev/null 2>&1 || { echo "stage-console-deploy: cargo-xwin is not on PATH" >&2; exit 2; }
[ -d "$mirror_dir" ] || { echo "stage-console-deploy: mirror dir does not exist: $mirror_dir" >&2; exit 2; }

# THE PAGE IS EMBEDDED IN THE BINARY, SO A STALE TREE SHIPS YESTERDAY'S UI. This happened: a local
# branch built a page that no longer carried main's Activity export and time window, and the only
# symptom was a page-size drop at deploy time. Refuse a dirty tree, a HEAD that does not contain the
# fetched main, and a page that does not match the committed source.
if [ -n "$(git status --porcelain)" ]; then
    echo "stage-console-deploy: the worktree is dirty; commit the page and source before staging" >&2
    git status --short >&2
    exit 2
fi
if git rev-parse --verify -q origin/main >/dev/null; then
    if ! git merge-base --is-ancestor origin/main HEAD; then
        echo "stage-console-deploy: HEAD does not contain origin/main; fetch and merge/rebase before staging" >&2
        exit 2
    fi
fi
echo "stage-console-deploy: checking the page against its source..."
scripts/build-web.sh --check >/dev/null

echo "stage-console-deploy: building $version for $target"
SUMMRISE_BUILD_VERSION="$version" cargo xwin build --manifest-path device/Cargo.toml \
    --release --target "$target" -p summrise-console

exe="device/target/$target/release/summrise-console.exe"
[ -f "$exe" ] || { echo "stage-console-deploy: the build produced no $exe" >&2; exit 2; }

# The version must be in the bytes, not only in the variable: a build that ignored
# SUMMRISE_BUILD_VERSION would deploy a binary that reports yesterday's release.
# `grep -c`, not `grep -q`: with `set -o pipefail`, an early-exiting `grep -q` gives `strings` a
# SIGPIPE and the pipeline reports failure on a match — the check would fail exactly when it should pass.
if [ "$(strings -n 4 "$exe" | grep -cF "$version" || true)" -eq 0 ]; then
    echo "stage-console-deploy: $exe does not contain the string $version — did the build ignore SUMMRISE_BUILD_VERSION?" >&2
    exit 2
fi

sha="$(sha256sum "$exe" | cut -d' ' -f1)"
staged="$mirror_dir/summrise-console-$version.exe"
deploy="$mirror_dir/deploy-console-$version.cmd"
cp "$exe" "$staged"
# The post-deploy real-device check travels with the deploy, so the runbook's command fetches the
# same script that was tested with this tree instead of relying on a copy from an earlier session.
cp scripts/real-device-check.ps1 "$mirror_dir/real-device-check.ps1"

# Page-directory staging is opt-in and lockstep: the helper stages the page with the exe above,
# writes one manifest with both hashes, extends the deploy cmd with the page swap, and refuses a
# page that is not the one embedded in the exe. Without --page-dir none of this runs.
declare -A page=()
deploy_target="$deploy"
if [ -n "$page_dir" ]; then
    # The cmd is rendered to a temporary name and published only after the page was staged and
    # verified: a refused page must not leave a runnable binary-only cmd on the mirror.
    deploy_target="$deploy.tmp"
fi
sed -e "s|__VERSION__|$version|g" \
    -e "s|__SHA256__|$sha|g" \
    -e "s|__BASE_URL__|$base_url|g" \
    -e "s|__CONSOLE_ORIGIN__|$console_origin|g" \
    scripts/deploy-console.cmd.template > "$deploy_target"
if [ -n "$page_dir" ]; then
    page_meta="$(python3 scripts/stage-console-page-dir.py \
        --exe "$staged" --page-dir "$page_dir" --out "$mirror_dir" --version "$version" \
        --cmd "$deploy_target" --base-url "$base_url" --console-origin "$console_origin" \
        --console-data "$console_data")" || { rm -f "$deploy_target"; exit 2; }
    while IFS='=' read -r key value; do
        case "$key" in
            PAGE_*) page["$key"]="$value" ;;
        esac
    done <<< "$page_meta"
    mv "$deploy_target" "$deploy"
fi

# 2.0.31 shipped a new console binary while /installer still served 0.3.291: neither this script nor
# the runbook staged the setup into the console's --data directory. Installer staging is opt-in, but
# once requested a download/digest failure is FATAL here — no stale setup may ship silently.
installer=""
installer_staged=""
installer_stage=""
installer_digest=""
if [ -z "$installer_base" ] && [ -z "$installer_url" ]; then
    echo "stage-console-deploy: no installer URL given; skipping installer staging (console binary only)" >&2
    echo "stage-console-deploy: pass --installer-base https://console.saisi.online/installers/releases to stage the setup" >&2
else
    if [ -n "$installer_base" ]; then
        installer_url="${installer_base%/}/v$version/canary/SummriseSetup-$version-canary.exe"
    fi
    installer="${installer_url##*/}"
    case "$installer" in
        "SummriseSetup-$version-"*.exe) ;;
        *) echo "stage-console-deploy: installer URL must name SummriseSetup-$version-<channel>.exe: $installer_url" >&2; exit 2 ;;
    esac
    command -v curl >/dev/null 2>&1 || { echo "stage-console-deploy: curl is required to stage the installer" >&2; exit 2; }

    if [ -z "$installer_sha256" ]; then
        sums_url="${installer_url%/*}/SHA256SUMS"
        sums="$mirror_dir/SHA256SUMS-$version.tmp"
        if curl -f -sS --retry 1 -o "$sums" "$sums_url"; then
            installer_sha256="$(awk -v want="$installer" '{ line=$0; sub(/^[0-9A-Fa-f]+[ *]+/, "", line); if (line == want || line == "./" want) { print tolower($1); exit } }' "$sums")"
            rm -f "$sums"
            [ -n "$installer_sha256" ] || { echo "stage-console-deploy: $sums_url has no digest for $installer; pass --installer-sha256" >&2; exit 2; }
            echo "stage-console-deploy: digest from $sums_url: $installer_sha256"
        else
            rm -f "$sums"
            echo "stage-console-deploy: no SHA256SUMS at $sums_url and no --installer-sha256; refusing to stage an unpinned installer" >&2
            exit 2
        fi
    fi

    installer_staged="$mirror_dir/$installer"
    echo "stage-console-deploy: downloading $installer_url"
    curl -f -sS --retry 2 -o "$installer_staged" "$installer_url" || { echo "stage-console-deploy: installer download failed" >&2; exit 2; }
    actual="$(sha256sum "$installer_staged" | cut -d' ' -f1)"
    # Known release sizes catch a truncated, corrupt or plainly wrong artifact before it is staged.
    # The digest remains authoritative, so a size drift only warns (a re-packed release can be
    # staged deliberately with a matching --installer-sha256).
    expected_size=""
    case "$version" in
        2.0.31) expected_size=93378003 ;;
    esac
    if [ -n "$expected_size" ]; then
        actual_size="$(stat -c%s "$installer_staged")"
        tolerance=$((expected_size / 100))
        if [ "$actual_size" -lt "$((expected_size - tolerance))" ] || [ "$actual_size" -gt "$((expected_size + tolerance))" ]; then
            echo "stage-console-deploy: WARNING installer size $actual_size differs from $expected_size for $version; check the artifact" >&2
        else
            echo "stage-console-deploy: installer size $actual_size (expected ~$expected_size)"
        fi
    fi
    if [ -n "$installer_sha256" ]; then
        if [ "$actual" != "$installer_sha256" ]; then
            echo "stage-console-deploy: installer digest mismatch: want $installer_sha256 got $actual" >&2
            exit 2
        fi
        installer_digest="$installer_sha256"
        echo "stage-console-deploy: installer sha256 verified: $installer_digest"
    else
        echo "stage-console-deploy: no expected digest; refusing to stage an unpinned installer" >&2
        exit 2
    fi

    installer_stage="$mirror_dir/stage-installer-$version.cmd"
    cat > "$installer_stage" <<'CMD'
@echo off
rem Staged by scripts/stage-console-deploy.bash for __VERSION__. Do not edit the mirror copy.
rem Run AFTER deploy-console-__VERSION__.cmd. Old setup files are left in place until /installer
rem is verified, so the previous installer stays the newest-mtime fallback if this is rolled back.
setlocal DisableDelayedExpansion
set "SETUP=__INSTALLER__"
set "TMP=C:\Windows\Temp\__INSTALLER__"
set "DEST=__CONSOLE_DATA__\installer\__INSTALLER__"
set "SRC=__BASE_URL__/__INSTALLER__"
set "WANT=__INSTALLER_SHA256__"
set "ENDPOINT=__CONSOLE_ORIGIN__/installer"
echo === DOWNLOAD SETUP ===
curl -f -sS --retry 2 -o "%TMP%" "%SRC%" || goto :fail
echo === HASH ===
for /f "tokens=*" %%H in ('certutil -hashfile "%TMP%" SHA256 ^| findstr /R /V ":"') do set "GOT=%%H"
echo got  %GOT%
if not defined WANT goto :hashfail
echo want %WANT%
if /I not "%GOT%"=="%WANT%" goto :hashfail
:stage
echo === COPY TO CONSOLE DATA (old installers kept) ===
if not exist "__CONSOLE_DATA__\installer\" mkdir "__CONSOLE_DATA__\installer" || goto :fail
copy /Y "%TMP%" "%DEST%" >nul || goto :fail
echo === VERIFY INSTALLER ENDPOINT ===
powershell -NoProfile -Command "$r = Invoke-RestMethod -Uri '%ENDPOINT%' -TimeoutSec 10 -ErrorAction Stop; if ($r.filename -ne '%SETUP%' -or $r.version -ne '__VERSION__') { $r | ConvertTo-Json -Compress; exit 1 }; $r | ConvertTo-Json -Compress"
if errorlevel 1 goto :endpointfail
echo INSTALLER_OK %SETUP% __VERSION__
echo rollback: del "%DEST%" ^| the endpoint then falls back to the previous newest-mtime setup
goto :eof
:hashfail
echo ABORT: downloaded setup does not match the staged digest; nothing was copied
exit /b 2
:endpointfail
echo ABORT: /installer did not report %SETUP% __VERSION__ after the copy
exit /b 4
:fail
echo ABORT: installer staging failed; no previously staged installer was touched
exit /b 1
CMD
    python3 - "$installer_stage" "$version" "$installer_digest" "$installer" "$base_url" "$console_data" "$console_origin" <<'PY'
from pathlib import Path
import sys

path, version, digest, installer, base, data, origin = sys.argv[1:8]
text = Path(path).read_text()
for token, value in (("__VERSION__", version), ("__INSTALLER_SHA256__", digest),
                     ("__INSTALLER__", installer), ("__BASE_URL__", base),
                     ("__CONSOLE_DATA__", data), ("__CONSOLE_ORIGIN__", origin)):
    text = text.replace(token, value)
Path(path).write_text(text)
PY
fi

echo
echo "staged:"
echo "  $staged  ($(stat -c%s "$staged") bytes, sha256 $sha)"
echo "  $deploy"
if [ -n "$installer_staged" ]; then
    echo "  $installer_staged  ($(stat -c%s "$installer_staged") bytes, sha256 $installer_digest)"
fi
if [ -n "$installer_stage" ]; then
    echo "  $installer_stage"
fi
if [ -n "$page_dir" ]; then
    echo "  $mirror_dir/${page[PAGE_ZIP]}  ($(stat -c%s "$mirror_dir/${page[PAGE_ZIP]}") bytes, sha256 ${page[PAGE_ZIP_SHA256]})"
    echo "  $mirror_dir/${page[PAGE_MANIFEST]}  (sha256 ${page[PAGE_MANIFEST_SHA256]})"
    echo "  $mirror_dir/${page[PAGE_PS1]}  (sha256 ${page[PAGE_PS1_SHA256]})"
    echo "  $mirror_dir/${page[PAGE_PLANNED_RECORD]}  (planned-deploy record the soak can read)"
fi
echo
echo "run on the console host (DESKTOP-9VH92BJ, task SummriseConsole):"
echo "  powershell -NoProfile -Command \"Invoke-WebRequest -UseBasicParsing $base_url/deploy-console-$version.cmd -OutFile C:\\Windows\\Temp\\deploy.cmd; cmd /c C:\\Windows\\Temp\\deploy.cmd\""
if [ -n "$installer_stage" ]; then
    echo
    echo "then stage the setup on the same host (no console restart needed):"
    echo "  curl.exe -f -sS -o C:\\Windows\\Temp\\stage-installer.cmd $base_url/stage-installer-$version.cmd && cmd /c C:\\Windows\\Temp\\stage-installer.cmd"
fi
if [ -n "$page_dir" ]; then
    echo
    echo "the deploy cmd also swaps the page directory (no restart of its own); after it succeeds:"
    echo "  add: set SUMMRISE_CONSOLE_PAGE_DIR=$console_data\\page   to $console_data\\run-console.cmd"
    echo "  then restart the task once (detached) and verify GET / carries the version meta"
fi
echo
echo "rollback, if the health line does not say $version:"
echo "  schtasks /end /tn SummriseConsole && taskkill /F /IM summrise-console.exe"
echo "  copy /Y C:\\SummriseConsole\\summrise-console.exe.bak-<previous> C:\\SummriseConsole\\summrise-console.exe"
echo "  schtasks /run /tn SummriseConsole"
