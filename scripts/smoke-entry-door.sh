#!/usr/bin/env bash
# scripts/smoke-entry-door.sh — the product loop through the HUB ENTRY and the local entry.
#
# ONE `summrise-device` process, no `summrise-console` binary, no TLS. The process is a **hub**
# (`<data>/role.json` `"role":"hub"`): its loopback local entry still serves the device's own
# API, local page, MCP server, audit and record — the legs the retired `smoke-local.sh` proved for
# a node — and the hub entry (plain loopback HTTP behind the deployment's TLS reverse proxy) serves the
# embedded page and brand assets, `/health`, `/session`, the signed `/entry/identity` document,
# the entry-local sign-in routes, the in-process control mount, the S3b `/events` feed and the S4
# hub MCP doors. No console process exists and none is needed: the entry serves the page itself.
#
# The fixture is `scripts/hub-entry-fixture.sh`: a throwaway data dir with `role.json`, a hub
# identity, an epoch-1 subkey seed + root-signed certificate (the PUBLIC test root `[0x31;32]`,
# public key `48075a…15dd`, the `SUMMRISE_CONSOLE_GRANT_KEY` pin this script compiles into the
# binary), and a fresh control store bound by the documented `--designate-hub` one-shot. The
# assertions below are real signatures and closed door shapes, never mocks.
#
# Boundary, stated precisely: a full browser session needs the `/auth` identity exchange, which
# is not wired on this tree (C5c-1/2: `LocalControlPlane` answers unavailable), so this smoke
# does not claim an authenticated console session. What it proves is the sign-in and origin gate
# itself: `/auth` refuses malformed bodies and foreign origins, `/session` is signed out,
# `/logout` clears the cookies, control rows and `/events` refuse a missing assertion cookie, a
# same-origin POST with a bad cookie is an auth refusal, and a foreign origin is refused before
# any verification. The page-credential and bearer MCP flows that need a principal or a token
# are proved end-to-end in `scripts/smoke-enroll-hub.sh` (real hub + mesh + enrolled node) and in
# the O23 Rust suite (`device/device/tests/mcp_hub.rs`). The browser call door `/entry/mcp` is
# armed only with BOTH a pinned root key and a mesh broker; this fixture has the pin but no
# broker, so the closed `404 entry_route_unknown` pin below is for THIS configuration and must be
# re-pinned, never widened, if the smoke ever configures a broker.
#
# Usage:
#   bash scripts/smoke-entry-door.sh
#
# Environment:
#   CARGO            the cargo binary (default /home/zss/.cargo/bin/cargo, then PATH)
#   SMOKE_KEEP       1 keeps the temp directories even on success
#   SMOKE_NO_BUILD   1 smokes the binary already present (it must carry the fixture root pin)
#
# A dedicated `CARGO_TARGET_DIR` is recommended: the fixture root pin is a compile-time input.
# Exits 0 and prints `SMOKE OK` only when every assertion passed. On the first failure it prints
# the failing request/response (or path), the reason, and keeps the temp directory as evidence.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_CWD="$ROOT"
if [ "${CARGO_TARGET_DIR+x}" != x ]; then
    TARGET_DIR="$ROOT/device/target"
else
    case "$CARGO_TARGET_DIR" in
        '') printf '%s\n' 'CARGO_TARGET_DIR must not be empty (Cargo rejects an empty target directory)' >&2; exit 1 ;;
        /*) TARGET_DIR="$CARGO_TARGET_DIR" ;;
        *) TARGET_DIR="$BUILD_CWD/$CARGO_TARGET_DIR" ;;
    esac
fi
DEVICE_BIN="$TARGET_DIR/debug/summrise-device"
CARGO_BIN="${CARGO:-/home/zss/.cargo/bin/cargo}"

DEVICE_DIR=""
DEVICE_PID=""
HTTP_DIR=""
LAST_URL=""
LAST_STATUS=""
LAST_BODY=""
LAST_HDR=""
DEVICE_LOG=""
ENTRY_PORT=""
DEVICE_PORT=""
ROOT_PUB=""
HUB_ID=""

pass() {
    printf 'PASS %s\n' "$*"
}

# A failure body must not become a credential leak: the bootstrap/install token and a bearer are
# secret-shaped values. Redact 64-hex runs and the known token before any body or log is printed.
redact() {
    local text
    text="$(cat)"
    text="$(printf '%s' "$text" | LC_ALL=C sed -E 's/[0-9a-f]{64}/***REDACTED***/g')"
    if [ -n "${TOKEN:-}" ]; then
        text="${text//$TOKEN/***REDACTED***}"
    fi
    if [ -n "${MCP_TOKEN:-}" ]; then
        text="${text//$MCP_TOKEN/***REDACTED***}"
    fi
    printf '%s' "$text"
}

fail() {
    printf 'FAIL %s\n' "$*" >&2
    if [ -n "$LAST_URL" ]; then
        printf '  request: %s\n' "$LAST_URL" >&2
        printf '  status:  %s\n' "${LAST_STATUS:-<no response>}" >&2
        if [ -n "$LAST_HDR" ] && [ -f "$LAST_HDR" ]; then
            printf '  headers: %s\n' "$LAST_HDR" >&2
            sed 's/^/    /' "$LAST_HDR" >&2 || true
        fi
        if [ -n "$LAST_BODY" ] && [ -f "$LAST_BODY" ]; then
            printf '  body (%s):\n' "$LAST_BODY" >&2
            head -c 4000 "$LAST_BODY" | redact | sed 's/^/    /' >&2 || true
            printf '\n' >&2
        fi
    fi
    local log
    for log in "$DEVICE_LOG"; do
        if [ -n "$log" ] && [ -f "$log" ]; then
            printf '  log (%s, tail):\n' "$log" >&2
            tail -n 40 "$log" | redact | sed 's/^/    /' >&2 || true
        fi
    done
    exit 1
}

cleanup() {
    local code=$?
    trap - EXIT
    set +e

    if [ -n "$DEVICE_PID" ]; then
        kill "$DEVICE_PID" 2>/dev/null
    fi
    local deadline=$((SECONDS + 5))
    while [ "$SECONDS" -lt "$deadline" ]; do
        local alive=0
        if [ -n "$DEVICE_PID" ] && kill -0 "$DEVICE_PID" 2>/dev/null; then
            alive=1
        fi
        [ "$alive" -eq 0 ] && break
        sleep 0.1
    done
    if [ -n "$DEVICE_PID" ]; then
        kill -9 "$DEVICE_PID" 2>/dev/null
    fi
    wait 2>/dev/null

    if [ "$code" -ne 0 ] || [ "${SMOKE_KEEP:-0}" = "1" ]; then
        printf 'smoke: kept evidence:\n' >&2
        [ -n "$DEVICE_DIR" ] && printf '  device dir:  %s\n' "$DEVICE_DIR" >&2
    else
        [ -n "$DEVICE_DIR" ] && rm -rf "$DEVICE_DIR"
    fi
    exit "$code"
}
trap cleanup EXIT

