#!/usr/bin/env bash
# Read-only exposure audit (B2; acceptance rows A6-A9 + B2 static checks) for the hub cutover.
#
#   sudo scripts/deploy/exposure-audit.sh --device-id <64-hex target device> [--evidence-dir DIR]
#   scripts/deploy/exposure-audit.sh --fixture --ss-file F --ps-file F --units-file F \
#        --nginx-config F --nginx-snippet F --origin http://127.0.0.1:PORT \
#        --loopback-entry http://127.0.0.1:PORT --device-id <hex> [--cert-file F] [--evidence-dir DIR]
#
# Deployment mode runs real host commands and MUST NOT be given fixture files:
#   - listeners from `ss -ltnp`: hub entry 127.0.0.1:7736 and local entry 127.0.0.1:7737 loopback
#     only; broker 100.85.163.159:8443 and relay 100.85.163.159:8444 on the tailnet IP only;
#     nginx 100.85.163.159:443 on the tailnet IP only; no 0.0.0.0 for any of them;
#   - the live vhost: exactly one active proxy_pass -> http://127.0.0.1:7736, no console upstream,
#     server_name console.saisi.online, Host/X-Forwarded-User/X-Forwarded-Proto pass-through, TLS;
#   - the live mirror snippet: union leaves (old console/shell + new helper/hub/broker/relay),
#     immutable, GET/HEAD only, autoindex off, disable_symlinks, /installers/ 404, mirror root
#     /var/lib/summrise (never /var/lib/summrise-hub);
#   - no summrise-console process or unit; no console staging unit;
#   - host gate: wrong Host -> 421; origin /fleet without session -> 401; forged X-Forwarded-User
#     through the origin -> 401/403 (never 200); unauthenticated POST /mcp/<device-id> -> 401/403;
#     direct tailnet-IP connection to 7736/7737 refused;
#   - TLS cert expiry > 30 days (openssl; renewal mechanism is recorded manually in the runbook).
#
# `--fixture` is for scripts/deploy/test-shell-tools.sh only: it reads the given fixture files and
# probes the loopback fixture origins, skips the direct tailnet-IP connection, and marks the
# evidence `mode: fixture` (never acceptance evidence).
#
# Exit codes: 0 all executed checks PASS, 1 any FAIL, 2 usage/config error.
set -euo pipefail

FIXTURE=0
ORIGIN="https://console.saisi.online" LOOPBACK_ENTRY="http://127.0.0.1:7736"
HOST_HEADER="console.saisi.online" TAILNET_IP="100.85.163.159"
ENTRY_PORT=7736 LOCAL_PORT=7737 BROKER_PORT=8443 RELAY_PORT=8444 PROXY_PORT=443
SS_FILE="" PS_FILE="" UNITS_FILE=""
NGINX_CONFIG="/etc/nginx/sites-enabled/console-saisi.conf"
NGINX_SNIPPET="/etc/nginx/snippets/summrise-static-artifacts.conf"
CERT_FILE="" MIN_CERT_DAYS=30
DEVICE_ID=""
EVIDENCE_DIR=""
CURL_CMD="curl" OPENSSL_CMD="openssl"

