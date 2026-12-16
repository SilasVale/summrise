#!/usr/bin/env bash
# C5b M5 epoch-rotation drill — real processes, loopback only, fixture custody (no host writes).
#
#   scripts/deploy/c5b-m4m5-drill.sh \
#       [--evidence-dir DIR] [--work-dir DIR] [--keep] [--no-build] [--bin-dir DIR] [--ports-auto]
#
# What it does
#   1. Builds (or reuses) `summrise-device`, `summrise-broker`, `summrise-relay` with the public
#      O23/ceremony fixture root pinned at build time (`SUMMRISE_CONSOLE_GRANT_KEY`, never a
#      production seed). A supplied binary without that pin is refused: a production candidate
#      must never be exercised against a test root.
#   2. Builds a fresh temporary hub store with the real M4a ceremony CLI: `--subkey-init` and
#      holder-signed `--sign-subkey` for epoch 1 and a pre-staged epoch 2, then `--designate-hub`.
#      A fixture one-time enrollment code per node is seeded in the control store's `codes.json`.
#   3. Starts a loopback broker and relay, the hub role at epoch 1, enrolls two nodes through the
#      hub entry's real `POST /devices` (`summrise-device --enroll`), and starts both nodes. Each
#      node boots from its minted enrollment credential (staged at epoch 1) and confirms epoch 1
#      from the hub's P7 control-state broadcast (no console process or console channel).
#   4. Mints a pre-bump epoch-1-bound token and a legacy (`grant_epoch` absent) token into the
#      stopped store, proves both at epoch 1, then backs up the epoch-1 state and rehearses a
#      rollback *before* confirmation: nodes stopped, hub bumped 1->2 and started, then restored
#      to epoch 1 and reopened; epoch-1 token works again and both nodes confirm epoch 1.
#   5. Runs the real rotation: negative bump controls (wrong `--expect-epoch`,
#      `--root-public-key-file` mismatch, wrong-epoch certificate), then the offline
#      `--control-bump-epoch --expect-epoch 1` bump. A fresh epoch-2-bound token is minted after
#      the bump. The hub is restarted at epoch 2; node A confirms normally while node B's pin
#      write is obstructed (a directory at `workspace-pin.json.tmp`), proving `/api/health` and
#      `/api/status` degrade to 503 `{"status":"degraded","reason":"pin: pin_io"}` and the drill
#      verdict fails. After clearing the obstruction and restarting node B with
#      `SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH=2`, it confirms and persists epoch 2.
#   6. Asserts P7/no-D3 and revocation boundaries: both nodes persist `workspace-pin.json`
#      (`grant_epoch` 2, `confirmed_at_ms`), write no refusal audit row for the admitted fact, keep
#      the enrollment credential unchanged, and never write `peer-revocations.json` (revocations
#      are not carried over P7).
#   7. Token evidence: the pre-bump epoch-1 token is refused 401 (the hub audit index, S4b
#      `<hub>/audit.db`, records one `denied` row `stale_epoch`), the legacy token still returns
#      200, and the fresh epoch-2 token returns 200 through the hub entry to the node.
#   8. Records the post-confirmation rollback refusal: the epoch-1 backup is restored and the hub
#      reopened at epoch 1; each node refuses the below-floor epoch-1 fact (`bad_grant`, audited),
#      keeps its epoch-2 pin byte-for-byte and stays healthy. Restoring the epoch-2 state recovers
#      the drill without touching any pin file.
#   9. Writes machine-readable evidence under `--evidence-dir` (default
#      `/mnt/build/lanes24/c5b-m4m5-drill/<UTC>`): `preflight.txt`, `drill.jsonl` (one JSON line
#      per check), `drill-summary.json`, `custody-t0-readiness.json` (schema
#      `summrise-custody-t0-v1`, fixture only: the two root-signed subkey certificates are
#      anchor-chain maintenance and do NOT count toward T0; no root-signed acceptance document
#      exists), token proof JSONs, pin snapshots, role snapshot and the hub/node/broker/relay logs.
#
# Safety / limits
#   - Loopback only: the hub entry, hub local API, both node APIs, broker and relay bind
#     127.0.0.1; no public port, no `--allow-public-bind`, no host file outside the temp workdir
#     and the evidence directory. No systemd, no root, no vm2/9VH contact.
#   - The fixture root seed is the public test root `[0x31;32]` (the same one the O23 fixture and
#     ceremony tests pin), written 0600 into the temp workdir and removed on exit; it is not a
#     production secret and never reaches the evidence directory.
#   - Exits 0 and prints `DRILL OK` only when every check passed; any failure exits 1 and records
#     the failed step. Exit 2 on usage/configuration error.
#
# This is the fixture drill; the live vm2 window drill (B7) is the runbook in
# `/mnt/build/lanes24/m5-drill.md` and is NOT executed by this script.

set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# The public fixture root (the O23/ceremony test pin): [0x31; 32] and its Ed25519 public key.
# This is a test key, never a production root; the build pin must equal it.
FIXTURE_ROOT_SEED_HEX="3131313131313131313131313131313131313131313131313131313131313131"
FIXTURE_ROOT_PUB="48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd"
HUB_IDENTITY_SEED_HEX="3333333333333333333333333333333333333333333333333333333333333333"

EVIDENCE_ROOT="${M5_DRILL_EVIDENCE_ROOT:-/mnt/build/lanes24/c5b-m4m5-drill}"
EVIDENCE_DIR=""
WORKDIR=""
KEEP=0
BUILD=1
BIN_DIR=""
PORTS_AUTO=0

ENTRY_PORT=17736
HUB_API_PORT=17737
NODE_A_PORT=17738
NODE_B_PORT=17739
BROKER_PORT=18443
RELAY_PORT=18444

HUB_PID=""
NODE_A_PID=""
NODE_B_PID=""
BROKER_PID=""
RELAY_PID=""
NODE_A_ID=""
NODE_B_ID=""
WS=""
STARTED_AT=""
STARTED_EPOCH=""

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }
say() { printf 'drill: %s\n' "$*"; }
die_usage() { printf 'c5b-m4m5-drill: %s\n' "$*" >&2; exit 2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --evidence-dir) [ $# -ge 2 ] || die_usage "--evidence-dir needs a path"; EVIDENCE_DIR="$2"; shift ;;
    --work-dir) [ $# -ge 2 ] || die_usage "--work-dir needs a path"; WORKDIR="$2"; shift ;;
    --keep) KEEP=1 ;;
    --no-build) BUILD=0 ;;
    --bin-dir) [ $# -ge 2 ] || die_usage "--bin-dir needs a path"; BIN_DIR="$2"; BUILD=0; shift ;;
    --ports-auto) PORTS_AUTO=1 ;;
    --help|-h) usage; exit 0 ;;
    *) die_usage "unknown argument '$1' (try --help)" ;;
  esac
  shift
done

if [ -z "$WORKDIR" ]; then
  WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/c5b-m4m5-drill.XXXXXX")"
  KEEP_WORKDIR=0
else
  mkdir -p "$WORKDIR"
  chmod 700 "$WORKDIR"
  KEEP_WORKDIR=1
fi
WORK="${WORKDIR}/run"
rm -rf "$WORK"
mkdir -p "$WORK/logs" "$WORK/secrets" "$WORK/backup" "$WORK/pins"
chmod 700 "$WORK"

if [ -z "$EVIDENCE_DIR" ]; then
  EVIDENCE_DIR="$EVIDENCE_ROOT/$(date -u +%Y%m%dT%H%M%SZ)"
fi
if [ -d "$EVIDENCE_DIR" ] && [ -n "$(ls -A "$EVIDENCE_DIR" 2>/dev/null || true)" ]; then
  printf 'c5b-m4m5-drill: evidence directory %s is not empty; choose a fresh --evidence-dir\n' "$EVIDENCE_DIR" >&2
  exit 2
fi
mkdir -p "$EVIDENCE_DIR/logs" "$EVIDENCE_DIR/pins"
chmod 700 "$EVIDENCE_DIR"

HUB_DATA="$WORK/hub/data"
HUB_INSTALL="$WORK/hub/install"
HUB_LOGS="$WORK/logs"
NODE_A_DATA="$WORK/node-a/data"
NODE_A_INSTALL="$WORK/node-a/install"
NODE_B_DATA="$WORK/node-b/data"
NODE_B_INSTALL="$WORK/node-b/install"
ROOT_SEED_FILE="$WORK/holder/root.seed"
HUB_BROKER="http://127.0.0.1:$BROKER_PORT"
HUB_RELAY="127.0.0.1:$RELAY_PORT"

# ---------------------------------------------------------------------------------------------
# Embedded Python helper: fixture JSON/private-file writes, evidence JSONL, probes.
# It never prints a token, seed or code; every private write is 0600.
# ---------------------------------------------------------------------------------------------
cat >"$WORK/helper.py" <<'PY'
#!/usr/bin/env python3
import datetime
import hashlib
import json
import os
import secrets
import socket
import sys
import time


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def utc_ms():
    return int(time.time() * 1000)


def die(msg, code=1):
    print(f"helper: {msg}", file=sys.stderr)
    sys.exit(code)


def write_private(path, text):
    parent = os.path.dirname(path)
    if parent:
        os.makedirs(parent, exist_ok=True, mode=0o700)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(text)
    finally:
        try:
            os.chmod(path, 0o600)
        except OSError:
            pass


def read_json(path):
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return json.load(handle)
    except OSError as exc:
        die(f"cannot read {path}: {exc}")
    except ValueError as exc:
        die(f"{path} is not JSON: {exc}")


def parse_kv(items):
    out = {}
    for item in items:
        if "=" not in item:
            die(f"expected key=value, got {item!r}")
        key, value = item.split("=", 1)
        if value.startswith("@"):
            out[key] = read_json(value[1:])
        else:
            try:
                out[key] = json.loads(value)
            except ValueError:
                out[key] = value
    return out


def scalar(value):
    if isinstance(value, str):
        return value
    return json.dumps(value, separators=(",", ":"), sort_keys=True)


