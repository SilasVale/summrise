#!/usr/bin/env bash
# The Linux console staging is a set of scripts that run on a host this gate cannot reach, so the
# gate proves the parts that are decidable here: the page/exe lockstep (G1), the deterministic
# bundle and manifest, the unit's syntax, the rendered installer's dry run against a loopback
# mirror, and the mirror proof's three comparisons against loopback stubs.
#
#   scripts/test-console-linux-preflight.sh
#
# No Rust build, no root, no systemd, no real console and no Linux host is touched.
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
ORIGIN_PIDS=()

cleanup() {
    for pid in "${ORIGIN_PIDS[@]}"; do
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
    rm -rf "$WORK"
}
trap cleanup EXIT

fail() {
    echo "console-linux-stage: $*" >&2
    exit 1
}

expect_contains() { # expect_contains <description> <text> <needle>
    case "$2" in
        *"$3"*) ;;
        *) fail "$1: expected '$3' in: $2" ;;
    esac
}

free_port() {
    python3 - <<'PY'
import socket
sock = socket.socket()
sock.bind(("127.0.0.1", 0))
print(sock.getsockname()[1])
sock.close()
PY
}

wait_port() { # wait_port <port>
    for _ in $(seq 1 100); do
        if (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; then
            return 0
        fi
        sleep 0.05
    done
    fail "nothing listening on 127.0.0.1:$1"
}

# ── 0. every script parses ─────────────────────────────────────────────────────────────────────
for script in scripts/stage-console-linux.bash scripts/mirror-proof-console.sh \
    scripts/deploy-console-linux.sh.template; do
    bash -n "$ROOT/$script" || fail "bash -n $script"
done
python3 "$ROOT/scripts/stage-console-linux.py" --help >/dev/null || fail "the staging helper does not start"

# ── fixtures: a page and a "binary" that embeds it ─────────────────────────────────────────────
page="$WORK/page"
mkdir -p "$page"
printf '<html><head><meta name="console-version" content="stamped at read time" /></head><body>mirror fixture</body></html>' >"$page/index.html"
printf 'icon fixture bytes' >"$page/icon.png"
make_exe() { # make_exe <out> <version> <page-dir>
    {
        printf '\177ELF fake console\n'
        printf 'version=%s\n' "$2"
        cat "$3/index.html" "$3/icon.png"
    } >"$1"
    chmod +x "$1"
}
exe="$WORK/summrise-console"
make_exe "$exe" 9.9.9 "$page"
other_page="$WORK/other-page"
mkdir -p "$other_page"
printf '<html>a different build</html>' >"$other_page/index.html"
printf 'a different icon' >"$other_page/icon.png"
other_exe="$WORK/other-console"
make_exe "$other_exe" 9.9.9 "$other_page"

stage() { # stage <mirror-dir> [extra args...]
    local mirror=$1
    shift
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --page-dir "$page" \
        --icon "$page/icon.png" --mirror-dir "$mirror" --base-url http://127.0.0.1:1 \
        --install-dir "$WORK/opt" --data-dir "$WORK/var" --port 17736 "$@"
}

run_expect_fail() { # run_expect_fail <description> <needle> <command...>
    local description=$1 needle=$2
    shift 2
    local output status
    set +e
    output=$("$@" 2>&1)
    status=$?
    set -e
    [ "$status" -ne 0 ] || fail "$description: expected a refusal, got exit 0: $output"
    expect_contains "$description" "$output" "$needle"
}

# ── 1. argument and input refusals ─────────────────────────────────────────────────────────────
mkdir -p "$WORK/mirror"
run_expect_fail "a bad version is refused" "digits and dots" \
    "$ROOT/scripts/stage-console-linux.bash" 1.2.x --mirror-dir "$WORK/mirror"
run_expect_fail "the live port is refused" "live Windows console's port" \
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --mirror-dir "$WORK/mirror" --port 7736
run_expect_fail "a missing mirror dir is refused" "mirror dir does not exist" \
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --mirror-dir "$WORK/nope"
run_expect_fail "a missing page is refused" "no page at" \
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --page-dir "$WORK/no-page" --mirror-dir "$WORK/mirror"
wrong_version_exe="$WORK/wrong-version"
make_exe "$wrong_version_exe" 9.9.8 "$page"
run_expect_fail "a binary without the version string is refused" "does not contain the string 9.9.9" \
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$wrong_version_exe" --page-dir "$page" \
    --icon "$page/icon.png" --mirror-dir "$WORK/mirror"
run_expect_fail "a page the binary does not embed is refused" "not embedded" \
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$other_exe" --page-dir "$page" \
    --icon "$page/icon.png" --mirror-dir "$WORK/mirror"

# --check validates and writes nothing.
plan=$("$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --page-dir "$page" \
    --icon "$page/icon.png" --mirror-dir "$WORK/mirror" --check)
expect_contains "--check prints its plan" "$plan" "nothing was written (--check)"
[ -z "$(ls -A "$WORK/mirror")" ] || fail "--check wrote into the mirror: $(ls -A "$WORK/mirror")"

# ── 2. the happy path: G1 manifest, deterministic bundle, unit, installer ─────────────────────
mirror="$WORK/mirror"
stage "$mirror"
for name in summrise-console-9.9.9 console-page-9.9.9.tar.gz deploy-console-9.9.9.manifest.json \
    summrise-console-staging.service deploy-console-linux-9.9.9.sh mirror-proof-console.sh planned-deploy-9.9.9.json; do
    [ -f "$mirror/$name" ] || fail "the staging did not publish $name"
done
python3 - "$mirror" "$exe" "$page" <<'PY' || fail "the manifest does not name the staged bytes"
import hashlib
import json
import sys
from pathlib import Path

mirror, exe, page = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
manifest = json.loads((mirror / "deploy-console-9.9.9.manifest.json").read_text())
assert manifest["version"] == "9.9.9", manifest
assert manifest["platform"] == "linux", manifest
assert manifest["exe"]["sha256"] == hashlib.sha256(exe.read_bytes()).hexdigest(), manifest
for name in ("index.html", "icon.png"):
    want = hashlib.sha256((page / name).read_bytes()).hexdigest()
    assert manifest["page"][name]["sha256"] == want, (name, manifest)
PY
unit="$mirror/summrise-console-staging.service"
grep -q "^Environment=SUMMRISE_CONSOLE_PAGE_DIR=$WORK/var/page$" "$unit" || fail "the unit does not set the page dir"
grep -q -- "--port 17736" "$unit" || fail "the unit does not carry the spare port"
grep -q "^User=summrise$" "$unit" || fail "the unit does not carry the default service user"
grep -q -- "--bind 127.0.0.1" "$unit" || fail "the unit does not bind loopback"
deploy="$mirror/deploy-console-linux-9.9.9.sh"
bash -n "$deploy" || fail "the rendered installer does not parse"
if grep -q '__[A-Z0-9_]*__' "$deploy"; then
    fail "the rendered installer has a leftover placeholder: $(grep -o '__[A-Z0-9_]*__' "$deploy" | sort -u | tr '\n' ' ')"
fi
grep -q "SummriseConsole" "$deploy" || fail "the installer does not state what it leaves untouched"
python3 - "$mirror/planned-deploy-9.9.9.json" <<'PY' || fail "the planned record is not the G4 shape"
import json
import sys
record = json.load(open(sys.argv[1]))
assert record["mode"] == "staging", record
assert record["unit"] == "summrise-console-staging.service", record
assert record["port"] == 17736, record
assert "Windows console is not restarted" in record["expected_restart"], record
assert "untouched" in record["rollback"]["windows_console"], record
PY

# Determinism: the same inputs staged elsewhere give the same bundle and manifest bytes.
mirror2="$WORK/mirror2"
mkdir -p "$mirror2"
stage "$mirror2"
for name in console-page-9.9.9.tar.gz deploy-console-9.9.9.manifest.json; do
    cmp -s "$mirror/$name" "$mirror2/$name" || fail "$name is not deterministic"
done

# ── 3. the staging unit is a valid systemd unit ───────────────────────────────────────────────
if command -v systemd-analyze >/dev/null 2>&1; then
    verify="$WORK/verify"
    mkdir -p "$verify/install" "$verify/data" "$verify/mirror"
    cp "$exe" "$verify/install/summrise-console"
    chmod +x "$verify/install/summrise-console"
    "$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --page-dir "$page" \
        --icon "$page/icon.png" --mirror-dir "$verify/mirror" --base-url http://127.0.0.1:1 \
        --install-dir "$verify/install" --data-dir "$verify/data" --service-user "$(id -un)" \
        --port 17736 >/dev/null
    systemd-analyze verify "$verify/mirror/summrise-console-staging.service" || fail "systemd-analyze verify"
else
    echo "console-linux-stage: systemd-analyze not installed; unit syntax is unverified here" >&2
fi

# ── 4. the rendered installer's dry run against a loopback mirror ────────────────────────────
mirror3="$WORK/mirror3"
mkdir -p "$mirror3" "$WORK/opt3" "$WORK/var3"
: >"$WORK/var3/operator.token"
: >"$WORK/var3/grant.seed"
port="$(free_port)"
"$ROOT/scripts/stage-console-linux.bash" 9.9.9 --binary "$exe" --page-dir "$page" \
    --icon "$page/icon.png" --mirror-dir "$mirror3" --base-url "http://127.0.0.1:$port" \
    --install-dir "$WORK/opt3" --data-dir "$WORK/var3" --port 17736 >/dev/null
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$mirror3" >/dev/null 2>&1 &
ORIGIN_PIDS+=($!)
wait_port "$port"
dry=$("$mirror3/deploy-console-linux-9.9.9.sh" --dry-run 2>&1)
expect_contains "the dry run claims nothing was changed" "$dry" "DRY_RUN_OK 9.9.9"
expect_contains "the dry run would restart the staging unit" "$dry" "systemctl restart summrise-console-staging.service"
[ ! -e "$WORK/opt3/summrise-console" ] || fail "the dry run installed the binary"
[ ! -e "$WORK/var3/page" ] || fail "the dry run created the page directory"
# A tampered artifact is refused before any change is planned.
cp "$mirror3/summrise-console-9.9.9" "$WORK/tampered"
printf 'tampered' >>"$mirror3/summrise-console-9.9.9"
set +e
tampered=$("$mirror3/deploy-console-linux-9.9.9.sh" --dry-run 2>&1)
tampered_status=$?
set -e
[ "$tampered_status" -ne 0 ] || fail "a tampered binary was not refused"
expect_contains "the tampered binary is named" "$tampered" "digest mismatch"
cp "$WORK/tampered" "$mirror3/summrise-console-9.9.9"

# ── 5. the mirror proof: three comparisons against loopback stubs ────────────────────────────
cat >"$WORK/fake-origin.py" <<'PY'
import http.server
import os
import sys


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self, code, body):
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/health":
            self.answer(int(os.environ.get("FAKE_HEALTH_STATUS", "200")), os.environ["FAKE_HEALTH"].encode())
        elif self.path == "/":
            self.answer(200, os.environ["FAKE_PAGE"].encode())
        else:
            self.answer(404, b"{}")

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        self.rfile.read(length)
        self.answer(int(os.environ["FAKE_MCP_STATUS"]), os.environ["FAKE_MCP_BODY"].encode())


http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
PY
start_origin() { # start_origin <health-json> <page> <mcp-status> <mcp-body> -> prints the port
    local port
    port="$(free_port)"
    FAKE_HEALTH="$1" FAKE_PAGE="$2" FAKE_MCP_STATUS="$3" FAKE_MCP_BODY="$4" \
        python3 "$WORK/fake-origin.py" "$port" >/dev/null 2>&1 &
    ORIGIN_PIDS+=($!)
    wait_port "$port"
    printf '%s' "$port"
}
HEALTH_A='{"status":"ok","version":"2.0.48","devices":3,"online":2}'
HEALTH_B='{"status":"ok","version":"2.0.49","devices":0,"online":0}'
PAGE_A='<html><meta name="console-version" content="2.0.48" /><meta name="ops-stream" content="off" />mirror</html>'
PAGE_B='<html><meta name="console-version" content="2.0.49" />stale</html>'
MCP_A='{"error":"unauthorized"}'
MCP_B='{"error":"different"}'

proof() { # proof <live-port> <mirror-port> <out> - returns the exit status
    set +e
    "$ROOT/scripts/mirror-proof-console.sh" --live-origin "http://127.0.0.1:$1" \
        --mirror-origin "http://127.0.0.1:$2" --out "$3" >"$WORK/proof.log" 2>&1
    local status=$?
    set -e
    return "$status"
}

live="$(start_origin "$HEALTH_A" "$PAGE_A" 401 "$MCP_A")"
mirror="$(start_origin "$HEALTH_A" "$PAGE_A" 401 "$MCP_A")"
proof "$live" "$mirror" "$WORK/ok.jsonl" || fail "identical origins failed the proof: $(cat "$WORK/proof.log")"
grep -q '"check": "summary", "failed": \[\], "live_origin"' "$WORK/ok.jsonl" || fail "the summary is not ok: $(cat "$WORK/ok.jsonl")"
grep -q 'MIRROR_PROOF_OK' "$WORK/proof.log" || fail "the proof did not print MIRROR_PROOF_OK"

mirror_page="$(start_origin "$HEALTH_A" "$PAGE_B" 401 "$MCP_A")"
proof "$live" "$mirror_page" "$WORK/page.jsonl" && fail "a differing page passed the proof"
grep -q '"check": "page", "live":.*"ok": false' "$WORK/page.jsonl" || fail "the page difference is not recorded: $(cat "$WORK/page.jsonl")"

mirror_health="$(start_origin "$HEALTH_B" "$PAGE_A" 401 "$MCP_A")"
proof "$live" "$mirror_health" "$WORK/health.jsonl" && fail "a differing health version passed the proof"
grep -q '"check": "health", "live":.*"ok": false' "$WORK/health.jsonl" || fail "the health difference is not recorded: $(cat "$WORK/health.jsonl")"

mirror_mcp="$(start_origin "$HEALTH_A" "$PAGE_A" 500 "$MCP_B")"
proof "$live" "$mirror_mcp" "$WORK/mcp.jsonl" && fail "a differing MCP door passed the proof"
grep -q '"check": "mcp", "live":.*"ok": false' "$WORK/mcp.jsonl" || fail "the MCP difference is not recorded: $(cat "$WORK/mcp.jsonl")"

check=$("$ROOT/scripts/mirror-proof-console.sh" --check)
expect_contains "--check prints its plan" "$check" "nothing was requested (--check)"

echo "CONSOLE_LINUX_STAGE_TEST_OK"
