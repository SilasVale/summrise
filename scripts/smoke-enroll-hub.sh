#!/usr/bin/env bash
# scripts/smoke-enroll-hub.sh — the operator's loop on a real hub: enroll a node through the hub
# entry, call it through the bearer MCP doors, and read the calls out of both audits and journals.
#
# This is the console-coupled `smoke-enroll.sh`'s successor. It starts four real processes — a
# `summrise-broker` and `summrise-relay` on loopback, a **hub** `summrise-device` serving the hub
# entry, and a **node** `summrise-device` — and executes the journey end to end:
#
#   1. a fresh hub fixture (`scripts/hub-entry-fixture.sh`: role.json, root public anchor, epoch-1
#      subkey seed + root-signed certificate, hub identity) is bound by `--designate-hub`;
#   2. the node's identity is minted, the hub's two control-store records are seeded (one
#      enrollment code; one bearer token for the hub and one for the node), and the hub starts
#      with the mesh broker/relay;
#   3. the node runs the real `--enroll <hub-entry-url> <code>` path: `POST /devices` against the
#      hub entry, real signature, real code consumption, real answer verified against the build
#      root pin, writing the console-free `console-token.json` credential and the deployment link
#      `console.json` (its `url` the hub origin; the retired console members are not written);
#   4. the node starts on the mesh; the hub's `/mcp/<node-id>` door (node bearer) forwards a
#      `state.get` call over the mesh to the node, and `/mcp/<hub-id>` (hub bearer) runs one on
#      the hub itself without dialing;
#   5. the hub's and node's `audit.db`, `events.jsonl` and `record.db` are read: the hub logs one ingress row
#      per call (bytes = the answered body's length), the remote target writes one mesh-transport
#      begin/end pair plus a record call pair on the node, and the self target writes its pair and
#      record call pair on the hub without touching the node.
#
# The two seeded control-store records exist because the operator routes that mint codes/tokens
# (`POST /enroll`, `POST /tokens`) are behind the entry's assertion cookie, and the entry's `/auth`
# exchange is not wired on this tree (C5c-1/2; `LocalControlPlane` answers unavailable): no HTTP
# path can mint them from a shell yet. They are the same `codes.json`/`tokens.json` records the
# control role's own loader validates, written by the fixture helper (hash only, never the
# secret in the file). Everything else is the real product path; see the boundary note in the
# smoke report.
#
# Usage:
#   bash scripts/smoke-enroll-hub.sh
#
# Environment:
#   CARGO            the cargo binary (default /home/zss/.cargo/bin/cargo, then PATH)
#   SMOKE_KEEP       1 keeps the temp directories even on success
#   SMOKE_NO_BUILD   1 smokes the binaries already present (the device must carry the fixture pin)
#
# A dedicated `CARGO_TARGET_DIR` is recommended: the fixture root pin is a compile-time input.
# Exits 0 and prints `SMOKE OK` only when every assertion passed.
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
BROKER_BIN="$TARGET_DIR/debug/summrise-broker"
RELAY_BIN="$TARGET_DIR/debug/summrise-relay"
CARGO_BIN="${CARGO:-/home/zss/.cargo/bin/cargo}"

WORK=""
HUB_PID=""
NODE_PID=""
RELAY_PID=""
BROKER_PID=""
HUB_LOG=""
NODE_LOG=""
BROKER_LOG=""
RELAY_LOG=""
ENROLL_OUT_FILE=""
ENROLL_ERR_FILE=""
ENROLL_CODE=""
NODE_TOKEN=""
HUB_TOKEN=""

pass() {
    printf 'PASS %s\n' "$*"
}

redact() {
    local text
    text="$(cat)"
    text="$(printf '%s' "$text" | LC_ALL=C sed -E 's/srm_[0-9a-f]{64}/srm_***REDACTED***/g')"
    if [ -n "${ENROLL_CODE:-}" ]; then
        text="${text//$ENROLL_CODE/***ENROLL_CODE***}"
    fi
    if [ -n "${NODE_TOKEN:-}" ]; then
        text="${text//$NODE_TOKEN/srm_***REDACTED***}"
    fi
    if [ -n "${HUB_TOKEN:-}" ]; then
        text="${text//$HUB_TOKEN/srm_***REDACTED***}"
    fi
    printf '%s' "$text"
}

fail() {
    printf 'FAIL %s\n' "$*" >&2
    if [ -n "${LAST_URL:-}" ]; then
        printf '  request: %s\n' "$LAST_URL" >&2
        printf '  status:  %s\n' "${LAST_STATUS:-<no response>}" >&2
        if [ -n "${LAST_BODY:-}" ] && [ -f "$LAST_BODY" ]; then
            printf '  body (%s):\n' "$LAST_BODY" >&2
            head -c 4000 "$LAST_BODY" | redact | sed 's/^/    /' >&2 || true
            printf '\n' >&2
        fi
    fi
    local log
    for log in "$ENROLL_OUT_FILE" "$ENROLL_ERR_FILE" "$HUB_LOG" "$NODE_LOG" "$BROKER_LOG" "$RELAY_LOG"; do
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

    local pid
    for pid in "$NODE_PID" "$HUB_PID" "$RELAY_PID" "$BROKER_PID"; do
        [ -n "$pid" ] && kill "$pid" 2>/dev/null
    done
    local deadline=$((SECONDS + 5))
    while [ "$SECONDS" -lt "$deadline" ]; do
        local alive=0
        for pid in "$NODE_PID" "$HUB_PID" "$RELAY_PID" "$BROKER_PID"; do
            if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
                alive=1
            fi
        done
        [ "$alive" -eq 0 ] && break
        sleep 0.1
    done
    for pid in "$NODE_PID" "$HUB_PID" "$RELAY_PID" "$BROKER_PID"; do
        [ -n "$pid" ] && kill -9 "$pid" 2>/dev/null
    done
    wait 2>/dev/null

    if [ "$code" -ne 0 ] || [ "${SMOKE_KEEP:-0}" = "1" ]; then
        printf 'smoke: kept evidence:\n' >&2
        [ -n "$WORK" ] && printf '  work dir: %s\n' "$WORK" >&2
    else
        [ -n "$WORK" ] && rm -rf "$WORK"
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

now_ms() {
    python3 -c 'import time; print(int(time.time() * 1000))'
}

# Wait for a mesh process to print the one address line it promises on stdout.
read_bound_address() {
    local file="$1" label="$2" pid="$3" timeout="${4:-10}"
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if [ -s "$file" ]; then
            local line
            line="$(head -n 1 "$file" | tr -d '\r\n')"
            case "$line" in
                127.0.0.1:*) printf '%s\n' "$line"; return 0 ;;
            esac
        fi
        if [ -n "$pid" ] && ! process_alive "$pid"; then
            return 1
        fi
        sleep 0.1
    done
    return 1
}

