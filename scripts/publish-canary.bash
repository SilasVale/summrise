#!/usr/bin/env bash
# Publish one 2.1.0 canary candidate: the complete 8-role / 22-asset signed bundle, staged by the
# revision-9 helper and self-verified before this script reports success. It never writes a channel
# pointer, never tags, and never publishes a GitHub release: Root's finalize step owns the pointer.
#
#   scripts/publish-canary.bash --version 2.1.0 \
#       --channel canary --port 18090 --mirror http://127.0.0.1:18100 \
#       --launcher-key ~/.keys/launcher.seed --release-key ~/.keys/release.seed \
#       --out /srv/canary-2.1.0 [--mirror-dir /srv/mirror] \
#       [--hub http://127.0.0.1:7736 | --console http://127.0.0.1:19000]  # optional origin check
#
# `--mirror` is the base the signed document advertises (the versioned base, e.g.
# `https://console.saisi.online/installers/releases/v2.1.0/canary`; a loopback http base is allowed
# for rehearsal). `--console` is the legacy 2.0.x origin check only; 2.1.0 uses `--hub`/`--origin`.
# `--mirror-dir` copies the 22 staged assets into a directory a static mirror serves.
#
# The build keys are NOT passed here: the binaries must already have been built with the matching
# public keys, and a script that also chose them would be a second place for the key policy to live.
#
# INPUT OVERRIDES (a local rehearsal, never a release): `SUMMRISE_DESKTOP_SOURCE` names a prebuilt
# `win-unpacked` directory (required on Linux; it is the clearly-labelled fake Electron payload in
# `rehearse-release.sh`), `SUMMRISE_HELPER_SOURCE` a prebuilt helper executable, `SUMMRISE_*_SOURCE`
# the launch/device/ops/hub/broker/relay artifacts, and `SUMMRISE_SETUP_SOURCE` a prebuilt setup.
# `summrise-ops-bootstrap.exe` is migration-only bridge material from the installer workflow's run
# artifact and is never part of the 22-asset release bundle or this Setup.
set -euo pipefail

# A non-login shell does not read ~/.profile; rustup's default location is the one place cargo is
# guaranteed to be, and a publish that fails because PATH was small is a publish that lied.
command -v cargo >/dev/null 2>&1 || export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null 2>&1 || { echo "publish-canary: cargo is not on PATH" >&2; exit 1; }
# The committed page is checked before any build; that needs Node/npm. Python archives the desktop
# payload and reads the PE VERSIONINFO when Electron is built here.
command -v node >/dev/null 2>&1 || { echo "publish-canary: node is not on PATH (needed to check the committed page and build the Electron payload)" >&2; exit 1; }
command -v npm >/dev/null 2>&1 || { echo "publish-canary: npm is not on PATH (needed to check the committed page and build the Electron payload)" >&2; exit 1; }
python_exe="$(command -v python 2>/dev/null || command -v python3 2>/dev/null || true)"
[ -n "$python_exe" ] || { echo "publish-canary: python is not on PATH (needed to archive the desktop payload and run the staging helper)" >&2; exit 1; }

version=""
channel="canary"
port="18080"
mirror=""
launcher_key=""
release_key=""
out=""
console_url=""
hub_url=""
mirror_dir=""
target="x86_64-pc-windows-msvc"
source_sha=""

usage() {
    sed -n '2,27p' "$0" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

while [ $# -gt 0 ]; do
    case "$1" in
        --version) version="$2"; shift 2 ;;
        --channel) channel="$2"; shift 2 ;;
        --port) port="$2"; shift 2 ;;
        --mirror) mirror="${2%/}"; shift 2 ;;
        --launcher-key) launcher_key="$2"; shift 2 ;;
        --release-key) release_key="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --console) console_url="$2"; shift 2 ;;
        --hub|--origin) hub_url="$2"; shift 2 ;;
        --mirror-dir) mirror_dir="$2"; shift 2 ;;
        --target) target="$2"; shift 2 ;;
        --source-sha) source_sha="$2"; shift 2 ;;
        --help|-h) usage 0 ;;
        *) echo "publish-canary: unknown argument '$1'" >&2; usage 2 ;;
    esac
done

for required in version mirror launcher_key release_key out; do
    [ -n "${!required}" ] || { echo "publish-canary: --${required//_/-} is required" >&2; exit 2; }