process_alive() {
    local pid="$1"
    kill -0 "$pid" 2>/dev/null || return 1
    local state
    state="$(ps -o stat= -p "$pid" 2>/dev/null)" || return 1
    case "$state" in
        Z*) return 1 ;;
    esac
    return 0
}

# One HTTP exchange. Every body and header set is kept under $HTTP_DIR/<label>.* so a failure can
# point at the exact response instead of a summary.
request() {
    local label="$1" method="$2" url="$3" data="${4:-}"
    shift 4
    LAST_URL="$url"
    LAST_STATUS=""
    LAST_BODY="$HTTP_DIR/$label.body"
    LAST_HDR="$HTTP_DIR/$label.hdr"
    local args=(-sS --max-time 15 -X "$method" -o "$LAST_BODY" -D "$LAST_HDR" -w '%{http_code}')
    if [ -n "$data" ]; then
        args+=(--data-binary "$data")
    fi
    args+=("$@")
    LAST_STATUS="$(curl "${args[@]}" "$url" 2>"$HTTP_DIR/$label.curl.err")" || LAST_STATUS=000
    printf '%s\n' "$LAST_STATUS" >"$HTTP_DIR/$label.status"
}

assert_status() {
    local expected="$1" what="$2"
    if [ "$LAST_STATUS" != "$expected" ]; then
        fail "$what: expected HTTP $expected, got ${LAST_STATUS:-<none>}"
    fi
    pass "$what -> HTTP $expected"
}

wait_for_200() {
    local url="$1" label="$2" pid="$3" timeout="${4:-15}"
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if [ -n "$pid" ] && ! process_alive "$pid"; then
            fail "$label: the process exited before $url answered 200"
        fi
        request "$label" GET "$url" ""
        [ "$LAST_STATUS" = "200" ] && return 0
        sleep 0.2
    done
    return 1
}

# One plain-HTTP exchange against the hub entry. `--resolve` pins localhost to loopback so the
# request cannot leave the machine and the Host the door gates on is `localhost` exactly as a
# reverse proxy's would be; the entry itself never terminates TLS.
entry_request() {
    local label="$1" method="$2" url="$3" data="${4:-}"
    shift 4
    request "$label" "$method" "$url" "$data" \
        --resolve "localhost:$ENTRY_PORT:127.0.0.1" "$@"
}

wait_for_200_entry() {
    local url="$1" label="$2" timeout="${3:-15}"
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if [ -n "$DEVICE_PID" ] && ! process_alive "$DEVICE_PID"; then
            fail "$label: the device exited before $url answered 200"
        fi
        entry_request "$label" GET "$url" ""
        [ "$LAST_STATUS" = "200" ] && return 0
        sleep 0.2
    done
    return 1
}

# One JSON-RPC message from either a plain JSON body or an SSE body (the last non-empty data line).
jsonrpc_message() {
    python3 - "$1" <<'PY'
import json
import sys

raw = open(sys.argv[1], encoding="utf-8", errors="replace").read()
text = raw.strip()
if text.startswith("{"):
    data = text
else:
    values = [
        line[5:].strip()
        for line in raw.splitlines()
        if line.startswith("data:")
    ]
    values = [value for value in values if value]
    if not values:
        print("no JSON-RPC data line in the response", file=sys.stderr)
        raise SystemExit(2)
    data = values[-1]
try:
    message = json.loads(data)
except Exception as error:
    print(f"the JSON-RPC message is not JSON: {error}", file=sys.stderr)
    raise SystemExit(2)
print(json.dumps(message, separators=(",", ":")))
PY
}

# A closed entry error: status, a JSON error code, and optional extra fields.
assert_entry_error() {
    local expected_status="$1" expected_error="$2" what="$3"
    if [ "$LAST_STATUS" != "$expected_status" ]; then
        fail "$what: expected HTTP $expected_status, got ${LAST_STATUS:-<none>}"
    fi
    if ! CLOSED_ERROR="$(python3 - "$LAST_BODY" "$expected_status" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if not isinstance(document, dict):
    raise SystemExit(f"the refusal is not a JSON object: {document!r}")
if not isinstance(document.get("error"), str) or not document["error"]:
    raise SystemExit(f"the refusal carries no error code: {document}")
if not isinstance(document.get("status"), int) or document["status"] != int(sys.argv[2]):
    raise SystemExit(f"the refusal's status field disagrees: {document}")
print(document["error"])
PY
)"; then
    fail "$what did not answer the closed error shape"
fi
    if [ "$CLOSED_ERROR" != "$expected_error" ]; then
        fail "$what: expected error '$expected_error', got '$CLOSED_ERROR'"
    fi
    pass "$what -> HTTP $expected_status ($expected_error)"
}

for tool in curl python3 openssl; do
    command -v "$tool" >/dev/null 2>&1 || fail "missing required tool: $tool"
done
if [ -z "${SMOKE_NO_BUILD:-}" ] && [ ! -x "$CARGO_BIN" ]; then
    CARGO_BIN="$(command -v cargo 2>/dev/null || true)"
fi
if [ -z "${SMOKE_NO_BUILD:-}" ] && [ ! -x "$CARGO_BIN" ]; then
    fail "no cargo was found (set CARGO, or SMOKE_NO_BUILD=1 for a binary-only run)"
fi

DEVICE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/summrise-smoke-entry.XXXXXX")" || fail "mktemp -d failed"
DEVICE_DATA="$DEVICE_DIR/data"
DEVICE_INSTALL="$DEVICE_DIR/install"
HTTP_DIR="$DEVICE_DIR/http"
DEVICE_LOG="$DEVICE_DIR/device.log"
mkdir -p "$HTTP_DIR" || fail "cannot create temp directories"

# Two ports, held open together so they cannot collide, then released for the two listeners.
if ! read -r DEVICE_PORT ENTRY_PORT < <(python3 - <<'PY'
import socket

sockets = []
ports = []
for _ in range(2):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.bind(("127.0.0.1", 0))
    sockets.append(sock)
    ports.append(sock.getsockname()[1])
for sock in sockets:
    sock.close()
print(*ports)
PY
); then
    fail "could not find two free loopback ports"
fi
case "$DEVICE_PORT" in
    ''|*[!0-9]*) fail "bad device port: '$DEVICE_PORT'" ;;
esac
case "$ENTRY_PORT" in
    ''|*[!0-9]*) fail "bad entry port: '$ENTRY_PORT'" ;;
esac
[ "$DEVICE_PORT" != "$ENTRY_PORT" ] || fail "the two ports collided: $DEVICE_PORT"
echo "smoke: device port $DEVICE_PORT, entry port $ENTRY_PORT"

# --- the hub fixture: role.json, identity, epoch-1 subkey cert, control store -------------------
FIXTURE_OUT="$(bash "$ROOT/scripts/hub-entry-fixture.sh" init \
    --data "$DEVICE_DATA" --install "$DEVICE_INSTALL" \
    --entry-bind "127.0.0.1:$ENTRY_PORT" --allowed-host localhost)" \
    || fail "the hub entry fixture could not be written"
