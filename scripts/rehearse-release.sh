#!/usr/bin/env bash
# Rehearse one 2.2.0 canary candidate entirely on loopback: build the signer and a real Linux
# verifier, use a clearly-labelled FAKE desktop/helper payload, publish the complete 8-role /
# 22-asset bundle with the revision-9 helper, serve it from a loopback mirror/hub-origin fixture,
# and prove it with verify-release.sh --hub, verify-release.py --manifest, candidate-check (8/22
# and the D3 6/18 fallback; pointer SKIP) and mirror-pointer (8/22 and 6/18, rollback 2.0.50).
#
#   scripts/rehearse-release.sh [--version 2.2.0] [--keys DIR] [--out DIR] [--port 18099]
#
# Runs on the Linux build host: cargo-xwin cross-builds launch/device, native cargo builds
# hub/broker/relay, and the local NSIS builds SummriseSetup from the fake payloads. Nothing is
# published: no GitHub release, no tag, no channel pointer, no host action. The fixture names the
# fake payloads in their bytes and on stdout; it is evidence only, never a release.
# The 2.2.0 canary default is side-load/private; the loopback mirror simulates that private
# distribution and the loopback origin fixture is a 2.2.0 group host (/health + closed `/`).
set -euo pipefail

version="2.2.0"
keys="${SUMMRISE_KEYS_DIR:-$HOME/canary-kit-archive-2026-10-22/keys}"
out=""
device_port="18099"
keep="${REHEARSE_KEEP:-}"

usage() { sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
while [ $# -gt 0 ]; do
    case "$1" in
        --version) version="$2"; shift 2 ;;
        --keys) keys="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --port) device_port="$2"; shift 2 ;;
        --keep) keep=1; shift ;;
        --help|-h) usage 0 ;;
        *) echo "rehearse-release: unknown argument '$1'" >&2; usage 2 ;;
    esac
done
case "$version" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "rehearse-release: --version must be X.Y.Z, not '$version'" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
command -v cargo >/dev/null 2>&1 || export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null 2>&1 || { echo "rehearse-release: cargo is not on PATH" >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "rehearse-release: python3 is not on PATH" >&2; exit 1; }
for seed in launcher release console; do
    [ -r "$keys/$seed.seed" ] || { echo "rehearse-release: missing seed $keys/$seed.seed" >&2; exit 2; }
done

