#!/usr/bin/env bash
# The console deploy goes through the host device's shell: the fetch and the swap are `runs.exec`
# calls on DESKTOP-9VH92BJ. With that device offline the console still serves its page, and the only
# symptom used to be a bare `the console did not answer: HTTP Error 503` after a full build. This
# checks the door BEFORE the build, and in the three states that matter:
#
#   reconnecting     /mcp answers 503 device reconnecting -> refuse by name, before building
#   open             the door answers -> preflight succeeds, nothing is built
#   console-down     /health does not answer -> say the console is down, do not ask the door
#
# The console is a loopback stub; no real console, host device or Rust build is touched.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
SERVER=""
PORT=""

cleanup() {
    [[ -n "$SERVER" ]] && kill "$SERVER" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT

fail() {
    echo "console-deploy-preflight: $*" >&2
    exit 1
}

bash -n "$ROOT/scripts/console-deploy.sh" || fail "bash -n scripts/console-deploy.sh"

cat >"$WORK/fake-console.py" <<'PY'
import http.server
import json
import os
import sys

MODE = os.environ["FAKE_MODE"]
LOG = os.environ["FAKE_LOG"]


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def record(self, line):
        with open(LOG, "a") as handle:
            handle.write(line + "\n")

    def send_json(self, status, payload):
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.record("GET " + self.path)
        if self.path != "/health":
            self.send_json(404, {"error": "not found"})
        elif MODE == "console-down":
            self.send_json(503, {"error": "down"})
        else:
            self.send_json(
                200,
                {
                    "status": "ok",
                    "devices": 4,
                    "online": 1 if MODE == "open" else 0,
                    "uptime_s": 1,
                    "access_configured": True,
                    "max_queued_frames": 1,
                    "version": "9.9.9-fake",
                },
            )

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        try:
            tool = json.loads(self.rfile.read(length))["request"]["params"]["name"]
        except Exception:
            tool = "?"
        self.record("POST %s %s" % (self.path, tool))
        if self.path != "/mcp":
            self.send_json(404, {"error": "not found"})
        elif MODE == "reconnecting":
            self.send_json(503, {"error": "device reconnecting", "retry_after_ms": 1000})
        else:
            self.send_json(
                200,
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {"content": [{"type": "text", "text": "{\"status\":\"ok\"}"}]},
                },
            )


class Server(http.server.HTTPServer):
    def handle_error(self, request, client_address):
        # The probe connect and the teardown kill can close a socket mid-handler. That is the rig
        # hanging up, not a wrong answer; anything else is still printed.
        import sys

        if isinstance(sys.exc_info()[1], (BrokenPipeError, ConnectionResetError)):
            return
        super().handle_error(request, client_address)


Server(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
PY

free_port() {
    python3 - <<'PY'
import socket

sock = socket.socket()
sock.bind(("127.0.0.1", 0))
print(sock.getsockname()[1])
sock.close()
PY
}

start_console() { # start_console <mode>
    # The port from free_port can be taken between the close and the bind, and the bind can be
    # slow under load: retry with a fresh port instead of failing the deploy test for it.
    local attempt
    for attempt in 1 2 3; do
        PORT="$(free_port)"
        : >"$WORK/requests"
        FAKE_MODE="$1" FAKE_LOG="$WORK/requests" python3 "$WORK/fake-console.py" "$PORT" &
        SERVER=$!
        for _ in $(seq 1 200); do
            if (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then
                return 0
            fi
            kill -0 "$SERVER" 2>/dev/null || break
            sleep 0.05
        done
        stop_console
    done
    fail "the fake console did not start after 3 attempts (last port :$PORT)"
}

stop_console() {
    [[ -n "$SERVER" ]] && kill "$SERVER" 2>/dev/null || true
    [[ -n "$SERVER" ]] && wait "$SERVER" 2>/dev/null || true
    SERVER=""
}

OUTPUT=""
STATUS=0

run_preflight() { # run_preflight <fake console root>
    set +e
    # `--preflight-only` is the mode under test: it must stop before cargo, so a slow run is a bug.
    OUTPUT="$(SUMMRISE_CONSOLE_URL="$1" timeout 20 bash "$ROOT/scripts/console-deploy.sh" \
        0.0.0-preflight --preflight-only 2>&1)"
    STATUS=$?
    set -e
}

expect() { # expect <description> <text>
    case "$OUTPUT" in
        *"$2"*) ;;
        *) fail "$1: the output lacks '$2': $OUTPUT" ;;
    esac
}