ROOT_PUB="$(printf '%s\n' "$FIXTURE_OUT" | sed -n 's/^root_public_key=//p')"
HUB_ID="$(printf '%s\n' "$FIXTURE_OUT" | sed -n 's/^hub_node_id=//p')"
[ -n "$ROOT_PUB" ] || fail "the fixture printed no root_public_key"
[ -n "$HUB_ID" ] || fail "the fixture printed no hub_node_id"
echo "smoke: device dir  $DEVICE_DIR"
echo "smoke: fixture root pin ${ROOT_PUB:0:12}…  hub $HUB_ID"

if [ -z "${SMOKE_NO_BUILD:-}" ]; then
    echo "smoke: building (incremental) with $CARGO_BIN (SUMMRISE_CONSOLE_GRANT_KEY=$ROOT_PUB)"
    export SUMMRISE_CONSOLE_GRANT_KEY="$ROOT_PUB"
    (cd "$ROOT" && "$CARGO_BIN" build --manifest-path device/Cargo.toml -p summrise-device) \
        || fail "cargo build failed"
fi
[ -x "$DEVICE_BIN" ] || fail "missing binary: $DEVICE_BIN"
# The hub's compiled root anchor must be the fixture root the subkey certificate chains to. Cargo
# tracks option_env! as a rebuild input; if an older binary still carries another pin (or the
# all-zero placeholder), rebuild once explicitly instead of failing with a chain error.
if ! grep -aqF "$ROOT_PUB" "$DEVICE_BIN"; then
    if [ -z "${SMOKE_NO_BUILD:-}" ] && [ -w "$ROOT/device/device/src/console.rs" ]; then
        touch "$ROOT/device/device/src/console.rs"
        (cd "$ROOT" && "$CARGO_BIN" build --manifest-path device/Cargo.toml -p summrise-device) \
            || fail "cargo build failed"
    fi
    grep -aqF "$ROOT_PUB" "$DEVICE_BIN" \
        || fail "the binary at $DEVICE_BIN was not built with the fixture root pin $ROOT_PUB (build with SUMMRISE_CONSOLE_GRANT_KEY=$ROOT_PUB)"
fi
pass "device binary carries the fixture root pin ($ROOT_PUB)"

# The documented hub-move one-shot: opens a fresh store in Designate mode, binds the workspace to
# this hub's node id, self-enrolls the hub row and prints the inventory. It never listens.
if ! "$DEVICE_BIN" --designate-hub --data "$DEVICE_DATA" \
    >"$DEVICE_DIR/designate.out" 2>"$DEVICE_DIR/designate.err"; then
    sed 's/^/  designate: /' "$DEVICE_DIR/designate.err" >&2 || true
    fail "--designate-hub refused the fixture hub"
fi
if ! DESIGNATE_SUMMARY="$(python3 - "$DEVICE_DIR/designate.out" "$HUB_ID" <<'PY'
import re
import sys

text = open(sys.argv[1], encoding="utf-8").read().strip()
hub_id = sys.argv[2]
pattern = re.compile(
    r"^hub designated: workspace=([0-9a-f]{32}) epoch=([0-9]+) hub=([0-9a-f]{64}) "
    r"binding=([a-z]+) devices=([0-9]+) tokens=([0-9]+)$"
)
match = pattern.match(text)
if not match:
    raise SystemExit(f"--designate-hub did not print the designated inventory: {text!r}")
workspace, epoch, hub, binding, devices, tokens = match.groups()
if hub != hub_id:
    raise SystemExit(f"--designate-hub bound hub {hub}, not the fixture identity {hub_id}")
if epoch != "1":
    raise SystemExit(f"--designate-hub left the fresh workspace at epoch {epoch}, not 1")
if binding != "written":
    raise SystemExit(f"--designate-hub did not write the binding: {text!r}")
if int(devices) != 1:
    raise SystemExit(f"--designate-hub self-enrolled {devices} devices, not the hub row alone")
if int(tokens) != 0:
    raise SystemExit(f"--designate-hub found {tokens} tokens on a fresh store")
print(f"workspace {workspace}, epoch {epoch}, hub {hub[:12]}…, devices {devices}")
PY
)"; then
    fail "--designate-hub did not bind the fresh control store"
fi
pass "--designate-hub bound the fresh store ($DESIGNATE_SUMMARY)"

# --- the hub process ---------------------------------------------------------------------------
# role.json names the hub role and the entry bind/allowed_hosts; no entry flag is passed. The
# loopback listener is the device's own port; the entry is the second listener.
"$DEVICE_BIN" --install "$DEVICE_INSTALL" --data "$DEVICE_DATA" --port "$DEVICE_PORT" \
    >"$DEVICE_LOG" 2>&1 &
DEVICE_PID=$!
DEVICE_BASE="http://127.0.0.1:$DEVICE_PORT"
ENTRY_BASE="http://localhost:$ENTRY_PORT"

if ! wait_for_200_entry "$ENTRY_BASE/health" entry-health 20; then
    fail "entry GET /health did not answer 200 within 20 s"
fi
ENTRY_HEALTH_BODY="$LAST_BODY"
pass "entry GET /health -> HTTP 200"

# --- the loopback local entry: the device is a hub, and its local surface is unchanged --------
if ! wait_for_200 "$DEVICE_BASE/api/health" device-health "$DEVICE_PID" 15; then
    fail "device GET /api/health did not answer 200 within 15 s"
fi
HEALTH_BODY="$LAST_BODY"
pass "device GET /api/health -> HTTP 200"

if ! DEVICE_HEALTH="$(python3 - "$HEALTH_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("status") != "ok":
    raise SystemExit(f"health status is {document.get('status')!r}: {document}")
if document.get("role") != "hub":
    raise SystemExit(f"local /api/health does not report the hub role: {document}")
if document.get("scope") != "local":
    raise SystemExit(f"local /api/health does not report the local scope: {document}")
if not isinstance(document.get("pid"), int):
    raise SystemExit(f"health has no integer pid: {document}")
if not isinstance(document.get("version"), str):
    raise SystemExit(f"health has no version string: {document}")
print(f"version {document.get('version')}, pid {document['pid']}, role {document['role']}")
PY
)"; then
    fail "device /api/health did not report status ok with the hub role"
fi
pass "device /api/health reports status ok ($DEVICE_HEALTH)"

request device-local-page GET "$DEVICE_BASE/" ""
assert_status 200 "device GET /"
LOCAL_PAGE="$DEVICE_DIR/local-page.body"
cp "$LAST_BODY" "$LOCAL_PAGE" || fail "cannot copy the local page"
if ! grep -qF '<div id="root"></div>' "$LOCAL_PAGE"; then
    fail "device / does not carry the React local page's <div id=\"root\"></div> mount point"
fi
pass "device GET / serves the React local page"