die() { printf 'exposure-audit: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'exposure-audit: %s\n' "$*" >&2; exit 2; }
usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --fixture) FIXTURE=1 ;;
    --origin) [ $# -ge 2 ] || usage_err "--origin needs a URL"; ORIGIN="$2"; shift ;;
    --loopback-entry) [ $# -ge 2 ] || usage_err "--loopback-entry needs a URL"; LOOPBACK_ENTRY="$2"; shift ;;
    --host-header) [ $# -ge 2 ] || usage_err "--host-header needs a hostname"; HOST_HEADER="$2"; shift ;;
    --tailnet-ip) [ $# -ge 2 ] || usage_err "--tailnet-ip needs an address"; TAILNET_IP="$2"; shift ;;
    --entry-port) [ $# -ge 2 ] || usage_err "--entry-port needs a port"; ENTRY_PORT="$2"; shift ;;
    --local-port) [ $# -ge 2 ] || usage_err "--local-port needs a port"; LOCAL_PORT="$2"; shift ;;
    --broker-port) [ $# -ge 2 ] || usage_err "--broker-port needs a port"; BROKER_PORT="$2"; shift ;;
    --relay-port) [ $# -ge 2 ] || usage_err "--relay-port needs a port"; RELAY_PORT="$2"; shift ;;
    --proxy-port) [ $# -ge 2 ] || usage_err "--proxy-port needs a port"; PROXY_PORT="$2"; shift ;;
    --ss-file) [ $# -ge 2 ] || usage_err "--ss-file needs a path"; SS_FILE="$2"; shift ;;
    --ps-file) [ $# -ge 2 ] || usage_err "--ps-file needs a path"; PS_FILE="$2"; shift ;;
    --units-file) [ $# -ge 2 ] || usage_err "--units-file needs a path"; UNITS_FILE="$2"; shift ;;
    --nginx-config) [ $# -ge 2 ] || usage_err "--nginx-config needs a path"; NGINX_CONFIG="$2"; shift ;;
    --nginx-snippet) [ $# -ge 2 ] || usage_err "--nginx-snippet needs a path"; NGINX_SNIPPET="$2"; shift ;;
    --cert-file) [ $# -ge 2 ] || usage_err "--cert-file needs a path"; CERT_FILE="$2"; shift ;;
    --min-cert-days) [ $# -ge 2 ] || usage_err "--min-cert-days needs a number"; MIN_CERT_DAYS="$2"; shift ;;
    --device-id) [ $# -ge 2 ] || usage_err "--device-id needs a hex id"; DEVICE_ID="$2"; shift ;;
    --evidence-dir) [ $# -ge 2 ] || usage_err "--evidence-dir needs a path"; EVIDENCE_DIR="$2"; shift ;;
    --curl-cmd) [ $# -ge 2 ] || usage_err "--curl-cmd needs a command"; CURL_CMD="$2"; shift ;;
    --openssl-cmd) [ $# -ge 2 ] || usage_err "--openssl-cmd needs a command"; OPENSSL_CMD="$2"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

for v in ENTRY_PORT LOCAL_PORT BROKER_PORT RELAY_PORT PROXY_PORT MIN_CERT_DAYS; do
  [[ "${!v}" =~ ^[0-9]+$ ]] || usage_err "$v must be an integer"
done
[[ "$HOST_HEADER" =~ ^[a-z0-9.-]+$ ]] || usage_err "--host-header must be a hostname"
[[ "$TAILNET_IP" =~ ^[0-9.]+$ ]] || usage_err "--tailnet-ip must be an IPv4 address"
[[ -n "$DEVICE_ID" ]] || usage_err "--device-id is required (a real registered device id for the unauthenticated /mcp/<id> probe)"
[[ "$DEVICE_ID" =~ ^[A-Za-z0-9_-]+$ ]] || usage_err "--device-id must be a simple id"
if [[ "$FIXTURE" -eq 0 ]]; then
  for f in SS_FILE PS_FILE UNITS_FILE; do
    if [[ -n "${!f}" ]]; then usage_err "--${f,,} is only allowed with --fixture (deployment mode reads the real host)"; fi
  done
  CERT_FILE="${CERT_FILE:-/home/zss/.config/dsh-tls-console/fullchain.pem}"
else
  for f in SS_FILE PS_FILE UNITS_FILE; do
    [[ -n "${!f}" && -f "${!f}" ]] || usage_err "--fixture requires an existing --${f//_/-} (lowercase: --$(printf '%s' "$f" | tr 'A-Z_' 'a-z-'))"
  done
fi
[[ -f "$NGINX_CONFIG" ]] || die "nginx vhost not found: $NGINX_CONFIG"
[[ -f "$NGINX_SNIPPET" ]] || die "nginx snippet not found: $NGINX_SNIPPET"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
ROWS="$TMP/rows.tsv"
: >"$ROWS"
FAILED=0
record() { # record <id> <ok|fail|skip> <detail>
  local id="$1" status="$2" detail="${3//$'\t'/ }"
  printf '%s\t%s\t%s\n' "$id" "$status" "$detail" >>"$ROWS"
  case "$status" in
    ok) printf 'PASS %s: %s\n' "$id" "$detail" ;;
    fail) printf 'FAIL %s: %s\n' "$id" "$detail"; FAILED=1 ;;
    skip) printf 'SKIP %s: %s\n' "$id" "$detail" ;;
  esac
}
http_code() { # http_code <url> [curl args...] -> 3-digit code or 000; body in $TMP/body
  local url="$1"; shift
  local code
  code="$("$CURL_CMD" -sS --max-time 5 -o "$TMP/body" -w '%{http_code}' "$@" "$url" 2>/dev/null || true)"
  if [[ "$code" =~ ^[0-9]{3}$ ]]; then printf '%s' "$code"; else printf '000'; fi
}