refuse() { # refuse <description> <text>
    case "$OUTPUT" in
        *"$2"*) fail "$1: the output should not contain '$2': $OUTPUT" ;;
    esac
}

# ── 1. THE MEASURED FAILURE: the host device's channel is down ──────────────────────────────────
start_console reconnecting
run_preflight "http://127.0.0.1:$PORT"
[[ "$STATUS" -eq 1 ]] || fail "the reconnecting preflight exited $STATUS, not 1: $OUTPUT"
expect "the closed door is named" "door is closed"
expect "the host device is named" "DESKTOP-9VH92BJ"
expect "the console's own sentence is kept" "device reconnecting"
expect "the dependency is named" "runs.exec"
expect "the console's facts are kept" "9.9.9-fake"
expect "the fleet state is kept" "0 of 4 devices online"
refuse "the build did not run" "Compiling"
refuse "the build did not run" "built 0.0.0-preflight"
grep -q '^GET /health' "$WORK/requests" || fail "the preflight did not read /health"
grep -q '^POST /mcp state.get' "$WORK/requests" || fail "the preflight did not ask the host's door"
stop_console

# ── 2. THE DOOR IS OPEN: the preflight passes and still does not build ──────────────────────────
start_console open
run_preflight "http://127.0.0.1:$PORT"
[[ "$STATUS" -eq 0 ]] || fail "the open preflight exited $STATUS: $OUTPUT"
expect "the open door is stated" "door is open"
expect "the host device is named" "DESKTOP-9VH92BJ"
refuse "the preflight did not build" "Compiling"
[[ "$(grep -c '^POST /mcp' "$WORK/requests")" -eq 1 ]] ||
    fail "the preflight asked the door more than once: $(cat "$WORK/requests")"
stop_console

# ── 3. THE CONSOLE ITSELF IS DOWN: name it, and do not ask the host's door ───────────────────────
start_console console-down
run_preflight "http://127.0.0.1:$PORT"
[[ "$STATUS" -eq 1 ]] || fail "the console-down preflight exited $STATUS, not 1: $OUTPUT"
expect "the console is named" "the console"
expect "the health path is named" "/health"
expect "the consequence is stated" "cannot begin"
[[ "$(grep -c '^POST ' "$WORK/requests")" -eq 0 ]] ||
    fail "the preflight asked the door while the console was down: $(cat "$WORK/requests")"
stop_console

# ── 4. THE PAGE DIRECTORY IS STAGED IN LOCKSTEP WITH THE BINARY (G1-G4) ───────────────────────
STAGE="$ROOT/scripts/stage-console-deploy.bash"
PAGE_HELPER="$ROOT/scripts/stage-console-page-dir.py"
PAGE_TEMPLATE="$ROOT/scripts/deploy-console-page.ps1.template"
bash -n "$STAGE" || fail "bash -n scripts/stage-console-deploy.bash"
python3 - "$PAGE_HELPER" <<'PY' || fail "scripts/stage-console-page-dir.py does not compile"
import sys
compile(open(sys.argv[1]).read(), sys.argv[1], "exec")
PY
[ -f "$PAGE_TEMPLATE" ] || fail "scripts/deploy-console-page.ps1.template is missing"

PAGE_WORK="$WORK/page"
mkdir -p "$PAGE_WORK/dist" "$PAGE_WORK/mirror" "$PAGE_WORK/mirror2" "$PAGE_WORK/mirror-bad"
python3 - "$PAGE_WORK" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
index = (b'<!doctype html><meta name="console-version" content="__CONSOLE_VERSION__">'
         b'<meta name="ops-stream" content="__OPS_STREAM__">PAGE-BODY')