def cmd_port_free(args):
    if len(args) != 1:
        die("port-free <port>")
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    # The runtime listeners set SO_REUSEADDR; match that so TIME_WAIT from a previous drill run
    # does not read as a live listener. A real listener on the port still makes bind fail.
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        sock.bind(("127.0.0.1", int(args[0])))
    except OSError:
        return 1
    finally:
        sock.close()
    return 0


def cmd_free_port(_args):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.bind(("127.0.0.1", 0))
    print(sock.getsockname()[1])
    sock.close()
    return 0


def cmd_seed_codes(args):
    if len(args) < 4:
        die("seed-codes <codes.json> <workspace> <expires_at_ms> <code>...")
    path, workspace, expires, *codes = args
    rows = [
        {
            "code_hash": hashlib.sha256(code.encode("utf-8")).hexdigest(),
            "expires_at_ms": int(expires),
            "workspace": workspace,
        }
        for code in codes
    ]
    write_private(path, json.dumps(rows, separators=(",", ":")))
    return 0


def cmd_mint_token(args):
    if len(args) != 6:
        die("mint-token <tokens.json> <workspace> <token_file> <name> <device_id> <grant_epoch|none>")
    tokens_path, workspace, token_file, name, device_id, grant_epoch = args
    existing = []
    if os.path.exists(tokens_path):
        existing = read_json(tokens_path)
        if not isinstance(existing, list):
            die(f"{tokens_path} is not a token-store list")
    plaintext = "srm_" + secrets.token_hex(32)
    record = {
        "id": secrets.token_hex(32),
        "name": name,
        "kind": "device",
        "device_id": device_id,
        "tools": ["state.get"],
        "allow_destructive": False,
        "created_at_ms": utc_ms(),
        "owner_hex": workspace,
        "hash": hashlib.sha256(plaintext.encode("utf-8")).hexdigest(),
        "role": "operator",
    }
    if grant_epoch != "none":
        record["grant_epoch"] = int(grant_epoch)
    existing.append(record)
    write_private(tokens_path, json.dumps(existing, separators=(",", ":")))
    write_private(token_file, plaintext + "\n")
    # The record id is not a credential; the plaintext stays in the 0600 file only.
    print(record["id"])
    return 0


def cmd_patch_console(args):
    if len(args) != 2:
        die("patch-console <console.json> <token_file>")
    console_path, token_file = args
    write_private(
        console_path,
        json.dumps({"url": "http://127.0.0.1:9", "token_file": token_file}, separators=(",", ":"))
        + "\n",
    )
    return 0


def cmd_json_get(args):
    if len(args) != 2:
        die("json-get <file> <key>")
    doc = read_json(args[0])
    if not isinstance(doc, dict) or args[1] not in doc:
        return 1
    sys.stdout.write(scalar(doc[args[1]]) + "\n")
    return 0


def cmd_pin_check(args):
    if len(args) != 3:
        die("pin-check <pin.json> <workspace> <epoch>")
    path, workspace, epoch = args
    try:
        doc = read_json(path)
    except SystemExit:
        return 1
    confirmed = doc.get("confirmed_at_ms")
    ok = (
        doc.get("workspace") == workspace
        and doc.get("grant_epoch") == int(epoch)
        and isinstance(confirmed, int)
        and not isinstance(confirmed, bool)
    )
    print(
        "pin epoch={} confirmed_at_ms={} workspace={}".format(
            doc.get("grant_epoch"), confirmed, doc.get("workspace")
        )
    )
    return 0 if ok else 1


def cmd_new_code(_args):
    print("drill-" + secrets.token_hex(16))
    return 0


def cmd_free_cert_issued(args):
    if len(args) != 1:
        die("cert-issued <cert.json>")
    doc = read_json(args[0])
    print(doc["issued_at_ms"])
    return 0


def cmd_record(args):
    if len(args) < 3:
        die("record <jsonl> <status> <step> [key=value ...]")
    path, status, step = args[0], args[1], args[2]
    row = {"ts": utc_now(), "status": status, "step": step}
    row.update(parse_kv(args[3:]))
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(row, separators=(",", ":"), sort_keys=True) + "\n")
    return 0