# One HTTP exchange against the hub entry (Host `localhost`, loopback pinned).
entry_request() {
    local label="$1" method="$2" path="$3" data="${4:-}"
    shift 4
    LAST_URL="http://localhost:$ENTRY_PORT$path"
    LAST_STATUS=""
    LAST_BODY="$WORK/http/$label.body"
    LAST_HDR="$WORK/http/$label.hdr"
    local args=(-sS --max-time 20 -X "$method" -o "$LAST_BODY" -D "$LAST_HDR" -w '%{http_code}')
    if [ -n "$data" ]; then
        args+=(--data-binary "$data")
    fi
    args+=(--resolve "localhost:$ENTRY_PORT:127.0.0.1" "$@")
    LAST_STATUS="$(curl "${args[@]}" "$LAST_URL" 2>"$WORK/http/$label.curl.err")" || LAST_STATUS=000
    printf '%s\n' "$LAST_STATUS" >"$WORK/http/$label.status"
}

wait_entry_200() {
    local path="$1" label="$2" timeout="${3:-20}"
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if [ -n "$HUB_PID" ] && ! process_alive "$HUB_PID"; then
            fail "hub exited before GET $path answered 200"
        fi
        entry_request "$label" GET "$path" ""
        [ "$LAST_STATUS" = "200" ] && return 0
        sleep 0.2
    done
    return 1
}

wait_local_200() {
    local url="$1" label="$2" pid="$3" timeout="${4:-15}"
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if [ -n "$pid" ] && ! process_alive "$pid"; then
            fail "a device process exited before $url answered 200"
        fi
        LAST_URL="$url"
        LAST_BODY="$WORK/http/$label.body"
        LAST_HDR="$WORK/http/$label.hdr"
        LAST_STATUS="$(curl -sS --max-time 3 -o "$LAST_BODY" -D "$LAST_HDR" -w '%{http_code}' "$url" 2>"$WORK/http/$label.curl.err")" || LAST_STATUS=000
        [ "$LAST_STATUS" = "200" ] && return 0
        sleep 0.2
    done
    return 1
}

# Wait until the broker holds the peer's registration (the mesh link joined).
wait_registered() {
    local peer="$1" label="$2" pid="$3" timeout="${4:-30}"
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if [ -n "$pid" ] && ! process_alive "$pid"; then
            fail "$label exited before registering on the mesh"
        fi
        local stamp code
        stamp="$(now_ms)"
        code="$(curl -sS --max-time 3 -o /dev/null -w '%{http_code}' "$BROKER_URL/lookup/$peer?now_ms=$stamp" 2>/dev/null || true)"
        if [ "$code" = "200" ]; then
            return 0
        fi
        sleep 0.2
    done
    return 1
}

