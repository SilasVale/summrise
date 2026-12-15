#!/usr/bin/env bash
# Publish one canary build: the artifact the update path downloads, the document that names it, the
# first-generation sidecar, and the Windows installer — all in one directory a mirror can serve.
#
# The three files an update needs are the artifact, its document and (only for a seed) the sidecar.
# They are produced together here because a version signed into one and not the other is a release
# that half-exists: the runbook's 0.2.1 attempt shipped a 0.2.1 installer carrying a 0.1.9 sidecar,
# and the machine reported the old version while every log said the install succeeded.
#
#   scripts/publish-canary.bash --version 0.2.7 \
#       --channel canary --port 18090 --mirror http://<dev-box>:18100 \
#       --console http://127.0.0.1:19000        # optional: verify what the world sees
#       --launcher-key ~/.keys/launcher.seed --release-key ~/.keys/release.seed \
#       --out /srv/canary
#
# `--mirror` is the base the DOCUMENT advertises: the device fetches the artifact from it, so it
# must be an address that device can reach, not necessarily the one this host uses. `--allow-plaintext`
# is added automatically when that address is http, because the signer and the device both refuse
# plaintext to a non-loopback host without the operator's explicit opt-in.
#
# The build keys are NOT passed here: the binaries must already have been built with the matching
# public keys, and a script that also chose them would be a second place for the key policy to live.
set -euo pipefail

# A non-login shell does not read ~/.profile; rustup's default location is the one place cargo is
# guaranteed to be, and a publish that fails because PATH was small is a publish that lied.
command -v cargo >/dev/null 2>&1 || export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null 2>&1 || { echo "publish-canary: cargo is not on PATH" >&2; exit 1; }
# P1: the Electron desktop payload is the Run surface, so a P1 canary cannot be published without
# Node/npm and the Python VERSIONINFO reader that prove the PE face. Fail before any build.
command -v node >/dev/null 2>&1 || { echo "publish-canary: node is not on PATH (needed to build and face the Electron payload)" >&2; exit 1; }
command -v npm >/dev/null 2>&1 || { echo "publish-canary: npm is not on PATH (needed to build the Electron payload)" >&2; exit 1; }
python_exe="$(command -v python 2>/dev/null || command -v python3 2>/dev/null || true)"
[ -n "$python_exe" ] || { echo "publish-canary: python is not on PATH (needed for the PE VERSIONINFO check)" >&2; exit 1; }

version=""
channel="canary"
port="18080"
mirror=""
launcher_key=""
release_key=""
out=""
console_url=""
mirror_dir=""
target="x86_64-pc-windows-msvc"

usage() {
    sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'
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
        --mirror-dir) mirror_dir="$2"; shift 2 ;;
        --target) target="$2"; shift 2 ;;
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

root="$(cd "$(dirname "$0")/.." && pwd)"
# The cargo workspace is `device/`; the repository root is not a crate.
cd "$root/device"

# The release signer is the same binary for both keys; the scheme of the advertised address decides
# whether the opt-in is needed, and it is passed in exactly the form the device will see.
plaintext=""
case "$mirror" in
    http://localhost*|http://127.*|http://\[::1\]*) ;;
    http://*) plaintext="--allow-plaintext" ;;
    https://*) ;;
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
            if [[ -n "$sign_password" ]]; then
                "$authenticode_signer" sign /fd sha256 /f "$sign_pfx" /p "$sign_password" /tr "$sign_timestamp" /td sha256 "$file"
            else
                "$authenticode_signer" sign /fd sha256 /f "$sign_pfx" /tr "$sign_timestamp" /td sha256 "$file"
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
            # Signing was requested, so a tool that matches neither invocation is a broken publish,
            # not a silent no-op: the setup would ship unsigned while every log said "signing".
            echo "publish-canary: SUMMRISE_SIGN_PFX is set but $(basename "$authenticode_signer") matches neither signtool nor osslsigncode" >&2
            exit 2
            ;;
    esac
}

# The Console embeds this page at compile time. Refuse stale output before any build or signature.
echo "== checking the committed console page against its source"
"$root/scripts/build-web.sh" --check

echo "== building the release signer for this host (it signs the document and sidecar; it never ships)"
cargo build --release -p summrise-release
# **TWO SIGNERS, TWO JOBS.** This binary signs the release document and the sidecar; Authenticode is
# signtool/osslsigncode over a certificate. Writing this path into the Authenticode signer used to make
# `sign_file` dispatch on it, match neither case and ship an unsigned installer in silence.
release_signer="$PWD/target/release/summrise-release"

