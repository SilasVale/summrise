#!/usr/bin/env bash
# Compare the page, /health and the MCP door of a live hub ENTRY origin with a staged mirror hub
# ENTRY origin — the entry-origin successor of scripts/mirror-proof-console.sh.
#
#   scripts/mirror-proof-entry.sh \
#       --live-origin http://localhost:<live-entry-port> \
#       --mirror-origin http://localhost:<mirror-entry-port> \
#       --out /tmp/mirror-proof-entry.jsonl
#
# WHY THIS SCRIPT EXISTS (the C5e gate). The console-retirement inventory
# (/mnt/build/c5de-inventory.md §6.4 item 4, §3.2 item 111) required this successor to exist and be
# green before C5e deleted mirror-proof-console.sh: "Add the entry-origin mirror-proof successor as
# a NEW script (no deletion), so C5e could delete mirror-proof-console.sh against an already-green
# replacement." The retirement design (docs/superpowers/specs/2026-12-13-console-binary-
# retirement-design.md, C5e gate) says the same: the mirror-proof successor (entry-origin proof)
# must pass before the deployment surface is removed. This script is that successor. It proves the
# same invariant the console proof proved — a staged mirror serves the same page, health and MCP
# door as the live origin — but both origins are hub ENTRY doors (a hub-role summrise-device's
# entry, device/device/src/entry/), never the console binary. Nothing here talks to a console
# origin.
#
# ORIGINS. Both are required; there is deliberately no default for either.
#   --live-origin    $SUMMRISE_LIVE_ENTRY    the production entry door.
#   --mirror-origin  $SUMMRISE_MIRROR_ENTRY  the staged mirror entry door.
# The entry door has no single deployed URL: a hub's `<data>/role.json` names `entry.bind` (default
# `127.0.0.1:7736`), `entry.allowed_hosts` and, when a proxy fronts it, `entry.trusted_proxy`;
# `--entry-bind`/`--entry-host` override the file for a development start. TLS is the reverse
# proxy's, never the entry's: the entry serves plain HTTP on loopback, so a local/CI origin is
# `http://localhost:<port>` (the smokes in this repo start plain-HTTP hub entries), while a
# deployed origin is the proxy's `https://` name. Because both the bind and the public name are
# operator-chosen, inventing a default would guess; a missing origin is a usage failure (exit 2),
# never a skipped check. The variables deliberately do NOT fall back to SUMMRISE_LIVE_CONSOLE /
# SUMMRISE_MIRROR_CONSOLE: silently pointing an entry proof at a console origin would prove the
# wrong door. The two origins must differ, exactly as in the console proof.
# Pass --insecure only for an https:// mirror whose certificate chain curl cannot verify (a fixture
# or private leaf). It is off by default and is the operator's explicit choice; the proof compares
# bytes and door answers, and with --insecure it no longer also authenticates the mirror's
# certificate. The entry also refuses any Host it was not configured to answer (421): a loopback
# mirror must allowlist the host this script dials (localhost in the runbook and CI), or every
# check records unreachable and the proof fails closed.
#
# CHECKS (read-only: two GETs and one unauthenticated POST per origin; nothing is changed).
# Console assertion -> entry-origin equivalent, at the same strength:
#   health  GET /health: reachable, status == "ok" on both, version equal and present.
#           Entry addition: "entry" == true, "role" == "hub", "scope" == "hub" on both, so the
#           origin that answered is the hub entry door and not a console or local API that happens
#           to share the path. uptime_s is never compared (it differs by construction); devices,
#           online, control_pending, control_stuck and features are recorded but not compared:
#           they are per-deployment or per-data-directory facts (a mirror may hold its own control
#           store), exactly as the console proof treated its devices/online counts.
#   page    GET /: reachable and sha256 of the served bytes equal. The entry mounts the same
#           summrise-console-page artifact the console served (StaticPage, no page directory
#           configured), so a mirror built from the same release must serve byte-identical pages;
#           a difference is a failed proof, not a warning. The console-version and ops-stream
#           meta tags are recorded as observed facts, as before.
#   mcp     POST /mcp: the same unauthenticated JSON-RPC wrapper probe (zero device_id),
#           comparing HTTP status, response body and whether a WWW-Authenticate challenge is
#           issued — plus, at the entry, whether an mcp-session-id is issued, because a door
#           that opens a session for an unauthenticated probe is a different door. Equality is
#           asserted, not a fixed status: on this tree /mcp is the entry matrix's mcp.proxy
#           Target row (the page-credential bridge), and without a principal credential the
#           closed answer is 401 {"error":"unauthorized"} on both origins (no challenge, no
#           session); if the auth wiring changes, both origins must move together. Deliberately
#           unauthenticated either way: a passive mirror has no principals, so an authenticated
#           call would measure the absence of credentials rather than the door.
# Not probed, on purpose: /entry/mcp (the browser call door armed only with a pinned root and a
# mesh broker; a probe there measures whether pin+mesh facts arm it on each side, not mirror
# equivalence) and /entry/identity (a per-device signed document; live and mirror identities
# differ by design).
#
# OUTPUT AND EXIT. Same discipline and same machine-readable surface as the console proof, so a
# consumer written against mirror-proof-console.sh reads this successor unchanged: one OK/FAIL
# line per check, a JSONL record per check plus a summary record when --out is given, and
# MIRROR_PROOF_OK / MIRROR_PROOF_FAILED <checks>. Exit: 0 every check matched, 1 a check differed
# (including unreachable — a missing answer is recorded as a failure, never skipped), 2 usage or
# preflight failure.
set -euo pipefail