jsonrpc_message() {
    python3 - "$1" <<'PY'
import json
import sys

raw = open(sys.argv[1], encoding="utf-8", errors="replace").read()
text = raw.strip()
if text.startswith("{"):
    data = text
else:
    values = [line[5:].strip() for line in raw.splitlines() if line.startswith("data:")]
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

# POST an MCP message to a bearer door on the hub entry. The body is saved under $WORK/http.
mcp_post() {
    local label="$1" device="$2" token="$3" body="$4"
    entry_request "$label" POST "/mcp/$device" "$body" \
        -H "Authorization: Bearer $token" \
        -H 'Content-Type: application/json' \
        -H 'Accept: application/json'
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

WORK="$(mktemp -d "${TMPDIR:-/tmp}/summrise-smoke-enroll-hub.XXXXXX")" || fail "mktemp -d failed"
mkdir -p "$WORK/http" "$WORK/hub" "$WORK/node" || fail "cannot create temp directories"
HUB_DATA="$WORK/hub/data"
HUB_INSTALL="$WORK/hub/install"
NODE_DATA="$WORK/node/data"
NODE_INSTALL="$WORK/node/install"
HUB_LOG="$WORK/hub.log"
NODE_LOG="$WORK/node.log"
BROKER_LOG="$WORK/broker.log"
RELAY_LOG="$WORK/relay.log"
ENROLL_OUT_FILE="$WORK/enroll.out"
ENROLL_ERR_FILE="$WORK/enroll.err"

echo "smoke: work dir $WORK"

# Three loopback ports for the hub's local listener, the hub entry and the node's local listener.
if ! read -r HUB_PORT NODE_PORT ENTRY_PORT < <(python3 - <<'PY'
import socket

sockets = []
ports = []
for _ in range(3):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.bind(("127.0.0.1", 0))
    sockets.append(sock)
    ports.append(sock.getsockname()[1])
for sock in sockets:
    sock.close()
print(*ports)
PY
); then
    fail "could not find three free loopback ports"
fi
for port in "$HUB_PORT" "$NODE_PORT" "$ENTRY_PORT"; do
    case "$port" in
        ''|*[!0-9]*) fail "bad port: '$port'" ;;
    esac
done
[ "$HUB_PORT" != "$NODE_PORT" ] && [ "$HUB_PORT" != "$ENTRY_PORT" ] && [ "$NODE_PORT" != "$ENTRY_PORT" ] \
    || fail "the three ports collided: $HUB_PORT $NODE_PORT $ENTRY_PORT"
echo "smoke: hub port $HUB_PORT, node port $NODE_PORT, entry port $ENTRY_PORT"

# --- the hub fixture and the node identity -----------------------------------------------------
FIXTURE_OUT="$(bash "$ROOT/scripts/hub-entry-fixture.sh" init \
    --data "$HUB_DATA" --install "$HUB_INSTALL" \
    --entry-bind "127.0.0.1:$ENTRY_PORT" --allowed-host localhost --allowed-host 127.0.0.1)" \
    || fail "the hub entry fixture could not be written"
ROOT_PUB="$(printf '%s\n' "$FIXTURE_OUT" | sed -n 's/^root_public_key=//p')"
HUB_ID="$(printf '%s\n' "$FIXTURE_OUT" | sed -n 's/^hub_node_id=//p')"
[ -n "$ROOT_PUB" ] || fail "the fixture printed no root_public_key"
[ -n "$HUB_ID" ] || fail "the fixture printed no hub_node_id"

NODE_IDENTITY_OUT="$(bash "$ROOT/scripts/hub-entry-fixture.sh" node-identity --data "$NODE_DATA")" \
    || fail "the node identity could not be written"
NODE_ID="$(printf '%s\n' "$NODE_IDENTITY_OUT" | sed -n 's/^node_id=//p')"
[ -n "$NODE_ID" ] || fail "the node identity helper printed no node_id"
mkdir -p "$NODE_INSTALL" || fail "cannot create the node install directory"
echo "smoke: root pin ${ROOT_PUB:0:12}…, hub $HUB_ID, node $NODE_ID"

# --- build (device + mesh binaries) under the fixture root pin --------------------------------
if [ -z "${SMOKE_NO_BUILD:-}" ]; then
    echo "smoke: building with $CARGO_BIN (SUMMRISE_CONSOLE_GRANT_KEY=$ROOT_PUB)"
    export SUMMRISE_CONSOLE_GRANT_KEY="$ROOT_PUB"
    (cd "$ROOT" && "$CARGO_BIN" build --manifest-path device/Cargo.toml -p summrise-device -p summrise-mesh) \
        || fail "cargo build failed"
fi
for binary in "$DEVICE_BIN" "$BROKER_BIN" "$RELAY_BIN"; do
    [ -x "$binary" ] || fail "missing binary: $binary"
done
# Both processes arm the mesh and verify enrollment credentials against the compiled root pin, so
# the binary under test must carry the fixture root. Cargo tracks option_env! as a rebuild input;
# a stale target with another pin gets one explicit rebuild, then a closed failure.
if ! grep -aqF "$ROOT_PUB" "$DEVICE_BIN"; then
    if [ -z "${SMOKE_NO_BUILD:-}" ] && [ -w "$ROOT/device/device/src/build_pin.rs" ]; then
        touch "$ROOT/device/device/src/build_pin.rs"
        (cd "$ROOT" && "$CARGO_BIN" build --manifest-path device/Cargo.toml -p summrise-device) \
            || fail "cargo build failed"
    fi
    grep -aqF "$ROOT_PUB" "$DEVICE_BIN" \
        || fail "the binary at $DEVICE_BIN was not built with the fixture root pin $ROOT_PUB (build with SUMMRISE_CONSOLE_GRANT_KEY=$ROOT_PUB)"
fi
pass "device binary carries the fixture root pin ($ROOT_PUB)"

# --- bind the fresh store, then seed the node's enrollment code and the two bearers ------------
if ! "$DEVICE_BIN" --designate-hub --data "$HUB_DATA" \
    >"$WORK/designate.out" 2>"$WORK/designate.err"; then
    sed 's/^/  designate: /' "$WORK/designate.err" >&2 || true
    fail "--designate-hub refused the fixture hub"
fi
if ! DESIGNATE_SUMMARY="$(python3 - "$WORK/designate.out" "$HUB_ID" <<'PY'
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
    raise SystemExit(f"a fresh store landed at epoch {epoch}, not 1")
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

# One-time enrollment code: the helper writes only its SHA-256 hash and the workspace owner into
# the control store's codes.json. The plaintext exists only in this script's memory and the
# node's one `--enroll` command, matching how the operator mints one for a machine.
ENROLL_CODE="$(python3 -c 'import secrets; print(secrets.token_hex(32))')" || fail "could not mint an enrollment code"
if ! CODE_OUT="$(bash "$ROOT/scripts/hub-entry-fixture.sh" seed-enroll-code --data "$HUB_DATA" --code "$ENROLL_CODE")"; then
    fail "the enrollment code could not be seeded"
fi
ENROLL_HASH="$(printf '%s\n' "$CODE_OUT" | sed -n 's/^enrollment_code_hash=//p')"
[ -n "$ENROLL_HASH" ] || fail "the fixture printed no enrollment_code_hash"
pass "seeded one enrollment code hash into the hub control store"

HUB_TOKEN_FILE="$WORK/hub-token"
NODE_TOKEN_FILE="$WORK/node-token"
if ! bash "$ROOT/scripts/hub-entry-fixture.sh" seed-token --data "$HUB_DATA" \
    --device "$HUB_ID" --token-out "$HUB_TOKEN_FILE" --name smoke-hub --role operator \
    --tools state.get,files.read >"$WORK/hub-token.out"; then
    fail "the hub bearer record could not be seeded"
fi
if ! bash "$ROOT/scripts/hub-entry-fixture.sh" seed-token --data "$HUB_DATA" \
    --device "$NODE_ID" --token-out "$NODE_TOKEN_FILE" --name smoke-node --role operator \
    --tools state.get,files.read >"$WORK/node-token.out"; then
    fail "the node bearer record could not be seeded"
fi
HUB_TOKEN="$(tr -d '\r\n' <"$HUB_TOKEN_FILE")" || fail "cannot read the hub bearer"
NODE_TOKEN="$(tr -d '\r\n' <"$NODE_TOKEN_FILE")" || fail "cannot read the node bearer"
for token in "$HUB_TOKEN" "$NODE_TOKEN"; do
    case "$token" in
        srm_*) [ "${#token}" -eq 68 ] || fail "a seeded bearer has the wrong length" ;;
        *) fail "a seeded bearer does not carry the srm_ prefix" ;;
    esac
done
pass "seeded device-scoped bearer records for the hub and the node"

# --- start the broker, relay and hub -----------------------------------------------------------
"$BROKER_BIN" --bind 127.0.0.1:0 >"$BROKER_LOG" 2>&1 &
BROKER_PID=$!
if ! BROKER_ADDR="$(read_bound_address "$BROKER_LOG" broker "$BROKER_PID" 10)"; then
    fail "the broker did not print its bound loopback address"