# The local entry has no sign-in, cookie or panel token: the loopback listener and the
# local-workspace trust boundary are the proof (`http/gate.rs`), and the token bootstrap route
# M3b retired is gone — a loopback read works without a credential, and the retired route is 404.
request device-api-panel GET "$DEVICE_BASE/api/panel" ""
assert_status 200 "device GET /api/panel without a panel token (loopback trust)"
if ! PANEL_SUMMARY="$(python3 - "$LAST_BODY" "$DEVICE_PORT" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if not isinstance(document, dict):
    raise SystemExit("the snapshot is not a JSON object")
for key in ("version", "pid", "state", "data_dir", "mcp_endpoint"):
    if key not in document:
        raise SystemExit(f"the snapshot has no {key!r}: {sorted(document)}")
if not isinstance(document["pid"], int):
    raise SystemExit("the snapshot's pid is not an integer")
expected = f"http://127.0.0.1:{sys.argv[2]}/mcp"
if document["mcp_endpoint"] != expected:
    raise SystemExit(f"the snapshot's mcp_endpoint is {document['mcp_endpoint']!r}, not {expected!r}")
if "panel_token" in document:
    raise SystemExit("the snapshot carries a panel_token, which the local entry no longer has")
print(f"version {document['version']}, pid {document['pid']}, data_dir {document['data_dir']}")
PY
)"; then
    fail "device /api/panel did not answer the snapshot JSON"
fi
pass "device /api/panel is JSON ($PANEL_SUMMARY)"

request device-panel-bootstrap GET "$DEVICE_BASE/api/panel/bootstrap" ""
assert_status 404 "device GET /api/panel/bootstrap (retired with the panel token)"
if ! grep -qF '"error":"not_found"' "$LAST_BODY" && ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("error") != "not_found":
    raise SystemExit(f"unexpected retired-route answer: {document}")
PY
then
    fail "the retired panel bootstrap did not answer the closed not_found error"
fi
pass "the panel-token bootstrap route is retired (404 not_found)"

request device-local-health GET "$DEVICE_BASE/health" ""
assert_status 200 "device GET /health (local scope)"
if ! LOCAL_HEALTH="$(python3 - "$LAST_BODY" "$HUB_ID" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("status") != "ok":
    raise SystemExit(f"local /health status is {document.get('status')!r}: {document}")
if document.get("role") != "hub":
    raise SystemExit(f"local /health does not report the hub role: {document}")
if document.get("scope") != "local":
    raise SystemExit(f"local /health does not report the local scope: {document}")
if document.get("devices") != 0:
    raise SystemExit(f"local /health reports {document.get('devices')} fleet devices, not 0: {document}")
if not isinstance(document.get("uptime_s"), int):
    raise SystemExit(f"local /health has no integer uptime_s: {document}")
print(f"role {document['role']}, scope {document['scope']}, devices {document['devices']}")
PY
)"; then
    fail "device /health did not report the local hub scope"
fi
pass "device /health reports the local hub scope ($LOCAL_HEALTH)"

request device-local-session GET "$DEVICE_BASE/session" ""
assert_status 200 "device GET /session (local)"
if ! LOCAL_SESSION="$(python3 - "$LAST_BODY" "$HUB_ID" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("authenticated") is not True:
    raise SystemExit(f"local /session is not the trusted local shape: {document}")
if document.get("via") != "local" or document.get("scope") != "local":
    raise SystemExit(f"local /session does not name the local scope: {document}")
if document.get("device_id") != sys.argv[2]:
    raise SystemExit(f"local /session names device {document.get('device_id')!r}, not the hub {sys.argv[2]}")
print(f"device {document['device_id'][:12]}…, via {document['via']}, scope {document['scope']}")
PY
)"; then
    fail "device /session did not answer the local scope shape"
fi
pass "device /session reports the trusted local scope ($LOCAL_SESSION)"

# --- MCP on the loopback listener: initialize -> notifications/initialized -> tools/list -> tools/call
# The install token is the loopback MCP bearer, exactly as before; the hub role does not change it.
TOKEN="$(tr -d '\r\n' <"$DEVICE_DATA/token")" || fail "cannot read the device install token"
case "$TOKEN" in
    ''|*[!0-9a-f]*) fail "the install token is not lowercase hex" ;;
esac
[ "${#TOKEN}" -eq 64 ] || fail "the install token is ${#TOKEN} characters, not 64"
pass "device install token file is 64 lowercase hex characters (32 bytes)"
MCP_URL="$DEVICE_BASE/mcp"
AUTH=(-H "Authorization: Bearer $TOKEN")
MCP_HEADERS=(-H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream')
INIT_REQUEST='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke-entry-door","version":"0.1.0"}}}'

request mcp-initialize POST "$MCP_URL" "$INIT_REQUEST" "${AUTH[@]}" "${MCP_HEADERS[@]}"
assert_status 200 "mcp initialize"
SESSION="$(sed -n 's/^[Mm][Cc][Pp]-[Ss]ession-[Ii][Dd]:[[:space:]]*//p' "$HTTP_DIR/mcp-initialize.hdr" | tr -d '\r' | tail -n 1)"
if ! jsonrpc_message "$HTTP_DIR/mcp-initialize.body" >"$HTTP_DIR/mcp-initialize.json"; then
    fail "mcp initialize did not answer a JSON-RPC message"
fi
if ! PROTOCOL="$(python3 - "$HTTP_DIR/mcp-initialize.json" <<'PY'
import json
import sys

message = json.load(open(sys.argv[1], encoding="utf-8"))
if "error" in message:
    raise SystemExit(f"initialize returned a JSON-RPC error: {message['error']}")
result = message.get("result")
if not isinstance(result, dict):
    raise SystemExit(f"initialize has no result object: {message}")
version = result.get("protocolVersion")
if not isinstance(version, str) or not version:
    raise SystemExit(f"initialize has no protocolVersion: {message}")
print(version)
PY
)"; then
    fail "mcp initialize did not negotiate a protocol version"
fi
if [ -n "$SESSION" ]; then
    pass "mcp initialize negotiated $PROTOCOL with session id $SESSION"
else
    pass "mcp initialize negotiated $PROTOCOL (no session id issued)"
fi

SESSION_HEADERS=()
if [ -n "$SESSION" ]; then
    SESSION_HEADERS+=(-H "Mcp-Session-Id: $SESSION")
fi
SESSION_HEADERS+=(-H "Mcp-Protocol-Version: $PROTOCOL")

request mcp-initialized POST "$MCP_URL" '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
    "${AUTH[@]}" "${MCP_HEADERS[@]}" "${SESSION_HEADERS[@]}"
case "$LAST_STATUS" in
    200|202) pass "mcp notifications/initialized accepted (HTTP $LAST_STATUS)" ;;
    *) fail "mcp notifications/initialized was refused: HTTP $LAST_STATUS" ;;
esac

request mcp-tools-list POST "$MCP_URL" '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
    "${AUTH[@]}" "${MCP_HEADERS[@]}" "${SESSION_HEADERS[@]}"