done
case "$version" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "publish-canary: --version must be X.Y.Z, not '$version'" >&2; exit 2 ;;
esac
case "$channel" in
    stable|canary) ;;
    *) echo "publish-canary: --channel must be stable or canary" >&2; exit 2 ;;
esac
if [ -n "$hub_url" ] && [ -n "$console_url" ]; then
    echo "publish-canary: --hub/--origin and --console are mutually exclusive" >&2
    exit 2
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
# On Linux the Windows resource compiler is LLVM's windres; the Windows runner finds rc.exe via the
# SDK. Fill the gap only when the caller did not name one.
if [ -z "${WINDRES:-}" ] && command -v llvm-windres >/dev/null 2>&1; then
    export WINDRES="$(command -v llvm-windres)"
fi
# The cargo workspace is `device/`; the repository root is not a crate.
cd "$root/device"
cargo_target="${CARGO_TARGET_DIR:-$PWD/target}"
if [ -z "$source_sha" ]; then
    source_sha="${SUMMRISE_SOURCE_SHA:-}"
fi
if [ -z "$source_sha" ]; then
    source_sha="$(git -C "$root" rev-parse HEAD)"
fi
case "$source_sha" in
    *[!0-9a-f]*|'') echo "publish-canary: --source-sha must be a 40-hex commit, not '$source_sha'" >&2; exit 2 ;;
esac
[ "${#source_sha}" -eq 40 ] || { echo "publish-canary: --source-sha must be a 40-hex commit, not '$source_sha'" >&2; exit 2; }

case "$mirror" in
    http://localhost*|http://127.*|http://\[::1\]*|https://*) ;;
    http://*) echo "publish-canary: --mirror may be http only on loopback; use https:// for a real mirror" >&2; exit 2 ;;
    *) echo "publish-canary: --mirror must be http(s)://, not '$mirror'" >&2; exit 2 ;;
esac

# **THE BUILD KEYS ARE NOT OPTIONAL.** A binary built without them embeds the phase-1 placeholder
# and refuses every seed and every update — the first CI-built installer did exactly that on a real
# machine. They are public keys, so they are environment variables that must be present, not flags
# that can be forgotten: a publish without them is a publish of a device that cannot be trusted.
: "${SUMMRISE_LAUNCHER_PUBKEY:?SUMMRISE_LAUNCHER_PUBKEY is not set}"
: "${SUMMRISE_RELEASE_PUBKEY:?SUMMRISE_RELEASE_PUBKEY is not set}"
: "${SUMMRISE_CONSOLE_GRANT_KEY:?SUMMRISE_CONSOLE_GRANT_KEY is not set}"
export SUMMRISE_LAUNCHER_PUBKEY SUMMRISE_RELEASE_PUBKEY SUMMRISE_CONSOLE_GRANT_KEY

# **AUTHENTICODE IS OPTIONAL BY ENVIRONMENT, NOT BY SILENCE.** A certificate cannot live in this
# repository, but the publish path should be ready when one exists: with SUMMRISE_SIGN_PFX set, every
# user-facing PE is signed before the installer packages it, and the setup is signed afterwards. With
# no certificate the publish says "unsigned" once, so an operator reads that fact rather than
# discovering it in a SmartScreen prompt.
sign_pfx="${SUMMRISE_SIGN_PFX:-}"
sign_password="${SUMMRISE_SIGN_PASSWORD:-}"
sign_timestamp="${SUMMRISE_SIGN_TIMESTAMP:-http://timestamp.digicert.com}"
authenticode_signer=""
if [[ -n "$sign_pfx" ]]; then
    [[ -f "$sign_pfx" ]] || { echo "publish-canary: SUMMRISE_SIGN_PFX is not a file: $sign_pfx" >&2; exit 2; }
    authenticode_signer="$(command -v signtool 2>/dev/null || command -v signtool.exe 2>/dev/null || true)"
    if [[ -z "$authenticode_signer" ]] && command -v osslsigncode >/dev/null 2>&1; then
        authenticode_signer="$(command -v osslsigncode)"
    fi
    [[ -n "$authenticode_signer" ]] || {
        echo "publish-canary: SUMMRISE_SIGN_PFX is set but neither signtool nor osslsigncode is available" >&2
        exit 2
    }
    echo "== Authenticode signer: $authenticode_signer"
else
    echo "== Authenticode: unsigned (set SUMMRISE_SIGN_PFX to sign the binaries and setup)"
fi