fi
BROKER_URL="http://$BROKER_ADDR"
pass "broker bound $BROKER_ADDR"

"$RELAY_BIN" --bind 127.0.0.1:0 >"$RELAY_LOG" 2>&1 &
RELAY_PID=$!
if ! RELAY_ADDR="$(read_bound_address "$RELAY_LOG" relay "$RELAY_PID" 10)"; then
    fail "the relay did not print its bound loopback address"
fi
pass "relay bound $RELAY_ADDR"

# The mesh dial and the route member are unconditional since S5 P4 retired the P5/C1 flags: no
# feature environment is needed to arm the hub's `/mcp/<device>` forwarding or the node's doors.
"$DEVICE_BIN" \
    --install "$HUB_INSTALL" --data "$HUB_DATA" --port "$HUB_PORT" \
    --mesh-broker "$BROKER_URL" --mesh-relay "$RELAY_ADDR" \
    >"$HUB_LOG" 2>&1 &
HUB_PID=$!

if ! wait_entry_200 /health entry-health 25; then
    fail "hub entry GET /health did not answer 200 within 25 s"
fi
HUB_HEALTH="$LAST_BODY"
cp "$HUB_HEALTH" "$WORK/hub-health-before.json" || fail "cannot copy the hub health document"
if ! python3 - "$HUB_HEALTH" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("status") != "ok" or document.get("entry") is not True:
    raise SystemExit(f"the hub entry is not healthy: {document}")
if document.get("role") != "hub" or document.get("scope") != "hub":
    raise SystemExit(f"the hub entry does not report role/scope hub: {document}")
if document.get("devices") != 1:
    raise SystemExit(f"a fresh designated hub reports {document.get('devices')} devices, not 1")
if not isinstance(document.get("version"), str):
    raise SystemExit(f"the hub entry has no version string: {document}")
PY
then
    fail "hub entry /health does not report status ok, entry true, role hub, devices 1"
fi
pass "hub entry is healthy: role hub, entry true, devices 1"

if ! wait_local_200 "http://127.0.0.1:$HUB_PORT/api/health" hub-api-health "$HUB_PID" 15; then
    fail "hub local /api/health did not answer 200 within 15 s"
fi
pass "hub local listener is healthy"

if ! wait_registered "$HUB_ID" "hub" "$HUB_PID" 30; then
    fail "the hub never registered on the mesh broker"
fi
pass "hub joined the mesh (broker holds $HUB_ID)"

# --- enroll the node through the hub entry -----------------------------------------------------
if ! "$DEVICE_BIN" --enroll "http://127.0.0.1:$ENTRY_PORT" "$ENROLL_CODE" \
    --data "$NODE_DATA" --install "$NODE_INSTALL" --allow-plaintext \
    >"$ENROLL_OUT_FILE" 2>"$ENROLL_ERR_FILE"; then
    fail "the node's real --enroll against the hub entry failed"
fi
ENROLL_OUT="$(tr -d '\r\n' <"$ENROLL_OUT_FILE")" || fail "cannot read the enrollment output"
if [ "$ENROLL_OUT" != "enrolled $NODE_ID" ]; then
    fail "the enrollment output was '$ENROLL_OUT', not 'enrolled $NODE_ID'"
fi
pass "node --enroll registered $NODE_ID through the hub entry"

# The two files enrollment writes, checked as the node will read them.
if ! ENROLL_FILES="$(python3 - "$NODE_DATA" "$NODE_ID" "http://127.0.0.1:$ENTRY_PORT" <<'PY'
import json
import os
import re
import sys

data, node_id, entry_url = sys.argv[1:4]

token_path = os.path.join(data, "console-token.json")
link_path = os.path.join(data, "console.json")
for path in (token_path, link_path):
    if not os.path.isfile(path):
        raise SystemExit(f"enrollment did not write {path}")
    mode = os.stat(path).st_mode & 0o777
    if mode != 0o600:
        raise SystemExit(f"{path} is mode {mode:o}, not 0600")

token_doc = json.load(open(token_path, encoding="utf-8"))
if token_doc.get("id") != node_id:
    raise SystemExit(f"console-token.json names id {token_doc.get('id')!r}, not the node {node_id}")
channel_token = token_doc.get("token") or ""
if not re.fullmatch(r"[0-9a-f]{64}", channel_token):
    raise SystemExit("console-token.json's channel token is not 64 lowercase hex")
enrollment = token_doc.get("enrollment")
if not isinstance(enrollment, dict):
    raise SystemExit(f"console-token.json carries no verified enrollment credential: {token_doc}")
subkey = token_doc.get("subkey")
if not isinstance(subkey, dict):
    raise SystemExit(f"console-token.json carries no epoch subkey certificate: {token_doc}")
if subkey.get("epoch") != 1:
    raise SystemExit(f"the enrollment subkey certificate is epoch {subkey.get('epoch')}, not 1")
if len(subkey.get("public_key") or "") != 64 or len(subkey.get("signature") or "") != 128:
    raise SystemExit(f"the subkey certificate shape is wrong: {subkey}")

link = json.load(open(link_path, encoding="utf-8"))
if link.get("url") != entry_url:
    raise SystemExit(f"console.json points at {link.get('url')!r}, not {entry_url!r}")
if "allow_plaintext" in link or "token_file" in link:
    raise SystemExit(f"console.json still carries retired console members: {link}")
print("console-token.json: id + token + epoch-1 enrollment credential and subkey (console-free boot source); console.json: hub origin only, no retired console members")
PY
)"; then
    fail "the enrollment files are not the verified deployment link the node expects"
fi
pass "enrollment wrote the 0600 deployment link ($ENROLL_FILES)"

# The one-time code is spent: the control store no longer holds its hash.
if ! SPENT_SUMMARY="$(python3 - "$HUB_DATA/control/codes.json" "$ENROLL_HASH" <<'PY'
import json
import sys

codes = json.load(open(sys.argv[1], encoding="utf-8"))
if not isinstance(codes, list):
    raise SystemExit("codes.json is not a JSON list")
spent = sys.argv[2]
remaining = [row for row in codes if isinstance(row, dict) and row.get("code_hash") == spent]
if remaining:
    raise SystemExit(f"the enrollment code is still outstanding after enrollment: {remaining}")