assert_status 200 "mcp tools/list"
if ! jsonrpc_message "$HTTP_DIR/mcp-tools-list.body" >"$HTTP_DIR/mcp-tools-list.json"; then
    fail "mcp tools/list did not answer a JSON-RPC message"
fi
if ! TOOLS_INFO="$(python3 - "$HTTP_DIR/mcp-tools-list.json" <<'PY'
import json
import sys

message = json.load(open(sys.argv[1], encoding="utf-8"))
if "error" in message:
    raise SystemExit(f"tools/list returned a JSON-RPC error: {message['error']}")
result = message.get("result")
if not isinstance(result, dict):
    raise SystemExit(f"tools/list has no result object: {message}")
tools = result.get("tools")
if not isinstance(tools, list) or not tools:
    raise SystemExit(f"tools/list returned no tools: {message}")
names = [tool.get("name") for tool in tools if isinstance(tool, dict)]
if "host.facts" in names:
    chosen = "host.facts"
elif "state.get" in names:
    chosen = "state.get"
else:
    raise SystemExit(f"neither host.facts nor state.get is advertised: {names}")
print(f"{len(tools)} {chosen}")
PY
)"; then
    fail "mcp tools/list did not advertise a usable tool"
fi
read -r TOOL_COUNT MCP_TOOL <<<"$TOOLS_INFO"
pass "mcp tools/list advertised $TOOL_COUNT tools; using $MCP_TOOL"

CALL_REQUEST="$(printf '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"%s","arguments":{}}}' "$MCP_TOOL")"
request mcp-tools-call POST "$MCP_URL" "$CALL_REQUEST" \
    "${AUTH[@]}" "${MCP_HEADERS[@]}" "${SESSION_HEADERS[@]}"
assert_status 200 "mcp tools/call $MCP_TOOL"
if ! jsonrpc_message "$HTTP_DIR/mcp-tools-call.body" >"$HTTP_DIR/mcp-tools-call.json"; then
    fail "mcp tools/call $MCP_TOOL did not answer a JSON-RPC message"
fi
if ! CALL_SUMMARY="$(python3 - "$HTTP_DIR/mcp-tools-call.json" "$MCP_TOOL" <<'PY'
import json
import sys

message = json.load(open(sys.argv[1], encoding="utf-8"))
tool = sys.argv[2]
if "error" in message:
    raise SystemExit(f"{tool} returned a JSON-RPC error: {message['error']}")
result = message.get("result")
if not isinstance(result, dict):
    raise SystemExit(f"{tool} has no result object: {message}")
if result.get("isError") is True:
    raise SystemExit(f"{tool} returned isError: {json.dumps(result)[:2000]}")
content = result.get("content")
if not isinstance(content, list) or not content:
    raise SystemExit(f"{tool} returned no content: {message}")
text = content[0].get("text") if isinstance(content[0], dict) else None
if not isinstance(text, str):
    raise SystemExit(f"{tool} returned no text content: {message}")
try:
    parsed = json.loads(text)
except Exception as error:
    raise SystemExit(f"{tool} text content is not JSON: {error}: {text[:500]}")
if not isinstance(parsed, dict):
    raise SystemExit(f"{tool} text content is not a JSON object: {text[:500]}")
print(f"{len(content)} content item(s), keys {', '.join(sorted(parsed)[:8])}")
PY
)"; then
    fail "mcp tools/call $MCP_TOOL did not return a successful JSON-RPC result"
fi
pass "mcp tools/call $MCP_TOOL returned a JSON-RPC result with no error ($CALL_SUMMARY)"

# --- the device record: audit and journal ------------------------------------------------------
AUDIT_FILE="$DEVICE_DATA/events.jsonl"
deadline=$((SECONDS + 5))
while [ "$SECONDS" -lt "$deadline" ]; do
    if [ -f "$AUDIT_FILE" ] && grep -qF "\"tool\":\"$MCP_TOOL\"" "$AUDIT_FILE"; then
        break
    fi
    sleep 0.1
done
if [ ! -f "$AUDIT_FILE" ] || ! grep -qF "\"tool\":\"$MCP_TOOL\"" "$AUDIT_FILE"; then
    fail "device audit $AUDIT_FILE does not contain a row for $MCP_TOOL"
fi
if ! AUDIT_SUMMARY="$(python3 - "$AUDIT_FILE" "$MCP_TOOL" <<'PY'
import json
import sys

path, tool = sys.argv[1], sys.argv[2]
begins = {}
ends = {}
for number, line in enumerate(open(path, encoding="utf-8"), start=1):
    line = line.strip()
    if not line:
        continue
    try:
        row = json.loads(line)
    except Exception:
        continue
    if row.get("event") == "begin" and row.get("tool") == tool:
        begins[row.get("id")] = (number, row)
    elif row.get("event") == "end":
        ends[row.get("id")] = (number, row)
if not begins:
    raise SystemExit(f"no begin row for {tool}")
matched = []
for call_id, (begin_line, begin) in begins.items():
    if begin.get("decision") != "allow":
        continue
    end = ends.get(call_id)
    if end and end[1].get("ok") is True:
        matched.append((call_id, begin_line, end[0]))
if not matched:
    raise SystemExit(f"no allowed begin/end pair for {tool}: begins={begins}, ends={ends}")
call_id, begin_line, end_line = matched[-1]
print(f"id {call_id}, begin line {begin_line}, end line {end_line}, ok")
PY
)"; then
    fail "device audit $AUDIT_FILE has no allowed begin/end pair for $MCP_TOOL"
fi
pass "device audit events.jsonl records $MCP_TOOL ($AUDIT_SUMMARY)"

# The one-shot designation writes its own journal row to the same file; the hub boot's
# device.started and the MCP call pair are in record.db.
if ! python3 - "$AUDIT_FILE" <<'PY'
import json
import sys

rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.strip()
    if line:
        try:
            rows.append(json.loads(line))
        except Exception:
            pass
if not any(row.get("tool") == "hub.designate" for row in rows):
    raise SystemExit("events.jsonl has no hub.designate row for the one-shot")
PY
then
    fail "device audit events.jsonl has no hub.designate row for the one-shot"
fi
pass "device audit events.jsonl records the one-shot hub.designate row"

RECORD_FILE="$DEVICE_DATA/record.db"
if ! CALL_PAIR="$(python3 - "$RECORD_FILE" "$MCP_TOOL" <<'PY'
import json
from pathlib import Path
import sqlite3
import sys


def read_record(path):
    path = Path(path).resolve()
    if not path.is_file():
        raise SystemExit("record database is missing or is not a regular file")
    try:
        connection = sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)
        try:
            connection.execute("PRAGMA query_only=ON")
            if connection.execute("PRAGMA query_only").fetchone() != (1,):
                raise SystemExit("record reader is not query-only")
            if connection.execute("SELECT value FROM meta WHERE key='schema_version'").fetchone() != ("1",):
                raise SystemExit("record schema_version is not 1")
            rows = []
            for seq, raw in connection.execute("SELECT seq,json FROM feed ORDER BY seq"):
                row = json.loads(raw)
                if type(seq) is not int or seq <= 0 or not isinstance(row, dict):
                    raise SystemExit("record has an invalid sequence or JSON object")
                rows.append((seq, row))
            return rows
        finally:
            connection.close()
    except (OSError, sqlite3.Error, ValueError):
        raise SystemExit("record database cannot be read as schema-1 JSON")