sign_file() {
    local file="$1"
    [[ -n "$authenticode_signer" ]] || return 0
    case "$(basename "$authenticode_signer")" in
        signtool*)
            # Git Bash rewrites `/fd`, `/f`, `/tr`... as POSIX paths for a native exe; turn that off
            # for signtool and hand it Windows-form paths.
            local file_win sign_pfx_win
            file_win="$(win_path "$file")"
            sign_pfx_win="$(win_path "$sign_pfx")"
            if [[ -n "$sign_password" ]]; then
                MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' "$authenticode_signer" sign /fd sha256 /f "$sign_pfx_win" /p "$sign_password" /tr "$sign_timestamp" /td sha256 "$file_win"
            else
                MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' "$authenticode_signer" sign /fd sha256 /f "$sign_pfx_win" /tr "$sign_timestamp" /td sha256 "$file_win"
            fi
            ;;
        osslsigncode)
            local signed="$file.signed"
            if [[ -n "$sign_password" ]]; then
                "$authenticode_signer" sign -pkcs12 "$sign_pfx" -pass "$sign_password" -t "$sign_timestamp" -h sha256 -in "$file" -out "$signed"
            else
                "$authenticode_signer" sign -pkcs12 "$sign_pfx" -t "$sign_timestamp" -h sha256 -in "$file" -out "$signed"
            fi
            mv "$signed" "$file"
            ;;
        *)
            echo "publish-canary: SUMMRISE_SIGN_PFX is set but $(basename "$authenticode_signer") matches neither signtool nor osslsigncode" >&2
            exit 2
            ;;
    esac
}

win_path() {
    if command -v cygpath >/dev/null 2>&1; then
        cygpath -w "$1"
    else
        printf '%s' "$1"
    fi
}

work="$(mktemp -d "${TMPDIR:-/tmp}/publish-canary.XXXXXX")"
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

# The page is embedded in the device binary at compile time. Refuse stale output before any build.
echo "== checking the committed console page against its source"
"$root/scripts/build-web.sh" --check

echo "== building the release signer for this host (it signs every sidecar and the release document; it never ships)"
cargo build --release -p summrise-release
release_signer="$cargo_target/release/summrise-release"
if [ ! -x "$release_signer" ] && [ -x "$release_signer.exe" ]; then release_signer="$release_signer.exe"; fi
[ -x "$release_signer" ] || { echo "publish-canary: the release signer was not built at $release_signer" >&2; exit 1; }

# **BEFORE THE BUILD, NOT AFTER IT.** `SUMMRISE_BUILD_VERSION` is read by build.rs, so exporting it
# after the cargo line only labels the document: the binary keeps whatever version it was last built
# as, and the update installs an app whose /health disagrees with the release that named it.
export SUMMRISE_BUILD_VERSION="$version"

# --- the Electron desktop payload (or the rehearsal's labelled fake source) ---------------------
desktop_dir="$root/device/desktop-electron"
desktop_payload="$desktop_dir/dist/win-unpacked"
desktop_source_env="${SUMMRISE_DESKTOP_SOURCE:-}"
if [[ -n "$desktop_source_env" ]]; then
    [[ -d "$desktop_source_env" ]] || { echo "publish-canary: SUMMRISE_DESKTOP_SOURCE must be a win-unpacked directory: $desktop_source_env" >&2; exit 2; }
    desktop_payload="$desktop_source_env"
    echo "== desktop payload: prebuilt $desktop_payload"
else
    if [[ "$(uname -s)" == Linux ]]; then
        echo "publish-canary: on Linux the Electron Windows payload cannot be built; set SUMMRISE_DESKTOP_SOURCE to a prebuilt win-unpacked directory" >&2
        exit 2
    fi
    echo "== building the Electron desktop payload for $version"
    # **VERSION INJECTION, PE FACE, AND PROOF.** The packaged asar's package.json must make
    # `app.getVersion()` == $version; electron-builder's extraMetadata injects it without touching the
    # committed 0.2.0 placeholder, and the asar check below proves it reached the package. pe-face must
    # run BEFORE Authenticode signing: a signature over an un-faced exe would pin a stale icon/version.
    (
        cd "$desktop_dir"
        npm ci
        npm run typecheck
        npm test
        npm run build:js
        npm run dist -- --win dir -c.win.signAndEditExecutable=false -c.extraMetadata.version="$version"
        node scripts/pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$version"
        node scripts/probe-pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$version.0"
        "$python_exe" ../../scripts/check-windows-versioninfo.py --expect "$version.0" dist/win-unpacked/SummriseDesktop.exe
        node - "dist/win-unpacked/resources/app.asar" "$version" <<'NODE'
const asar = require("@electron/asar");
const [archive, version] = process.argv.slice(2);
const files = asar.listPackage(archive).map((p) => p.replace(/\\/g, "/"));
const required = [
  "src/main.js", "src/helper-host.js", "src/hub-entry.js",
  "src/cli-exit.js", "src/window-state.js", "src/self-check.js", "src/offline.html",
];
for (const need of required) {
  if (!files.some((f) => f === `/${need}` || f.endsWith(`/${need}`))) {
    console.error(`app.asar is missing ${need}`);
    process.exit(1);
  }
}
const pkg = JSON.parse(asar.extractFile(archive, "package.json").toString("utf8"));
if (pkg.version !== version) {
  console.error(`app.asar package.json version ${pkg.version} != ${version}`);
  process.exit(1);
}
console.log(`app.asar: ${files.length} entries; package.json version ${pkg.version}; required src files present`);
NODE
    )