print(f"{len(codes)} code(s) outstanding, the used hash is gone")
PY
)"; then
    fail "the enrollment code was not consumed from the control store"
fi
pass "enrollment consumed the one-time code ($SPENT_SUMMARY)"

# The hub's control audit index carries the register row (its Entry shape: kind + device_id +
# status): S4b writes every control, entry-auth and MCP-door row to `<hub data>/audit.db`, the
# append-only record beside the ingress-only `events.jsonl`.
if ! REGISTER_SUMMARY="$(python3 - "$HUB_DATA/audit.db" "$NODE_ID" <<'PY'
import json
import sqlite3
import sys
import time

path, node_id = sys.argv[1], sys.argv[2]
deadline = time.time() + 10
matches = []
while time.time() < deadline:
    matches = []
    try:
        connection = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
        for (text,) in connection.execute("SELECT json FROM feed ORDER BY seq"):
            try:
                row = json.loads(text)
            except Exception:
                continue
            if row.get("kind") == "register" and row.get("device_id") == node_id:
                matches.append(row)
        connection.close()
    except sqlite3.Error:
        pass
    if matches:
        break
    time.sleep(0.1)
else:
    raise SystemExit("no register row for the node in the hub audit index")
if len(matches) != 1:
    raise SystemExit(f"expected one register row for the node, found {len(matches)}: {matches}")
row = matches[0]
if row.get("status") != 200:
    raise SystemExit(f"the register row is status {row.get('status')}, not 200: {row}")
if not isinstance(row.get("ts_ms"), int):
    raise SystemExit(f"the register row has no integer timestamp: {row}")
print(f"register row at ts_ms {row['ts_ms']}, status 200")
PY
)"; then
    fail "the hub audit index does not record the node registration"
fi
pass "hub audit.db records the node register row ($REGISTER_SUMMARY)"

# Hub health now counts the hub row and the enrolled node: devices 2.
if ! DEVICES_SUMMARY="$(python3 - "$ENTRY_PORT" <<'PY'
import json
import sys
import time
import urllib.request

port = sys.argv[1]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
deadline = time.time() + 15
last = None
while time.time() < deadline:
    try:
        request = urllib.request.Request(
            f"http://127.0.0.1:{port}/health",
            headers={"Host": f"localhost:{port}"},
        )
        last = json.load(opener.open(request, timeout=3))
        if last.get("devices") == 2:
            print(f"devices {last['devices']}, entry {last['entry']}, status {last['status']}")
            raise SystemExit(0)
    except SystemExit:
        raise
    except Exception as error:
        last = {"error": str(error)}
    time.sleep(0.2)
raise SystemExit(f"hub entry /health never reached devices 2: {last}")
PY
)"; then
    fail "hub entry /health did not count the enrolled node"
fi
pass "hub entry /health counts the enrolled node ($DEVICES_SUMMARY)"

# --- start the node and join the mesh ----------------------------------------------------------
"$DEVICE_BIN" \
    --install "$NODE_INSTALL" --data "$NODE_DATA" --port "$NODE_PORT" \
    --mesh-broker "$BROKER_URL" --mesh-relay "$RELAY_ADDR" \
    >"$NODE_LOG" 2>&1 &
NODE_PID=$!

if ! wait_local_200 "http://127.0.0.1:$NODE_PORT/api/health" node-api-health "$NODE_PID" 20; then
    fail "node /api/health did not answer 200 within 20 s"
fi
if ! python3 - "$WORK/http/node-api-health.body" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
if document.get("status") != "ok":
    raise SystemExit(f"node /api/health is not ok: {document}")
if document.get("role") != "node" or document.get("scope") != "local":
    raise SystemExit(f"node /api/health does not report role node/scope local: {document}")
PY
then
    fail "node /api/health does not report the node's local scope"
fi
pass "node is serving its local API with the node role"

if ! wait_registered "$NODE_ID" "node" "$NODE_PID" 40; then
    fail "the node never registered on the mesh broker"
fi
pass "node joined the mesh (broker holds $NODE_ID)"

# --- remote call: node bearer at /mcp/<node> -> hub forwards over the mesh -> node executes ----
# Readiness: the first successful tools/list through the door proves the mesh route is usable;
# it writes ingress rows but no target audit pair (O23's filter: tools/list is not a call). Once
# it answers, the measured state.get call is the only new ingress row.
TOOLS_LIST='{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
READY=""
deadline=$((SECONDS + 60))
while [ "$SECONDS" -lt "$deadline" ]; do
    if ! process_alive "$NODE_PID" || ! process_alive "$HUB_PID"; then
        fail "a device exited while waiting for the remote door to become ready"
    fi
    mcp_post remote-ready "$NODE_ID" "$NODE_TOKEN" "$TOOLS_LIST"
    if [ "$LAST_STATUS" = "200" ] && jsonrpc_message "$LAST_BODY" >"$WORK/http/remote-ready.json" 2>/dev/null; then
        if python3 - "$WORK/http/remote-ready.json" <<'PY'
import json
import sys

message = json.load(open(sys.argv[1], encoding="utf-8"))
result = message.get("result")
if not isinstance(result, dict) or not isinstance(result.get("tools"), list):
    raise SystemExit(f"the remote door answered no tools/list result: {message}")
PY
        then
            READY=1
            break
        fi
    fi
    sleep 0.5
done
[ -n "$READY" ] || fail "remote /mcp/<node> tools/list did not answer 200 within 60 s (mesh route not usable)"
pass "remote /mcp/<node> tools/list answered through the hub and mesh"

# Snapshot the row counts, then make the measured remote call.
if ! REMOTE_BEFORE="$(python3 - "$HUB_DATA/events.jsonl" "$NODE_DATA/events.jsonl" <<'PY'
import json
import sys


def rows(path):
    out = []
    try:
        for line in open(path, encoding="utf-8"):
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return out


hub, node = rows(sys.argv[1]), rows(sys.argv[2])
print(
    sum(1 for row in hub if row.get("kind") == "entry_route"),
    sum(1 for row in hub if row.get("event") == "begin"),
    sum(1 for row in node if row.get("event") == "begin"),
)
PY
)"; then
    fail "cannot snapshot the audit row counts before the remote call"
