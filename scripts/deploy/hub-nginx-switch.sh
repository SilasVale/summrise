#!/usr/bin/env bash
# Switch the public origin's nginx upstream between the hub entry and the 2.0.50 console — safely.
#
#   scripts/deploy/hub-nginx-switch.sh --to hub     [--config PATH] [--check]
#   scripts/deploy/hub-nginx-switch.sh --to console [--config PATH] [--check]
#   scripts/deploy/hub-nginx-switch.sh --restore FILE [--config PATH] [--check]
#
# Only the single active `proxy_pass http://…;` line is changed (the vhost has one). The script
# backs up the exact original bytes, refuses an ambiguous/unknown upstream or any change beyond that
# one line, runs `nginx -t`, reloads nginx (never restarts DSH/cloudflared), and on a failed `-t`
# restores the original bytes without reloading. `--probe-origin` + `--expect-version` (and optional
# `--expect-role`/`--expect-scope`) verifies the public origin after reload; a probe failure exits 1
# and does NOT auto-revert — the operator decides (the previous backup and the reverse `--to` are
# printed).
#
# The live vhost is root-owned; run this as root. `--check` validates and prints the plan without
# writing. Never touches other nginx files, `/var/lib/summrise`, cloudflared, DSH or the nodes.
#
# Exit codes: 0 ok / already at target, 1 refused or failed (nginx -t failed with the original
# restored; reload failed with the original restored; probe mismatch), 2 usage or restore also failed.
set -euo pipefail

TO="" RESTORE="" CONFIG="/etc/nginx/sites-enabled/console-saisi.conf"
HUB_UPSTREAM="http://127.0.0.1:7736" CONSOLE_UPSTREAM="http://100.74.250.98:7736"
BACKUP_DIR="/var/backups/summrise-nginx" NGINX_CMD="nginx" RELOAD_CMD="systemctl reload nginx"
CHECK=0 PROBE_ORIGIN="" EXPECT_VERSION="" EXPECT_ROLE="" EXPECT_SCOPE=""
PROBE_SECONDS=15 CURL_CMD="curl" EVIDENCE_DIR=""

die() { printf 'hub-nginx-switch: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'hub-nginx-switch: %s\n' "$*" >&2; exit 2; }
usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }
ts_utc() { date -u +%Y%m%dT%H%M%SZ; }