fi
test -f "$desktop_payload/SummriseDesktop.exe" || { echo "publish-canary: the desktop payload has no SummriseDesktop.exe: $desktop_payload" >&2; exit 1; }
test -f "$desktop_payload/resources/app.asar" || { echo "publish-canary: the desktop payload has no resources/app.asar: $desktop_payload" >&2; exit 1; }
echo "== desktop payload: $desktop_payload"
sha256sum "$desktop_payload/SummriseDesktop.exe" "$desktop_payload/resources/app.asar" 2>/dev/null || true

# --- Windows runtime artifacts ---------------------------------------------------------------
echo "== building the Windows runtime for $target"
launch_source="${SUMMRISE_LAUNCH_SOURCE:-}"
device_source="${SUMMRISE_DEVICE_SOURCE:-}"
helper_source="${SUMMRISE_HELPER_SOURCE:-}"
ops_source="${SUMMRISE_OPS_SOURCE:-}"
cargo_packages=()
[ -n "$launch_source" ] || cargo_packages+=(-p summrise-launch)
[ -n "$device_source" ] || cargo_packages+=(-p summrise-device)
[ -n "$helper_source" ] || cargo_packages+=(-p summrise-helper)
[ -n "$ops_source" ] || cargo_packages+=(-p summrise-ops)
if [ "${#cargo_packages[@]}" -gt 0 ]; then
    # **THE BINARIES CARRY THEIR OWN C RUNTIME.** A dynamically linked MSVC build imports
    # `VCRUNTIME140.dll`, which a clean Windows does not reliably have; the launcher then fails to
    # start under the installer's nsExec and the service is never registered. `+crt-static` applies
    # to this Windows cross-build only, never to the native Linux artifacts below.
    RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static" \
        cargo xwin build --release --target "$target" "${cargo_packages[@]}"
fi
bin="$cargo_target/$target/release"
pick_bin() {
    local role="$1" override="$2" candidate
    if [ -n "$override" ]; then printf '%s' "$override"; return 0; fi
    for candidate in "$bin/summrise-$role.exe" "$bin/summrise-$role"; do
        if [ -f "$candidate" ]; then printf '%s' "$candidate"; return 0; fi
    done
    echo "publish-canary: the $role artifact was not built under $bin" >&2
    return 1
}
launch_artifact="$(pick_bin launch "$launch_source")"
device_artifact="$(pick_bin device "$device_source")"
helper_artifact="$(pick_bin helper "$helper_source")"
# `summrise-ops.exe` is the installer payload's native operations runner (not a release role): the
# Setup copies it early and in the final payload, so the publisher needs the freshly built exe and
# must sign it like the other payload images. `cargo build -p summrise-ops` also emits the
# migration-only bootstrap bin; that one is never bundled or staged by this script.
ops_artifact="$(pick_bin ops "$ops_source")"

# --- Linux runtime artifacts (hub = hub-role device build; broker/relay = mesh bins) ------------
hub_source="${SUMMRISE_HUB_SOURCE:-}"
broker_source="${SUMMRISE_BROKER_SOURCE:-}"
relay_source="${SUMMRISE_RELAY_SOURCE:-}"
if [[ -z "$hub_source" || -z "$broker_source" || -z "$relay_source" ]]; then
    if [[ "$(uname -s)" != Linux ]]; then
        echo "publish-canary: on $(uname -s) set SUMMRISE_HUB_SOURCE, SUMMRISE_BROKER_SOURCE and SUMMRISE_RELAY_SOURCE to prebuilt Linux artifacts" >&2
        exit 2
    fi
    echo "== building the Linux hub, broker and relay natively"
    if [[ -z "$hub_source" ]]; then
        cargo build --release -p summrise-device
        hub_source="$cargo_target/release/summrise-device"
    fi
    if [[ -z "$broker_source" || -z "$relay_source" ]]; then
        cargo build --release -p summrise-mesh --bin summrise-broker --bin summrise-relay
        [ -n "$broker_source" ] || broker_source="$cargo_target/release/summrise-broker"
        [ -n "$relay_source" ] || relay_source="$cargo_target/release/summrise-relay"
    fi