fi
read -r REMOTE_INGRESS_BEFORE REMOTE_HUB_BEGINS_BEFORE REMOTE_NODE_BEGINS_BEFORE <<<"$REMOTE_BEFORE"

REMOTE_CALL='{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"state.get","arguments":{}}}'
mcp_post remote-state-get "$NODE_ID" "$NODE_TOKEN" "$REMOTE_CALL"
if [ "$LAST_STATUS" != "200" ]; then
    fail "remote /mcp/<node> state.get expected HTTP 200, got ${LAST_STATUS:-<none>}"
fi
cp "$LAST_BODY" "$WORK/http/remote-state-get.saved" || fail "cannot save the remote response"
REMOTE_BYTES="$(wc -c <"$WORK/http/remote-state-get.saved" | tr -d ' ')"
if ! jsonrpc_message "$WORK/http/remote-state-get.saved" >"$WORK/http/remote-state-get.json"; then
    fail "remote state.get did not answer a JSON-RPC message"
fi
if ! python3 - "$WORK/http/remote-state-get.json" <<'PY'
import json
import sys

message = json.load(open(sys.argv[1], encoding="utf-8"))
if "error" in message:
    raise SystemExit(f"remote state.get returned a JSON-RPC error: {message['error']}")
result = message.get("result")
if not isinstance(result, dict) or result.get("isError") is True:
    raise SystemExit(f"remote state.get returned no successful result: {message}")
content = result.get("content")
text = content[0].get("text") if isinstance(content, list) and content and isinstance(content[0], dict) else None
if not isinstance(text, str):
    raise SystemExit(f"remote state.get returned no text content: {message}")
try:
    inner = json.loads(text)
except Exception as error:
    raise SystemExit(f"remote state.get text is not JSON: {error}: {text[:500]}")
health = inner.get("health") if isinstance(inner, dict) else None
if not isinstance(health, dict) or health.get("status") != "ok":
    raise SystemExit(f"remote state.get health is not ok: {inner}")
print(f"health.status {health['status']}, keys {', '.join(sorted(inner)[:8])}")
PY
then
    fail "remote state.get did not return a healthy state snapshot"
fi
pass "remote /mcp/<node> state.get answered 200 with a healthy state snapshot ($REMOTE_BYTES bytes)"

if ! REMOTE_AUDIT="$(python3 - "$HUB_DATA/events.jsonl" "$NODE_DATA/events.jsonl" \
    "$REMOTE_INGRESS_BEFORE" "$REMOTE_HUB_BEGINS_BEFORE" "$REMOTE_NODE_BEGINS_BEFORE" \
    "$NODE_ID" "mcp.device" "$REMOTE_BYTES" "node" "$HUB_ID" <<'PY'
import json
import re
import sys
import time

hub_path, node_path = sys.argv[1], sys.argv[2]
before_ingress, before_hub_begins, before_node_begins = (int(value) for value in sys.argv[3:6])
target, route, expected_bytes, pair_on, peer = sys.argv[6:11]
expected_bytes = int(expected_bytes)


def rows(path):
    out = []
    try:
        for line in open(path, encoding="utf-8"):
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return out


deadline = time.time() + 20
while time.time() < deadline:
    hub, node = rows(hub_path), rows(node_path)
    ingresses = [row for row in hub if row.get("kind") == "entry_route"]
    if len(ingresses) > before_ingress:
        break
    time.sleep(0.2)
else:
    raise SystemExit(f"no new entry_route ingress row on the hub within 20 s (had {before_ingress})")

if len(ingresses) != before_ingress + 1:
    new_rows = ingresses[before_ingress:]
    raise SystemExit(
        f"expected exactly one new ingress row, found {len(ingresses) - before_ingress}: {new_rows}"
    )
ingress = ingresses[-1]
if not re.fullmatch(r"[0-9a-f]{32}", str(ingress.get("trace") or "")):
    raise SystemExit(f"the ingress trace is not 32 lowercase hex: {ingress}")
trace = ingress["trace"]
for key, expected in (("route", route), ("target", target), ("status", 200)):
    if ingress.get(key) != expected:
        raise SystemExit(f"ingress {key} is {ingress.get(key)!r}, not {expected!r}: {ingress}")
if ingress.get("bytes") != expected_bytes:
    raise SystemExit(
        f"ingress bytes is {ingress.get('bytes')!r}, not the answered body length {expected_bytes}: {ingress}"
    )

hub_begins = [row for row in hub if row.get("event") == "begin"]
node_begins = [row for row in node if row.get("event") == "begin"]
source, other = (node, hub) if pair_on == "node" else (hub, node)
source_name = "node" if pair_on == "node" else "hub"
source_begins = node_begins if pair_on == "node" else hub_begins
other_begins = hub_begins if pair_on == "node" else node_begins

# Exactly one new target pair on the expected side, and none on the other side.
if pair_on == "node" and len(hub_begins) != before_hub_begins:
    raise SystemExit(f"the hub wrote a target pair for a remote call: {hub_begins[before_hub_begins:]}")
if pair_on == "hub" and len(node_begins) != before_node_begins:
    raise SystemExit(f"the node wrote a target pair for a hub self call: {node_begins[before_node_begins:]}")
expected_source = before_node_begins if pair_on == "node" else before_hub_begins
if len(source_begins) != expected_source + 1:
    raise SystemExit(
        f"expected exactly one new {source_name} begin row, found {len(source_begins) - expected_source}: {source_begins[expected_source:]}"
    )
if any(row.get("call") == trace for row in other_begins):
    raise SystemExit(f"the {('hub' if pair_on == 'node' else 'node')} wrote a target begin for {trace}")

deadline = time.time() + 20
while time.time() < deadline:
    hub, node = rows(hub_path), rows(node_path)
    source = node if pair_on == "node" else hub
    begins = [row for row in source if row.get("event") == "begin" and row.get("call") == trace]
    if begins:
        ends = [row for row in source if row.get("event") == "end" and row.get("id") == begins[0].get("id")]
        if ends:
            break
    time.sleep(0.2)
else:
    raise SystemExit(f"no complete begin/end pair for {trace} on the {source_name} within 20 s")