if [ -n "${CARGO_TARGET_DIR:-}" ]; then
    case "$CARGO_TARGET_DIR" in
        /*) cargo_target="$CARGO_TARGET_DIR" ;;
        *) cargo_target="$root/$CARGO_TARGET_DIR" ;;
    esac
else
    cargo_target="$root/device/target"
fi
export CARGO_TARGET_DIR="$cargo_target"
start="$(date +%s)"
signer="$cargo_target/release/summrise-release"
[ -x "$signer" ] || [ -x "$signer.exe" ] || {
    echo "== building the release signer"
    cargo build --release --manifest-path device/Cargo.toml -p summrise-release
}
[ -x "$signer" ] || [ -x "$signer.exe" ] || { echo "rehearse-release: signer missing at $signer" >&2; exit 1; }
[ -x "$signer.exe" ] && signer="$signer.exe"

echo "== deriving the launcher, release and grant public keys"
SUMMRISE_LAUNCHER_PUBKEY="$("$signer" pubkey --key-file "$keys/launcher.seed")"
export SUMMRISE_LAUNCHER_PUBKEY
SUMMRISE_RELEASE_PUBKEY="$("$signer" pubkey --key-file "$keys/release.seed")"
export SUMMRISE_RELEASE_PUBKEY
SUMMRISE_CONSOLE_GRANT_KEY="$("$signer" pubkey --key-file "$keys/console.seed")"
export SUMMRISE_CONSOLE_GRANT_KEY
printf '  launcher %s\n  release  %s\n  grant    %s\n' \
    "$SUMMRISE_LAUNCHER_PUBKEY" "$SUMMRISE_RELEASE_PUBKEY" "$SUMMRISE_CONSOLE_GRANT_KEY"

# The verifier is a REAL device binary built with the same release keys and grant pin: it runs the
# same `--check-update` a deployed device runs, so this is not a mirror-only check.
echo "== building the Linux verifier (device) for $version"
SUMMRISE_BUILD_VERSION="$version" cargo build --release --manifest-path device/Cargo.toml -p summrise-device
device_bin="$cargo_target/release/summrise-device"
[ -x "$device_bin" ] || { echo "rehearse-release: the verifier was not built at $device_bin" >&2; exit 1; }

if [ -z "$out" ]; then out="$(mktemp -d "${TMPDIR:-/tmp}/canary-rehearsal.XXXXXX")"; fi
mkdir -p "$out"
[ -z "$(ls -A "$out")" ] || { echo "rehearse-release: --out must be empty: $out" >&2; exit 2; }

work="$(mktemp -d "${TMPDIR:-/tmp}/canary-rehearsal-work.XXXXXX")"
srv=""
device_pid=""
verifier_root=""
cleanup() {
    if [ -n "$srv" ]; then kill "$srv" 2>/dev/null || true; wait "$srv" 2>/dev/null || true; fi
    if [ -n "$device_pid" ]; then kill "$device_pid" 2>/dev/null || true; wait "$device_pid" 2>/dev/null || true; fi
    if [ -z "$keep" ]; then
        if [ -n "$verifier_root" ]; then rm -rf "$verifier_root"; fi
        rm -rf "$work"
    else
        echo "rehearse: kept work=$work out=$out"
    fi
}
trap cleanup EXIT

# The source SHA in the staged inventory must be an annotated tag's peeled commit for
# verify-release.py's git leg. A throwaway fixture repo keeps the real repository untouched.
fixture_repo="$work/fixture-repo"
mkdir -p "$fixture_repo"
(
    cd "$fixture_repo"
    git init -q
    printf 'rehearsal fixture source for %s\n' "$version" > README
    git add README
    git -c user.name=Rehearsal -c user.email=rehearsal@example.invalid commit -q -m "rehearsal fixture source"
    git tag -a "v$version" -m "rehearsal fixture tag v$version"
)
fixture_sha="$(git -C "$fixture_repo" rev-parse HEAD)"
echo "== fixture source/tag: v$version -> $fixture_sha"

# The fake payloads are labelled in their bytes: this rehearsal never produces a publishable asset.
fake_desktop="$work/fake-desktop"
mkdir -p "$fake_desktop/resources"
printf 'REHEARSAL FAKE ELECTRON DESKTOP PAYLOAD - NOT A RELEASE\n' > "$fake_desktop/SummriseDesktop.exe"
printf 'REHEARSAL FAKE app.asar - NOT A RELEASE\n' > "$fake_desktop/resources/app.asar"
fake_helper="$work/fake-helper"
mkdir -p "$fake_helper"
printf 'REHEARSAL FAKE HELPER PAYLOAD - NOT A RELEASE\n' > "$fake_helper/summrise-helper.exe"
echo "== fake desktop/helper payloads (clearly labelled; rehearsal evidence only)"

mport="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
origin="http://127.0.0.1:$mport"
base="$origin/releases/v$version/canary"

echo "== publishing $version to $out (served at $base)"
SUMMRISE_DESKTOP_SOURCE="$fake_desktop" SUMMRISE_HELPER_SOURCE="$fake_helper/summrise-helper.exe" \
SUMMRISE_SOURCE_SHA="$fixture_sha" \
    scripts/publish-canary.bash --version "$version" --channel canary --port "$device_port" \
    --mirror "$base" --out "$out" --mirror-dir "$work/mirror" \
    --launcher-key "$keys/launcher.seed" --release-key "$keys/release.seed"

# The mirror layout a deploy mirror serves: releases/v<v>/<ch>/ 22 leaves, the channel pointer at
# channels/release-<ch>.json (a copy of the signed release document), and the previous 2.0.50
# rollback directory (16 leaves, fixture bytes; only its presence/count is checked locally).
serve="$work/serve"
mkdir -p "$serve/releases/v$version" "$serve/channels" "$serve/releases/v2.0.50/canary"
cp -a "$work/mirror" "$serve/releases/v$version/canary"
cp "$work/mirror/release-$version-canary.json" "$serve/channels/release-canary.json"
python3 - "$serve/releases/v2.0.50/canary" <<'PY'
import hashlib
import json
import sys
from pathlib import Path

root = Path(sys.argv[1])
names = [
    "summrise-launch-2.0.50-canary.exe", "summrise-device-2.0.50-canary.exe",
    "summrise-console-2.0.50-canary.exe", "summrise-shell-2.0.50-canary.exe",
    "SummriseSetup-2.0.50-canary.exe", "summrise-helper-2.0.50-canary.exe",
    "SummriseDesktop-2.0.50-canary.zip",
]
leaves = []
for name in names:
    raw = (f"rehearsal previous 2.0.50 fixture leaf {name}\n").encode()
    (root / name).write_bytes(raw)
    leaves.append(name)
    leaves.append(name.rsplit(".", 1)[0] + ".sidecar.json" if not name.endswith("-linux-x86_64") else name + ".sidecar.json")
for name in leaves:
    if not (root / name).exists():
        (root / name).write_bytes(json.dumps({"version": "2.0.50", "channel": "canary", "artifact": name}).encode() + b"\n")
(root / "release-2.0.50-canary.json").write_text(
    json.dumps({"version": "2.0.50", "channel": "canary", "artifacts": {},
                "rehearsal": "previous rollback fixture"}) + "\n", encoding="utf-8")
listed = sorted(set(leaves))
sums = "".join(f"{hashlib.sha256((root / n).read_bytes()).hexdigest()}  {n}\n" for n in listed)
(root / "SHA256SUMS").write_text(sums, encoding="utf-8")
(root / "READY").write_text(hashlib.sha256(sums.encode()).hexdigest() + "\n", encoding="utf-8")
PY

# Serve the mirror layout and a loopback 2.2.0 group-host fixture (health + closed `/`) on one
# origin. There is no operator page: the local-first page is served by each machine's loopback
# entry, and the hub entry answers 404 for `/` (see lf-release-plan H4/N4).
python3 - "$serve" "$version" "$mport" >"$work/http.log" 2>&1 <<'PY' &
import http.server
import json
import os
import sys
import urllib.parse

root, version, port = sys.argv[1], sys.argv[2], int(sys.argv[3])


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, body, content_type):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_GET(self):
        path = urllib.parse.urlsplit(self.path).path
        if path == "/health":
            self.respond(json.dumps({"status": "ok", "version": version,
                                     "role": "hub", "scope": "hub"}).encode(), "application/json")
            return
        if path in ("/", "/index.html", "/app", "/auth", "/next", "/logout", "/session"):
            body = b'{"error":"entry_route_unknown"}\n'
            self.send_response(404)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)
            return
        rel = os.path.normpath(urllib.parse.unquote(path).lstrip("/"))
        full = os.path.join(root, rel)
        if rel.startswith("..") or not os.path.isfile(full):
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        self.respond(open(full, "rb").read(), "application/octet-stream")

    do_HEAD = do_GET


http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
PY
srv=$!
for _ in $(seq 1 100); do
    curl -fsS --max-time 2 -o /dev/null "$origin/health" 2>/dev/null && break
    sleep 0.1
done
curl -fsS --max-time 2 -o /dev/null "$origin/health" || { echo "rehearse-release: loopback origin did not start on $mport" >&2; cat "$work/http.log" >&2 || true; exit 1; }

# Boot the verifier device once so its state document names the release being checked.
verifier_root="$(mktemp -d "${TMPDIR:-/tmp}/canary-verifier.XXXXXX")"
device_data="$verifier_root/data"
device_install="$verifier_root/install"
mkdir -p "$device_data" "$device_install"
dport="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
echo "== booting the verifier device once on 127.0.0.1:$dport as $version"
"$device_bin" --install "$device_install" --data "$device_data" --port "$dport" \
    --release-version "$version" --release-channel canary \
    >"$verifier_root/device.log" 2>&1 &
device_pid=$!
healthy=""
for _ in $(seq 1 150); do
    if curl -fsS --max-time 2 -o /dev/null "http://127.0.0.1:$dport/api/health"; then healthy=1; break; fi
    kill -0 "$device_pid" 2>/dev/null || break
    sleep 0.1
done
if [ -z "$healthy" ]; then
    echo "rehearse-release: the verifier device did not answer /api/health" >&2
    sed 's/^/  /' "$verifier_root/device.log" >&2 || true
    exit 1
fi
kill "$device_pid" 2>/dev/null || true
wait "$device_pid" 2>/dev/null || true
device_pid=""
[ -s "$device_data/state.json" ] || { echo "rehearse-release: the verifier device wrote no state document" >&2; exit 1; }

echo "== verify-release.sh --hub (mirror pointer/device/installer + hub origin + device update)"
scripts/verify-release.sh "$version" --mirror "$base" --hub "$origin" --channel canary \
    --device "$device_bin" --device-data "$device_data" --device-install "$device_install" \
    --installer-pubkey "$SUMMRISE_LAUNCHER_PUBKEY" --release-tool "$signer" --require-installer

echo "== verify-release.py --manifest --forbid-retired-roles --hub-url (22-asset closure)"
python3 - "$out" "$version" "canary" "$fixture_sha" > "$work/manifest.json" <<'PY'
import hashlib
import json
import sys
from pathlib import Path

out, version, channel, source = Path(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
assets = []
for path in sorted(out.iterdir()):
    if path.is_file():
        raw = path.read_bytes()
        assets.append({"name": path.name, "bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()})
document = (out / f"release-{version}-{channel}.json").read_bytes()
manifest = {
    "version": version, "tag": "v" + version, "channel": channel, "source_sha": source,
    "pointer_sha256": hashlib.sha256(document).hexdigest(), "pointer_bytes": len(document),
    "device_asset": f"summrise-device-{version}-{channel}.exe",
    "roles": ["launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup"],
    "assets": assets,
}
print(json.dumps(manifest, sort_keys=True, indent=2))
PY
( cd "$fixture_repo" && python3 "$root/scripts/verify-release.py" --version "$version" \
    --manifest "$work/manifest.json" --pointer-url "$origin/channels/release-canary.json" \
    --base-url "$base" --git-remote "$fixture_repo" --hub-url "$origin" \
    --forbid-retired-roles --retries 1 --timeout 15 --out "$work/verify-evidence.json" )

echo "== candidate-check 8/22 (signatures real; pointer SKIP recorded)"
python3 scripts/deploy/candidate-check.py --candidate-dir "$out" --version "$version" --channel canary \
    --launcher-public-key "$SUMMRISE_LAUNCHER_PUBKEY" --release-public-key "$SUMMRISE_RELEASE_PUBKEY" \
    --release-cmd "$signer" --skip-pointer-check --out "$work/candidate-check-8-22.json"

echo "== mirror-pointer local layout 8/22 with rollback 2.0.50 (16)"
python3 scripts/deploy/mirror-pointer.py --mirror-root "$serve" --channel canary --version "$version" \
    --previous-version 2.0.50 --previous-assets 16 --out "$work/mirror-pointer-8-22.json"

# D3 6/18 fallback evidence: derive an 18-asset candidate from the staged 22 by removing the
# helper/desktop roles and re-signing the inventory + SHA256SUMS/READY. This is a contract fixture
# for deploy tooling; the 8/22 bundle above is the actual R1 release shape.
echo "== D3 6/18 fallback (candidate-check + mirror-pointer override)"
cand18="$work/candidate-6-18"
serve18="$work/serve-6-18"
mkdir -p "$cand18" "$serve18/releases/v$version/canary" "$serve18/channels"
python3 - "$out" "$cand18" "$version" "canary" "$signer" "$keys/release.seed" <<'PY'
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

out, dst, version, channel, signer, release_key = (Path(sys.argv[1]), Path(sys.argv[2]),
                                                   sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6])
roles = ["launch", "device", "setup", "hub", "broker", "relay"]
drop = {"helper", "desktop"}


def base(role):
    if role == "setup":
        return f"SummriseSetup-{version}-{channel}.exe"
    if role in ("hub", "broker", "relay"):
        return f"summrise-{role}-{version}-{channel}-linux-x86_64"
    return f"summrise-{role}-{version}-{channel}.exe"


def sidecar(name):
    for ext in (".exe", ".zip", ".json"):
        if name.endswith(ext):
            return name[:-len(ext)] + ".sidecar.json"
    return name + ".sidecar.json"


keep = set()
for role in roles:
    keep.add(base(role))
    keep.add(sidecar(base(role)))
keep |= {f"release-{version}-{channel}.json", f"release-{version}-{channel}.sidecar.json",
         "inventory.json", "inventory.sidecar.json"}
for path in out.iterdir():
    if path.name in keep:
        shutil.copy2(path, dst / path.name)

inventory = json.loads((out / "inventory.json").read_text(encoding="utf-8"))
inventory["artifacts"] = {role: base(role) for role in roles}
(dst / "inventory.json").write_text(json.dumps(inventory, sort_keys=True, indent=2) + "\n", encoding="utf-8")
subprocess.run([signer, "sidecar", "--key-file", release_key, "--artifact", str(dst / "inventory.json"),
                "--version", version, "--channel", channel, "--out", str(dst / "inventory.sidecar.json")],
               check=True, capture_output=True, text=True)
covered = sorted(n for n in keep if n not in ("SHA256SUMS", "READY"))
sums = "".join(f"{hashlib.sha256((dst / n).read_bytes()).hexdigest()}  {n}\n" for n in covered)
(dst / "SHA256SUMS").write_text(sums, encoding="utf-8")
(dst / "READY").write_text(hashlib.sha256(sums.encode()).hexdigest() + "\n", encoding="utf-8")
PY
mkdir -p "$serve18/releases/v$version/canary"
cp "$cand18"/* "$serve18/releases/v$version/canary/"
cp "$cand18/release-$version-canary.json" "$serve18/channels/release-canary.json"
python3 scripts/deploy/candidate-check.py --candidate-dir "$cand18" --version "$version" --channel canary \
    --expected-roles launch,device,setup,hub,broker,relay --expected-count 18 \
    --launcher-public-key "$SUMMRISE_LAUNCHER_PUBKEY" --release-public-key "$SUMMRISE_RELEASE_PUBKEY" \
    --release-cmd "$signer" --skip-pointer-check --out "$work/candidate-check-6-18.json"
python3 scripts/deploy/mirror-pointer.py --mirror-root "$serve18" --channel canary --version "$version" \
    --roles launch,device,setup,hub,broker,relay --expect-assets 18 --previous-version "" \
    --out "$work/mirror-pointer-6-18.json"

# The finalizer currently pins the legacy production origin/base
# (https://console.saisi.online/installers/releases/<tag>/<channel>; scripts/finalize-release.py and
# device/release/src/finalize_validate.rs) while this loopback candidate records the loopback
# mirror. 2.2.0 canary is side-loaded/private and the public console origin is retired; the
# distribution origin is Lead decision D1 (lf-release-plan §13). This offline proof therefore
# keeps validating against the current pin from a production-origin COPY: the inventory's mirror
# field is the only change, its sidecar is re-signed with the real release key, and SHA256SUMS/READY
# are recomputed over the new bytes. The staged loopback bundle above is not modified, and no
# finalize phase is executed. Do not run S4/S6 until D1 is ruled and the pin is updated.
echo "== finalize-config offline proof from a production-origin copy of the staged 22"
prod="$work/finalize-prod"
rm -rf "$prod"
mkdir -p "$prod"
python3 - "$out" "$prod" "$version" "canary" "$signer" "$keys/release.seed" <<'PY'
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

out, dst, version, channel, signer, release_key = (Path(sys.argv[1]), Path(sys.argv[2]),
                                                   sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6])
for path in out.iterdir():
    shutil.copy2(path, dst / path.name)
mirror = f"https://console.saisi.online/installers/releases/v{version}/{channel}"
inventory = json.loads((dst / "inventory.json").read_text(encoding="utf-8"))
inventory["mirror"] = mirror
(dst / "inventory.json").write_text(json.dumps(inventory, sort_keys=True, indent=2) + "\n", encoding="utf-8")
subprocess.run([signer, "sidecar", "--key-file", release_key, "--artifact", str(dst / "inventory.json"),
                "--version", version, "--channel", channel, "--out", str(dst / "inventory.sidecar.json")],
               check=True, capture_output=True, text=True)
names = [line.split("  ", 1)[1] for line in (out / "SHA256SUMS").read_text(encoding="utf-8").splitlines()]
sums = "".join(f"{hashlib.sha256((dst / n).read_bytes()).hexdigest()}  {n}\n" for n in names)
(dst / "SHA256SUMS").write_text(sums, encoding="utf-8")
(dst / "READY").write_text(hashlib.sha256(sums.encode()).hexdigest() + "\n", encoding="utf-8")
PY
python3 - "$prod" "$work/draft-assets.json" <<'PY'
import hashlib
import json
import sys
from pathlib import Path

out, dst = Path(sys.argv[1]), Path(sys.argv[2])
rows = []
for index, path in enumerate(sorted(p for p in out.iterdir() if p.is_file()), 1):
    rows.append({"id": index, "name": path.name, "size": path.stat().st_size,
                 "state": "uploaded", "sha256": hashlib.sha256(path.read_bytes()).hexdigest()})
dst.write_text(json.dumps(rows, sort_keys=True, indent=2) + "\n", encoding="utf-8")
PY
mkdir -p "$work/artifact-root"
printf 'previous pointer fixture\n' > "$work/previous-pointer.json"
printf '{"root_author":"lead","confirmed":true,"artifact_root":"%s","artifact_origin":"https://console.saisi.online/installers/releases"}\n' "$work/artifact-root" > "$work/mapping-receipt.json"
python3 scripts/build-finalize-config.py --version "$version" --channel canary --source-sha "$fixture_sha" \
    --repository fixture/release --release-id 1 --ci-run-id 2 --installer-run-id 3 \
    --launcher-public-key "$SUMMRISE_LAUNCHER_PUBKEY" --release-public-key "$SUMMRISE_RELEASE_PUBKEY" \
    --inventory "$prod/inventory.json" --assets "$work/draft-assets.json" \
    --sha256-map "$prod/SHA256SUMS" --release-cli "$signer" \
    --checkout "$root" --release-source-root "$root/device/release" \
    --authority-from-source-sha --skip-authority-precheck \
    --receipt "$work/mapping-receipt.json" --artifact-root "$work/artifact-root" \
    --pointer-path "$work/pointer.json" --pointer-previous-file "$work/previous-pointer.json" \
    --config "$work/finalize-config.json" --config-sha256-out "$work/finalize-config.sha256"
python3 - "$work/finalize-config.json" "$root/scripts/finalize-release.py" <<'PY'
import importlib.util
import json
import sys
from pathlib import Path

config = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
spec = importlib.util.spec_from_file_location("finalize_release_rehearsal", sys.argv[2])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.validate_config(config, skip_authority_precheck=True)
print(f"FINALIZE_CONFIG_OK {len(config['expected_assets'])} assets / {len(config['expected_assets'])} names")
PY

elapsed=$(( $(date +%s) - start ))
echo "PASS: $version staged 22 assets, mirrored and verified on loopback in ${elapsed}s"
echo "  staged bundle: $out"
echo "  dl3 fallback fixture: $cand18"
echo "  evidence: $work"