# --- 1. listeners -------------------------------------------------------------
if [[ "$FIXTURE" -eq 1 ]]; then
  SS_IN="$SS_FILE"
else
  SS_IN="$TMP/ss.txt"
  ss -ltnp >"$SS_IN" 2>"$TMP/ss.err" || die "ss -ltnp failed: $(cat "$TMP/ss.err")"
fi
listen_addrs() { # listen_addrs <file> <port>
  awk -v p=":$2" '
    /^LISTEN/ { state=1; local=$4 }
    /^tcp[[:space:]]+LISTEN/ { state=1; local=$5 }
    state==1 {
      if (length(local) >= length(p) && substr(local, length(local)-length(p)+1) == p) print local
      state=0
    }
  ' "$1"
}
check_port() { # check_port <id> <port> <expected-addr> <label>
  local id="$1" port="$2" expected="$3" label="$4"
  local addrs; addrs="$(listen_addrs "$SS_IN" "$port" | sort -u | tr '\n' ' ' | sed 's/ $//')"
  if [[ -z "$addrs" ]]; then record "$id" fail "$label: no listener on :$port (expected $expected)"; return; fi
  local bad=""
  local a
  for a in $addrs; do [[ "$a" == "$expected" ]] || bad="$bad $a"; done
  if [[ -n "$bad" ]]; then
    record "$id" fail "$label: :$port listens on$bad (expected only $expected)"
  else
    record "$id" ok "$label: :$port on $expected only"
  fi
}
check_port "A6-listener-entry" "$ENTRY_PORT" "127.0.0.1:$ENTRY_PORT" "hub entry loopback only"
check_port "A6-listener-local" "$LOCAL_PORT" "127.0.0.1:$LOCAL_PORT" "local entry loopback only"
check_port "A6-listener-broker" "$BROKER_PORT" "$TAILNET_IP:$BROKER_PORT" "mesh broker tailnet only"
check_port "A6-listener-relay" "$RELAY_PORT" "$TAILNET_IP:$RELAY_PORT" "mesh relay tailnet only"
check_port "A6-listener-proxy" "$PROXY_PORT" "$TAILNET_IP:$PROXY_PORT" "reverse proxy tailnet only"

# --- 2. nginx vhost -----------------------------------------------------------
python3 - "$NGINX_CONFIG" "$HOST_HEADER" "$ENTRY_PORT" >"$TMP/vhost.txt" <<'PY'
import re, sys
path, host, entry = sys.argv[1], sys.argv[2], int(sys.argv[3])
text = open(path, encoding="utf-8", errors="replace").read()
active = [l for l in text.splitlines() if not re.match(r"^\s*#", l)]
problems = []
proxies = [l.strip() for l in active if re.match(r"^\s*proxy_pass\s+", l)]
if len(proxies) != 1:
    problems.append(f"expected exactly one active proxy_pass, found {len(proxies)}")
else:
    m = re.search(r"proxy_pass\s+(https?://[^;\s]+)\s*;", proxies[0])
    want = f"http://127.0.0.1:{entry}"
    if not m:
        problems.append(f"cannot parse proxy_pass line: {proxies[0]!r}")
    elif m.group(1) != want:
        problems.append(f"proxy_pass is {m.group(1)!r}, expected {want!r}")
if any("100.74.250.98" in l or ":7736" in l and "127.0.0.1:7736" not in l for l in active if re.match(r"^\s*proxy_pass\s+", l)):
    problems.append("active proxy_pass still references the old console upstream")