# **BEFORE THE BUILD, NOT AFTER IT.** `SUMMRISE_BUILD_VERSION` is read by build.rs, so exporting it
# after the cargo line only labels the document: the binary keeps whatever version it was last built
# as, and the update installs an app whose /health disagrees with the release that named it. The
# 0.3.46 publish set this in its caller, which is the workaround this line removes.
export SUMMRISE_BUILD_VERSION="$version"

echo "== building the runtime for $target"
# **THE BINARIES CARRY THEIR OWN C RUNTIME.** A dynamically linked MSVC build imports
# `VCRUNTIME140.dll`, which a clean Windows does not reliably have; the launcher then fails to start
# under the installer's nsExec and the service is never registered — the install's only visible symptom
# is `sc start`'s 1060 (measured 2026-11-06 on a real install, and the CI-built installer links the
# same way). `+crt-static` makes the launcher and the app depend on system DLLs only.
export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static"
cargo xwin build --release --target "$target" -p summrise-launch -p summrise-device -p summrise-console -p summrise-shell
bin="target/$target/release"
mkdir -p "$out"

echo "== building the Electron desktop payload for $version"
# **VERSION INJECTION, PE FACE, AND PROOF.** The packaged asar's package.json must make
# `app.getVersion()` == $version; electron-builder's extraMetadata injects it without touching the
# committed 0.2.0 placeholder, and the asar check below proves it reached the package. pe-face must
# run BEFORE Authenticode signing: a signature over an un-faced exe would pin a stale icon/version.
desktop_dir="$root/device/desktop-electron"
desktop_source="$desktop_dir/dist/win-unpacked"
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
  "src/main.js", "src/helper-host.js", "src/fallback-shell.js", "src/hub-entry.js",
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
test -f "$desktop_source/SummriseDesktop.exe" || { echo "publish-canary: the Electron payload has no SummriseDesktop.exe" >&2; exit 1; }
test -f "$desktop_source/resources/app.asar" || { echo "publish-canary: the Electron payload has no resources/app.asar" >&2; exit 1; }
echo "== desktop payload: $desktop_source"
sha256sum "$desktop_source/SummriseDesktop.exe" "$desktop_source/resources/app.asar" 2>/dev/null || true

if [[ -n "$authenticode_signer" ]]; then
    for file in summrise-launch.exe summrise-device.exe summrise-console.exe summrise-shell.exe summrise-helper.exe; do
        sign_file "$bin/$file"
    done
    # P1: the Electron image is signed AFTER pe-face; the icon/VERSIONINFO resources stay intact.
    sign_file "$desktop_source/SummriseDesktop.exe"
fi

echo "== signing the release document for $version ($channel)"
artifact="$bin/summrise-device.exe"
cp "$artifact" "$out/summrise-device-$version.exe"
"$release_signer" sign --key-file "$release_key" \
    --artifact "$out/summrise-device-$version.exe" \
    --version "$version" --channel "$channel" \
    --url "$mirror/summrise-device-$version.exe" \
    --min-version 0.1.0 $plaintext \
    --out "$out/release-$version.json"

# The channel pointer is what a device's `update.json` names: one file per channel that always holds
# the newest document. Written here so publishing cannot forget it — the alternative was a manual copy
# that worked exactly until the first publish someone did from another shell.
cp "$out/release-$version.json" "$out/release-$channel.json"
echo "== channel pointer: release-$channel.json -> $version"

echo "== signing the first-generation sidecar with the launcher key"
"$release_signer" sidecar --key-file "$launcher_key" \
    --artifact "$artifact" --version "$version" --channel "$channel" \
    --out "$bin/summrise-device.sidecar.json"
# The mirror carries the sidecar beside the artifact, named the way the operator's 0.3.271 publish
# had it: a mirror that serves an exe without its sidecar is a release that half-exists.
cp "$bin/summrise-device.sidecar.json" "$out/summrise-device-$version.sidecar.json"
# The sidecar names its channel, so one shared file cannot serve both channels of one version: the
# generic name is the last publish's, and the channel-qualified copy is what a verifier reads.
cp "$bin/summrise-device.sidecar.json" "$out/summrise-device-$version-$channel.sidecar.json"