if len(begins) != 1 or len(ends) != 1:
    raise SystemExit(f"expected one begin and one end for {trace}: begins={begins} ends={ends}")
begin, end = begins[0], ends[0]
if begin.get("decision") != "allow":
    raise SystemExit(f"target begin is not an allow: {begin}")
if begin.get("tool") != "state.get":
    raise SystemExit(f"target begin tool is {begin.get('tool')!r}, not state.get: {begin}")
if begin.get("transport") != "mesh" or end.get("transport") != "mesh":
    raise SystemExit(f"target pair transport is not mesh: begin={begin} end={end}")
if begin.get("peer") != peer or end.get("peer") != peer:
    raise SystemExit(f"target pair peer is not {peer}: begin={begin} end={end}")
if end.get("ok") is not True:
    raise SystemExit(f"target end is not ok: {end}")
if not isinstance(begin.get("id"), int) or begin["id"] != end.get("id"):
    raise SystemExit(f"target pair ids do not match: begin={begin} end={end}")
print(
    f"ingress trace {trace}, bytes {ingress['bytes']}, {source_name} pair id {begin['id']} "
    f"(allow, mesh, peer {peer[:12]}…, end ok)"
)
PY
)"; then
    fail "the remote call did not leave exactly one ingress row and one mesh target pair on the node"
fi
pass "remote call audit is consistent ($REMOTE_AUDIT)"

if ! REMOTE_RECORD="$(python3 - "$NODE_DATA/record.db" <<'PY'
import json
import sqlite3
import sys
import time
from pathlib import Path

path = Path(sys.argv[1]).resolve()
deadline = time.time() + 20
while time.time() < deadline:
    connection = sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)
    try:
        rows = []
        for seq, raw in connection.execute("SELECT seq,json FROM feed ORDER BY seq"):
            row = json.loads(raw)
            if type(seq) is not int or seq <= 0 or not isinstance(row, dict):
                continue
            if type(row.get("seq")) is not int or row["seq"] != seq or row.get("v") != 1:
                continue
            rows.append((seq, row))
    finally:
        connection.close()
    started = [
        (seq, row)
        for seq, row in rows
        if row.get("type") == "call.started"
        and (row.get("trace") or {}).get("call")
        and (row.get("payload") or {}).get("tool") == "state.get"
    ]
    if started:
        seq, row = started[-1]
        call = row["trace"]["call"]
        finished = [
            (fseq, frow)
            for fseq, frow in rows
            if frow.get("type") == "call.finished"
            and (frow.get("trace") or {}).get("call") == call
            and (frow.get("payload") or {}).get("ok") is True
        ]
        if finished and seq < finished[-1][0]:
            has_device_started = any(frow.get("type") == "device.started" for _, frow in rows)
            print(
                f"trace {call} pairs {seq} -> {finished[-1][0]}, "
                f"device.started {'present' if has_device_started else 'MISSING'}"
            )
            raise SystemExit(0 if has_device_started else 1)
    time.sleep(0.2)
raise SystemExit("the node record.db has no successful state.get call pair")
PY
)"; then
    fail "the node record.db has no successful state.get call pair and device.started"
fi
pass "node journal record.db records the remote call pair ($REMOTE_RECORD)"

# --- self call: hub bearer at /mcp/<hub> -> the hub executes without dialing -------------------
if ! SELF_BEFORE="$(python3 - "$HUB_DATA/events.jsonl" "$NODE_DATA/events.jsonl" <<'PY'
import json
import sys


def rows(path):
    out = []
    try:
        for line in open(path, encoding="utf-8"):
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return out


hub, node = rows(sys.argv[1]), rows(sys.argv[2])
print(
    sum(1 for row in hub if row.get("kind") == "entry_route"),
    sum(1 for row in hub if row.get("event") == "begin"),
    sum(1 for row in node if row.get("event") == "begin"),
)
PY
)"; then
    fail "cannot snapshot the audit row counts before the self call"
fi
read -r SELF_INGRESS_BEFORE SELF_HUB_BEGINS_BEFORE SELF_NODE_BEGINS_BEFORE <<<"$SELF_BEFORE"

SELF_CALL='{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"state.get","arguments":{}}}'
mcp_post self-state-get "$HUB_ID" "$HUB_TOKEN" "$SELF_CALL"
if [ "$LAST_STATUS" != "200" ]; then
    fail "self /mcp/<hub> state.get expected HTTP 200, got ${LAST_STATUS:-<none>}"
fi
cp "$LAST_BODY" "$WORK/http/self-state-get.saved" || fail "cannot save the self response"
SELF_BYTES="$(wc -c <"$WORK/http/self-state-get.saved" | tr -d ' ')"
if ! jsonrpc_message "$WORK/http/self-state-get.saved" >"$WORK/http/self-state-get.json"; then
    fail "self state.get did not answer a JSON-RPC message"
fi
if ! python3 - "$WORK/http/self-state-get.json" <<'PY'
import json
import sys

message = json.load(open(sys.argv[1], encoding="utf-8"))
if "error" in message:
    raise SystemExit(f"self state.get returned a JSON-RPC error: {message['error']}")
result = message.get("result")
if not isinstance(result, dict) or result.get("isError") is True:
    raise SystemExit(f"self state.get returned no successful result: {message}")
content = result.get("content")
text = content[0].get("text") if isinstance(content, list) and content and isinstance(content[0], dict) else None
if not isinstance(text, str):
    raise SystemExit(f"self state.get returned no text content: {message}")
try:
    inner = json.loads(text)
except Exception as error:
    raise SystemExit(f"self state.get text is not JSON: {error}: {text[:500]}")
health = inner.get("health") if isinstance(inner, dict) else None
if not isinstance(health, dict) or health.get("status") != "ok":
    raise SystemExit(f"self state.get health is not ok: {inner}")
print(f"health.status {health['status']}")
PY
then
    fail "self state.get did not return a healthy state snapshot"
fi
pass "self /mcp/<hub> state.get answered 200 with a healthy state snapshot ($SELF_BYTES bytes)"

if ! SELF_AUDIT="$(python3 - "$HUB_DATA/events.jsonl" "$NODE_DATA/events.jsonl" \
    "$SELF_INGRESS_BEFORE" "$SELF_HUB_BEGINS_BEFORE" "$SELF_NODE_BEGINS_BEFORE" \
    "$HUB_ID" "mcp.device" "$SELF_BYTES" "hub" "$HUB_ID" <<'PY'