def device_rows(path):
    rows = read_record(path)
    for seq, row in rows:
        if type(row.get("seq")) is not int or row["seq"] != seq or type(row.get("v")) is not int or row["v"] != 1:
            raise SystemExit("device envelope version or SQL/JSON sequence mismatch")
    return rows


def call_pairs(rows, tool):
    started, finished = {}, {}
    for seq, row in rows:
        trace = row.get("trace")
        call = trace.get("call") if isinstance(trace, dict) else None
        payload = row.get("payload")
        if not isinstance(call, str) or not call or not isinstance(payload, dict) or payload.get("tool") != tool:
            continue
        if row.get("type") == "call.started":
            started[call] = seq
        elif row.get("type") == "call.finished" and payload.get("ok") is True:
            finished[call] = seq
    return [(call, seq, finished[call]) for call, seq in started.items() if call in finished and seq < finished[call]]

path, tool = sys.argv[1:]
rows = device_rows(path)
if not any(row.get("type") == "device.started" for _, row in rows):
    raise SystemExit("device record has no device.started")
paired = call_pairs(rows, tool)
if not paired:
    raise SystemExit("device record has no ordered successful same-trace call pair for the selected tool")
call, start, finish = paired[-1]
print(f"trace {call} pairs {start} -> {finish}")
PY
)"; then
    fail "device record $RECORD_FILE has no startup and successful call.started/call.finished pair for $MCP_TOOL"
fi
pass "device journal record.db contains device.started"
pass "device journal carries the call pair ($CALL_PAIR)"

# --- the hub entry: health, page and assets, identity, session/auth, gates, doors --------------
# GET /health: the entry's own probe — role hub, entry true, the hub's self-enrolled device row.
if ! ENTRY_HEALTH="$(python3 - "$ENTRY_HEALTH_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("status") != "ok":
    raise SystemExit(f"health status is {document.get('status')!r}: {document}")
if document.get("entry") is not True:
    raise SystemExit(f"health does not report the entry door: {document}")
if document.get("role") != "hub" or document.get("scope") != "hub":
    raise SystemExit(f"entry /health does not report the hub role/scope: {document}")
if not isinstance(document.get("version"), str):
    raise SystemExit(f"health has no version string: {document}")
if not isinstance(document.get("uptime_s"), int):
    raise SystemExit(f"health has no integer uptime_s: {document}")
if document.get("devices") != 1:
    raise SystemExit(f"entry /health devices is {document.get('devices')}, not the hub row alone")
for key in ("online", "control_pending", "control_stuck"):
    if not isinstance(document.get(key), int):
        raise SystemExit(f"entry /health has no integer {key}: {document}")
features = document.get("features")
if not isinstance(features, dict):
    raise SystemExit(f"entry /health has no features object: {document}")
for key in ("assertion", "service_uri", "resolve", "data_plane", "presence_view", "control_ack"):
    if not isinstance(features.get(key), int):
        raise SystemExit(f"entry /health features has no integer {key}: {features}")
if features["assertion"] != 1 or features["service_uri"] != 1 or features["data_plane"] != 1:
    raise SystemExit(f"entry /health features do not advertise the mounted control plane: {features}")
print(f"version {document['version']}, devices {document['devices']}, features assertion {features['assertion']}")
PY
)"; then
    fail "entry /health did not report status ok with entry true and the hub facts"
fi
pass "entry /health reports status ok, entry true, role hub ($ENTRY_HEALTH)"

# The page and its brand assets are the entry's own (C5c-3 moved the page origin here).
entry_request entry-root GET "$ENTRY_BASE/" ""
assert_status 200 "entry GET /"
if ! grep -qF '<div id="root"></div>' "$LAST_BODY"; then
    fail "entry GET / is not the embedded React page (no <div id=\"root\"></div>)"
fi
if ! grep -qi '^content-type:[[:space:]]*text/html' "$LAST_HDR"; then
    fail "entry GET / is not text/html"
fi
if ! grep -qi '^cache-control:[[:space:]]*no-store' "$LAST_HDR" \
    || ! grep -qi '^x-frame-options:[[:space:]]*DENY' "$LAST_HDR" \
    || ! grep -qi '^x-content-type-options:[[:space:]]*nosniff' "$LAST_HDR"; then
    fail "entry GET / is missing the door's no-store / framing / sniffing headers"
fi
if ! cmp -s "$LOCAL_PAGE" "$LAST_BODY"; then
    fail "entry GET / bytes differ from the local page bytes (both are the embedded page)"
fi
pass 'entry GET / serves the embedded React page with the door headers and the same bytes as the local page'

entry_request entry-app GET "$ENTRY_BASE/app" ""
assert_status 200 "entry GET /app"
if ! cmp -s "$LOCAL_PAGE" "$LAST_BODY"; then
    fail "entry GET /app bytes differ from the embedded page"
fi
pass "entry GET /app serves the same embedded page"

for asset in /favicon.ico /assets/icon.png /assets/icon-16.png /assets/icon-32.png; do
    entry_request "entry-asset" GET "$ENTRY_BASE$asset" ""
    assert_status 200 "entry GET $asset"
    if ! grep -qi '^content-type:[[:space:]]*image/png' "$LAST_HDR"; then
        fail "entry GET $asset is not image/png"
    fi
    if [ ! -s "$LAST_BODY" ]; then
        fail "entry GET $asset returned an empty body"
    fi
done
pass "entry serves the brand assets as non-empty image/png"

# The signed identity document: proxy mode only (the reverse proxy owns TLS), device_id = this
# hub's mesh identity, nonce echoed, and the Ed25519 signature verified against that public key.
NONCE="$(python3 -c 'import secrets; print(secrets.token_hex(32))')" || fail "could not mint a nonce"
entry_request entry-identity GET "$ENTRY_BASE/entry/identity?nonce=$NONCE" ""
assert_status 200 "entry GET /entry/identity"
if ! IDENTITY_SUMMARY="$(python3 - "$LAST_BODY" "$NONCE" "$HUB_ID" <<'PY'
import base64
import json
import re
import subprocess
import sys
import tempfile

document = json.load(open(sys.argv[1], encoding="utf-8"))
nonce, hub_id = sys.argv[2], sys.argv[3]
if document.get("schema") != "entry.identity.v1":
    raise SystemExit(f"unexpected schema: {document}")
if document.get("nonce") != nonce:
    raise SystemExit(f"the document does not echo the nonce: {document}")
if document.get("host") != "localhost":
    raise SystemExit(f"the document names another host: {document}")