live_origin="${SUMMRISE_LIVE_ENTRY-}"
mirror_origin="${SUMMRISE_MIRROR_ENTRY-}"
out=""
timeout=15
check_only=0
insecure=0

while [ $# -gt 0 ]; do
    case "$1" in
        --live-origin) [ $# -ge 2 ] || { echo "mirror-proof-entry: --live-origin needs a value" >&2; exit 2; }; live_origin="${2%/}"; shift 2 ;;
        --mirror-origin) [ $# -ge 2 ] || { echo "mirror-proof-entry: --mirror-origin needs a value" >&2; exit 2; }; mirror_origin="${2%/}"; shift 2 ;;
        --out) [ $# -ge 2 ] || { echo "mirror-proof-entry: --out needs a value" >&2; exit 2; }; out="$2"; shift 2 ;;
        --timeout) [ $# -ge 2 ] || { echo "mirror-proof-entry: --timeout needs a value" >&2; exit 2; }; timeout="$2"; shift 2 ;;
        --insecure) insecure=1; shift ;;
        --check | --preflight-only) check_only=1; shift ;;
        -h | --help) sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "mirror-proof-entry: unknown argument $1" >&2; exit 2 ;;
    esac
done

case "$timeout" in
    *[!0-9]* | "") echo "mirror-proof-entry: --timeout must be seconds: $timeout" >&2; exit 2 ;;
esac
for origin in "$live_origin" "$mirror_origin"; do
    [ -n "$origin" ] || continue
    case "$origin" in
        http://* | https://*) ;;
        *) echo "mirror-proof-entry: origins must be http(s): $origin" >&2; exit 2 ;;
    esac
done
if [ -n "$live_origin" ] && [ -n "$mirror_origin" ]; then
    [ "$live_origin" != "$mirror_origin" ] || { echo "mirror-proof-entry: the live and mirror origins are the same: $live_origin" >&2; exit 2; }
fi

if [ "$check_only" = 1 ]; then
    echo "mirror-proof-entry: plan"
    echo "  live    ${live_origin:-<unset: pass --live-origin or set SUMMRISE_LIVE_ENTRY>}"
    echo "  mirror  ${mirror_origin:-<unset: pass --mirror-origin or set SUMMRISE_MIRROR_ENTRY>}"
    echo "  checks  /health (status+version+entry+role/scope), / (page sha256), POST /mcp (status+body+challenge+session)"
    echo "  out     ${out:-stdout only}"
    echo "  insecure  $insecure"
    echo "  nothing was requested (--check)"
    exit 0
fi

[ -n "$live_origin" ] || { echo "mirror-proof-entry: --live-origin is required (or set SUMMRISE_LIVE_ENTRY); the entry door has no default origin" >&2; exit 2; }
[ -n "$mirror_origin" ] || { echo "mirror-proof-entry: --mirror-origin is required (or set SUMMRISE_MIRROR_ENTRY); the entry door has no default origin" >&2; exit 2; }

for tool in curl sha256sum mktemp python3; do
    command -v "$tool" >/dev/null 2>&1 || { echo "mirror-proof-entry: $tool is required" >&2; exit 2; }
done

WORK="$(mktemp -d)"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT

curl_insecure=()
if [ "$insecure" = 1 ]; then
    curl_insecure=(--insecure)
fi

MCP_BODY='{"device_id":"0000000000000000000000000000000000000000000000000000000000000000","request":{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"mirror-proof-entry","version":"1"}}}}'

fetch() { # fetch <origin> <side> - never fails the script; a missing file is recorded as a failure
    local origin=$1 side=$2
    curl -fsS -m "$timeout" ${curl_insecure[@]+"${curl_insecure[@]}"} "$origin/health" -o "$WORK/health.$side" 2>"$WORK/health.$side.err" || true
    curl -fsS -m "$timeout" ${curl_insecure[@]+"${curl_insecure[@]}"} "$origin/" -o "$WORK/page.$side" 2>"$WORK/page.$side.err" || true
    curl -sS -m "$timeout" ${curl_insecure[@]+"${curl_insecure[@]}"} -D "$WORK/mcp.$side.headers" -o "$WORK/mcp.$side.body" \
        -w '%{http_code}' -X POST "$origin/mcp" \
        -H 'content-type: application/json' -H 'accept: application/json' \
        -d "$MCP_BODY" >"$WORK/mcp.$side.status" 2>"$WORK/mcp.$side.err" || true
}

echo "mirror-proof-entry: fetching both origins (read-only)"
fetch "$live_origin" live
fetch "$mirror_origin" mirror