echo "== building the installer on this host (NSIS)"
# NSIS is not a build dependency of the runtime, so it is looked for where it actually lands: PATH,
# the Chocolatey install on a Windows host, and the extracted release tree this repository uses when
# the host has none.
makensis=""
for candidate in "$(command -v makensis 2>/dev/null || true)" \
                 "/c/Program Files (x86)/NSIS/makensis.exe" \
                 "$HOME/tools/nsis/usr/bin/makensis" \
                 "/tmp/nsis/usr/bin/makensis"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then makensis="$candidate"; break; fi
done
# Empty until a setup actually reached $out; the mirror copy must not assume one exists.
installer_path=""
installer_sidecar=""
if [ -n "$makensis" ]; then
    # **MAKENSIS'S COMPILED-IN PREFIX IS NOT WHERE NSIS LIVES.** The distro package keeps its data
    # under /usr/share/nsis, but an extracted release tree (the one this repository uses on hosts
    # without the package) keeps it under <prefix>/usr/share/nsis beside the binary. makensis
    # honours NSISDIR, so probe the trees that actually occur instead of trusting the default and
    # failing later with a compile error that names none of this.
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
    source_dir="$PWD/$bin"
    if [[ ! -f "$desktop_source/SummriseDesktop.exe" || ! -f "$desktop_source/resources/app.asar" ]]; then
        echo "publish-canary: refusing to build a Rust-only setup: $desktop_source lacks SummriseDesktop.exe or resources/app.asar" >&2
        exit 1
    fi
    desktop_source_arg="$desktop_source"
    if command -v cygpath >/dev/null 2>&1; then
        desktop_source_arg="$(cygpath -w "$desktop_source")"
    fi
    browser_args=()
    if [ -n "${SUMMRISE_BROWSER_SOURCE:-}" ]; then
        browser_args=(-DBROWSER_SOURCE="$SUMMRISE_BROWSER_SOURCE")
    fi
    # P1: no WebView2 bootstrapper is fetched or bundled; Electron ships its own Chromium and the
    # setup only logs the machine's WebView2 state for the Rust fallback.
    (cd installer && "$makensis" -DVERSION="$version" -DPORT="$port" \
        -DCHANNEL="$channel" -DSOURCE="$source_dir" \
        -DDESKTOP_SOURCE="$desktop_source_arg" "${browser_args[@]}" summrise.nsi)
    # The copy is what makes the installer exist; under `set -e` a failed copy exits, so the path is
    # set only after NSIS wrote the file and it reached $out.
    cp "installer/SummriseSetup-$version-$channel.exe" "$out/"
    installer_path="$out/SummriseSetup-$version-$channel.exe"
    sign_file "$installer_path"
    # Attest the final setup bytes, including the Authenticode signature when configured. The
    # existing sidecar binds publisher-signed bytes/version/channel; it does not attest NSIS/payload.
    installer_sidecar="$out/SummriseSetup-$version-$channel.sidecar.json"
    "$release_signer" sidecar --key-file "$launcher_key" \
        --artifact "$installer_path" --version "$version" --channel "$channel" \
        --out "$installer_sidecar"
else
    echo "publish-canary: makensis was not found; the installer is not in this publish" >&2
fi

# The mirror directory is what the public URL serves. Copying here instead of by hand is the difference
# between a publish that is complete and one that is complete once someone remembers the cp. The
# installer may not exist (no makensis), and a `cp` of a missing file under `set -e` would turn a
# publish without an installer into no publish at all.
if [[ -n "$mirror_dir" ]]; then
    cp "$out/summrise-device-$version.exe" \
       "$out/release-$version.json" "$out/release-$channel.json" "$mirror_dir/"
    if [[ -n "$installer_path" ]]; then
        cp "$installer_path" "$installer_sidecar" "$mirror_dir/"
    fi
    echo "== mirrored to $mirror_dir"
fi

# The publish is only half the job: what matters is what the world sees. With `--console` the script
# checks the mirror and the running console against this version before it claims success.
if [[ -n "$console_url" ]]; then
    installer_verify_args=()
    if [[ -n "$installer_path" ]]; then
        installer_verify_args=(--require-installer --release-tool "$release_signer")
    fi
    "$root/scripts/verify-release.sh" "$version" --mirror "$mirror" --console "$console_url" --channel "$channel" \
        "${installer_verify_args[@]}"
fi

echo "== what a mirror must serve"
ls -l "$out"
cat <<EOF

The device updates with:

  summrise-device --check-update $mirror/release-$version.json \\
      --channel $channel --allow-plaintext   # only when the mirror is plain http

The first generation is seeded by the installer, which carries the sidecar signed above.

Then check that what you published is what is running:

  scripts/verify-release.sh $version --mirror $mirror --console <console-url>
EOF