if not any(re.search(rf"^\s*server_name\s+.*\b{re.escape(host)}\b", l) for l in active):
    problems.append(f"server_name does not include {host}")
for needle, why in (("proxy_set_header Host $host", "Host pass-through missing"),
                    ("proxy_set_header X-Forwarded-User $tailnet_login", "X-Forwarded-User pass-through missing"),
                    ("proxy_set_header X-Forwarded-Proto $scheme", "X-Forwarded-Proto pass-through missing"),
                    ("ssl_certificate", "ssl_certificate missing"),
                    ("ssl_certificate_key", "ssl_certificate_key missing")):
    if needle not in text:
        problems.append(why)
if "proxy_buffering off" not in text:
    problems.append("proxy_buffering off missing (SSE/websocket streaming)")
if "gzip off" not in text:
    problems.append("gzip off missing")
print("; ".join(problems) if problems else "one proxy_pass -> http://127.0.0.1:%d; server_name %s; TLS; pass-through headers; buffering/gzip off" % (entry, host))
PY
if [[ -s "$TMP/vhost.txt" ]]; then
  if grep -q ';' "$TMP/vhost.txt" && ! grep -q '^one proxy_pass' "$TMP/vhost.txt"; then record "A6-nginx-upstream" fail "$(cat "$TMP/vhost.txt")"
  else record "A6-nginx-upstream" ok "$(cat "$TMP/vhost.txt")"; fi
else record "A6-nginx-upstream" fail "vhost check produced no result"; fi

# --- 3. mirror snippet --------------------------------------------------------
python3 - "$NGINX_SNIPPET" >"$TMP/snippet.txt" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8", errors="replace").read()
low = text.lower()
problems = []
for token in ("console", "shell", "launch", "device", "helper", "desktop", "hub", "broker", "relay", "SummriseSetup"):
    if token.lower() not in low:
        problems.append(f"leaf union missing {token}")
if "release-canary.json" not in text:
    problems.append("pointer leaf release-canary.json missing")
if "immutable" not in low:
    problems.append("Cache-Control immutable missing")
if "autoindex off" not in low:
    problems.append("autoindex off missing")
if "disable_symlinks" not in low:
    problems.append("disable_symlinks missing")
if "limit_except get head" not in low and not ("get" in low and "head" in low and "limit_except" in low):
    problems.append("GET/HEAD-only limit missing")
if "return 404" not in low and "=404" not in low:
    problems.append("/installers/ 404 fallback missing")
if "/var/lib/summrise/" not in text and "/var/lib/summrise;" not in text:
    problems.append("mirror root /var/lib/summrise missing")
if "/var/lib/summrise-hub" in text:
    problems.append("snippet references the hub data dir /var/lib/summrise-hub")
if "sidecar" not in low:
    problems.append("canonical sidecar names missing from the union regex")
else:
    m = re.search(r'location\s+~\s+"([^"]+)"\s*\{', text)
    if not m:
        problems.append("no versioned-leaves location regex found")
    else:
        try:
            rx = re.compile(m.group(1))
        except re.error as exc:
            problems.append(f"snippet location regex does not compile: {exc}")
        else:
            prefix = "/installers/releases/2.1.0/canary/"
            for name in ("summrise-launch-2.1.0-canary.sidecar.json",
                         "summrise-console-2.1.0-canary.sidecar.json",
                         "SummriseSetup-2.1.0-canary.sidecar.json",
                         "SummriseDesktop-2.1.0-canary.sidecar.json",
                         "summrise-hub-2.1.0-canary-linux-x86_64",
                         "summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json",
                         "release-2.1.0-canary.sidecar.json", "inventory.sidecar.json"):
                if not rx.fullmatch(prefix + name):
                    problems.append(f"snippet regex does not accept canonical leaf {name}")
            for name in ("summrise-launch-2.1.0-canary.exe.sidecar.json",
                         "summrise-console-2.1.0-canary.exe.sidecar.json",
                         "SummriseSetup-2.1.0-canary.exe.sidecar.json",
                         "SummriseDesktop-2.1.0-canary.zip.sidecar.json",
                         "release-2.1.0-canary.json.sidecar.json",
                         "inventory.json.sidecar.json",
                         "summrise-hub-2.1.0-canary-linux-x86_64.exe"):
                if rx.search(prefix + name):
                    problems.append(f"snippet regex accepts non-canonical sidecar/leaf {name}")