icon = b'\x89PNG\r\n\x1a\nICON-BODY'
(root / 'dist' / 'index.html').write_bytes(index)
(root / 'icon.png').write_bytes(icon)
(root / 'summrise-console-2.0.99.exe').write_bytes(b'MZ fake console 2.0.99\x00' + index + b'\x00' + icon + b'\x00')
(root / 'stale-console-2.0.99.exe').write_bytes(b'MZ fake console 2.0.99\x00OLD-PAGE\x00' + icon + b'\x00')
PY
EXE="$PAGE_WORK/summrise-console-2.0.99.exe"

render_deploy() { # render_deploy <out> <version> <sha>
    sed -e "s|__VERSION__|$2|g" -e "s|__SHA256__|$3|g" \
        -e "s|__BASE_URL__|http://127.0.0.1:18100|g" \
        -e "s|__CONSOLE_ORIGIN__|http://127.0.0.1:7736|g" \
        "$ROOT/scripts/deploy-console.cmd.template" > "$1"
}

FAKE_SHA="$(sha256sum "$EXE" | cut -d' ' -f1)"
render_deploy "$PAGE_WORK/no-page.cmd" 2.0.99 "$FAKE_SHA"
cp "$PAGE_WORK/no-page.cmd" "$PAGE_WORK/page.cmd"

PAGE_META="$(python3 "$PAGE_HELPER" --exe "$EXE" --page-dir "$PAGE_WORK/dist" --icon "$PAGE_WORK/icon.png" \
    --out "$PAGE_WORK/mirror" --version 2.0.99 --cmd "$PAGE_WORK/page.cmd" \
    --base-url http://127.0.0.1:18100 --console-origin http://127.0.0.1:7736 2>"$PAGE_WORK/helper.err")" ||
    fail "the page staging helper refused a matching page and exe: $(cat "$PAGE_WORK/helper.err")"
grep -q '^PAGE_ZIP=console-page-2.0.99.zip$' <<<"$PAGE_META" || fail "the helper did not report the page zip: $PAGE_META"
grep -q '^PAGE_MANIFEST_SHA256=[0-9a-f]\{64\}$' <<<"$PAGE_META" || fail "the helper did not report a manifest hash: $PAGE_META"
grep -q '^PAGE_PS1_SHA256=[0-9a-f]\{64\}$' <<<"$PAGE_META" || fail "the helper did not report a PowerShell hash: $PAGE_META"

cat >"$PAGE_WORK/assert.py" <<'PY'
import hashlib, json, pathlib, sys, zipfile

work = pathlib.Path(sys.argv[1])
exe = pathlib.Path(sys.argv[2])
mirror = work / "mirror"


