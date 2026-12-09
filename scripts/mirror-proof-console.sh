#!/usr/bin/env bash
# Compare the page, /health and the MCP door of the live console with a staged Linux mirror.
#
#   scripts/mirror-proof-console.sh \
#       --mirror-origin http://127.0.0.1:17736 \
#       --live-origin https://console.saisi.online \
#       --out /tmp/mirror-proof.jsonl
#
# READ-ONLY: three GETs and one unauthenticated POST per origin, nothing changed on either side.
# The mirror is the staging instance (summrise-console-staging.service); the live origin is the
# Windows console this release keeps as the default. Both origins serve the same artifact and the
# same page directory, so the page bytes and the /health status+version are expected to be equal;
# a difference is a failed proof, not a warning.
#
# The MCP probe is deliberately unauthenticated: a passive mirror has no device channels, so an
# authenticated call would measure the absence of devices rather than the door. What must match is
# the door's own answer (HTTP status, body and whether it issues a challenge).
#
# Exit: 0 every check matched, 1 a check differed, 2 usage or preflight failure.
set -euo pipefail

live_origin="${SUMMRISE_LIVE_CONSOLE-https://console.saisi.online}"
mirror_origin="${SUMMRISE_MIRROR_CONSOLE-http://127.0.0.1:17736}"
out=""
timeout=15
check_only=0

while [ $# -gt 0 ]; do
    case "$1" in
        --live-origin) [ $# -ge 2 ] || { echo "mirror-proof: --live-origin needs a value" >&2; exit 2; }; live_origin="${2%/}"; shift 2 ;;
        --mirror-origin) [ $# -ge 2 ] || { echo "mirror-proof: --mirror-origin needs a value" >&2; exit 2; }; mirror_origin="${2%/}"; shift 2 ;;
        --out) [ $# -ge 2 ] || { echo "mirror-proof: --out needs a value" >&2; exit 2; }; out="$2"; shift 2 ;;
        --timeout) [ $# -ge 2 ] || { echo "mirror-proof: --timeout needs a value" >&2; exit 2; }; timeout="$2"; shift 2 ;;
        --check | --preflight-only) check_only=1; shift ;;
        -h | --help) sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "mirror-proof: unknown argument $1" >&2; exit 2 ;;
    esac
done

case "$timeout" in
    *[!0-9]* | "") echo "mirror-proof: --timeout must be seconds: $timeout" >&2; exit 2 ;;
esac
for origin in "$live_origin" "$mirror_origin"; do
    case "$origin" in
        http://* | https://*) ;;
        *) echo "mirror-proof: origins must be http(s): $origin" >&2; exit 2 ;;
    esac
done
[ "$live_origin" != "$mirror_origin" ] || { echo "mirror-proof: the live and mirror origins are the same: $live_origin" >&2; exit 2; }

if [ "$check_only" = 1 ]; then
    echo "mirror-proof: plan"
    echo "  live    $live_origin"
    echo "  mirror  $mirror_origin"
    echo "  checks  /health (status+version), / (page sha256), POST /mcp (status+body+challenge)"
    echo "  out     ${out:-stdout only}"
    echo "  nothing was requested (--check)"
    exit 0
fi

for tool in curl sha256sum mktemp python3; do
    command -v "$tool" >/dev/null 2>&1 || { echo "mirror-proof: $tool is required" >&2; exit 2; }
done

WORK="$(mktemp -d)"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT

MCP_BODY='{"device_id":"0000000000000000000000000000000000000000000000000000000000000000","request":{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"mirror-proof","version":"1"}}}}'

fetch() { # fetch <origin> <side> - never fails the script; a missing file is recorded as a failure
    local origin=$1 side=$2
    curl -fsS -m "$timeout" "$origin/health" -o "$WORK/health.$side" 2>"$WORK/health.$side.err" || true
    curl -fsS -m "$timeout" "$origin/" -o "$WORK/page.$side" 2>"$WORK/page.$side.err" || true
    curl -sS -m "$timeout" -D "$WORK/mcp.$side.headers" -o "$WORK/mcp.$side.body" \
        -w '%{http_code}' -X POST "$origin/mcp" \
        -H 'content-type: application/json' -H 'accept: application/json' \
        -d "$MCP_BODY" >"$WORK/mcp.$side.status" 2>"$WORK/mcp.$side.err" || true
}

echo "mirror-proof: fetching both origins (read-only)"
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
        'devices': data.get('devices'),
        'online': data.get('online'),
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
    for line in headers.decode('latin-1').splitlines():
        if line.lower().startswith('www-authenticate:'):
            challenge = line.split(':', 1)[1].strip()
    return {
        'reachable': status is not None and body is not None,
        'status': int(status) if status and status.strip().isdigit() else None,
        'body': (body or b'').decode('utf-8', 'replace')[:400],
        'body_sha256': hashlib.sha256(body).hexdigest() if body is not None else None,
        'www_authenticate': challenge,
    }


def record(check, ok, live, mirror, note=None):
    entry = {'check': check, 'ok': bool(ok), 'live': live, 'mirror': mirror}
    if note:
        entry['note'] = note
    records.append(entry)
    mark = 'OK  ' if ok else 'FAIL'
    print('%s %-6s live=%s mirror=%s' % (mark, check, json.dumps(live, sort_keys=True), json.dumps(mirror, sort_keys=True)))


live, mirror = health_facts('live'), health_facts('mirror')
record('health', live.get('reachable') and mirror.get('reachable')
       and live.get('status') == mirror.get('status') == 'ok'
       and live.get('version') == mirror.get('version'), live, mirror,
       'devices/online are observed, not compared: the staging instance has its own data directory' if live.get('devices') != mirror.get('devices') else None)

live, mirror = page_facts('live'), page_facts('mirror')
record('page', live.get('reachable') and mirror.get('reachable') and live.get('sha256') == mirror.get('sha256'),
       live, mirror, 'same artifact and page directory, so the served bytes must match')

live, mirror = mcp_facts('live'), mcp_facts('mirror')
record('mcp', live.get('reachable') and mirror.get('reachable')
       and live.get('status') == mirror.get('status')
       and live.get('body') == mirror.get('body')
       and bool(live.get('www_authenticate')) == bool(mirror.get('www_authenticate')),
       live, mirror, 'unauthenticated on purpose: this is the door, not a device call')

failed = [entry['check'] for entry in records if not entry['ok']]
summary = {'check': 'summary', 'ok': not failed, 'failed': failed,
           'at': datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
           'live_origin': live_origin, 'mirror_origin': mirror_origin}
records.append(summary)
lines = [json.dumps(entry, sort_keys=True) for entry in records]
if out:
    with open(out, 'w') as handle:
        handle.write('\n'.join(lines) + '\n')
    print('mirror-proof: wrote %s' % out)
print('MIRROR_PROOF_OK' if not failed else 'MIRROR_PROOF_FAILED %s' % ' '.join(failed))
sys.exit(0 if not failed else 1)
PY