print("; ".join(problems) if problems else "union leaves (old console/shell + new launch/device/helper/desktop/hub/broker/relay/setup, canonical sidecars only), immutable, GET/HEAD, autoindex off, disable_symlinks, 404 fallback, mirror root")
PY
if grep -q ';' "$TMP/snippet.txt"; then record "B2-nginx-snippet" fail "$(cat "$TMP/snippet.txt")"
else record "B2-nginx-snippet" ok "$(cat "$TMP/snippet.txt")"; fi

# --- 4. no console process/unit ----------------------------------------------
if [[ "$FIXTURE" -eq 1 ]]; then
  PS_IN="$PS_FILE"; UNITS_IN="$UNITS_FILE"
else
  PS_IN="$TMP/ps.txt"; UNITS_IN="$TMP/units.txt"
  ps -eo pid=,comm=,args= >"$PS_IN" 2>/dev/null || die "ps failed"
  systemctl list-units --all --type=service --no-legend >"$UNITS_IN" 2>/dev/null || die "systemctl list-units failed"
fi
console_ps="$(grep -Ei 'summrise-console|summrise-console-staging' "$PS_IN" | grep -v 'exposure-audit' | head -n 3 || true)"
console_units="$(grep -Ei 'summrise-console' "$UNITS_IN" | head -n 3 || true)"
if [[ -n "$console_ps" || -n "$console_units" ]]; then
  record "A6-no-console" fail "console process/unit present: ${console_ps:+process: $(printf '%s' "$console_ps" | tr '\n' '; ')}${console_units:+unit: $(printf '%s' "$console_units" | tr '\n' '; ')}"
else
  record "A6-no-console" ok "no summrise-console process and no console unit in the sampled host state"
fi

# --- 5. host gate / forged header --------------------------------------------
code="$(http_code "$LOOPBACK_ENTRY/" -H "Host: evil.example")"
if [[ "$code" == "421" ]]; then record "A7-host-gate" ok "wrong Host to loopback entry -> 421"
else record "A7-host-gate" fail "wrong Host to loopback entry -> $code (expected 421)"; fi
code="$(http_code "$ORIGIN/fleet")"
if [[ "$code" == "401" || "$code" == "403" ]]; then record "A7-origin-fleet-no-session" ok "origin /fleet without session -> $code"
else record "A7-origin-fleet-no-session" fail "origin /fleet without session -> $code (expected 401; not data)"; fi
code="$(http_code "$ORIGIN/fleet" -H "X-Forwarded-User: attacker")"
if [[ "$code" == "401" || "$code" == "403" ]]; then record "A7-forged-header" ok "forged X-Forwarded-User through origin -> $code (not impersonated)"
else record "A7-forged-header" fail "forged X-Forwarded-User through origin -> $code (expected 401/403; 200 would be impersonation)"; fi

# --- 6. unauthenticated MCP ---------------------------------------------------
code="$(http_code "$ORIGIN/mcp/$DEVICE_ID" -X POST -H 'content-type: application/json' --data '{}')"
if [[ "$code" == "401" || "$code" == "403" ]]; then record "A8-unauth-mcp" ok "unauthenticated POST /mcp/$DEVICE_ID -> $code"
else record "A8-unauth-mcp" fail "unauthenticated POST /mcp/$DEVICE_ID -> $code (expected 401/403, never data)"; fi

# --- 7. direct non-loopback refused ------------------------------------------
if [[ "$FIXTURE" -eq 1 ]]; then
  record "A7-direct-nonloopback" skip "fixture mode: direct tailnet-IP connection not attempted"