def sha(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


manifest = json.loads((mirror / "deploy-console-2.0.99.manifest.json").read_text())
assert manifest["exe"]["sha256"] == sha(exe), "the manifest does not carry the exe hash"
assert manifest["page"]["files"]["index.html"] == sha(work / "dist" / "index.html")
assert manifest["page"]["files"]["icon.png"] == sha(work / "icon.png")

archive = zipfile.ZipFile(mirror / manifest["page"]["zip"])
assert sorted(archive.namelist()) == ["icon.png", "index.html"], archive.namelist()
assert archive.read("index.html") == (work / "dist" / "index.html").read_bytes()
assert archive.read("icon.png") == (work / "icon.png").read_bytes()

ps1 = (mirror / "deploy-console-page-2.0.99.ps1").read_text()
for token in ("__VERSION__", "__MANIFEST_SHA256__", "__ZIP_SHA256__", "__EXE_SHA256__", "__CONSOLE_DATA__"):
    assert token not in ps1, token
assert "$Version = '2.0.99'" in ps1
for guard in ("icacls", "Move-Item", "Save-Record", "AreAccessRulesProtected", "planned"):
    assert guard in ps1, guard

planned = json.loads((mirror / "planned-deploy-2.0.99.json").read_text())
assert planned["planned"] is True and planned["exe_sha256"] == sha(exe)

base = (work / "no-page.cmd").read_text()
cmd = (work / "page.cmd").read_text()
for marker in ("PAGE_PS1", "PLANNED DEPLOY RECORD", "PAGE DIRECTORY", ":pagefail"):
    assert marker in cmd, marker
for marker in ("PAGE_PS1", "PAGE DIRECTORY", "pagefail"):
    assert marker not in base, marker
assert cmd.index("PLANNED DEPLOY RECORD") < cmd.index("echo === STOP ===")
assert cmd.index("echo === HEALTH ===") < cmd.index("echo === PAGE DIRECTORY ===")


def subsequence(small, big):
    it = iter(big)
    return all(any(item == candidate for candidate in it) for item in small)


assert subsequence(base.splitlines(), cmd.splitlines()), "the page steps changed the binary deploy"
PY
python3 "$PAGE_WORK/assert.py" "$PAGE_WORK" "$EXE" || fail "the staged page artifacts do not match the manifest"

# Determinism: the same page and exe stage to the same bytes.
python3 "$PAGE_HELPER" --exe "$EXE" --page-dir "$PAGE_WORK/dist" --icon "$PAGE_WORK/icon.png" \
    --out "$PAGE_WORK/mirror2" --version 2.0.99 >/dev/null 2>&1 || fail "the second page staging failed"
cmp "$PAGE_WORK/mirror/console-page-2.0.99.zip" "$PAGE_WORK/mirror2/console-page-2.0.99.zip" ||
    fail "the page bundle is not deterministic"
cmp "$PAGE_WORK/mirror/deploy-console-2.0.99.manifest.json" "$PAGE_WORK/mirror2/deploy-console-2.0.99.manifest.json" ||
    fail "the page manifest is not deterministic"

# G1 refuses a page that is not the one embedded in the binary.
set +e
python3 "$PAGE_HELPER" --exe "$PAGE_WORK/stale-console-2.0.99.exe" --page-dir "$PAGE_WORK/dist" \
    --icon "$PAGE_WORK/icon.png" --out "$PAGE_WORK/mirror-bad" --version 2.0.99 \
    >/dev/null 2>"$PAGE_WORK/mismatch.err"
MISMATCH_STATUS=$?
set -e
[ "$MISMATCH_STATUS" -eq 2 ] || fail "a page from another build exited $MISMATCH_STATUS, not 2"
grep -q "different builds" "$PAGE_WORK/mismatch.err" || fail "the lockstep mismatch was not named: $(cat "$PAGE_WORK/mismatch.err")"
[ ! -f "$PAGE_WORK/mirror-bad/deploy-console-2.0.99.manifest.json" ] || fail "a mismatched page was staged anyway"

# A page directory without index.html is refused by name.
mkdir -p "$PAGE_WORK/empty-dist" "$PAGE_WORK/mirror-missing"
set +e
python3 "$PAGE_HELPER" --exe "$EXE" --page-dir "$PAGE_WORK/empty-dist" --icon "$PAGE_WORK/icon.png" \
    --out "$PAGE_WORK/mirror-missing" --version 2.0.99 >/dev/null 2>"$PAGE_WORK/missing.err"
MISSING_STATUS=$?
set -e
[ "$MISSING_STATUS" -eq 2 ] || fail "a page directory without index.html exited $MISSING_STATUS, not 2"
grep -q "no index.html" "$PAGE_WORK/missing.err" || fail "the missing page was not named: $(cat "$PAGE_WORK/missing.err")"

# An already-annotated deploy cmd is refused instead of being annotated twice.
set +e
python3 "$PAGE_HELPER" --exe "$EXE" --page-dir "$PAGE_WORK/dist" --icon "$PAGE_WORK/icon.png" \
    --out "$PAGE_WORK/mirror" --version 2.0.99 --cmd "$PAGE_WORK/page.cmd" \
    >/dev/null 2>"$PAGE_WORK/double.err"
DOUBLE_STATUS=$?
set -e
[ "$DOUBLE_STATUS" -eq 2 ] || fail "annotating the deploy cmd twice exited $DOUBLE_STATUS, not 2"
grep -q "already carries the page deploy steps" "$PAGE_WORK/double.err" ||
    fail "the double annotation was not named: $(cat "$PAGE_WORK/double.err")"

# ── 5. THE STAGE SCRIPT: THE NO-PAGE CMD IS BYTE-IDENTICAL, --page-dir IS WIRED ───────────────
FAKE="$WORK/fake-repo"
mkdir -p "$FAKE/scripts" "$FAKE/device/console-page/web/dist" "$FAKE/device/console-page/assets" "$FAKE/bin" \
    "$WORK/mirror-a" "$WORK/mirror-b" "$WORK/mirror-c"
cp "$ROOT/scripts/stage-console-deploy.bash" "$ROOT/scripts/build-web.sh" \
    "$ROOT/scripts/real-device-check.ps1" "$ROOT/scripts/deploy-console.cmd.template" \
    "$ROOT/scripts/stage-console-page-dir.py" "$ROOT/scripts/deploy-console-page.ps1.template" "$FAKE/scripts/"
cp "$ROOT/device/console-page/web/dist/index.html" "$FAKE/device/console-page/web/dist/"
cp "$ROOT/device/console-page/assets/icon.png" "$FAKE/device/console-page/assets/"
cat >"$FAKE/bin/cargo" <<'SH'
#!/usr/bin/env bash
# A stand-in for the two cargo calls this tree makes. `cargo xwin build` writes the console exe the
# stage script expects, with the page embedded like include_str! does; FAKE_STALE_PAGE embeds a page
# from another build. `cargo run ... -p summrise-xtask -- console-logic` and
# `... -- payload-contract --check` are the page-vs-source and payload-contract gates build-web.sh
# --check runs: the real xtask byte-checks the wasm logic and the generated contract, which cannot
# run in a fake tree with no wasm toolchain, so this branch asserts what it can (the expected
# manifest and subcommand, --check for payload-contract, and a committed page for console-logic)
# instead of silently accepting any invocation.
if [ "${1:-}" = run ]; then
    manifest="" subcommand="" check=0
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --manifest-path) manifest="$2"; shift 2 ;;
            console-logic) subcommand=console-logic; shift ;;
            payload-contract) subcommand=payload-contract; shift ;;
            --check) check=1; shift ;;
            *) shift ;;
        esac
    done
    fake_root="$(cd "$(dirname "$0")/.." && pwd)"
    [ "$manifest" = "$fake_root/device/Cargo.toml" ] ||
        { echo "fake cargo run: unexpected manifest path: $manifest" >&2; exit 1; }
    case "$subcommand" in
        console-logic) ;;
        payload-contract)
            [ "$check" = 1 ] ||
                { echo "fake cargo run: payload-contract must carry --check" >&2; exit 1; }
            exit 0
            ;;
        *) echo "fake cargo run: unsupported xtask subcommand" >&2; exit 1 ;;
    esac
    page="${manifest%/device/Cargo.toml}/device/console-page/web/dist/index.html"
    [ -f "$page" ] || { echo "console-logic: cannot read the committed page" >&2; exit 1; }
    exit 0