fi
for pair in "launch:$launch_artifact" "device:$device_artifact" "helper:$helper_artifact" \
            "ops:$ops_artifact" \
            "hub:$hub_source" "broker:$broker_source" "relay:$relay_source"; do
    role="${pair%%:*}"; path="${pair#*:}"
    [ -f "$path" ] || { echo "publish-canary: the $role artifact is missing: $path" >&2; exit 1; }
done

if [[ -n "$authenticode_signer" ]]; then
    for file in "$launch_artifact" "$device_artifact" "$helper_artifact" "$ops_artifact"; do
        sign_file "$file"
    done
    # P1: the Electron image is signed AFTER pe-face; the icon/VERSIONINFO resources stay intact.
    sign_file "$desktop_payload/SummriseDesktop.exe"
fi

# **THE DESKTOP ZIP IS THE SAME SIGNED PAYLOAD, ARCHIVED AFTER AUTHENTICODE.** The release sidecar
# is signed over this exact zip later.
desktop_zip="$work/SummriseDesktop-$version-$channel.zip"
echo "== archiving the desktop payload"
"$python_exe" - "$desktop_payload" "$desktop_zip" <<'PY'
import os
import sys
import zipfile

src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as archive:
    for root, dirs, files in os.walk(src):
        dirs.sort()
        files.sort()
        for name in files:
            full = os.path.join(root, name)
            archive.write(full, os.path.relpath(full, src))
PY
[ -s "$desktop_zip" ] || { echo "publish-canary: the desktop zip was not written: $desktop_zip" >&2; exit 1; }

# --- the NSIS setup ---------------------------------------------------------------------------
# The installer packages launch/device/helper/ops + the signed device sidecar + the Electron desktop
# tree; the source directory is assembled in the work directory so the tree stays clean.
nsis_source="$work/nsis-source"
mkdir -p "$nsis_source"
cp "$launch_artifact" "$nsis_source/summrise-launch.exe"
cp "$device_artifact" "$nsis_source/summrise-device.exe"
cp "$helper_artifact" "$nsis_source/summrise-helper.exe"
cp "$ops_artifact" "$nsis_source/summrise-ops.exe"
"$release_signer" sidecar --key-file "$launcher_key" \
    --artifact "$nsis_source/summrise-device.exe" --version "$version" --channel "$channel" \
    --out "$nsis_source/summrise-device.sidecar.json"

setup_artifact="${SUMMRISE_SETUP_SOURCE:-}"
if [[ -n "$setup_artifact" ]]; then
    [ -f "$setup_artifact" ] || { echo "publish-canary: SUMMRISE_SETUP_SOURCE is not a file: $setup_artifact" >&2; exit 2; }
    echo "== setup: prebuilt $setup_artifact"