else
  direct_ok=1; direct_detail=""
  for port in "$ENTRY_PORT" "$LOCAL_PORT"; do
    c="$("$CURL_CMD" -sS --max-time 3 -o /dev/null -w '%{http_code}' -H "Host: $HOST_HEADER" "http://$TAILNET_IP:$port/health" 2>/dev/null || true)"
    if [[ "$c" =~ ^[0-9]{3}$ && "$c" != "000" ]]; then direct_ok=0; direct_detail="$direct_detail $TAILNET_IP:$port -> HTTP $c"; fi
  done
  if [[ "$direct_ok" -eq 1 ]]; then record "A7-direct-nonloopback" ok "direct $TAILNET_IP connections to $ENTRY_PORT/$LOCAL_PORT refused (loopback-only listeners)"
  else record "A7-direct-nonloopback" fail "direct tailnet-IP connection answered:$direct_detail (expected connection refusal)"; fi
fi

# --- 8. certificate -----------------------------------------------------------
cert_check() {
  local file="$1"
  [[ -f "$file" ]] || { record "A9-cert" fail "cert file missing: $file"; return; }
  local enddate end_epoch now_epoch days
  enddate="$("$OPENSSL_CMD" x509 -enddate -noout -in "$file" 2>/dev/null | sed -n 's/^notAfter=//p')" || true
  [[ -n "$enddate" ]] || { record "A9-cert" fail "openssl could not read notAfter from $file"; return; }
  end_epoch="$(date -u -d "$enddate" +%s 2>/dev/null || true)"
  [[ -n "$end_epoch" ]] || { record "A9-cert" fail "could not parse cert expiry '$enddate'"; return; }
  now_epoch="$(date -u +%s)"
  days=$(( (end_epoch - now_epoch) / 86400 ))
  if (( days >= MIN_CERT_DAYS )); then
    record "A9-cert" ok "certificate expires in $days days ($enddate; >= $MIN_CERT_DAYS); renewal mechanism recorded in runbook"
  else
    record "A9-cert" fail "certificate expires in $days days ($enddate; needs >= $MIN_CERT_DAYS)"
  fi
}
if [[ -n "$CERT_FILE" ]]; then cert_check "$CERT_FILE"
elif [[ "$FIXTURE" -eq 1 ]]; then record "A9-cert" skip "fixture mode: no --cert-file given"
else record "A9-cert" fail "no --cert-file and not fixture mode"; fi

# --- evidence + summary -------------------------------------------------------
MODE_LABEL="deployment"; [[ "$FIXTURE" -eq 1 ]] && MODE_LABEL="fixture"
if [[ -n "$EVIDENCE_DIR" ]]; then
  mkdir -p "$EVIDENCE_DIR"
  chmod 0700 "$EVIDENCE_DIR" 2>/dev/null || true
  TS="$(date -u +%Y%m%dT%H%M%SZ)"
  cp "$ROWS" "$EVIDENCE_DIR/exposure-$TS.tsv"
  python3 - "$ROWS" "$EVIDENCE_DIR/exposure-$TS.json" "$MODE_LABEL" <<'PY'
import json, sys, datetime
rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    parts = line.rstrip("\n").split("\t")
    if len(parts) >= 2:
        rows.append({"id": parts[0], "status": parts[1], "detail": parts[2] if len(parts) > 2 else ""})
doc = {"schema": 1, "tool": "exposure-audit", "mode": sys.argv[3],
       "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
       "rows": rows, "failed": any(r["status"] == "fail" for r in rows),
       "fixture_skips": [r["id"] for r in rows if r["status"] == "skip"]}
open(sys.argv[2], "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
  chmod 0600 "$EVIDENCE_DIR"/exposure-"$TS".json "$EVIDENCE_DIR"/exposure-"$TS".tsv 2>/dev/null || true
  printf 'exposure-audit: evidence %s/exposure-%s.{json,tsv}\n' "$EVIDENCE_DIR" "$TS"
fi
if [[ "$FAILED" -ne 0 ]]; then
  printf 'exposure-audit: EXPOSURE_FAIL (mode=%s); see FAIL rows above\n' "$MODE_LABEL" >&2
  exit 1
fi
if [[ "$MODE_LABEL" == "fixture" ]]; then
  printf 'exposure-audit: FIXTURE_OK (mode=fixture; skipped rows are not acceptance evidence)\n'
else
  printf 'exposure-audit: EXPOSURE_OK (mode=deployment)\n'
fi