device_id = document.get("device_id") or ""
signature = document.get("signature") or ""
issued_at_ms = document.get("issued_at_ms")
if device_id != hub_id:
    raise SystemExit(f"the document names device {device_id!r}, not the fixture hub {hub_id}")
if not re.fullmatch(r"[0-9a-f]{128}", signature):
    raise SystemExit(f"signature is not 128 lowercase hex: {signature!r}")
if not isinstance(issued_at_ms, int) or issued_at_ms <= 0:
    raise SystemExit(f"issued_at_ms is not a positive integer: {issued_at_ms!r}")
tls = document.get("tls") or {}
if tls.get("mode") != "proxy":
    raise SystemExit(f"tls mode is not proxy: {document}")
if tls.get("spki_sha256") is not None:
    raise SystemExit(f"proxy mode must carry no spki pin: {document}")
message = "\n".join(
    [
        "entry.identity.v1",
        device_id,
        "proxy",
        "",
        document["host"],
        nonce,
        str(issued_at_ms),
    ]
).encode("utf-8")
public_der = bytes.fromhex("302a300506032b6570032100") + bytes.fromhex(device_id)
public_body = base64.b64encode(public_der).decode("ascii")
public_pem = (
    "-----BEGIN PUBLIC KEY-----\n"
    + "\n".join(public_body[i : i + 64] for i in range(0, len(public_body), 64))
    + "\n-----END PUBLIC KEY-----\n"
)
with tempfile.TemporaryDirectory() as work:
    message_path = f"{work}/message.bin"
    signature_path = f"{work}/signature.bin"
    key_path = f"{work}/device.pub.pem"
    open(message_path, "wb").write(message)
    open(signature_path, "wb").write(bytes.fromhex(signature))
    open(key_path, "w", encoding="utf-8").write(public_pem)
    check = subprocess.run(
        [
            "openssl",
            "pkeyutl",
            "-verify",
            "-rawin",
            "-pubin",
            "-inkey",
            key_path,
            "-in",
            message_path,
            "-sigfile",
            signature_path,
        ],
        capture_output=True,
    )
    if check.returncode != 0:
        detail = check.stderr.decode("utf-8", "replace").strip()
        raise SystemExit(f"the identity signature does not verify against device_id: {detail}")
print(f"device {device_id[:12]}…, issued_at_ms {issued_at_ms}, signature verified")
PY
)"; then
    fail "entry /entry/identity did not answer the signed proxy-mode identity document"
fi
pass "entry /entry/identity is the signed proxy-mode identity document ($IDENTITY_SUMMARY)"

entry_request entry-identity-nonce GET "$ENTRY_BASE/entry/identity" ""
assert_entry_error 400 nonce_required "entry GET /entry/identity without a nonce"

# Signed-out /session, cookie-clearing /logout, and the sign-in body/CSRF gates. No authenticated
# session is claimed (the /auth exchange is C5c-1/2's); the closed shapes are real.
entry_request entry-session GET "$ENTRY_BASE/session" ""
assert_status 200 "entry GET /session"
if ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("authenticated") is not False:
    raise SystemExit(f"session is not the signed-out shape: {document}")
if document.get("via") != "entry" or document.get("scope") != "hub":
    raise SystemExit(f"session does not name the entry hub scope: {document}")
if document.get("email") is not None:
    raise SystemExit(f"session carries an email: {document}")
if "access" in document:
    raise SystemExit(f"session still carries the retired access facts: {document}")
PY
then
    fail "entry /session did not answer the signed-out entry hub shape"
fi
if ! grep -qi '^set-cookie:.*summrise_entry=' "$LAST_HDR" \
    || ! grep -qi '^set-cookie:.*summrise_entry_refresh=' "$LAST_HDR"; then
    fail "signed-out /session did not clear both entry cookies"
fi
pass "entry GET /session reports the signed-out entry hub shape and clears cookies"

entry_request entry-logout POST "$ENTRY_BASE/logout" ""
assert_status 200 "entry POST /logout without a session"
if ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document != {}:
    raise SystemExit(f"logout answered {document}, not the closed empty object")
PY
then
    fail "entry POST /logout did not answer {}"
fi
if ! grep -qi '^set-cookie:.*summrise_entry=' "$LAST_HDR" \
    || ! grep -qi '^set-cookie:.*summrise_entry_refresh=' "$LAST_HDR"; then
    fail "logout did not clear both entry cookies"
fi
pass "entry POST /logout clears both cookies and answers {}"

entry_request entry-auth-no-json POST "$ENTRY_BASE/auth" '{}'
assert_entry_error 415 bad_request "entry POST /auth without a JSON content type"

entry_request entry-auth-empty POST "$ENTRY_BASE/auth" '{}' -H 'Content-Type: application/json'
assert_entry_error 400 bad_request "entry POST /auth with neither token nor code"

entry_request entry-auth-foreign POST "$ENTRY_BASE/auth" '{}' \
    -H 'Content-Type: application/json' -H 'Origin: https://evil.example'
assert_entry_error 403 entry_cross_origin "entry POST /auth from a foreign origin"

entry_request entry-next-no-code GET "$ENTRY_BASE/next" ""
assert_status 303 "entry GET /next without a code redirects to the page"
if ! tr -d '\r' <"$LAST_HDR" | grep -qi '^location:[[:space:]]*/$'; then
    fail "entry GET /next without a code does not redirect to /"
fi
pass "entry GET /next without a code -> 303 /"

# The S3b events feed is mounted on the hub entry and needs the assertion cookie.
entry_request entry-events GET "$ENTRY_BASE/events" ""
assert_status 401 "entry GET /events without an assertion cookie"
if ! EVENTS_REFUSAL="$(python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("error") != "entry_auth_required":
    raise SystemExit(f"events refusal carries another code: {document}")
if document.get("route") != "events.stream":
    raise SystemExit(f"events refusal names another route: {document}")
if document.get("status") != 401:
    raise SystemExit(f"events refusal does not carry its integer status: {document}")
print("route events.stream, error entry_auth_required")
PY
)"; then
    fail "entry GET /events did not answer the closed assertion refusal"
fi
if ! grep -qi '^content-type:[[:space:]]*application/json' "$LAST_HDR" \
    || ! grep -qi '^cache-control:[[:space:]]*no-store' "$LAST_HDR"; then
    fail "entry /events refusal is not application/json with cache-control no-store"
fi
pass "entry GET /events refuses a missing assertion ($EVENTS_REFUSAL)"

# The M3b control mount is real on this hub: a control row without the assertion cookie is the
# closed auth refusal (not 404/501), and the origin policy runs before the assertion check.
entry_request entry-workspace GET "$ENTRY_BASE/workspace" ""
assert_status 401 "entry GET /workspace without an assertion cookie"
if ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("error") != "entry_auth_required" or document.get("status") != 401:
    raise SystemExit(f"control row refusal is not the closed auth refusal: {document}")
PY
then
    fail "control row GET /workspace did not answer entry_auth_required"