python3 - "$WORK" "$live_origin" "$mirror_origin" "$out" <<'PY'
import hashlib
import json
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

work, live_origin, mirror_origin, out = Path(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
records = []


def read(name):
    path = work / name
    return path.read_bytes() if path.is_file() else None


def health_facts(side):
    body = read('health.' + side)
    if body is None:
        return {'reachable': False}
    try:
        data = json.loads(body)
    except ValueError:
        return {'reachable': True, 'parse_error': body[:120].decode('utf-8', 'replace')}
    return {
        'reachable': True,
        'status': data.get('status'),
        'version': data.get('version'),
        'entry': data.get('entry'),
        'role': data.get('role'),
        'scope': data.get('scope'),
        'uptime_s': data.get('uptime_s'),
        'devices': data.get('devices'),
        'online': data.get('online'),
        'control_pending': data.get('control_pending'),
        'control_stuck': data.get('control_stuck'),
        'features': data.get('features'),
    }


def page_facts(side):
    body = read('page.' + side)
    if body is None:
        return {'reachable': False}
    text = body.decode('utf-8', 'replace')
    meta = dict(re.findall(r'<meta name="([^"]+)" content="([^"]*)"', text))
    return {
        'reachable': True,
        'bytes': len(body),
        'sha256': hashlib.sha256(body).hexdigest(),
        'console_version': meta.get('console-version'),
        'ops_stream': meta.get('ops-stream'),
    }


def mcp_facts(side):
    status = read('mcp.' + side + '.status')
    body = read('mcp.' + side + '.body')
    headers = read('mcp.' + side + '.headers') or b''
    challenge = None
    session = None
    for line in headers.decode('latin-1').splitlines():
        if line.lower().startswith('www-authenticate:'):
            challenge = line.split(':', 1)[1].strip()
        if line.lower().startswith('mcp-session-id:'):
            session = line.split(':', 1)[1].strip()
    return {
        'reachable': status is not None and body is not None,
        'status': int(status) if status and status.strip().isdigit() else None,
        'body': (body or b'').decode('utf-8', 'replace')[:400],
        'body_sha256': hashlib.sha256(body).hexdigest() if body is not None else None,
        'www_authenticate': challenge,
        'mcp_session_id': session,
    }


def record(check, ok, live, mirror, note=None):
    entry = {'check': check, 'ok': bool(ok), 'live': live, 'mirror': mirror}
    if note:
        entry['note'] = note
    records.append(entry)
    mark = 'OK  ' if ok else 'FAIL'
    print('%s %-6s live=%s mirror=%s' % (mark, check, json.dumps(live, sort_keys=True), json.dumps(mirror, sort_keys=True)))


live, mirror = health_facts('live'), health_facts('mirror')
observed_differ = (
    live.get('uptime_s') != mirror.get('uptime_s')
    or live.get('devices') != mirror.get('devices')
    or live.get('online') != mirror.get('online')
    or live.get('control_pending') != mirror.get('control_pending')
    or live.get('control_stuck') != mirror.get('control_stuck')
    or live.get('features') != mirror.get('features')
)
record('health', live.get('reachable') and mirror.get('reachable')
       and live.get('version') is not None
       and live.get('status') == mirror.get('status') == 'ok'
       and live.get('version') == mirror.get('version')
       and live.get('entry') is True and mirror.get('entry') is True
       and live.get('role') == mirror.get('role') == 'hub'
       and live.get('scope') == mirror.get('scope') == 'hub', live, mirror,
       'uptime_s/devices/online/control_* /features are observed, not compared: uptime differs by construction and the rest are per-deployment or per-data-directory facts' if observed_differ else None)

live, mirror = page_facts('live'), page_facts('mirror')
record('page', live.get('reachable') and mirror.get('reachable') and live.get('sha256') == mirror.get('sha256'),
       live, mirror, 'same artifact and embedded page, so the served bytes must match')

live, mirror = mcp_facts('live'), mcp_facts('mirror')
record('mcp', live.get('reachable') and mirror.get('reachable')
       and live.get('status') == mirror.get('status')
       and live.get('body') == mirror.get('body')
       and bool(live.get('www_authenticate')) == bool(mirror.get('www_authenticate'))
       and bool(live.get('mcp_session_id')) == bool(mirror.get('mcp_session_id')),
       live, mirror, 'unauthenticated on purpose: this is the door, not a device call')

failed = [entry['check'] for entry in records if not entry['ok']]
summary = {'check': 'summary', 'ok': not failed, 'failed': failed,
           'at': datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
           'live_origin': live_origin, 'mirror_origin': mirror_origin,
           'origin_kind': 'entry'}
records.append(summary)
lines = [json.dumps(entry, sort_keys=True) for entry in records]
if out:
    with open(out, 'w') as handle:
        handle.write('\n'.join(lines) + '\n')
    print('mirror-proof-entry: wrote %s' % out)
print('MIRROR_PROOF_OK' if not failed else 'MIRROR_PROOF_FAILED %s' % ' '.join(failed))
sys.exit(0 if not failed else 1)
PY