else
    echo "== building the installer on this host (NSIS)"
    makensis=""
    for candidate in "$(command -v makensis 2>/dev/null || true)" \
                     "/c/Program Files (x86)/NSIS/makensis.exe" \
                     "$HOME/tools/nsis/usr/bin/makensis" \
                     "/tmp/nsis/usr/bin/makensis"; do
        if [ -n "$candidate" ] && [ -x "$candidate" ]; then makensis="$candidate"; break; fi
    done
    if [ -z "$makensis" ]; then
        echo "publish-canary: makensis was not found; the 22-asset 2.1.0 bundle needs SummriseSetup (install NSIS or set SUMMRISE_SETUP_SOURCE)" >&2
        exit 1
    fi
    if [ -n "${NSISDIR:-}" ] && [ ! -d "$NSISDIR/Stubs" ]; then
        echo "publish-canary: NSISDIR=$NSISDIR has no Stubs directory; probing the known NSIS trees" >&2
        unset NSISDIR
    fi
    if [ -z "${NSISDIR:-}" ]; then
        nsisdir=""
        for candidate in /usr/share/nsis \
                         /usr/local/share/nsis \
                         /tmp/nsis/usr/share/nsis \
                         "$HOME/tools/nsis/usr/share/nsis" \
                         "$(dirname "$makensis")" \
                         "$(dirname "$(dirname "$makensis")")/share/nsis"; do
            if [ -n "$candidate" ] && [ -d "$candidate/Stubs" ]; then nsisdir="$candidate"; break; fi
        done
        if [ -z "$nsisdir" ]; then
            echo "publish-canary: makensis is at $makensis but no NSIS data directory (Stubs) was found" >&2
            echo "publish-canary: set NSISDIR to the directory that contains Stubs, e.g. $HOME/tools/nsis/usr/share/nsis" >&2
            exit 1
        fi
        export NSISDIR="$nsisdir"
    fi
    echo "== NSISDIR: $NSISDIR"
    desktop_source_arg="$(win_path "$desktop_payload")"
    source_arg="$(win_path "$nsis_source")"
    browser_args=()
    if [ -n "${SUMMRISE_BROWSER_SOURCE:-}" ]; then
        browser_args=(-DBROWSER_SOURCE="$SUMMRISE_BROWSER_SOURCE")
    fi
    (cd installer && "$makensis" -DVERSION="$version" -DPORT="$port" \
        -DCHANNEL="$channel" -DSOURCE="$source_arg" \
        -DDESKTOP_SOURCE="$desktop_source_arg" "${browser_args[@]}" summrise.nsi)
    setup_artifact="$work/SummriseSetup-$version-$channel.exe"
    cp "installer/SummriseSetup-$version-$channel.exe" "$setup_artifact"
    sign_file "$setup_artifact"
fi

# --- stage the complete 22-asset bundle -------------------------------------------------------
if [ -e "$out" ] && [ -n "$(ls -A "$out" 2>/dev/null)" ]; then
    echo "publish-canary: --out must be empty: $out" >&2
    exit 2
fi
echo "== staging the complete 8-role / 22-asset bundle into $out"
"$python_exe" "$root/scripts/stage-release-bundle.py" stage \
    --signer "$release_signer" --out "$out" \
    --version "$version" --channel "$channel" --source-sha "$source_sha" --mirror "$mirror" \
    --launcher-pubkey "$SUMMRISE_LAUNCHER_PUBKEY" --release-pubkey "$SUMMRISE_RELEASE_PUBKEY" \
    --release-source-root "$root/device/release" \
    --launch "$launch_artifact" --device "$device_artifact" --helper "$helper_artifact" \
    --desktop "$desktop_zip" --hub "$hub_source" --broker "$broker_source" --relay "$relay_source" \
    --setup "$setup_artifact" \
    --launcher-seed "$launcher_key" --release-seed "$release_key"
count="$(find "$out" -mindepth 1 -maxdepth 1 -type f | wc -l | tr -d ' ')"
[ "$count" = "22" ] || { echo "publish-canary: the staged bundle holds $count files, expected 22" >&2; exit 1; }
echo "== staged 22 assets: 8 roles (launch, device, helper, desktop, hub, broker, relay, setup) + 6 fixed"

if [[ -n "$mirror_dir" ]]; then
    mkdir -p "$mirror_dir"
    cp "$out"/* "$mirror_dir/"
    echo "== mirrored 22 assets to $mirror_dir"
fi

# The publish is only half the job: what matters is what the world sees. With `--hub` (2.1.0) or
# the legacy `--console` the script checks the mirror and the running origin before it claims success.
if [[ -n "$console_url" || -n "$hub_url" ]]; then
    verify_args=(--mirror "$mirror" --channel "$channel" --require-installer \
        --release-tool "$release_signer" --installer-pubkey "$SUMMRISE_LAUNCHER_PUBKEY")
    if [[ -n "$hub_url" ]]; then
        verify_args+=(--hub "$hub_url")
    else
        verify_args+=(--console "$console_url")
    fi
    "$root/scripts/verify-release.sh" "$version" "${verify_args[@]}"
fi

echo "== what a mirror must serve"
ls -l "$out"
cat <<EOF

The 22 assets are a complete signed candidate; no channel pointer and no tag were written here.
Root's finalize step owns the pointer and publication.

The device updates with the versioned document:

  summrise-device --check-update $mirror/release-$version-$channel.json \\
      --channel $channel --allow-plaintext   # only when the mirror is plain http

The first generation is seeded by the installer, which carries the signed device sidecar.
EOF