fi
target=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --target) target="$2"; shift 2 ;;
        *) shift ;;
    esac
done
[ -n "$target" ] || exit 1
mkdir -p "device/target/$target/release"
{
    printf 'MZ fake console %s\n' "${SUMMRISE_BUILD_VERSION:-0.0.0}"
    if [ "${FAKE_STALE_PAGE:-0}" = 1 ]; then printf 'OLD-PAGE'; else cat device/console-page/web/dist/index.html; fi
    cat device/console-page/assets/icon.png
} > "device/target/$target/release/summrise-console.exe"
SH
cat >"$FAKE/bin/cargo-xwin" <<'SH'
#!/usr/bin/env bash
exit 0
SH
cat >"$FAKE/bin/npm" <<'SH'
#!/usr/bin/env bash
exit 0
SH
cat >"$FAKE/bin/node" <<'SH'
#!/usr/bin/env bash
exit 0
SH
chmod +x "$FAKE/bin/cargo" "$FAKE/bin/cargo-xwin" "$FAKE/bin/npm" "$FAKE/bin/node"
printf 'device/target/\n' >"$FAKE/.gitignore"
git -C "$FAKE" init -q
git -C "$FAKE" add -A
git -C "$FAKE" -c user.email=test@example.invalid -c user.name=test commit -qm "fake staging repo"