fi
pass "entry GET /workspace (control mount) -> HTTP 401 entry_auth_required"

entry_request entry-control-foreign POST "$ENTRY_BASE/workspace/policy" '{}' \
    -H 'Content-Type: application/json' \
    -H 'Cookie: summrise_entry=deadbeef; summrise_entry_refresh=deadbeef' \
    -H 'Origin: https://evil.example'
assert_entry_error 403 entry_cross_origin "entry POST /workspace/policy with a cookie from a foreign origin"

entry_request entry-control-same-origin POST "$ENTRY_BASE/workspace/policy" '{}' \
    -H 'Content-Type: application/json' \
    -H 'Cookie: summrise_entry=deadbeef; summrise_entry_refresh=deadbeef' \
    -H "Origin: http://localhost:$ENTRY_PORT"
assert_entry_error 401 entry_auth_required "entry POST /workspace/policy with a bad cookie from this origin"

# The S4 hub MCP doors are mounted on the hub entry: their unauthenticated shapes are closed
# refusals, never a JSON-RPC answer and never the pre-S4 fallback.
entry_request entry-mcp-proxy POST "$ENTRY_BASE/mcp" \
    "{\"device_id\":\"$HUB_ID\",\"request\":{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"state.get\",\"arguments\":{}}}}" \
    -H 'Content-Type: application/json' -H 'Accept: application/json'
assert_status 401 "entry POST /mcp (principal proxy) without a credential"
if ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document != {"error": "unauthorized"}:
    raise SystemExit(f"/mcp refusal is not the closed unauthorized code: {document}")
PY
then
    fail "entry POST /mcp did not answer the closed unauthorized refusal"
fi
pass "entry POST /mcp (principal proxy) -> HTTP 401 unauthorized"

entry_request entry-mcp-all POST "$ENTRY_BASE/mcp/all" "$INIT_REQUEST" \
    -H 'Content-Type: application/json' -H 'Accept: application/json'
assert_status 401 "entry POST /mcp/all without a bearer"
if ! grep -qi '^www-authenticate:[[:space:]]*Bearer realm="summrise-console"' "$LAST_HDR"; then
    fail "entry POST /mcp/all refusal carries no bearer challenge"
fi
if ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("error") != "unauthorized":
    raise SystemExit(f"/mcp/all refusal carries another error: {document}")
message = document.get("message")
if not isinstance(message, str) or "/mcp/all" not in message:
    raise SystemExit(f"/mcp/all refusal does not name its door: {document}")
PY
then
    fail "entry POST /mcp/all did not answer the closed bearer refusal"
fi
pass "entry POST /mcp/all -> HTTP 401 with the bearer challenge"

entry_request entry-mcp-device POST "$ENTRY_BASE/mcp/$HUB_ID" "$INIT_REQUEST" \
    -H 'Content-Type: application/json' -H 'Accept: application/json'
assert_status 401 "entry POST /mcp/<device> without a bearer"
if ! grep -qi '^www-authenticate:[[:space:]]*Bearer realm="summrise-console"' "$LAST_HDR"; then
    fail "entry POST /mcp/<device> refusal carries no bearer challenge"
fi
if ! python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("error") != "unauthorized":
    raise SystemExit(f"/mcp/<device> refusal carries another error: {document}")
PY
then
    fail "entry POST /mcp/<device> did not answer the closed bearer refusal"
fi
pass "entry POST /mcp/<device> -> HTTP 401 with the bearer challenge"

# The browser call door /entry/mcp is off in this configuration (pinned root is present, but no
# mesh broker is configured), so the route is not mounted: the closed unknown-route 404. See the
# header boundary.
entry_request entry-mcp-unauthenticated POST "$ENTRY_BASE/entry/mcp" "$INIT_REQUEST" "${MCP_HEADERS[@]}"
assert_status 404 "entry POST /entry/mcp unauthenticated (no mesh broker: browser door off)"
if ! ENTRY_MCP_REFUSAL="$(python3 - "$LAST_BODY" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if not isinstance(document, dict):
    raise SystemExit(f"the refusal is not a JSON object: {document!r}")
if document.get("error") != "entry_route_unknown":
    raise SystemExit(f"the refusal carries another error code: {document}")
if document.get("status") != 404 or not isinstance(document.get("status"), int):
    raise SystemExit(f"the refusal does not carry its integer status: {document}")
for field in ("route", "result"):
    if field in document:
        raise SystemExit(f"the refusal carries a routed {field!r} field: {document}")
print(f"error {document['error']}, status {document['status']}")
PY
)"; then
    fail "entry POST /entry/mcp did not answer the closed entry_route_unknown refusal"
fi
pass "entry POST /entry/mcp carries the closed entry_route_unknown refusal ($ENTRY_MCP_REFUSAL)"
if ! grep -qi '^content-type:[[:space:]]*application/json' "$LAST_HDR" \
    || ! grep -qi '^cache-control:[[:space:]]*no-store' "$LAST_HDR"; then
    fail "entry POST /entry/mcp refusal does not carry content-type application/json with cache-control no-store"
fi
pass "entry POST /entry/mcp refusal is application/json with cache-control no-store"

entry_request entry-mcp-get GET "$ENTRY_BASE/entry/mcp" ""
if [ "$LAST_STATUS" != "404" ] || ! grep -qF '"error":"entry_route_unknown"' "$LAST_BODY"; then
    fail "entry GET /entry/mcp: expected HTTP 404 entry_route_unknown, got HTTP ${LAST_STATUS:-<none>}"
fi
pass "entry GET /entry/mcp -> HTTP 404 (entry_route_unknown)"

# The host gate: a foreign Host never reaches a handler (the DNS-rebinding guard). `--resolve`
# still connects to loopback; only the claimed name is foreign.
entry_request entry-foreign-host GET "$ENTRY_BASE/health" "" -H "Host: evil.example"
if [ "$LAST_STATUS" != "421" ] || ! grep -qF 'host_not_allowed' "$LAST_BODY"; then
    fail "entry foreign-Host probe: expected HTTP 421 host_not_allowed, got HTTP ${LAST_STATUS:-<none>}"
fi
pass "entry GET /health with a foreign Host -> HTTP 421 (host_not_allowed)"

# No loopback route is ever merged into the door: the local entry's own API answers only on the
# local port, and the entry answers the unknown-route shape for those paths.
for path in /api/panel /api/panel/bootstrap /api/health; do
    label="entry-loopback$(printf '%s' "$path" | tr '/' '-')"
    entry_request "$label" GET "$ENTRY_BASE$path" ""
    if [ "$LAST_STATUS" != "404" ] || ! grep -qF '"error":"entry_route_unknown"' "$LAST_BODY"; then
        fail "entry $path: expected HTTP 404 entry_route_unknown, got HTTP ${LAST_STATUS:-<none>}"
    fi
done
pass "entry door serves none of the loopback API paths (404 entry_route_unknown)"

printf 'SMOKE OK\n'