def cmd_write_json(args):
    if len(args) < 2:
        die("write-json <out> [key=value ...]")
    path = args[0]
    doc = parse_kv(args[1:])
    parent = os.path.dirname(path)
    if parent:
        os.makedirs(parent, exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(doc, handle, indent=2, sort_keys=True)
        handle.write("\n")
    return 0


def cmd_assert_json(args):
    if len(args) != 3:
        die("assert-json <file> <key> <expected>")
    path, key, expected = args
    doc = read_json(path)
    actual = scalar(doc.get(key))
    if actual != expected:
        die(f"{path}: {key} is {actual!r}, expected {expected!r}")
    return 0


def summarize_rows(rows):
    deny_begins = [r for r in rows if r.get("event") == "begin" and r.get("decision") == "deny"]
    failed_ends = [r for r in rows if r.get("event") == "end" and r.get("ok") is False]
    bad_grant = [r for r in failed_ends if r.get("error_kind") == "bad_grant"]
    denied = [r for r in rows if r.get("kind") == "denied"]
    stale = [r for r in denied if r.get("detail") == "stale_epoch"]
    epoch = [r for r in rows if r.get("kind") == "workspace.epoch"]
    return {
        "rows": len(rows),
        "deny_begins": len(deny_begins),
        "unknown_deny_begins": sum(1 for r in deny_begins if r.get("tool") == "(unknown)"),
        "failed_ends": len(failed_ends),
        "bad_grant_ends": len(bad_grant),
        "denied_rows": len(denied),
        "stale_denied": len(stale),
        "epoch_rows": len(epoch),
        "epoch_details": [r.get("detail") for r in epoch],
    }


def cmd_events_summary(args):
    if len(args) != 1:
        die("events-summary <events.jsonl>")
    rows = []
    path = args[0]
    if os.path.exists(path):
        with open(path, "r", encoding="utf-8") as handle:
            for line in handle:
                line = line.strip()
                if not line:
                    continue
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    pass
    print(json.dumps(summarize_rows(rows), separators=(",", ":"), sort_keys=True))
    return 0


def cmd_audit_summary(args):
    """Read the hub audit index (`audit.db`, S4b): control rows and MCP-door `mcp`/`denied` rows."""
    if len(args) != 1:
        die("audit-summary <audit.db>")
    import sqlite3

    rows = []
    path = args[0]
    if os.path.exists(path):
        conn = sqlite3.connect(path, timeout=10)
        try:
            for (raw,) in conn.execute("SELECT json FROM feed ORDER BY seq ASC"):
                try:
                    rows.append(json.loads(raw))
                except ValueError:
                    pass
        finally:
            conn.close()
    print(json.dumps(summarize_rows(rows), separators=(",", ":"), sort_keys=True))
    return 0


def cmd_proof_check(args):
    if len(args) < 3:
        die("proof-check <proof.json> <expect_http> <true|false> [needle]")
    path, expect_http, expect_ok = args[0], args[1], args[2]
    needle = args[3] if len(args) > 3 else None
    doc = read_json(path)
    ok_value = doc.get("ok")
    problems = []
    if doc.get("http_status") != int(expect_http):
        problems.append(f"http_status={doc.get('http_status')} expected {expect_http}")
    if ok_value is not (expect_ok == "true"):
        problems.append(f"ok={ok_value} expected {expect_ok}")
    if doc.get("transport_error"):
        problems.append(f"transport_error={doc.get('transport_error')}")
    if needle is not None and needle not in json.dumps(doc):
        problems.append(f"needle {needle!r} not in proof")
    if problems:
        die("; ".join(problems))
    print(
        "proof http_status={} ok={} token_source={}".format(
            doc.get("http_status"), ok_value, doc.get("token_source")
        )
    )
    return 0


COMMANDS = {
    "port-free": cmd_port_free,
    "free-port": cmd_free_port,
    "seed-codes": cmd_seed_codes,
    "mint-token": cmd_mint_token,
    "patch-console": cmd_patch_console,
    "json-get": cmd_json_get,
    "pin-check": cmd_pin_check,
    "new-code": cmd_new_code,
    "cert-issued": cmd_free_cert_issued,
    "record": cmd_record,
    "write-json": cmd_write_json,
    "assert-json": cmd_assert_json,
    "events-summary": cmd_events_summary,
    "audit-summary": cmd_audit_summary,
    "proof-check": cmd_proof_check,
}

if __name__ == "__main__":
    if len(sys.argv) < 2 or sys.argv[1] not in COMMANDS:
        die("unknown helper command; use one of: " + ", ".join(sorted(COMMANDS)), 2)
    sys.exit(COMMANDS[sys.argv[1]](sys.argv[2:]))
PY
helper() { python3 "$WORK/helper.py" "$@"; }

# ---------------------------------------------------------------------------------------------
# Bookkeeping, evidence and cleanup
# ---------------------------------------------------------------------------------------------
CHECKS_OK=0

check() { # check <step> [key=value ...]
  local step=$1
  shift
  helper record "$EVIDENCE_DIR/drill.jsonl" ok "$step" "$@" || true
  CHECKS_OK=$((CHECKS_OK + 1))
}

copy_logs() {
  [ -n "${EVIDENCE_DIR:-}" ] && [ -d "$EVIDENCE_DIR" ] || return 0
  mkdir -p "$EVIDENCE_DIR/logs" "$EVIDENCE_DIR/pins" 2>/dev/null || true
  local f
  for f in "$WORK"/logs/*; do
    [ -f "$f" ] || continue
    cp -f "$f" "$EVIDENCE_DIR/logs/" 2>/dev/null || true
  done
  [ -f "$WORK/helper.py" ] && cp -f "$WORK/helper.py" "$EVIDENCE_DIR/helper.py" 2>/dev/null || true
  [ -f "$WORK/role.json.snapshot" ] && cp -f "$WORK/role.json.snapshot" "$EVIDENCE_DIR/role.json" 2>/dev/null || true
  return 0
}

stop_pid() { # stop_pid <pid> <name>
  local pid="${1:-}" name="${2:-process}" i
  [ -n "$pid" ] || return 0
  if kill -0 "$pid" 2>/dev/null; then
    kill -TERM "$pid" 2>/dev/null || true
    for i in $(seq 1 100); do
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.05
    done
    kill -KILL "$pid" 2>/dev/null || true
  fi
  wait "$pid" 2>/dev/null || true
}

cleanup() {
  local rc=$?
  trap - EXIT
  stop_pid "${NODE_A_PID:-}" node-a
  stop_pid "${NODE_B_PID:-}" node-b
  stop_pid "${HUB_PID:-}" hub
  stop_pid "${RELAY_PID:-}" relay
  stop_pid "${BROKER_PID:-}" broker
  copy_logs
  if [ "${KEEP:-0}" -eq 1 ] || [ "${KEEP_WORKDIR:-0}" -eq 1 ]; then
    say "workdir kept: $WORK"
  else
    rm -rf "$WORKDIR" 2>/dev/null || true
  fi
  exit "$rc"
}
trap cleanup EXIT

fail() {
  local reason="$*"
  helper record "$EVIDENCE_DIR/drill.jsonl" fail "drill-failed" "reason=$reason" 2>/dev/null || true
  helper write-json "$EVIDENCE_DIR/drill-summary.json" \
    schema=m5-drill-v1 verdict=fail failed_step="$reason" started_at="$STARTED_AT" \
    checked_ok="$CHECKS_OK" evidence_dir="$EVIDENCE_DIR" 2>/dev/null || true
  copy_logs
  printf 'c5b-m4m5-drill: FAIL: %s\n' "$reason" >&2
  if [ -f "$WORK/logs/hub.err" ]; then
    printf '%s\n' '--- hub.err (tail) ---' >&2
    tail -n 12 "$WORK/logs/hub.err" >&2 || true
  fi
  if [ -f "$WORK/logs/node-a.err" ]; then
    printf '%s\n' '--- node-a.err (tail) ---' >&2
    tail -n 8 "$WORK/logs/node-a.err" >&2 || true
  fi
  if [ -f "$WORK/logs/node-b.err" ]; then
    printf '%s\n' '--- node-b.err (tail) ---' >&2
    tail -n 8 "$WORK/logs/node-b.err" >&2 || true
  fi
  exit 1
}

http_get() { # http_get <url> <outfile> -> status code (or 000)
  local url=$1 out=$2 code
  code="$(curl -sS --max-time 5 -o "$out" -w '%{http_code}' "$url" 2>/dev/null)" || { echo 000; return 0; }
  printf '%s\n' "$code"
}

wait_http_status() { # wait_http_status <url> <outfile> <want> <timeout_s> <desc>
  local url=$1 out=$2 want=$3 timeout=$4 desc=$5 code
  local deadline=$(( $(date +%s) + timeout ))
  while :; do
    code="$(http_get "$url" "$out")"
    if [ "$code" = "$want" ]; then return 0; fi
    if [ "$(date +%s)" -ge "$deadline" ]; then
      printf 'c5b-m4m5-drill: timed out waiting for %s (last HTTP %s, wanted %s)\n' "$desc" "$code" "$want" >&2
      return 1
    fi
    sleep 0.2
  done
}

wait_lookup() { # wait_lookup <peer> <timeout_s> <desc>
  local peer=$1 timeout=$2 desc=$3 code
  local deadline=$(( $(date +%s) + timeout ))
  while :; do
    code="$(http_get "$HUB_BROKER/lookup/$peer?now_ms=$(date +%s%3N)" "$WORK/lookup.json")"
    if [ "$code" = 200 ]; then return 0; fi
    if [ "$(date +%s)" -ge "$deadline" ]; then
      printf 'c5b-m4m5-drill: timed out waiting for %s on the broker (HTTP %s)\n' "$desc" "$code" >&2
      return 1
    fi
    sleep 0.2
  done
}

wait_pin() { # wait_pin <node_data> <workspace> <epoch> <timeout_s> <desc>
  local data=$1 workspace=$2 epoch=$3 timeout=$4 desc=$5
  local deadline=$(( $(date +%s) + timeout ))
  while :; do
    if helper pin-check "$data/workspace-pin.json" "$workspace" "$epoch" >"$WORK/pin-check.out" 2>/dev/null; then
      return 0
    fi
    if [ "$(date +%s)" -ge "$deadline" ]; then
      printf 'c5b-m4m5-drill: timed out waiting for %s (pin: %s)\n' "$desc" "$(cat "$WORK/pin-check.out" 2>/dev/null || echo absent)" >&2
      return 1
    fi
    sleep 0.2
  done
}

wait_events() { # wait_events <desc> <timeout_s> <jsonl> <python-expr-over-summary>
  local desc=$1 timeout=$2 jsonl=$3 expr=$4
  local deadline=$(( $(date +%s) + timeout ))
  while :; do
    case "$jsonl" in
      *.db) helper audit-summary "$jsonl" >"$WORK/events-now.json" 2>/dev/null || true ;;
      *) helper events-summary "$jsonl" >"$WORK/events-now.json" 2>/dev/null || true ;;
    esac
    if python3 - "$WORK/events-now.json" "$expr" <<'PY'
import json, sys
doc = json.load(open(sys.argv[1], encoding="utf-8"))
ok = eval(sys.argv[2], {"__builtins__": {}}, {"s": doc})
sys.exit(0 if ok else 1)
PY
    then
      return 0
    fi
    if [ "$(date +%s)" -ge "$deadline" ]; then
      printf 'c5b-m4m5-drill: timed out waiting for %s (events: %s)\n' "$desc" "$(cat "$WORK/events-now.json" 2>/dev/null || true)" >&2
      return 1
    fi
    sleep 0.2
  done
}

snapshot_pin() { # snapshot_pin <name> <node_data>
  [ -f "$2/workspace-pin.json" ] && cp -f "$2/workspace-pin.json" "$EVIDENCE_DIR/pins/$1.json" || true
}

pin_sha() { sha256sum "$1/workspace-pin.json" | awk '{print $1}'; }

# ---------------------------------------------------------------------------------------------
# Preflight: evidence, binaries, ports
# ---------------------------------------------------------------------------------------------
STARTED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
STARTED_EPOCH="$(date +%s)"
REPO_TIP="$(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo unknown)"
if [ -n "$(git -C "$REPO" status --porcelain 2>/dev/null | head -n 1)" ]; then REPO_DIRTY=true; else REPO_DIRTY=false; fi
HOST_NAME="$(hostname 2>/dev/null || echo unknown)"
KERNEL="$(uname -sr 2>/dev/null || echo unknown)"
DISK_FREE_MIB="$(df -Pm "$WORKDIR" 2>/dev/null | awk 'NR==2{print $4}' || true)"
MEM_AVAILABLE_MIB="$(awk '/^MemAvailable:/{printf "%d", $2/1024}' /proc/meminfo 2>/dev/null || true)"
say "M5 epoch-rotation drill (fixture custody, loopback only)"
say "repo: $REPO"
say "evidence: $EVIDENCE_DIR"

if [ "$PORTS_AUTO" -eq 1 ]; then
  ENTRY_PORT="$(helper free-port)"
  HUB_API_PORT="$(helper free-port)"
  NODE_A_PORT="$(helper free-port)"
  NODE_B_PORT="$(helper free-port)"
  BROKER_PORT="$(helper free-port)"
  RELAY_PORT="$(helper free-port)"
  HUB_BROKER="http://127.0.0.1:$BROKER_PORT"
  HUB_RELAY="127.0.0.1:$RELAY_PORT"
fi
for port in "$ENTRY_PORT" "$HUB_API_PORT" "$NODE_A_PORT" "$NODE_B_PORT" "$BROKER_PORT" "$RELAY_PORT"; do
  case "$port" in
    7736|7737|8443|8444) die_usage "drill port $port collides with the live hub/mesh defaults (7736/7737/8443/8444); the fixture drill must never use them" ;;
  esac
  if ! helper port-free "$port"; then
    die_usage "127.0.0.1:$port is already in use; stop the listener or pass --ports-auto"
  fi
done
helper write-json "$WORK/ports.json" \
  entry="$ENTRY_PORT" hub_api="$HUB_API_PORT" node_a="$NODE_A_PORT" node_b="$NODE_B_PORT" \
  broker="$BROKER_PORT" relay="$RELAY_PORT"

TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/device/target}"
if [ -z "$BIN_DIR" ]; then BIN_DIR="$TARGET_DIR/debug"; fi
DEVICE_BIN="$BIN_DIR/summrise-device"
BROKER_BIN="$BIN_DIR/summrise-broker"
RELAY_BIN="$BIN_DIR/summrise-relay"

if [ "$BUILD" -eq 1 ]; then
  say "building summrise-device + summrise-mesh bins with the fixture build pin (target: $TARGET_DIR)"
  (
    cd "$REPO/device"
    env PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" \
      CARGO_TARGET_DIR="$TARGET_DIR" \
      CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}" \
      CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 \
      SUMMRISE_CONSOLE_GRANT_KEY="$FIXTURE_ROOT_PUB" \
      cargo build --offline -p summrise-device -p summrise-mesh --bins
  ) >"$WORK/logs/build.log" 2>&1 || fail "cargo build failed (see logs/build.log)"
  cp -f "$WORK/logs/build.log" "$EVIDENCE_DIR/logs/build.log" 2>/dev/null || true
else
  say "using prebuilt binaries from $BIN_DIR (--no-build)"
fi
for bin in "$DEVICE_BIN" "$BROKER_BIN" "$RELAY_BIN"; do
  [ -x "$bin" ] || fail "missing executable $bin"
done
if ! grep -a -q "$FIXTURE_ROOT_PUB" "$DEVICE_BIN"; then
  fail "the supplied summrise-device is not built with the fixture root pin ($FIXTURE_ROOT_PUB); a production/candidate binary must not be exercised against a test root — rebuild with SUMMRISE_CONSOLE_GRANT_KEY=$FIXTURE_ROOT_PUB"
fi
DEVICE_SHA="$(sha256sum "$DEVICE_BIN" | awk '{print $1}')"
BROKER_SHA="$(sha256sum "$BROKER_BIN" | awk '{print $1}')"
RELAY_SHA="$(sha256sum "$RELAY_BIN" | awk '{print $1}')"
helper write-json "$WORK/binaries.json" \
  device="$DEVICE_BIN" device_sha256="$DEVICE_SHA" \
  broker="$BROKER_BIN" broker_sha256="$BROKER_SHA" \
  relay="$RELAY_BIN" relay_sha256="$RELAY_SHA" \
  build_mode="$([ "$BUILD" -eq 1 ] && echo cargo-build || echo prebuilt)" \
  fixture_root_public_key="$FIXTURE_ROOT_PUB"
cat >"$EVIDENCE_DIR/preflight.txt" <<EOF
utc_start: $STARTED_AT
repo: $REPO
repo_tip: $REPO_TIP
repo_dirty: $REPO_DIRTY
host: $HOST_NAME
kernel: $KERNEL
disk_free_mib: ${DISK_FREE_MIB:-unknown}
mem_available_mib: ${MEM_AVAILABLE_MIB:-unknown}
device: $DEVICE_BIN
device_sha256: $DEVICE_SHA
broker: $BROKER_BIN
broker_sha256: $BROKER_SHA
relay: $RELAY_BIN
relay_sha256: $RELAY_SHA
build_mode: $([ "$BUILD" -eq 1 ] && echo cargo-build || echo prebuilt)
fixture_root_public_key: $FIXTURE_ROOT_PUB
fixture_root_is_production: false
ports_entry: 127.0.0.1:$ENTRY_PORT
ports_hub_api: 127.0.0.1:$HUB_API_PORT
ports_node_a: 127.0.0.1:$NODE_A_PORT
ports_node_b: 127.0.0.1:$NODE_B_PORT
ports_broker: 127.0.0.1:$BROKER_PORT
ports_relay: 127.0.0.1:$RELAY_PORT
live_ports_touched: none (7736/7737/8443/8444 refused)
EOF
check "preflight-binaries" repo_tip="$REPO_TIP" repo_dirty="$REPO_DIRTY" device_sha256="$DEVICE_SHA" broker_sha256="$BROKER_SHA" relay_sha256="$RELAY_SHA"
check "preflight-fixture-pin" fixture_root_public_key="$FIXTURE_ROOT_PUB" production_binary_refused=true
check "preflight-loopback-only" binds="127.0.0.1:$ENTRY_PORT,127.0.0.1:$HUB_API_PORT,127.0.0.1:$NODE_A_PORT,127.0.0.1:$NODE_B_PORT,127.0.0.1:$BROKER_PORT,127.0.0.1:$RELAY_PORT" public_bind=false

# ---------------------------------------------------------------------------------------------
# Hub data + real ceremony CLI (epoch 1 + pre-staged epoch 2)
# ---------------------------------------------------------------------------------------------
mkdir -p "$HUB_DATA/secrets" "$HUB_INSTALL" "$NODE_A_DATA" "$NODE_A_INSTALL" "$NODE_B_DATA" "$NODE_B_INSTALL" \
  "$WORK/holder" "$WORK/backup" "$WORK/secrets" "$WORK/pins" "$WORK/logs"
chmod 700 "$WORK/holder"
printf '%s\n' "$FIXTURE_ROOT_SEED_HEX" >"$ROOT_SEED_FILE"
chmod 600 "$ROOT_SEED_FILE"
printf '%s\n' "$FIXTURE_ROOT_PUB" >"$HUB_DATA/secrets/root.pub"
chmod 600 "$HUB_DATA/secrets/root.pub"
printf '%s\n' "$HUB_IDENTITY_SEED_HEX" >"$HUB_DATA/identity.key"
chmod 600 "$HUB_DATA/identity.key"

write_role() { # write_role <epoch>
  local epoch=$1
  cat >"$HUB_DATA/role.json" <<EOF
{"role":"hub","entry":{"bind":"127.0.0.1:$ENTRY_PORT","allowed_hosts":["localhost","127.0.0.1"],"trusted_proxy":"127.0.0.1"},"control":{"store_dir":"control","subkey_key_file":"secrets/epoch-$epoch.seed","subkey_certificate_file":"secrets/epoch-$epoch.cert.json","root_public_key_file":"secrets/root.pub","min_epoch":$epoch}}
EOF
  chmod 600 "$HUB_DATA/role.json"
}

one_shot() { # one_shot <args...> — env-isolated one-shot device invocation; stdout on success
  env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC "$DEVICE_BIN" "$@"
}

gen_epoch() { # gen_epoch <epoch>
  local epoch=$1
  local pub_file="$WORK/secrets/epoch-$epoch.pub"
  local cert_file="$HUB_DATA/secrets/epoch-$epoch.cert.json"
  one_shot --subkey-init --epoch "$epoch" \
    --key-out "$HUB_DATA/secrets/epoch-$epoch.seed" --pub-out "$pub_file" >"$WORK/subkey-init-$epoch.out" 2>"$WORK/subkey-init-$epoch.err" \
    || fail "subkey-init epoch $epoch failed: $(cat "$WORK/subkey-init-$epoch.err")"
  local pub
  pub="$(tr -d '[:space:]' <"$pub_file")"
  [ "${#pub}" = 64 ] || fail "subkey-init epoch $epoch did not print a 64-hex public key"
  one_shot --sign-subkey --root-key-file "$ROOT_SEED_FILE" --epoch "$epoch" \
    --subkey-public-key "$pub" --issued-at-ms "$(( $(date +%s%3N) - 1000 ))" --out "$cert_file" \
    >"$WORK/sign-subkey-$epoch.out" 2>"$WORK/sign-subkey-$epoch.err" \
    || fail "sign-subkey epoch $epoch failed: $(cat "$WORK/sign-subkey-$epoch.err")"
}

write_role 1
gen_epoch 1
gen_epoch 2
say "ceremony: epoch-1 and pre-staged epoch-2 subkeys generated and root-signed"
CERT1_SHA="$(sha256sum "$HUB_DATA/secrets/epoch-1.cert.json" | awk '{print $1}')"
CERT2_SHA="$(sha256sum "$HUB_DATA/secrets/epoch-2.cert.json" | awk '{print $1}')"
CERT1_ISSUED="$(helper cert-issued "$HUB_DATA/secrets/epoch-1.cert.json")"
CERT2_ISSUED="$(helper cert-issued "$HUB_DATA/secrets/epoch-2.cert.json")"

DESIGNATE_OUT="$(one_shot --designate-hub --data "$HUB_DATA" 2>"$WORK/designate.err")" || fail "designate-hub failed: $(cat "$WORK/designate.err")"
case "$DESIGNATE_OUT" in
  "hub designated:"*) ;;
  *) fail "unexpected designate-hub output: $DESIGNATE_OUT" ;;
esac
case "$DESIGNATE_OUT" in
  *"epoch=1"*) ;;
  *) fail "designate-hub did not report epoch=1: $DESIGNATE_OUT" ;;
esac
cp -f "$HUB_DATA/role.json" "$WORK/role.json.snapshot"
WS="$(helper json-get "$HUB_DATA/control/workspace.json" id)"
HUB_ID="$(helper json-get "$HUB_DATA/control/workspace.json" hub)"
[ -n "$WS" ] && [ -n "$HUB_ID" ] || fail "workspace.json did not name the workspace and hub"
check "ceremony-designate" workspace="$WS" hub="$HUB_ID" epoch=1 output="hub designated:"

# Fixture one-time enrollment codes in the control store (sha256 hashes only).
CODE_A="$(helper new-code)"
CODE_B="$(helper new-code)"
helper seed-codes "$HUB_DATA/control/codes.json" "$WS" "$(( $(date +%s%3N) + 900000 ))" "$CODE_A" "$CODE_B"
check "fixture-enrollment-codes" count=2 store="control/codes.json"

# ---------------------------------------------------------------------------------------------
# Loopback broker + relay
# ---------------------------------------------------------------------------------------------
env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC \
  "$BROKER_BIN" --bind "127.0.0.1:$BROKER_PORT" >"$WORK/logs/broker.out" 2>"$WORK/logs/broker.err" &
BROKER_PID=$!
wait_http_status "http://127.0.0.1:$BROKER_PORT/health" "$WORK/health-broker.json" 200 30 "broker /health" \
  || fail "broker did not become healthy"
env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC \
  "$RELAY_BIN" --bind "127.0.0.1:$RELAY_PORT" >"$WORK/logs/relay.out" 2>"$WORK/logs/relay.err" &
RELAY_PID=$!
sleep 0.2
kill -0 "$RELAY_PID" 2>/dev/null || fail "relay exited at startup (see logs/relay.err)"
check "loopback-broker-relay" broker="127.0.0.1:$BROKER_PORT" relay="127.0.0.1:$RELAY_PORT"

# ---------------------------------------------------------------------------------------------
# Hub + node process control
# ---------------------------------------------------------------------------------------------
start_hub() { # start_hub <epoch>
  local epoch=$1
  [ -z "$HUB_PID" ] || fail "hub process already running"
  printf -- '--- start hub at role epoch %s %s ---\n' "$epoch" "$(date -u +%FT%TZ)" >>"$WORK/logs/hub.err"
  env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC \
    SUMMRISE_C1_VERIFY=1 SUMMRISE_P5_MESH=1 SUMMRISE_P5_DIAL=1 \
    "$DEVICE_BIN" --install "$HUB_INSTALL" --data "$HUB_DATA" --port "$HUB_API_PORT" \
      --mesh-broker "$HUB_BROKER" --mesh-relay "$HUB_RELAY" \
      >>"$WORK/logs/hub.out" 2>>"$WORK/logs/hub.err" &
  HUB_PID=$!
  wait_http_status "http://127.0.0.1:$ENTRY_PORT/health" "$WORK/health-hub.json" 200 60 "hub entry /health" \
    || fail "hub entry did not become healthy at epoch $epoch"
  helper assert-json "$WORK/health-hub.json" status ok || fail "hub health was not ok"
  helper assert-json "$WORK/health-hub.json" role hub || fail "hub health did not report role=hub"
  helper assert-json "$WORK/health-hub.json" scope hub || fail "hub health did not report scope=hub"
}

stop_hub() { stop_pid "${HUB_PID:-}" hub; HUB_PID=""; }

start_node() { # start_node <a|b> [floor_env_epoch]
  local name=$1 floor="${2:-}" data install port logs pid
  case "$name" in
    a) data="$NODE_A_DATA"; install="$NODE_A_INSTALL"; port="$NODE_A_PORT"; logs="node-a";;
    b) data="$NODE_B_DATA"; install="$NODE_B_INSTALL"; port="$NODE_B_PORT"; logs="node-b";;
    *) fail "unknown node $name";;
  esac
  printf -- '--- start node %s floor_env=%s %s ---\n' "$name" "${floor:-none}" "$(date -u +%FT%TZ)" >>"$WORK/logs/$logs.err"
  if [ -n "$floor" ]; then
    env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC \
      SUMMRISE_C1_VERIFY=1 SUMMRISE_P5_MESH=1 SUMMRISE_P5_DIAL=1 SUMMRISE_NODE=1 \
      SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH="$floor" \
      "$DEVICE_BIN" --install "$install" --data "$data" --port "$port" \
        --mesh-broker "$HUB_BROKER" --mesh-relay "$HUB_RELAY" \
        >>"$WORK/logs/$logs.out" 2>>"$WORK/logs/$logs.err" &
  else
    env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC \
      SUMMRISE_C1_VERIFY=1 SUMMRISE_P5_MESH=1 SUMMRISE_P5_DIAL=1 SUMMRISE_NODE=1 \
      "$DEVICE_BIN" --install "$install" --data "$data" --port "$port" \
        --mesh-broker "$HUB_BROKER" --mesh-relay "$HUB_RELAY" \
        >>"$WORK/logs/$logs.out" 2>>"$WORK/logs/$logs.err" &
  fi
  pid=$!
  case "$name" in
    a) NODE_A_PID=$pid;;
    b) NODE_B_PID=$pid;;
  esac
  wait_http_status "http://127.0.0.1:$port/api/health" "$WORK/health-node-$name.json" 200 60 "node $name /api/health" \
    || fail "node $name did not become healthy"
  local peer
  case "$name" in a) peer="$NODE_A_ID";; b) peer="$NODE_B_ID";; esac
  wait_lookup "$peer" 60 "node $name mesh registration" || fail "node $name did not register on the broker"
}

stop_node() { # stop_node <a|b>
  case "$1" in
    a) stop_pid "${NODE_A_PID:-}" node-a; NODE_A_PID="";;
    b) stop_pid "${NODE_B_PID:-}" node-b; NODE_B_PID="";;
    *) fail "unknown node $1";;
  esac
}

enroll_node() { # enroll_node <a|b> <code>
  local name=$1 code=$2 data install out id
  case "$name" in
    a) data="$NODE_A_DATA"; install="$NODE_A_INSTALL";;
    b) data="$NODE_B_DATA"; install="$NODE_B_INSTALL";;
    *) fail "unknown node $name";;
  esac
  out="$(env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" TZ=UTC \
    "$DEVICE_BIN" --enroll --data "$data" --install "$install" --force --allow-plaintext \
      "http://127.0.0.1:$ENTRY_PORT" "$code" 2>"$WORK/enroll-$name.err")" \
    || fail "enroll node $name failed: $(cat "$WORK/enroll-$name.err")"
  case "$out" in
    "enrolled "*) id="${out#enrolled }";;
    *) fail "unexpected enroll output for node $name: $out";;
  esac
  [[ "$id" =~ ^[0-9a-f]{64}$ ]] || fail "enroll node $name returned a malformed id"
  # The enrollment credential is the node's boot pin source; the console channel link is pointed
  # at a dead loopback port (no console process exists in 2.1.0), as the O23 fixture does.
  helper patch-console "$data/console.json" "$data/console-token.json"
  case "$name" in
    a) NODE_A_ID="$id";;
    b) NODE_B_ID="$id";;
  esac
  helper write-json "$WORK/nodes.json" node_a_id="$NODE_A_ID" node_b_id="$NODE_B_ID" \
    node_a_port="$NODE_A_PORT" node_b_port="$NODE_B_PORT"
  helper record "$EVIDENCE_DIR/drill.jsonl" ok "enroll-node-$name" "device_id=$id"
}

# ---------------------------------------------------------------------------------------------
# Baseline: epoch 1, two nodes enrolled and confirmed by the P7 boot fact
# ---------------------------------------------------------------------------------------------
say "starting hub at epoch 1 and enrolling two nodes through POST /devices"
start_hub 1
enroll_node a "$CODE_A"
enroll_node b "$CODE_B"
start_node a
start_node b
wait_pin "$NODE_A_DATA" "$WS" 1 60 "node A epoch-1 confirmation" || fail "node A did not confirm epoch 1"
wait_pin "$NODE_B_DATA" "$WS" 1 60 "node B epoch-1 confirmation" || fail "node B did not confirm epoch 1"
for pair in "a:$NODE_A_DATA" "b:$NODE_B_DATA"; do
  name="${pair%%:*}"; data="${pair#*:}"
  wait_http_status "http://127.0.0.1:$([ "$name" = a ] && echo "$NODE_A_PORT" || echo "$NODE_B_PORT")/api/health" \
    "$WORK/health-node-$name.json" 200 30 "node $name health at epoch 1" || fail "node $name unhealthy at epoch 1"
  helper events-summary "$data/events.jsonl" >"$WORK/events-node-$name.json"
  helper assert-json "$WORK/events-node-$name.json" deny_begins 0 || fail "node $name wrote a refusal row at baseline"
  helper assert-json "$WORK/events-node-$name.json" failed_ends 0 || fail "node $name wrote a failed end at baseline"
  [ ! -e "$data/peer-revocations.json" ] || fail "node $name has a revocation pin before any revocation channel"
  snapshot_pin "node-$name-epoch-1-confirmed" "$data"
done
check "baseline-two-nodes-confirmed-epoch-1" workspace="$WS" epoch=1 d3_refusals=0 revocation_pins=0

# The running hub holds the control lock: the offline bump must refuse without writing.
BUMP_RC=0
BUMP_OUT="$(one_shot --control-bump-epoch --data "$HUB_DATA" --expect-epoch 1 2>"$WORK/bump-locked.err")" || BUMP_RC=$?
[ "$BUMP_RC" = 2 ] || fail "bumping against a running hub exited $BUMP_RC, expected 2"
grep -q '^summrise-device: hub_store_locked: ' "$WORK/bump-locked.err" \
  || fail "running-hub bump refusal did not name hub_store_locked: $(cat "$WORK/bump-locked.err")"
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 1 ] || fail "locked bump changed the workspace epoch"
check "bump-refuses-locked-hub" code=hub_store_locked exit=2 epoch_unchanged=1

# ---------------------------------------------------------------------------------------------
# Pre-bump tokens: epoch-1-bound + legacy, minted while the hub is stopped
# ---------------------------------------------------------------------------------------------
say "minting pre-bump epoch-1 and legacy tokens (stopped hub)"
stop_hub
TOKEN_PRE_EPOCH1="$WORK/secrets/pre-bump-epoch-1.token"
TOKEN_LEGACY="$WORK/secrets/legacy.token"
helper mint-token "$HUB_DATA/control/tokens.json" "$WS" "$TOKEN_PRE_EPOCH1" "pre-bump-epoch-1" "$NODE_A_ID" 1 >/dev/null
helper mint-token "$HUB_DATA/control/tokens.json" "$WS" "$TOKEN_LEGACY" "legacy-no-epoch" "$NODE_A_ID" none >/dev/null
start_hub 1
positive_proof() { # positive_proof <name> <token_file> <out_name> <timeout_s>
  local name=$1 token=$2 out="$EVIDENCE_DIR/token-$3.json" timeout=$4 deadline rc
  deadline=$(( $(date +%s) + timeout ))
  while :; do
    rc=0
    python3 "$REPO/scripts/deploy/hub-token-proof.py" \
      --origin "http://127.0.0.1:$ENTRY_PORT" --token-file "$token" \
      --device-id "$NODE_A_ID" --tool state.get --timeout 15 --out "$out" \
      >"$WORK/proof-$name.out" 2>"$WORK/proof-$name.err" || rc=$?
    if [ "$rc" = 0 ]; then
      helper proof-check "$out" 200 true >/dev/null || fail "token proof $name did not verify as 200 ok"
      return 0
    fi
    if [ "$(date +%s)" -ge "$deadline" ]; then
      printf 'c5b-m4m5-drill: token proof %s did not succeed (rc=%s): %s\n' "$name" "$rc" "$(cat "$WORK/proof-$name.err" 2>/dev/null || true)" >&2
      return 1
    fi
    sleep 0.4
  done
}
positive_proof baseline-epoch-1 "$TOKEN_PRE_EPOCH1" baseline-epoch-1 30 || fail "epoch-1 token did not work at epoch 1"
positive_proof baseline-legacy "$TOKEN_LEGACY" baseline-legacy 30 || fail "legacy token did not work at epoch 1"
helper audit-summary "$HUB_DATA/audit.db" >"$WORK/audit-hub-baseline.json"
helper assert-json "$WORK/audit-hub-baseline.json" denied_rows 0 || fail "hub denied a token at epoch 1"
check "baseline-tokens-epoch-1-and-legacy" epoch1_token=200 legacy_token=200 hub_denied=0

# ---------------------------------------------------------------------------------------------
# (a) Rollback BEFORE any node confirms N+1 — restores epoch 1 and N still works
# ---------------------------------------------------------------------------------------------
say "rollback rehearsal before node confirmation: bump to 2, restore epoch 1"
stop_hub
BACKUP_EPOCH1="$WORK/backup/epoch-1"
rm -rf "$BACKUP_EPOCH1"; mkdir -p "$BACKUP_EPOCH1"; chmod 700 "$BACKUP_EPOCH1"
cp -a "$HUB_DATA/control" "$BACKUP_EPOCH1/control"
cp -a "$HUB_DATA/secrets" "$BACKUP_EPOCH1/secrets"
cp -a "$HUB_DATA/role.json" "$BACKUP_EPOCH1/role.json"
stop_node a
stop_node b
write_role 2
BUMP_RC=0
BUMP_OUT="$(one_shot --control-bump-epoch --data "$HUB_DATA" --expect-epoch 1 2>"$WORK/bump-rehearsal.err")" || BUMP_RC=$?
[ "$BUMP_RC" = 0 ] || fail "rehearsal bump failed: $(cat "$WORK/bump-rehearsal.err")"
case "$BUMP_OUT" in *"epoch 1 -> 2"*) ;; *) fail "rehearsal bump output: $BUMP_OUT";; esac
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 2 ] || fail "rehearsal bump did not persist epoch 2"
start_hub 2
sleep 0.6
[ "$(helper json-get "$NODE_A_DATA/workspace-pin.json" grant_epoch)" = 1 ] || fail "offline node A moved during the rehearsal bump"
[ "$(helper json-get "$NODE_B_DATA/workspace-pin.json" grant_epoch)" = 1 ] || fail "offline node B moved during the rehearsal bump"
stop_hub
rm -rf "$HUB_DATA/control" "$HUB_DATA/secrets"
cp -a "$BACKUP_EPOCH1/control" "$HUB_DATA/control"
cp -a "$BACKUP_EPOCH1/secrets" "$HUB_DATA/secrets"
cp -a "$BACKUP_EPOCH1/role.json" "$HUB_DATA/role.json"
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 1 ] || fail "rollback did not restore epoch 1"
start_hub 1
start_node a
start_node b
wait_pin "$NODE_A_DATA" "$WS" 1 60 "node A epoch-1 confirmation after rollback" || fail "node A did not return to epoch 1"
wait_pin "$NODE_B_DATA" "$WS" 1 60 "node B epoch-1 confirmation after rollback" || fail "node B did not return to epoch 1"
positive_proof rollback-epoch-1 "$TOKEN_PRE_EPOCH1" rollback-epoch-1 30 || fail "epoch-1 token did not work on the rolled-back hub"
for pair in "a:$NODE_A_DATA" "b:$NODE_B_DATA"; do
  name="${pair%%:*}"; data="${pair#*:}"
  helper events-summary "$data/events.jsonl" >"$WORK/events-node-$name.json"
  helper assert-json "$WORK/events-node-$name.json" deny_begins 0 || fail "node $name saw an epoch-2 fact while offline"
  helper assert-json "$WORK/events-node-$name.json" failed_ends 0 || fail "node $name wrote a failed end after the rehearsal"
  snapshot_pin "node-$name-rollback-before-confirm" "$data"
done
check "rollback-before-confirmation-restores-epoch-1" epoch=1 epoch1_token=200 nodes_at_epoch=1 refusal_rows=0

# ---------------------------------------------------------------------------------------------
# (b) The real rotation 1 -> 2: negative controls, bump, fresh token, restart, P7 confirmation
# ---------------------------------------------------------------------------------------------
say "rotation 1 -> 2: negative bump controls, then the offline bump"
stop_hub
BACKUP_EPOCH1_MAIN="$WORK/backup/epoch-1-main"
rm -rf "$BACKUP_EPOCH1_MAIN"; mkdir -p "$BACKUP_EPOCH1_MAIN"; chmod 700 "$BACKUP_EPOCH1_MAIN"
cp -a "$HUB_DATA/control" "$BACKUP_EPOCH1_MAIN/control"
cp -a "$HUB_DATA/secrets" "$BACKUP_EPOCH1_MAIN/secrets"
cp -a "$HUB_DATA/role.json" "$BACKUP_EPOCH1_MAIN/role.json"
write_role 2

# Wrong expected epoch: closed refusal, nothing written.
BUMP_RC=0
BUMP_OUT="$(one_shot --control-bump-epoch --data "$HUB_DATA" --expect-epoch 9 2>"$WORK/bump-wrong-expect.err")" || BUMP_RC=$?
[ "$BUMP_RC" = 2 ] || fail "wrong --expect-epoch exited $BUMP_RC, expected 2"
grep -q '^summrise-device: expect_epoch_mismatch: ' "$WORK/bump-wrong-expect.err" \
  || fail "wrong --expect-epoch did not name expect_epoch_mismatch: $(cat "$WORK/bump-wrong-expect.err")"
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 1 ] || fail "wrong --expect-epoch changed the workspace"
check "bump-refuses-wrong-expect-epoch" code=expect_epoch_mismatch exit=2 epoch_unchanged=1

# Foreign root anchor file: the configured anchor disagrees with the build pin.
python3 - "$WORK/foreign-root.pub" <<'PY'
import base64, sys
# A fixed, unrelated Ed25519 public key for the foreign-anchor control; never a real root.
# 32 bytes of 0x7c's public point is not needed: use a syntactically valid random key from a seed.
seed = bytes([0x7c]) * 32
try:
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives import serialization
    key = Ed25519PrivateKey.from_private_bytes(seed)
    raw = key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    ).hex()
except Exception:
    # No cryptography: use the O23 fixture's public key for a FIXED different server key below.
    raw = "f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1"
with open(sys.argv[1], "w", encoding="utf-8") as handle:
    handle.write(raw + "\n")
PY
chmod 600 "$WORK/foreign-root.pub"
BUMP_RC=0
BUMP_OUT="$(one_shot --control-bump-epoch --data "$HUB_DATA" --expect-epoch 1 --root-public-key-file "$WORK/foreign-root.pub" 2>"$WORK/bump-foreign-anchor.err")" || BUMP_RC=$?
[ "$BUMP_RC" = 2 ] || fail "foreign root anchor bump exited $BUMP_RC, expected 2"
grep -q '^summrise-device: root_anchor_mismatch: ' "$WORK/bump-foreign-anchor.err" \
  || fail "foreign root anchor did not name root_anchor_mismatch: $(cat "$WORK/bump-foreign-anchor.err")"
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 1 ] || fail "foreign root anchor changed the workspace"
check "bump-refuses-foreign-root-anchor" code=root_anchor_mismatch exit=2 epoch_unchanged=1

# A certificate that does not chain at the target epoch: same root, wrong epoch certificate.
cp -a "$HUB_DATA/secrets/epoch-2.cert.json" "$WORK/epoch-2.cert.good.json"
cp -a "$HUB_DATA/secrets/epoch-1.cert.json" "$HUB_DATA/secrets/epoch-2.cert.json"
BUMP_RC=0
BUMP_OUT="$(one_shot --control-bump-epoch --data "$HUB_DATA" --expect-epoch 1 2>"$WORK/bump-wrong-cert.err")" || BUMP_RC=$?
[ "$BUMP_RC" = 2 ] || fail "wrong-epoch certificate bump exited $BUMP_RC, expected 2"
grep -q '^summrise-device: subkey_chain_invalid: ' "$WORK/bump-wrong-cert.err" \
  || fail "wrong-epoch certificate did not name subkey_chain_invalid: $(cat "$WORK/bump-wrong-cert.err")"
cp -a "$WORK/epoch-2.cert.good.json" "$HUB_DATA/secrets/epoch-2.cert.json"
chmod 600 "$HUB_DATA/secrets/epoch-2.cert.json"
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 1 ] || fail "wrong-epoch certificate changed the workspace"
check "bump-refuses-wrong-epoch-certificate" code=subkey_chain_invalid exit=2 epoch_unchanged=1

# The real offline bump.
say "running --control-bump-epoch --expect-epoch 1"
BUMP_RC=0
BUMP_OUT="$(one_shot --control-bump-epoch --data "$HUB_DATA" --expect-epoch 1 2>"$WORK/bump.err")" || BUMP_RC=$?
[ "$BUMP_RC" = 0 ] || fail "offline bump failed (rc=$BUMP_RC): $(cat "$WORK/bump.err")"
case "$BUMP_OUT" in
  "control bump-epoch: "*) ;;
  *) fail "unexpected bump output: $BUMP_OUT" ;;
esac
case "$BUMP_OUT" in
  *"epoch 1 -> 2"*) ;;
  *) fail "bump output did not report epoch 1 -> 2: $BUMP_OUT" ;;
esac
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 2 ] || fail "bump did not persist epoch 2"
helper events-summary "$HUB_DATA/events.jsonl" >"$WORK/events-hub-bumped.json"
# The rehearsal bump earlier in this run also left a workspace.epoch row in the same journal;
# the real bump must append one more `grant_epoch 1 -> 2` row as the latest one.
EPOCH_ROWS_AFTER_BUMP="$(helper json-get "$WORK/events-hub-bumped.json" epoch_rows)"
helper audit-summary "$HUB_DATA/audit.db" >"$WORK/audit-hub-bumped.json"
python3 - "$WORK/events-hub-bumped.json" "$WORK/audit-hub-bumped.json" <<'PY'
import json, sys
events = json.load(open(sys.argv[1], encoding="utf-8"))
audit = json.load(open(sys.argv[2], encoding="utf-8"))
assert events["epoch_details"], events["epoch_details"]
assert events["epoch_details"][-1] == "grant_epoch 1 -> 2", events["epoch_details"]
assert audit["epoch_details"], audit["epoch_details"]
assert audit["epoch_details"][-1] == "grant_epoch 1 -> 2", audit["epoch_details"]
PY
check "bump-1-to-2" exit=0 event_epoch_rows="$EPOCH_ROWS_AFTER_BUMP" audit_epoch_rows="$(helper json-get "$WORK/audit-hub-bumped.json" epoch_rows)" last_detail="grant_epoch 1 -> 2"

# Fresh epoch-2-bound token minted AFTER the bump (the control handler's grant_epoch shape).
TOKEN_FRESH_EPOCH2="$WORK/secrets/fresh-epoch-2.token"
helper mint-token "$HUB_DATA/control/tokens.json" "$WS" "$TOKEN_FRESH_EPOCH2" "fresh-epoch-2" "$NODE_A_ID" 2 >/dev/null
check "mint-fresh-epoch-2-token" minted_after_bump=true grant_epoch=2

BACKUP_EPOCH2="$WORK/backup/epoch-2"
rm -rf "$BACKUP_EPOCH2"; mkdir -p "$BACKUP_EPOCH2"; chmod 700 "$BACKUP_EPOCH2"
cp -a "$HUB_DATA/control" "$BACKUP_EPOCH2/control"
cp -a "$HUB_DATA/secrets" "$BACKUP_EPOCH2/secrets"
cp -a "$HUB_DATA/role.json" "$BACKUP_EPOCH2/role.json"

# Obstruct node B's pin write: `workspace-pin.json.tmp` is a directory, so the atomic persist
# fails with `pin_io` while the in-memory floor still moves. Node A must confirm normally.
say "starting hub at epoch 2; node B pin write obstructed to prove readiness degrades"
mkdir -p "$NODE_B_DATA/workspace-pin.json.tmp"
start_hub 2
wait_pin "$NODE_A_DATA" "$WS" 2 60 "node A epoch-2 confirmation" || fail "node A did not confirm epoch 2 from the P7 fact"
wait_http_status "http://127.0.0.1:$NODE_A_PORT/api/health" "$WORK/health-node-a.json" 200 30 "node A health at epoch 2" \
  || fail "node A unhealthy after confirming epoch 2"
helper events-summary "$NODE_A_DATA/events.jsonl" >"$WORK/events-node-a.json"
helper assert-json "$WORK/events-node-a.json" deny_begins 0 || fail "node A wrote a refusal row for the admitted epoch-2 fact"
helper assert-json "$WORK/events-node-a.json" failed_ends 0 || fail "node A wrote a failed end for the admitted epoch-2 fact"
snapshot_pin "node-a-epoch-2-confirmed" "$NODE_A_DATA"
check "node-a-confirms-epoch-2-over-p7" grant_epoch=2 confirmed_at_ms=true d3_refusal_rows=0

# Node B: 503 on both readiness probes with the closed `pin: pin_io` reason.
degraded_deadline=$(( $(date +%s) + 60 ))
degraded_ok=0
while :; do
  code="$(http_get "http://127.0.0.1:$NODE_B_PORT/api/health" "$WORK/health-node-b-degraded.json")"
  if [ "$code" = 503 ] && [ "$(helper json-get "$WORK/health-node-b-degraded.json" reason 2>/dev/null || true)" = "pin: pin_io" ]; then
    degraded_ok=1
    break
  fi
  [ "$(date +%s)" -ge "$degraded_deadline" ] && break
  sleep 0.2
done
[ "$degraded_ok" = 1 ] || fail "node B did not degrade to 503 pin: pin_io (last HTTP $code: $(cat "$WORK/health-node-b-degraded.json" 2>/dev/null || true))"
helper assert-json "$WORK/health-node-b-degraded.json" status degraded || fail "node B degraded health status was not degraded"
code="$(http_get "http://127.0.0.1:$NODE_B_PORT/api/status" "$WORK/status-node-b-degraded.json")"
[ "$code" = 503 ] || fail "node B /api/status answered $code while pin-degraded, expected 503"
[ "$(helper json-get "$WORK/status-node-b-degraded.json" reason 2>/dev/null || true)" = "pin: pin_io" ] \
  || fail "node B /api/status did not carry pin: pin_io: $(cat "$WORK/status-node-b-degraded.json" 2>/dev/null || true)"
[ "$(helper json-get "$NODE_B_DATA/workspace-pin.json" grant_epoch)" = 1 ] \
  || fail "node B pin advanced on disk despite the failed write"
grep -q 'the workspace pin was not persisted: pin_io' "$WORK/logs/node-b.err" \
  || fail "node B did not log the failed pin write"
helper events-summary "$NODE_B_DATA/events.jsonl" >"$WORK/events-node-b.json"
helper assert-json "$WORK/events-node-b.json" deny_begins 0 || fail "node B wrote a refusal row for the admitted epoch-2 fact"
helper assert-json "$WORK/events-node-b.json" failed_ends 0 || fail "node B wrote a failed end for the admitted epoch-2 fact"
snapshot_pin "node-b-pin-degraded" "$NODE_B_DATA"
check "node-b-pin-degraded-503" http_health=503 http_status=503 reason="pin: pin_io" old_pin_epoch=1 drill_verdict=fail

# Recover node B: clear the obstruction, set the deployment floor to the learned epoch, restart.
rm -rf "$NODE_B_DATA/workspace-pin.json.tmp"
stop_node b
start_node b 2
wait_pin "$NODE_B_DATA" "$WS" 2 60 "node B epoch-2 confirmation after recovery" || fail "node B did not confirm epoch 2 after recovery"
wait_http_status "http://127.0.0.1:$NODE_B_PORT/api/health" "$WORK/health-node-b.json" 200 30 "node B health after recovery" \
  || fail "node B unhealthy after recovery"
helper events-summary "$NODE_B_DATA/events.jsonl" >"$WORK/events-node-b-recovered.json"
helper assert-json "$WORK/events-node-b-recovered.json" deny_begins 0 || fail "node B wrote a refusal row after recovery"
helper assert-json "$WORK/events-node-b-recovered.json" failed_ends 0 || fail "node B wrote a failed end after recovery"
snapshot_pin "node-b-epoch-2-recovered" "$NODE_B_DATA"
check "node-b-recovers-and-persists-epoch-2" floor_env=2 grant_epoch=2 confirmed_at_ms=true d3_refusal_rows=0

# Both nodes: epoch-2 pin, P7-only learning, no revocation over P7, credential untouched.
for pair in "a:$NODE_A_DATA:$NODE_A_PORT" "b:$NODE_B_DATA:$NODE_B_PORT"; do
  name="${pair%%:*}"; rest="${pair#*:}"; data="${rest%%:*}"; port="${rest#*:}"
  helper pin-check "$data/workspace-pin.json" "$WS" 2 >/dev/null || fail "node $name pin is not a confirmed epoch-2 pin"
  wait_http_status "http://127.0.0.1:$port/api/health" "$WORK/health-node-$name.json" 200 30 "node $name health at epoch 2" \
    || fail "node $name unhealthy at epoch 2"
  [ ! -e "$data/peer-revocations.json" ] || fail "node $name wrote peer-revocations.json: revocation facts must not travel over P7"
  helper events-summary "$data/events.jsonl" >"$WORK/events-node-$name.json"
  helper assert-json "$WORK/events-node-$name.json" deny_begins 0 || fail "node $name wrote a refusal row after the epoch-2 fact"
  helper assert-json "$WORK/events-node-$name.json" failed_ends 0 || fail "node $name wrote a failed end after the epoch-2 fact"
done
[ "$NODE_A_ID" != "$NODE_B_ID" ] || fail "the two nodes share an identity"
check "p7-only-epoch-learning" nodes_epoch_2=2 d3_refusal_rows=0 peer_revocations_files=0 nodes_ids_distinct=true

# ---------------------------------------------------------------------------------------------
# Token evidence at epoch 2: stale epoch-1 401, legacy 200, fresh epoch-2 200
# ---------------------------------------------------------------------------------------------
say "token evidence at epoch 2"
STALE_OUT="$EVIDENCE_DIR/token-pre-bump-epoch-1-at-epoch-2.json"
STALE_RC=0
python3 "$REPO/scripts/deploy/hub-token-proof.py" \
  --origin "http://127.0.0.1:$ENTRY_PORT" --token-file "$TOKEN_PRE_EPOCH1" \
  --device-id "$NODE_A_ID" --tool state.get --timeout 15 --out "$STALE_OUT" \
  >"$WORK/proof-stale.out" 2>"$WORK/proof-stale.err" || STALE_RC=$?
[ "$STALE_RC" = 1 ] || fail "the pre-bump epoch-1 token was not refused at epoch 2 (exit $STALE_RC)"
helper proof-check "$STALE_OUT" 401 false stale >/dev/null || fail "the stale token refusal was not the expected 401 stale answer"
wait_events "hub audit denied row stale_epoch" 20 "$HUB_DATA/audit.db" 's["stale_denied"] >= 1' || fail "no hub audit denied row with detail stale_epoch"
positive_proof epoch-2-legacy "$TOKEN_LEGACY" epoch-2-legacy 30 || fail "the legacy token stopped working at epoch 2"
positive_proof epoch-2-fresh "$TOKEN_FRESH_EPOCH2" epoch-2-fresh 30 || fail "the fresh epoch-2 token did not work at epoch 2"
helper audit-summary "$HUB_DATA/audit.db" >"$WORK/audit-hub-epoch-2.json"
helper assert-json "$WORK/audit-hub-epoch-2.json" stale_denied 1 || fail "expected exactly one stale_epoch audit denial"
helper assert-json "$WORK/audit-hub-epoch-2.json" denied_rows 1 || fail "expected exactly one hub denied audit row (the stale token)"
check "tokens-at-epoch-2" stale_epoch1_401=true stale_denied_rows=1 legacy_token_200=true fresh_epoch2_token_200=true

# ---------------------------------------------------------------------------------------------
# (c) Rollback AFTER confirmation: the restored epoch-1 hub cannot downgrade the nodes
# ---------------------------------------------------------------------------------------------
say "post-confirmation rollback attempt: restore epoch 1, nodes must refuse the downgrade fact"
PIN_A_BEFORE="$(pin_sha "$NODE_A_DATA")"
PIN_B_BEFORE="$(pin_sha "$NODE_B_DATA")"
stop_hub
rm -rf "$HUB_DATA/control" "$HUB_DATA/secrets"
cp -a "$BACKUP_EPOCH1_MAIN/control" "$HUB_DATA/control"
cp -a "$BACKUP_EPOCH1_MAIN/secrets" "$HUB_DATA/secrets"
cp -a "$BACKUP_EPOCH1_MAIN/role.json" "$HUB_DATA/role.json"
[ "$(helper json-get "$HUB_DATA/control/workspace.json" grant_epoch)" = 1 ] || fail "downgrade restore did not put the hub store back at epoch 1"
start_hub 1
wait_events "node A refuses the epoch-1 fact" 30 "$NODE_A_DATA/events.jsonl" 's["deny_begins"] >= 1 and s["bad_grant_ends"] >= 1 and s["unknown_deny_begins"] >= 1' \
  || fail "node A did not refuse the below-floor epoch-1 fact with an audited bad_grant"
wait_events "node B refuses the epoch-1 fact" 30 "$NODE_B_DATA/events.jsonl" 's["deny_begins"] >= 1 and s["bad_grant_ends"] >= 1 and s["unknown_deny_begins"] >= 1' \
  || fail "node B did not refuse the below-floor epoch-1 fact with an audited bad_grant"
[ "$(pin_sha "$NODE_A_DATA")" = "$PIN_A_BEFORE" ] || fail "node A pin file was rewritten by the refused downgrade"
[ "$(pin_sha "$NODE_B_DATA")" = "$PIN_B_BEFORE" ] || fail "node B pin file was rewritten by the refused downgrade"
wait_http_status "http://127.0.0.1:$NODE_A_PORT/api/health" "$WORK/health-node-a.json" 200 30 "node A health during rollback attempt" || fail "node A unhealthy during rollback attempt"
wait_http_status "http://127.0.0.1:$NODE_B_PORT/api/health" "$WORK/health-node-b.json" 200 30 "node B health during rollback attempt" || fail "node B unhealthy during rollback attempt"
helper events-summary "$NODE_A_DATA/events.jsonl" >"$WORK/events-node-a-rollback.json"
helper events-summary "$NODE_B_DATA/events.jsonl" >"$WORK/events-node-b-rollback.json"
snapshot_pin "node-a-after-refused-downgrade" "$NODE_A_DATA"
snapshot_pin "node-b-after-refused-downgrade" "$NODE_B_DATA"
check "post-confirm-rollback-refused" hub_epoch=1 node_floor=2 downgrade_fact=bad_grant pin_unchanged=true node_health=200

# Fix forward: restore the epoch-2 state; the nodes stay at floor 2 and the drill recovers.
say "restoring epoch-2 state (fix forward): nodes stay at floor 2"
stop_hub
rm -rf "$HUB_DATA/control" "$HUB_DATA/secrets"
cp -a "$BACKUP_EPOCH2/control" "$HUB_DATA/control"
cp -a "$BACKUP_EPOCH2/secrets" "$HUB_DATA/secrets"
cp -a "$BACKUP_EPOCH2/role.json" "$HUB_DATA/role.json"
start_hub 2
sleep 1.5
[ "$(pin_sha "$NODE_A_DATA")" = "$PIN_A_BEFORE" ] || fail "node A pin changed after restoring epoch 2"
[ "$(pin_sha "$NODE_B_DATA")" = "$PIN_B_BEFORE" ] || fail "node B pin changed after restoring epoch 2"
helper events-summary "$NODE_A_DATA/events.jsonl" >"$WORK/events-node-a-restored.json"
helper events-summary "$NODE_B_DATA/events.jsonl" >"$WORK/events-node-b-restored.json"
A_NOW="$(helper json-get "$WORK/events-node-a-restored.json" deny_begins)"
B_NOW="$(helper json-get "$WORK/events-node-b-restored.json" deny_begins)"
[ "$A_NOW" = "$(helper json-get "$WORK/events-node-a-rollback.json" deny_begins)" ] || fail "node A wrote a new refusal row after the epoch-2 restore"
[ "$B_NOW" = "$(helper json-get "$WORK/events-node-b-rollback.json" deny_begins)" ] || fail "node B wrote a new refusal row after the epoch-2 restore"
positive_proof recovered-epoch-2-fresh "$TOKEN_FRESH_EPOCH2" recovered-epoch-2-fresh 30 || fail "the fresh epoch-2 token did not work after the fix-forward restore"
wait_http_status "http://127.0.0.1:$NODE_A_PORT/api/health" "$WORK/health-node-a.json" 200 30 "node A health after restore" || fail "node A unhealthy after restore"
wait_http_status "http://127.0.0.1:$NODE_B_PORT/api/health" "$WORK/health-node-b.json" 200 30 "node B health after restore" || fail "node B unhealthy after restore"
snapshot_pin "node-a-final-epoch-2" "$NODE_A_DATA"
snapshot_pin "node-b-final-epoch-2" "$NODE_B_DATA"
check "fix-forward-restore-epoch-2" hub_epoch=2 node_floor=2 pins_unchanged=true no_new_refusal_rows=true

# ---------------------------------------------------------------------------------------------
# Final teardown before declaring success: every process must be gone and no listener left.
stop_node a
stop_node b
stop_hub
stop_pid "${RELAY_PID:-}" relay; RELAY_PID=""
stop_pid "${BROKER_PID:-}" broker; BROKER_PID=""
for port in "$ENTRY_PORT" "$HUB_API_PORT" "$NODE_A_PORT" "$NODE_B_PORT" "$BROKER_PORT" "$RELAY_PORT"; do
  if ! helper port-free "$port"; then fail "listener still bound on 127.0.0.1:$port after teardown"; fi
done
check "teardown-clean" listeners_left=0

# ---------------------------------------------------------------------------------------------
# Custody T0 / root-signing boundary record + final summary
# ---------------------------------------------------------------------------------------------
FINISHED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
FINISHED_EPOCH="$(date +%s)"
DURATION=$(( FINISHED_EPOCH - STARTED_EPOCH ))

# R2: root-signed subkey certificates are anchor-chain maintenance and do NOT count toward T0.
# No acceptance document (grant/assertion/route/revocation/enrollment credential) is root-signed
# in this drill: the enrollment credentials are subkey-signed and the tokens are store records.
ROOT_SIGNED_OBJECTS="[{\"type\":\"subkey_certificate\",\"epoch\":1,\"issued_at_ms\":$CERT1_ISSUED,\"sha256\":\"$CERT1_SHA\",\"counts_toward_t0\":false,\"reason\":\"anchor-chain maintenance (R2)\"},{\"type\":\"subkey_certificate\",\"epoch\":2,\"issued_at_ms\":$CERT2_ISSUED,\"sha256\":\"$CERT2_SHA\",\"counts_toward_t0\":false,\"reason\":\"anchor-chain maintenance (R2)\"}]"
helper write-json "$EVIDENCE_DIR/custody-t0-readiness.json" \
  schema=summrise-custody-t0-v1 mode=fixture-drill fixture_not_a_deployment_record=true \
  generated_at="$FINISHED_AT" \
  t0_basis="max(deploy_record_utc, last_root_signed_acceptance_issuance_utc)" \
  deploy_record_utc="$STARTED_AT" \
  last_root_signed_acceptance_issuance_utc=null \
  last_root_signed_acceptance_document_count=0 \
  root_signed_objects="$ROOT_SIGNED_OBJECTS" \
  subkey_signed_objects='{"enrollment_credentials":2,"hub_child_grants_and_routes":"minted at call time under the subkey","tokens":"store records, not signed"}' \
  t0_utc="$STARTED_AT" \
  fixture_root_public_key="$FIXTURE_ROOT_PUB" \
  fixture_root_is_production=false \
  vm2_target_file="/var/lib/summrise-hub/evidence/custody-t0.json" \
  note="Fixture readiness only: the real custody-t0.json at the M4b window records the M4a deploy record and the last root-signed acceptance-document issuance (R2: root-signed subkey certificates do not count toward T0)."

cat >"$EVIDENCE_DIR/checks.md" <<EOF
# C5b M5 epoch-rotation drill — fixture run

- result: PASS
- started_at: $STARTED_AT
- finished_at: $FINISHED_AT
- duration_s: $DURATION
- checks_ok: $CHECKS_OK
- workspace: $WS
- hub_id: $HUB_ID
- node_a: $NODE_A_ID (127.0.0.1:$NODE_A_PORT)
- node_b: $NODE_B_ID (127.0.0.1:$NODE_B_PORT)
- entry: 127.0.0.1:$ENTRY_PORT (hub local API 127.0.0.1:$HUB_API_PORT)
- broker/relay: 127.0.0.1:$BROKER_PORT / 127.0.0.1:$RELAY_PORT
- device_sha256: $DEVICE_SHA
- broker_sha256: $BROKER_SHA
- relay_sha256: $RELAY_SHA
- fixture_root_public_key: $FIXTURE_ROOT_PUB (public test root; never a production root)
- repo_tip: $REPO_TIP (dirty: $REPO_DIRTY)
- host: $HOST_NAME / $KERNEL
- evidence: preflight.txt, drill.jsonl (checks), token-*.json (hub-token-proof), pins/ (pin
  snapshots), custody-t0-readiness.json (T0/root-signing boundary), logs/, role.json
EOF

helper write-json "$EVIDENCE_DIR/drill-summary.json" \
  schema=m5-drill-v1 verdict=pass drill_ok=true started_at="$STARTED_AT" finished_at="$FINISHED_AT" \
  duration_s="$DURATION" checks_ok="$CHECKS_OK" workspace="$WS" hub_id="$HUB_ID" \
  repo_tip="$REPO_TIP" repo_dirty="$REPO_DIRTY" host="$HOST_NAME" kernel="$KERNEL" \
  nodes=@"$WORK/nodes.json" binaries=@"$WORK/binaries.json" ports=@"$WORK/ports.json" \
  custody_t0=@"$EVIDENCE_DIR/custody-t0-readiness.json" \
  evidence_dir="$EVIDENCE_DIR" \
  topology="two real nodes + hub, loopback broker/relay, real ceremony CLI, real POST /devices enrollment" \
  p7="epoch facts only; no revocation over P7" \
  rollout_guard="before-confirmation rollback restores epoch 1; after-confirmation downgrade refused bad_grant with pin unchanged; fix-forward restores epoch 2" \
  tokens="pre-bump epoch-1 token 401 stale_epoch (hub denied row); legacy 200; fresh epoch-2 200" \
  known_limits="fixture drill only; Windows/Electron/lifecycle, real nginx/TLS/origin, systemd, holder custody, vm2/9VH and M4b window are M6"

say "evidence: $EVIDENCE_DIR"
printf 'DRILL OK\n'