run_stage() { # run_stage <mirror> [extra args...]
    local mirror="$1"
    shift
    PATH="$FAKE/bin:$PATH" bash "$FAKE/scripts/stage-console-deploy.bash" 2.0.99 \
        --mirror-dir "$mirror" --console-origin http://127.0.0.1:7736 \
        --base-url http://127.0.0.1:18100 "$@"
}

run_stage "$WORK/mirror-a" >"$WORK/stage-a.out" 2>&1 || fail "the no-page staging failed: $(cat "$WORK/stage-a.out")"
EXE_SHA="$(sha256sum "$FAKE/device/target/x86_64-pc-windows-msvc/release/summrise-console.exe" | cut -d' ' -f1)"
render_deploy "$WORK/expected-no-page.cmd" 2.0.99 "$EXE_SHA"
cmp "$WORK/expected-no-page.cmd" "$WORK/mirror-a/deploy-console-2.0.99.cmd" ||
    fail "the no-page deploy cmd is not byte-identical to the template render"
[ ! -e "$WORK/mirror-a/console-page-2.0.99.zip" ] || fail "the no-page staging published a page bundle"

run_stage "$WORK/mirror-b" --page-dir device/console-page/web/dist >"$WORK/stage-b.out" 2>&1 ||
    fail "the page-dir staging failed: $(cat "$WORK/stage-b.out")"
for artifact in console-page-2.0.99.zip deploy-console-2.0.99.manifest.json \
    deploy-console-page-2.0.99.ps1 planned-deploy-2.0.99.json; do
    [ -f "$WORK/mirror-b/$artifact" ] || fail "the page-dir staging did not publish $artifact"
done
STOP_LINE="$(grep -n 'echo === STOP ===' "$WORK/mirror-b/deploy-console-2.0.99.cmd" | cut -d: -f1)"
PLAN_LINE="$(grep -n 'PLANNED DEPLOY RECORD' "$WORK/mirror-b/deploy-console-2.0.99.cmd" | cut -d: -f1)"
HEALTH_LINE="$(grep -n 'echo === HEALTH ===' "$WORK/mirror-b/deploy-console-2.0.99.cmd" | cut -d: -f1)"
PAGE_LINE="$(grep -n 'echo === PAGE DIRECTORY ===' "$WORK/mirror-b/deploy-console-2.0.99.cmd" | cut -d: -f1)"
[ -n "$STOP_LINE" ] && [ -n "$PLAN_LINE" ] && [ -n "$HEALTH_LINE" ] && [ -n "$PAGE_LINE" ] ||
    fail "the page-dir deploy cmd is missing a page, planned-record or health step"
[ "$PLAN_LINE" -lt "$STOP_LINE" ] || fail "the planned-deploy record is written after the restart"
[ "$HEALTH_LINE" -lt "$PAGE_LINE" ] || fail "the page swap runs before the binary's health check"

export FAKE_STALE_PAGE=1
set +e
run_stage "$WORK/mirror-c" --page-dir device/console-page/web/dist >"$WORK/stage-c.out" 2>&1
STALE_STATUS=$?
set -e
unset FAKE_STALE_PAGE
[ "$STALE_STATUS" -ne 0 ] || fail "a stale page was staged with the binary"
grep -q "different builds" "$WORK/stage-c.out" || fail "the stale page was not named: $(cat "$WORK/stage-c.out")"
[ ! -f "$WORK/mirror-c/deploy-console-2.0.99.cmd" ] || fail "a deploy cmd was published for a mismatched page"

# A bad --page-dir is refused before the build, not after it.
mkdir -p "$WORK/mirror-d"
set +e
run_stage "$WORK/mirror-d" --page-dir "$WORK/no-such-page" >"$WORK/stage-d.out" 2>&1
BAD_DIR_STATUS=$?
set -e
[ "$BAD_DIR_STATUS" -eq 2 ] || fail "a missing --page-dir exited $BAD_DIR_STATUS, not 2"
grep -q "not a directory" "$WORK/stage-d.out" || fail "the missing page dir was not named: $(cat "$WORK/stage-d.out")"

echo "CONSOLE_DEPLOY_PREFLIGHT_TEST_OK"