while [ $# -gt 0 ]; do
  case "$1" in
    --to) [ $# -ge 2 ] || usage_err "--to needs hub|console"; TO="$2"; shift ;;
    --restore) [ $# -ge 2 ] || usage_err "--restore needs a file"; RESTORE="$2"; shift ;;
    --config) [ $# -ge 2 ] || usage_err "--config needs a path"; CONFIG="$2"; shift ;;
    --hub-upstream) [ $# -ge 2 ] || usage_err "--hub-upstream needs URL"; HUB_UPSTREAM="$2"; shift ;;
    --console-upstream) [ $# -ge 2 ] || usage_err "--console-upstream needs URL"; CONSOLE_UPSTREAM="$2"; shift ;;
    --backup-dir) [ $# -ge 2 ] || usage_err "--backup-dir needs a path"; BACKUP_DIR="$2"; shift ;;
    --nginx-cmd) [ $# -ge 2 ] || usage_err "--nginx-cmd needs a command"; NGINX_CMD="$2"; shift ;;
    --reload-cmd) [ $# -ge 2 ] || usage_err "--reload-cmd needs a command"; RELOAD_CMD="$2"; shift ;;
    --check) CHECK=1 ;;
    --probe-origin) [ $# -ge 2 ] || usage_err "--probe-origin needs URL"; PROBE_ORIGIN="$2"; shift ;;
    --expect-version) [ $# -ge 2 ] || usage_err "--expect-version needs X.Y.Z"; EXPECT_VERSION="$2"; shift ;;
    --expect-role) [ $# -ge 2 ] || usage_err "--expect-role needs hub|node"; EXPECT_ROLE="$2"; shift ;;
    --expect-scope) [ $# -ge 2 ] || usage_err "--expect-scope needs hub|local"; EXPECT_SCOPE="$2"; shift ;;
    --probe-seconds) [ $# -ge 2 ] || usage_err "--probe-seconds needs a number"; PROBE_SECONDS="$2"; shift ;;
    --curl-cmd) [ $# -ge 2 ] || usage_err "--curl-cmd needs a command"; CURL_CMD="$2"; shift ;;
    --evidence-dir) [ $# -ge 2 ] || usage_err "--evidence-dir needs a path"; EVIDENCE_DIR="$2"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

[[ -n "$TO" || -n "$RESTORE" ]] || usage_err "one of --to hub|console or --restore FILE is required"
[[ -z "$TO" || -z "$RESTORE" ]] || usage_err "--to and --restore are mutually exclusive"
if [[ -n "$TO" && "$TO" != "hub" && "$TO" != "console" ]]; then usage_err "--to must be hub or console"; fi
[[ -f "$CONFIG" ]] || die "no nginx vhost at '$CONFIG'"
[[ -r "$CONFIG" && -w "$(dirname "$CONFIG")" ]] || die "cannot read/write '$CONFIG' (run as root)"
if [[ -n "$RESTORE" ]]; then [[ -f "$RESTORE" ]] || die "no restore file at '$RESTORE'"; fi
[[ -n "$PROBE_ORIGIN" || -z "$EXPECT_VERSION" ]] || usage_err "--expect-version requires --probe-origin"
[[ -n "$PROBE_ORIGIN" || -z "$EXPECT_ROLE" ]] || usage_err "--expect-role requires --probe-origin"
[[ -n "$PROBE_ORIGIN" || -z "$EXPECT_SCOPE" ]] || usage_err "--expect-scope requires --probe-origin"
[[ "$PROBE_SECONDS" =~ ^[0-9]+$ ]] || usage_err "--probe-seconds must be an integer"
[[ "$HUB_UPSTREAM" == http://* || "$HUB_UPSTREAM" == https://* ]] || usage_err "--hub-upstream must be http(s)://…"
[[ "$CONSOLE_UPSTREAM" == http://* || "$CONSOLE_UPSTREAM" == https://* ]] || usage_err "--console-upstream must be http(s)://…"
if [[ "$TO" == "hub" ]]; then TARGET_UPSTREAM="$HUB_UPSTREAM"; else TARGET_UPSTREAM="$CONSOLE_UPSTREAM"; fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
PLAN="$TMP/plan.json"

# Build the exact new content in $TMP/new.conf; describe the change in $PLAN.
python3 - "$CONFIG" "$TO" "$RESTORE" "$HUB_UPSTREAM" "$CONSOLE_UPSTREAM" "$TMP/new.conf" "$PLAN" <<'PY'
import json, re, sys
config, to, restore, hub, console, out_path, plan_path = sys.argv[1:8]
original = open(config, encoding="utf-8").read()
if restore:
    new_text = open(restore, encoding="utf-8").read()
    known = (hub, console)
    active = [l for l in new_text.splitlines() if re.match(r"^\s*proxy_pass\s+https?://", l)]
    if len(active) != 1 or not any(u in active[0] for u in known):
        sys.exit("restore file is not a vhost with exactly one known proxy_pass upstream")
    doc = {"mode": "restore", "restore": restore, "upstream": next(u for u in known if u in active[0])}
    open(out_path, "w", encoding="utf-8").write(new_text)
    open(plan_path, "w", encoding="utf-8").write(json.dumps(doc))
    sys.exit(0)

target = hub if to == "hub" else console
other = console if to == "hub" else hub
lines = original.splitlines(keepends=True)
matches = [i for i, l in enumerate(lines) if re.match(r"^\s*proxy_pass\s+https?://", l)]
if len(matches) != 1:
    sys.exit(f"expected exactly one active proxy_pass http(s) line in {config}, found {len(matches)}; refusing")
idx = matches[0]
line = lines[idx]
current_match = re.search(r"proxy_pass\s+(https?://[^;\s]+)\s*;", line)
if not current_match:
    sys.exit(f"cannot parse the proxy_pass line: {line.strip()!r}")
current = current_match.group(1)
if current == target:
    doc = {"mode": "already", "upstream": current}
    open(out_path, "w", encoding="utf-8").write(original)
    open(plan_path, "w", encoding="utf-8").write(json.dumps(doc))
    sys.exit(0)
if current not in (hub, console):
    sys.exit(f"current upstream {current!r} is neither the known hub ({hub}) nor console ({console}) upstream; refusing to guess (edit manually or pass --hub-upstream/--console-upstream)")
new_line = line[:current_match.start(1)] + target + line[current_match.end(1):]
new_lines = lines[:idx] + [new_line] + lines[idx + 1:]
# Guard: exactly one line may differ, and it must be the proxy_pass line.
changed = [i for i, (a, b) in enumerate(zip(lines, new_lines)) if a != b]
if changed != [idx] or len(lines) != len(new_lines):
    sys.exit("internal guard: edit would change more than the proxy_pass line; refusing")
new_text = "".join(new_lines)
open(out_path, "w", encoding="utf-8").write(new_text)
open(plan_path, "w", encoding="utf-8").write(json.dumps({"mode": "switch", "from": current, "to": target, "line": idx + 1}))
PY

PLAN_MODE="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["mode"])' "$PLAN")"
PLAN_UPSTREAM="$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("to") or d.get("upstream"))' "$PLAN")"

if [[ "$PLAN_MODE" == "already" ]]; then
  echo "hub-nginx-switch: $CONFIG already points at $PLAN_UPSTREAM (no change)"
  # An operator may still want the probe (e.g. re-running the switch is idempotent); fall through to probe.
elif [[ "$CHECK" -eq 1 ]]; then
  if [[ "$PLAN_MODE" == "switch" ]]; then
    echo "hub-nginx-switch: CHECK_OK would change proxy_pass $PLAN_UPSTREAM on line $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["line"])' "$PLAN") of $CONFIG (no changes made)"
  else
    echo "hub-nginx-switch: CHECK_OK would restore $CONFIG from $RESTORE (upstream $PLAN_UPSTREAM; no changes made)"
  fi
  exit 0
else
  TS="$(ts_utc)"
  mkdir -p "$BACKUP_DIR"
  chmod 0700 "$BACKUP_DIR" 2>/dev/null || true
  BACKUP="$BACKUP_DIR/$(basename "$CONFIG").$TS.bak"
  if [[ -e "$BACKUP" ]]; then BACKUP="$BACKUP.$RANDOM"; fi
  cp -p "$CONFIG" "$BACKUP"
  echo "hub-nginx-switch: backed up $CONFIG -> $BACKUP (exact bytes)"

  cp -p "$CONFIG" "$TMP/original.conf"
  tmp_new="$(dirname "$CONFIG")/.$(basename "$CONFIG").new.$$"
  cp "$TMP/new.conf" "$tmp_new"
  chmod --reference="$CONFIG" "$tmp_new" 2>/dev/null || chmod 0644 "$tmp_new"
  mv -f "$tmp_new" "$CONFIG"
  if [[ "$PLAN_MODE" == "switch" ]]; then
    echo "hub-nginx-switch: changed proxy_pass $(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["from"] + " -> " + d["to"] + " on line " + str(d["line"]))' "$PLAN")"
  else
    echo "hub-nginx-switch: restored $CONFIG from $RESTORE"
  fi

  nginx_t_ok=1
  nginx_out=""
  nginx_out="$("$NGINX_CMD" -t 2>&1)" || nginx_t_ok=0
  printf '%s\n' "$nginx_out" | sed -n '1,20p'
  if [[ "$nginx_t_ok" -ne 1 ]]; then
    cp -p "$TMP/original.conf" "$CONFIG"
    die "nginx -t failed; restored the original $CONFIG and did NOT reload nginx. Backup: $BACKUP"
  fi
  echo "hub-nginx-switch: nginx -t passed"

  if ! bash -c "$RELOAD_CMD"; then
    echo "hub-nginx-switch: nginx reload failed; restoring the original $CONFIG and reloading it" >&2
    cp -p "$TMP/original.conf" "$CONFIG"
    if bash -c "$RELOAD_CMD"; then
      die "nginx reload failed with the new config; original restored and reloaded. Backup: $BACKUP"
    fi
    echo "hub-nginx-switch: RESTORE_AND_RELOAD_FAILED: nginx is still running the previous in-memory config; fix nginx by hand" >&2
    exit 2
  fi
  echo "hub-nginx-switch: reloaded nginx (reload only; DSH/cloudflared untouched)"
fi

# --- optional origin probe ---------------------------------------------------
probe_failed=0
probe_txt=""
if [[ -n "$PROBE_ORIGIN" ]]; then
  deadline=$(( $(date +%s) + PROBE_SECONDS ))
  ok=0
  while :; do
    body="$("$CURL_CMD" -fsS --max-time 5 "$PROBE_ORIGIN/health" 2>/dev/null || true)"
    if [[ -n "$body" ]]; then
      parsed="$(printf '%s' "$body" | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
    assert isinstance(d, dict)
    print("|".join(str(d.get(k, "")) for k in ("version", "role", "scope", "status")))
except Exception:
    sys.exit(1)
' 2>/dev/null || true)"
      if [[ -n "$parsed" ]]; then
        IFS='|' read -r hv hr hs hst <<<"$parsed"
        good=1
        [[ -z "$EXPECT_VERSION" || "$hv" == "$EXPECT_VERSION" ]] || good=0
        [[ -z "$EXPECT_ROLE" || "$hr" == "$EXPECT_ROLE" ]] || good=0
        [[ -z "$EXPECT_SCOPE" || "$hs" == "$EXPECT_SCOPE" ]] || good=0
        probe_txt="version=$hv role=$hr scope=$hs status=$hst"
        if [[ "$good" -eq 1 ]]; then ok=1; break; fi
      fi
    fi
    if (( $(date +%s) >= deadline )); then break; fi
    sleep 1
  done
  if [[ "$ok" -eq 1 ]]; then
    echo "hub-nginx-switch: origin probe OK $PROBE_ORIGIN/health ($probe_txt)"
  else
    probe_failed=1
    echo "hub-nginx-switch: origin probe FAILED $PROBE_ORIGIN/health (want version=${EXPECT_VERSION:-*} role=${EXPECT_ROLE:-*} scope=${EXPECT_SCOPE:-*}; last: ${probe_txt:-unreachable}); NOT reverting automatically" >&2
    if [[ -n "$TO" ]]; then
      echo "hub-nginx-switch: to revert: $0 --to $([[ "$TO" == "hub" ]] && echo console || echo hub) --config $CONFIG" >&2
    else
      echo "hub-nginx-switch: to revert: $0 --restore $BACKUP --config $CONFIG" >&2
    fi
  fi
fi

if [[ -n "$EVIDENCE_DIR" ]]; then
  mkdir -p "$EVIDENCE_DIR"
  python3 - "$EVIDENCE_DIR/nginx-switch-$(ts_utc).json" "$PLAN" "$CONFIG" "${BACKUP:-}" "$PLAN_MODE" "$PROBE_ORIGIN" "$EXPECT_VERSION" "$EXPECT_ROLE" "$EXPECT_SCOPE" "$probe_txt" "$probe_failed" <<'PY'
import json, sys, datetime
out, plan_path, config, backup, mode, origin, ev, er, es, probe, failed = sys.argv[1:12]
plan = json.load(open(plan_path))
doc = {"action": "hub-nginx-switch", "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
       "config": config, "backup": backup or None, "mode": mode, "plan": plan,
       "probe": {"origin": origin or None, "expect_version": ev or None, "expect_role": er or None,
                 "expect_scope": es or None, "observed": probe or None, "failed": failed == "1"}}
open(out, "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
  echo "hub-nginx-switch: evidence $EVIDENCE_DIR/nginx-switch-*.json"
fi

if [[ "$probe_failed" -eq 1 ]]; then exit 1; fi
echo "hub-nginx-switch: OK"