import json
import re
import sys
import time

hub_path, node_path = sys.argv[1], sys.argv[2]
before_ingress, before_hub_begins, before_node_begins = (int(value) for value in sys.argv[3:6])
target, route, expected_bytes, pair_on, peer = sys.argv[6:11]
expected_bytes = int(expected_bytes)


def rows(path):
    out = []
    try:
        for line in open(path, encoding="utf-8"):
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return out


deadline = time.time() + 20
while time.time() < deadline:
    hub, node = rows(hub_path), rows(node_path)
    ingresses = [row for row in hub if row.get("kind") == "entry_route"]
    if len(ingresses) > before_ingress:
        break
    time.sleep(0.2)
else:
    raise SystemExit(f"no new entry_route ingress row on the hub within 20 s (had {before_ingress})")

if len(ingresses) != before_ingress + 1:
    raise SystemExit(
        f"expected exactly one new ingress row, found {len(ingresses) - before_ingress}: {ingresses[before_ingress:]}"
    )
ingress = ingresses[-1]
if not re.fullmatch(r"[0-9a-f]{32}", str(ingress.get("trace") or "")):
    raise SystemExit(f"the ingress trace is not 32 lowercase hex: {ingress}")
trace = ingress["trace"]
for key, expected in (("route", route), ("target", target), ("status", 200)):
    if ingress.get(key) != expected:
        raise SystemExit(f"ingress {key} is {ingress.get(key)!r}, not {expected!r}: {ingress}")
if ingress.get("bytes") != expected_bytes:
    raise SystemExit(
        f"ingress bytes is {ingress.get('bytes')!r}, not {expected_bytes}: {ingress}"
    )

hub_begins = [row for row in hub if row.get("event") == "begin"]
node_begins = [row for row in node if row.get("event") == "begin"]
if len(node_begins) != before_node_begins:
    raise SystemExit(f"the node wrote a target pair for a hub self call: {node_begins[before_node_begins:]}")
if len(hub_begins) != before_hub_begins + 1:
    raise SystemExit(
        f"expected one new hub begin row, found {len(hub_begins) - before_hub_begins}: {hub_begins[before_hub_begins:]}"
    )
if any(row.get("call") == trace for row in node_begins):
    raise SystemExit(f"the node wrote a target begin for the hub self call {trace}")

deadline = time.time() + 20
while time.time() < deadline:
    hub = rows(hub_path)
    begins = [row for row in hub if row.get("event") == "begin" and row.get("call") == trace]
    if begins:
        ends = [row for row in hub if row.get("event") == "end" and row.get("id") == begins[0].get("id")]
        if ends:
            break
    time.sleep(0.2)
else:
    raise SystemExit(f"no complete hub begin/end pair for {trace} within 20 s")

if len(begins) != 1 or len(ends) != 1:
    raise SystemExit(f"expected one hub begin and one hub end for {trace}: begins={begins} ends={ends}")
begin, end = begins[0], ends[0]
if begin.get("decision") != "allow":
    raise SystemExit(f"hub target begin is not an allow: {begin}")
if begin.get("tool") != "state.get":
    raise SystemExit(f"hub target begin tool is {begin.get('tool')!r}, not state.get: {begin}")
if begin.get("transport") != "mesh" or end.get("transport") != "mesh":
    raise SystemExit(f"hub target pair transport is not mesh: begin={begin} end={end}")
if begin.get("peer") != peer or end.get("peer") != peer:
    raise SystemExit(f"hub target pair peer is not {peer}: begin={begin} end={end}")
if end.get("ok") is not True:
    raise SystemExit(f"hub target end is not ok: {end}")
if not isinstance(begin.get("id"), int) or begin["id"] != end.get("id"):
    raise SystemExit(f"hub target pair ids do not match: begin={begin} end={end}")
print(
    f"ingress trace {trace}, bytes {ingress['bytes']}, hub pair id {begin['id']} "
    f"(allow, mesh, peer {peer[:12]}…, end ok); node untouched"
)
PY
)"; then
    fail "the self call did not leave exactly one ingress row and one hub target pair"
fi
pass "self call audit is consistent ($SELF_AUDIT)"

if ! SELF_RECORD="$(python3 - "$HUB_DATA/record.db" <<'PY'
import json
import sqlite3
import sys
import time
from pathlib import Path

path = Path(sys.argv[1]).resolve()
deadline = time.time() + 20
while time.time() < deadline:
    connection = sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)
    try:
        rows = []
        for seq, raw in connection.execute("SELECT seq,json FROM feed ORDER BY seq"):
            row = json.loads(raw)
            if type(seq) is not int or seq <= 0 or not isinstance(row, dict):
                continue
            if type(row.get("seq")) is not int or row["seq"] != seq or row.get("v") != 1:
                continue
            rows.append((seq, row))
    finally:
        connection.close()
    started = [
        (seq, row)
        for seq, row in rows
        if row.get("type") == "call.started"
        and (row.get("trace") or {}).get("call")
        and (row.get("payload") or {}).get("tool") == "state.get"
    ]
    if len(started) >= 1:
        # The self call is the newest state.get pair on the hub (a hub has executed no remote call).
        seq, row = started[-1]
        call = row["trace"]["call"]
        finished = [
            (fseq, frow)
            for fseq, frow in rows
            if frow.get("type") == "call.finished"
            and (frow.get("trace") or {}).get("call") == call
            and (frow.get("payload") or {}).get("ok") is True
        ]
        if finished and seq < finished[-1][0]:
            has_device_started = any(frow.get("type") == "device.started" for _, frow in rows)
            print(
                f"trace {call} pairs {seq} -> {finished[-1][0]}, "
                f"device.started {'present' if has_device_started else 'MISSING'}"
            )
            raise SystemExit(0 if has_device_started else 1)
    time.sleep(0.2)
raise SystemExit("the hub record.db has no successful self state.get call pair")
PY
)"; then
    fail "the hub record.db has no successful self-call pair and device.started"
fi
pass "hub journal record.db records the self call pair ($SELF_RECORD)"

printf 'SMOKE OK\n'
