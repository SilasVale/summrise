#!/usr/bin/env bash
# Read-only hub acceptance checks (acceptance matrix A1-A4, A10-A11, B1-B3, B6, B8, C1-C2, C5).
#
#   sudo scripts/deploy/hub-acceptance.sh \
#        --origin https://console.saisi.online --device-id <fleet node device hex> \
#        --token-file /run/summrise/acceptance-token \
#        --control-dir /var/lib/summrise-hub/control --hub-data /var/lib/summrise-hub \
#        --inventory-report DIR/inventory-*.json --migration-report DIR/migrate-import-*.json \
#        --evidence-dir DIR
#
# --token-file is an EXISTING pre-cutover device bearer token (the `srm_...` credential used for
# POST /mcp/<device-id>; B3). It is never the operator sign-in credential (secrets/operator.token)
# and is never printed or written to evidence. Put it in a 0600 file outside the repo, pass its path,
# and remove it after the run (or use hub-token-proof.py --token-env SUMMRISE_TOKEN directly).
#
# Deployment mode reads the real host (systemctl, journalctl, ss) and probes the real origin and
# loopback entries; fixture files are refused. It asserts the settled semantics and RECORDS the
# actual JSON shape (the exact hub-role keys are owned by the pending hub design, B-2):
#   A1 hub unit active + enabled; C2 broker/relay units active + enabled
#   A2 loopback entry /health with Host: console.saisi.online -> 200, status ok, version 2.1.0,
#      role=hub, scope=hub (extra fields tolerated; features.control=false fails); when the
#      health body exposes release sha/channel fields (release_sha/releaseSha/sha256,
#      release_channel/releaseChannel/channel) they must equal --expected-release-sha /
#      --expected-release-channel (default: installed hub binary sha, canary)
#   A3 local entry (127.0.0.1:7736): /api/health 200, / 200 with meta console-version=2.1.0,
#      /session -> authenticated:true, via:"local", scope:"local", device_id=<the hub's own row
#      in control/workspace.json> (the node listener is the hub, not --device-id);
#      /fleet /tokens /workspace /members closed (403/404); /mcp/all -> 403 {"error":"hub_only"};
#      Host: console.saisi.online -> 421 (local entry refuses the origin host)
#   A4 origin /health = entry health; origin / = page with meta console-version=2.1.0
#   A10 /installer*, /ops/*, /peer/resolve, /devices/x/channel retired (404/410); /fleet /tokens
#       /workspace /members unauthenticated -> 401 (not 404); POST /auth -> typed error JSON (not a
#       session); /next -> entry redirect or typed refusal (never 200 page); POST /mcp/<id> unauth
#       -> 401/403; origin /session -> hub scope, unauthenticated; loopback /session -> hub scope
#   A11 journal: no root-seed/grant-seed load, no page-dir override, no panic, bounded ERROR count
#       (redacted counts only); unit files: no secret/root-seed/page-dir/--allow-public-bind/
#       --mesh-stun flags; the installed hub unit ExecStart must carry
#       `--release-version <expected> --release-sha <expected> --release-channel <expected>`
#       (the `summrise-device` release facts behind /health.version) with no template placeholders;
#       hub data dir separate from the static mirror root
#   B1 compare inventory report vs import report with migrate-control-state.py compare
#   B2 control dir: matches the import report's after manifest (sha256/bytes; all present allowlist
#      files — 5 on the real 9VH store, absent join-codes.json/peer-revocations.json = empty/0, not
#      fabricated; workspace.json may differ only by the verified post-import mesh record added
#      with --set-workspace-mesh, whose pre-mesh bytes still match the manifest), 0600/0640 files
#      (control/refresh.json must be 0600 hash-only C5c-1 rows; a signed-in hub writes it after the
#      first exchange and it is not in the import manifest; transient control.lock / login.code are
#      skipped, never migrated state),
#      0700 dir, owner --expected-owner; role.json valid (M4a:
#      control.root_public_key_file anchor file when named, 64-lowercase-hex), store_dir ==
#      control dir, min_epoch <= workspace grant_epoch, subkey seed/cert exist under hub data
#      (outside the control store) owner-only; the epoch certificate is well-formed, names the
#      workspace grant_epoch and is within its 7-day MAX_SUBKEY_CERT_AGE_MS lifetime
#   B3 token call: hub-token-proof.py with --token-file (token never printed)
#   B6 no root seed material anywhere under hub data (subkey epoch seeds and operator token are
#      allowed only in their documented paths)
#   B8 no console sessions store (sessions.json / sessions.db*) under hub data
#   C1 broker --print-pin equals a pin in workspace.mesh.pins; mesh.broker == expected broker URL
#      (absent/stale record: set it with the hub stopped via
#      `scripts/deploy/hub-ceremony.sh --set-mesh --broker <URL> --pin <pin>`; never hand-edit)
#   C2 mesh binds tailnet-only (8443/8444), broker TLS /health answers (HTTP 200 JSON), units
#   C5 no mesh-stun/MESH_STUN in unit files or hub data; STUN absence recorded as a 2.1.0 limit
#
# `--fixture` is for scripts/deploy/test-shell-tools.sh only: unit states, ss, journal, systemd dir
# and broker health come from fixtures/loopback servers and the evidence is marked mode=fixture
# (never acceptance evidence).
#
# Exit codes: 0 all rows PASS, 1 any FAIL, 2 usage/config error.
set -euo pipefail

FIXTURE=0
ORIGIN="https://console.saisi.online"
LOOPBACK_ENTRY="http://127.0.0.1:7736" LOCAL_ENTRY="http://127.0.0.1:7737"
HOST_HEADER="console.saisi.online" TAILNET_IP="100.85.163.159"
EXPECTED_VERSION="2.1.0" EXPECTED_ROLE="hub" EXPECTED_SCOPE="hub"
EXPECTED_RELEASE_SHA="" EXPECTED_RELEASE_CHANNEL="canary"
HUB_BINARY="/opt/summrise-hub/summrise-device"
DEVICE_ID="" TOKEN_FILE=""
CONTROL_DIR="/var/lib/summrise-hub/control" HUB_DATA="/var/lib/summrise-hub"
INVENTORY_REPORT="" MIGRATION_REPORT=""
ROLE_JSON="" SYSTEMD_DIR="/etc/systemd/system" JOURNAL_FILE="" UNITS_FILE="" SS_FILE=""
MIRROR_ROOT="/var/lib/summrise"
EXPECTED_OWNER="summrise"
BROKER_PRINT_PIN_CMD="" BROKER_HEALTH_URL="" EXPECTED_PIN=""
BROKER_URL="" RELAY_PORT=8444 BROKER_PORT=8443
MAX_JOURNAL_ERRORS=5
EVIDENCE_DIR=""
SYSTEMCTL_CMD="systemctl" JOURNALCTL_CMD="journalctl" CURL_CMD="curl"

die() { printf 'hub-acceptance: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'hub-acceptance: %s\n' "$*" >&2; exit 2; }
usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --fixture) FIXTURE=1 ;;
    --origin) [ $# -ge 2 ] || usage_err "--origin needs a URL"; ORIGIN="$2"; shift ;;
    --loopback-entry) [ $# -ge 2 ] || usage_err "--loopback-entry needs a URL"; LOOPBACK_ENTRY="$2"; shift ;;
    --local-entry) [ $# -ge 2 ] || usage_err "--local-entry needs a URL"; LOCAL_ENTRY="$2"; shift ;;
    --host-header) [ $# -ge 2 ] || usage_err "--host-header needs a hostname"; HOST_HEADER="$2"; shift ;;
    --tailnet-ip) [ $# -ge 2 ] || usage_err "--tailnet-ip needs an IPv4"; TAILNET_IP="$2"; shift ;;
    --expected-version) [ $# -ge 2 ] || usage_err "--expected-version needs X.Y.Z"; EXPECTED_VERSION="$2"; shift ;;
    --expected-release-sha) [ $# -ge 2 ] || usage_err "--expected-release-sha needs 64-hex"; EXPECTED_RELEASE_SHA="$2"; shift ;;
    --expected-release-channel|--expected-channel) [ $# -ge 2 ] || usage_err "--expected-release-channel needs canary|stable"; EXPECTED_RELEASE_CHANNEL="$2"; shift ;;
    --hub-binary) [ $# -ge 2 ] || usage_err "--hub-binary needs a path"; HUB_BINARY="$2"; shift ;;
    --device-id) [ $# -ge 2 ] || usage_err "--device-id needs a device id"; DEVICE_ID="$2"; shift ;;
    --token-file) [ $# -ge 2 ] || usage_err "--token-file needs a path"; TOKEN_FILE="$2"; shift ;;
    --control-dir) [ $# -ge 2 ] || usage_err "--control-dir needs a path"; CONTROL_DIR="$2"; shift ;;
    --hub-data) [ $# -ge 2 ] || usage_err "--hub-data needs a path"; HUB_DATA="$2"; shift ;;
    --inventory-report) [ $# -ge 2 ] || usage_err "--inventory-report needs a path"; INVENTORY_REPORT="$2"; shift ;;
    --migration-report) [ $# -ge 2 ] || usage_err "--migration-report needs a path"; MIGRATION_REPORT="$2"; shift ;;
    --role-json) [ $# -ge 2 ] || usage_err "--role-json needs a path"; ROLE_JSON="$2"; shift ;;
    --systemd-dir) [ $# -ge 2 ] || usage_err "--systemd-dir needs a path"; SYSTEMD_DIR="$2"; shift ;;
    --journal-file) [ $# -ge 2 ] || usage_err "--journal-file needs a path"; JOURNAL_FILE="$2"; shift ;;
    --units-file) [ $# -ge 2 ] || usage_err "--units-file needs a path"; UNITS_FILE="$2"; shift ;;
    --ss-file) [ $# -ge 2 ] || usage_err "--ss-file needs a path"; SS_FILE="$2"; shift ;;
    --mirror-root) [ $# -ge 2 ] || usage_err "--mirror-root needs a path"; MIRROR_ROOT="$2"; shift ;;
    --expected-owner) [ $# -ge 2 ] || usage_err "--expected-owner needs a user name"; EXPECTED_OWNER="$2"; shift ;;
    --broker-print-pin-cmd) [ $# -ge 2 ] || usage_err "--broker-print-pin-cmd needs a command"; BROKER_PRINT_PIN_CMD="$2"; shift ;;
    --broker-health-url) [ $# -ge 2 ] || usage_err "--broker-health-url needs a URL"; BROKER_HEALTH_URL="$2"; shift ;;
    --expected-pin) [ $# -ge 2 ] || usage_err "--expected-pin needs 64 hex"; EXPECTED_PIN="$2"; shift ;;
    --broker-url) [ $# -ge 2 ] || usage_err "--broker-url needs a URL"; BROKER_URL="$2"; shift ;;
    --max-journal-errors) [ $# -ge 2 ] || usage_err "--max-journal-errors needs a number"; MAX_JOURNAL_ERRORS="$2"; shift ;;
    --evidence-dir) [ $# -ge 2 ] || usage_err "--evidence-dir needs a path"; EVIDENCE_DIR="$2"; shift ;;
    --systemctl-cmd) [ $# -ge 2 ] || usage_err "--systemctl-cmd needs a command"; SYSTEMCTL_CMD="$2"; shift ;;
    --journalctl-cmd) [ $# -ge 2 ] || usage_err "--journalctl-cmd needs a command"; JOURNALCTL_CMD="$2"; shift ;;
    --curl-cmd) [ $# -ge 2 ] || usage_err "--curl-cmd needs a command"; CURL_CMD="$2"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[[ -n "$DEVICE_ID" ]] || usage_err "--device-id is required (the fleet node device id for /mcp/<id> and the token proof; the local /session row is the hub's own)"
[[ "$DEVICE_ID" =~ ^[A-Za-z0-9_-]+$ ]] || usage_err "--device-id must be a simple id"
[[ -n "$TOKEN_FILE" && -f "$TOKEN_FILE" ]] || usage_err "--token-file is required and must exist (never printed)"
[[ -n "$INVENTORY_REPORT" && -f "$INVENTORY_REPORT" ]] || usage_err "--inventory-report is required for B1 (migrate inventory report)"
[[ -n "$MIGRATION_REPORT" && -f "$MIGRATION_REPORT" ]] || usage_err "--migration-report is required for B1/B2 (migrate import report)"
[[ -d "$CONTROL_DIR" ]] || die "control dir not found: $CONTROL_DIR"
[[ -d "$HUB_DATA" ]] || die "hub data dir not found: $HUB_DATA"
[[ -n "$ROLE_JSON" ]] || ROLE_JSON="$HUB_DATA/role.json"
[[ -n "$BROKER_PRINT_PIN_CMD" ]] || BROKER_PRINT_PIN_CMD="/opt/summrise-hub/summrise-broker --print-pin --tls-identity $HUB_DATA/mesh/broker.key"
[[ -n "$BROKER_URL" ]] || BROKER_URL="https://$TAILNET_IP:8443"
[[ -n "$BROKER_HEALTH_URL" ]] || BROKER_HEALTH_URL="https://$TAILNET_IP:8443/health"
[[ "$BROKER_PORT" =~ ^[0-9]+$ && "$RELAY_PORT" =~ ^[0-9]+$ ]] || usage_err "mesh ports must be integers"
[[ "$MAX_JOURNAL_ERRORS" =~ ^[0-9]+$ ]] || usage_err "--max-journal-errors must be an integer"
if [[ "$FIXTURE" -eq 0 ]]; then
  for f in UNITS_FILE SS_FILE JOURNAL_FILE; do
    if [[ -n "${!f}" ]]; then usage_err "--${f//_/-} is only allowed with --fixture (deployment mode reads the real host)"; fi
  done
else
  for f in UNITS_FILE SS_FILE JOURNAL_FILE; do
    [[ -n "${!f}" && -f "${!f}" ]] || usage_err "--fixture requires an existing --${f//_/-} (lowercase: --$(printf '%s' "$f" | tr 'A-Z_' 'a-z-'))"
  done
  [[ -d "$SYSTEMD_DIR" ]] || usage_err "--fixture requires an existing --systemd-dir with the unit files"
  [[ "$ORIGIN" != "https://console.saisi.online" || "$LOOPBACK_ENTRY" != "http://127.0.0.1:7736" ]] || usage_err "--fixture requires fixture --origin/--loopback-entry URLs"
fi
[[ -d "$SYSTEMD_DIR" ]] || die "systemd dir not found: $SYSTEMD_DIR"
[[ "$EXPECTED_RELEASE_CHANNEL" == "canary" || "$EXPECTED_RELEASE_CHANNEL" == "stable" ]] || usage_err "--expected-release-channel must be canary or stable (got '$EXPECTED_RELEASE_CHANNEL')"
if [[ -z "$EXPECTED_RELEASE_SHA" ]]; then
  if [[ "$FIXTURE" -eq 1 ]]; then
    usage_err "--fixture requires --expected-release-sha HEX (the fixture hub unit's --release-sha; fixture mode never reads /opt)"
  fi
  [[ -f "$HUB_BINARY" ]] || usage_err "--expected-release-sha is required when --hub-binary '$HUB_BINARY' is not a readable file"
  EXPECTED_RELEASE_SHA="$(sha256sum "$HUB_BINARY" | awk '{print $1}')"
fi
[[ "$EXPECTED_RELEASE_SHA" =~ ^[0-9a-fA-F]{64}$ ]] || usage_err "--expected-release-sha must be 64 hex (got '$EXPECTED_RELEASE_SHA')"
EXPECTED_RELEASE_SHA="$(printf '%s' "$EXPECTED_RELEASE_SHA" | tr 'A-F' 'a-f')"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
ROWS="$TMP/rows.tsv"; : >"$ROWS"
ROUTES="$TMP/routes.txt"; : >"$ROUTES"
FAILED=0
record() {
  local id="$1" status="$2" detail="${3//$'\t'/ }"
  printf '%s\t%s\t%s\n' "$id" "$status" "$detail" >>"$ROWS"
  case "$status" in
    ok) printf 'PASS %s: %s\n' "$id" "$detail" ;;
    fail) printf 'FAIL %s: %s\n' "$id" "$detail"; FAILED=1 ;;
    skip) printf 'SKIP %s: %s\n' "$id" "$detail" ;;
  esac
}
CODE="000"
fetch() { # fetch <url> [curl args...]; body -> $TMP/body, status -> $CODE
  local url="$1"; shift
  local c
  c="$("$CURL_CMD" -sS --max-time 8 -o "$TMP/body" -w '%{http_code}' "$@" "$url" 2>/dev/null || true)"
  if [[ "$c" =~ ^[0-9]{3}$ ]]; then CODE="$c"; else CODE="000"; fi
}
run_assert() { # run_assert <row-id> <assert.py args...>
  local id="$1"; shift
  local out rc=0
  out="$(python3 "$TMP/assert.py" "$@" 2>&1)" || rc=$?
  case "$out" in
    ok:*) record "$id" ok "${out#ok: }" ;;
    fail:*) record "$id" fail "${out#fail: }" ;;
    *) record "$id" fail "check crashed (rc=$rc): $(printf '%s' "$out" | tail -n 2 | tr '\n' ' ')" ;;
  esac
}

cat >"$TMP/assert.py" <<'PY'
import hashlib, json, os, re, stat, sys, pwd, time
from pathlib import Path


def finish(ok, msg):
    print(("ok: " if ok else "fail: ") + msg)
    sys.exit(0)


def compact(doc, limit=420):
    s = json.dumps(doc, sort_keys=True, separators=(",", ":"))
    return s if len(s) <= limit else s[: limit - 1] + "…"


def load_json(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def health_hub(path, ver, expected_sha="", expected_channel=""):
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"health is not JSON: {exc}")
    if not isinstance(d, dict):
        finish(False, "health is not a JSON object")
    probs = []
    if d.get("status") not in ("ok", "healthy"):
        probs.append(f"status={d.get('status')!r}")
    if str(d.get("version")) != ver:
        probs.append(f"version={d.get('version')!r} != {ver}")
    if d.get("role") != "hub":
        probs.append(f"role={d.get('role')!r} != 'hub'")
    if d.get("scope") != "hub":
        probs.append(f"scope={d.get('scope')!r} != 'hub'")
    # Release facts when the health body exposes them (exact hub-role shape is pending B-2, so
    # absent fields are tolerated; release-channel is currently supplied on the hub ExecStart).
    for key in ("release_sha", "releaseSha", "sha256"):
        if key in d and expected_sha and str(d[key]).lower() != expected_sha.lower():
            probs.append(f"{key}={str(d[key])[:16]}… != expected release sha {expected_sha[:16]}…")
    for key in ("release_channel", "releaseChannel", "channel"):
        if key in d and expected_channel and str(d[key]) != expected_channel:
            probs.append(f"{key}={d[key]!r} != expected release channel {expected_channel!r}")
    feat = d.get("features")
    if isinstance(feat, dict) and feat.get("control") is False:
        probs.append("features.control=false")
    if probs:
        finish(False, "; ".join(probs) + " | actual: " + compact(d))
    finish(True, f"status=ok version={ver} role=hub scope=hub; actual: {compact(d)}")


def health_local(path, ver):
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"local health is not JSON: {exc}")
    if not isinstance(d, dict):
        finish(False, "local health is not a JSON object")
    probs = []
    if d.get("status") not in ("ok", "healthy"):
        probs.append(f"status={d.get('status')!r}")
    if str(d.get("version")) != ver:
        probs.append(f"version={d.get('version')!r} != {ver}")
    # The hub host's local entry is the same process answering on its loopback device listener:
    # `role: "hub"` with `scope: "local"` is the truthful shape. What must hold here is the local
    # scope and the closed control/MCP doors below; `role=hub, scope=hub` is asserted on the
    # entry's /health (A2) and the origin /health (A4).
    if d.get("scope") == "hub":
        probs.append("local health claims scope=hub")
    if probs:
        finish(False, "; ".join(probs) + " | actual: " + compact(d))
    finish(True, f"local health ok (version={ver}); actual: {compact(d)}")


def session_local(path, device_id):
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"local /session is not JSON: {exc}")
    if not isinstance(d, dict):
        finish(False, "local /session is not a JSON object")
    probs = []
    if d.get("authenticated") is not True:
        probs.append(f"authenticated={d.get('authenticated')!r}")
    if d.get("via") != "local":
        probs.append(f"via={d.get('via')!r} != 'local'")
    if d.get("scope") != "local":
        probs.append(f"scope={d.get('scope')!r} != 'local'")
    if device_id and d.get("device_id") != device_id:
        probs.append(f"device_id={d.get('device_id')!r} != {device_id!r}")
    if probs:
        finish(False, "; ".join(probs) + " | actual: " + compact(d))
    finish(True, f"authenticated=true via=local scope=local; actual: {compact(d)}")


def session_hub(path):
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"/session is not JSON: {exc}")
    if not isinstance(d, dict):
        finish(False, "/session is not a JSON object")
    probs = []
    if d.get("scope") != "hub":
        probs.append(f"scope={d.get('scope')!r} != 'hub'")
    if d.get("authenticated") is not False:
        probs.append(f"unauthenticated /session claims authenticated={d.get('authenticated')!r}")
    if probs:
        finish(False, "; ".join(probs) + " | actual: " + compact(d))
    finish(True, f"scope=hub, unauthenticated; actual: {compact(d)}")


def page_meta(path, ver):
    try:
        raw = Path(path).read_bytes()
        text = raw.decode("utf-8", "replace")
    except Exception as exc:
        finish(False, f"page unreadable: {exc}")
    m = re.search(r'name=["\']console-version["\']\s+content=["\']([^"\']+)["\']', text)
    if not m:
        m = re.search(r'content=["\']([^"\']+)["\']\s+name=["\']console-version["\']', text)
    if not m:
        finish(False, f"page ({len(raw)} bytes) has no console-version meta")
    if m.group(1) != ver:
        finish(False, f"page meta {m.group(1)!r} != {ver}; page bytes={len(raw)}")
    finish(True, f"page meta console-version={ver}; bytes={len(raw)}")


def auth_error(path):
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"POST /auth body is not JSON: {exc}")
    if not isinstance(d, dict):
        finish(False, "POST /auth body is not a JSON object")
    probs = []
    if not d.get("error"):
        probs.append("no typed error field")
    for bad in ("authenticated", "session", "token"):
        if bad in d:
            probs.append(f"looks like a console session response (has {bad!r})")
    if probs:
        finish(False, "; ".join(probs) + " | actual: " + compact(d))
    finish(True, f"typed error, not a console session: {compact(d)}")


def next_check(path, code):
    if code in ("301", "302", "303", "307", "308"):
        finish(True, f"/next -> {code} redirect (entry login-code redirect)")
    if code not in ("400", "404", "405", "410"):
        finish(False, f"/next -> {code} (expected redirect or typed refusal, never a console page)")
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"/next -> {code} but body is not typed JSON: {exc}")
    if not isinstance(d, dict) or not d.get("error"):
        finish(False, f"/next -> {code} without a typed error: {compact(d)}")
    finish(True, f"/next -> {code} typed refusal: {compact(d)}")


def mcp_hub_only(path):
    try:
        d = load_json(path)
    except Exception as exc:
        finish(False, f"local /mcp/all body is not JSON: {exc}")
    if not isinstance(d, dict) or d.get("error") != "hub_only":
        finish(False, f"local /mcp/all is not hub_only: {compact(d)}")
    finish(True, f"403 hub_only: {compact(d)}")


def broker_health(path):
    try:
        raw = Path(path).read_text(encoding="utf-8", errors="replace")
        d = json.loads(raw)
    except Exception as exc:
        finish(False, f"broker /health is not JSON: {exc}")
    if not isinstance(d, dict):
        finish(False, "broker /health is not a JSON object")
    probs = []
    st = d.get("status")
    if st is not None and str(st).lower() not in ("ok", "healthy", "up", "ready"):
        probs.append(f"status={st!r}")
    if d.get("error"):
        probs.append(f"error={d.get('error')!r}")
    if probs:
        finish(False, "; ".join(probs) + " | actual: " + compact(d))
    finish(True, f"broker /health JSON ok (keys: {', '.join(sorted(d)[:12])}); actual: {compact(d)}")


def report_manifest(path):
    doc = load_json(path)
    if not isinstance(doc, dict):
        raise ValueError("report is not a JSON object")
    if isinstance(doc.get("after"), dict):
        return doc["after"].get("files", {}).get("manifest", [])
    return doc.get("files", {}).get("manifest", [])


def report_mesh_present_at_import(path):
    """The import report's `after.workspace.mesh_present` (False = the source had no mesh)."""
    try:
        doc = load_json(path)
    except Exception:
        return None
    after = doc.get("after") if isinstance(doc, dict) else None
    workspace = after.get("workspace") if isinstance(after, dict) else None
    value = workspace.get("mesh_present") if isinstance(workspace, dict) else None
    return value if isinstance(value, bool) else None


def workspace_mesh_delta(path, want):
    """Whether workspace.json is the imported pre-mesh state plus only a valid mesh record.

    `--set-workspace-mesh` rewrites workspace.json through the control store's whole-file JSON
    write, so the only change is the added `mesh` member. The raw bytes of that member (and its
    separating comma) are spliced out without re-serializing anything; the remaining bytes must
    hash and count to the import report's workspace.json manifest entry exactly. The added record
    must also have the public broker/0-2-pin shape (C1 then requires the broker URL and printed
    pin to match). Any other delta fails B2.
    """
    def skip_string(text, i):
        i += 1
        while i < len(text):
            if text[i] == "\\":
                i += 2
            elif text[i] == '"':
                return i + 1
            else:
                i += 1
        raise ValueError("unterminated JSON string")

    def top_level_members(text):
        spans = {}
        i, n = 0, len(text)
        while i < n and text[i].isspace():
            i += 1
        if i >= n or text[i] != "{":
            return spans
        i += 1
        while i < n:
            while i < n and text[i].isspace():
                i += 1
            if i >= n or text[i] == "}":
                break
            if text[i] == ",":
                i += 1
                continue
            key_start = i
            if text[i] != '"':
                return {}
            i = skip_string(text, i)
            key = json.loads(text[key_start:i])
            while i < n and text[i].isspace():
                i += 1
            if i >= n or text[i] != ":":
                return {}
            i += 1
            while i < n and text[i].isspace():
                i += 1
            depth = 0
            while i < n:
                c = text[i]
                if c == '"':
                    i = skip_string(text, i)
                    continue
                if c in "{[":
                    depth += 1
                elif c in "}]":
                    if depth == 0:
                        break
                    depth -= 1
                elif c == "," and depth == 0:
                    break
                i += 1
            spans[key] = (key_start, i)
            if i < n and text[i] == ",":
                i += 1
            elif i < n and text[i] == "}":
                break
            else:
                return {}
        return spans

    try:
        text = Path(path).read_text(encoding="utf-8")
        doc = json.loads(text)
    except Exception:
        return False
    if not isinstance(doc, dict) or not isinstance(doc.get("mesh"), dict):
        return False
    mesh = doc["mesh"]
    broker, pins = mesh.get("broker"), mesh.get("pins")
    if not isinstance(broker, str) or not broker.strip():
        return False
    if not isinstance(pins, list) or len(pins) > 2:
        return False
    if any(not isinstance(pin, str) or not re.fullmatch(r"[0-9a-f]{64}", pin) for pin in pins):
        return False
    spans = top_level_members(text)
    if "mesh" not in spans:
        return False
    key_start, value_end = spans["mesh"]
    start, end = key_start, value_end
    j = key_start - 1
    while j >= 0 and text[j].isspace():
        j -= 1
    if j >= 0 and text[j] == ",":
        start = j
    else:
        k = value_end
        while k < len(text) and text[k].isspace():
            k += 1
        if k < len(text) and text[k] == ",":
            end = k + 1
    pre = (text[:start] + text[end:]).encode("utf-8")
    return hashlib.sha256(pre).hexdigest() == want[0] and len(pre) == want[1]


# Transient control-store entries: never part of the migrated allowlist. `control.lock` is the
# advisory lock (its mode/owner are not store facts, and its file persists after a clean stop);
# `login.code` is C5c-2's hash-only one-time code (<=2 min TTL, spent on use, absent when spent).
TRANSIENT_CONTROL = {"control.lock", "login.code"}
# The control store's atomic writer keeps the previous complete JSON as `<name>.bak` on every
# rewrite. Those companions are not imported state, but a running hub creates them naturally
# (designate already writes devices.json.bak); B2 accepts them beside the manifest files and
# still refuses any other extra name. Modes/owner are checked by B2-control-perms like every
# other control-file.
CONTROL_STATE_NAMES = {
    "workspace.json", "tokens.json", "devices.json", "codes.json", "join-codes.json",
    "connections.json", "peer-revocations.json", "refresh.json",
}
CONTROL_BACKUP_RE = re.compile(r"^(.+)\.bak$")
REFRESH_SCHEMA = "control.refresh.v1"
REFRESH_ROLES = {"member", "operator", "admin"}
REFRESH_KEYS = {"refresh_hash", "principal_id", "workspace", "role", "expires_at_ms", "created_at_ms"}


def refresh_store_check(path):
    """Validate the hub-only C5c-1 control/refresh.json (hash-only rows, schema, 0600).

    A signed-in hub persists this file after the first exchange; it is not a console file and it
    is not in the import manifest. Accept it only with the exact hash-only shape and mode; any
    plaintext/extra field or loose mode fails B2.
    """
    try:
        st = os.lstat(path)
    except OSError as exc:
        return False, f"unreadable: {exc}"
    if not stat.S_ISREG(st.st_mode):
        return False, "not a regular file"
    mode = stat.S_IMODE(st.st_mode)
    if mode != 0o600:
        return False, f"mode {mode:04o} != 0600"
    try:
        doc = json.loads(Path(path).read_text(encoding="utf-8"))
    except Exception as exc:
        return False, f"not valid JSON: {exc}"
    if not isinstance(doc, dict) or set(doc) != {"schema", "rows"}:
        return False, "keys must be exactly schema+rows"
    if doc.get("schema") != REFRESH_SCHEMA:
        return False, f"schema {doc.get('schema')!r} != {REFRESH_SCHEMA!r}"
    rows = doc.get("rows")
    if not isinstance(rows, list) or len(rows) > 256:
        return False, "rows must be a list of at most 256 rows"
    for i, row in enumerate(rows):
        if not isinstance(row, dict) or set(row) != REFRESH_KEYS:
            return False, f"row {i} keys must be exactly {', '.join(sorted(REFRESH_KEYS))}"
        if not isinstance(row.get("refresh_hash"), str) or not re.fullmatch(r"[0-9a-f]{64}", row["refresh_hash"]):
            return False, f"row {i} refresh_hash is not sha256 hex (hash-only rows)"
        for key in ("principal_id", "workspace"):
            if not isinstance(row.get(key), str) or not re.fullmatch(r"[0-9a-f]{32}", row[key]):
                return False, f"row {i} {key} is not 32 lowercase hex"
        if row.get("role") not in REFRESH_ROLES:
            return False, f"row {i} role {row.get('role')!r} is not one of {', '.join(sorted(REFRESH_ROLES))}"
        for key in ("expires_at_ms", "created_at_ms"):
            val = row.get(key)
            if isinstance(val, bool) or not isinstance(val, int) or val < 0:
                return False, f"row {i} {key} must be a non-negative integer"
        if row["expires_at_ms"] <= row["created_at_ms"]:
            return False, f"row {i} expires_at_ms must be after created_at_ms"
    return True, f"{len(rows)} hash-only rows, schema {REFRESH_SCHEMA}, mode 0600"


def control_manifest(control_dir, report):
    try:
        want = report_manifest(report)
    except Exception as exc:
        finish(False, f"cannot read migration report: {exc}")
    if not want:
        finish(False, "migration report has no after.files.manifest")
    want_map = {row["path"]: (row["sha256"], row["bytes"]) for row in want}
    mesh_at_import = report_mesh_present_at_import(report)
    root = Path(control_dir)
    got = {}
    transient = []
    atomic_backups = []
    # Transient control entries are skipped only in their documented regular-file shape; a
    # directory or symlink with one of those names is a STOP, not silently ignored.
    for name in sorted(TRANSIENT_CONTROL):
        cand = root / name
        if cand.exists() or cand.is_symlink():
            if cand.is_symlink() or not cand.is_file():
                finish(False, f"control/{name} must be a regular file when present (transient control entry; not migrated state)")
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = str(p.relative_to(root))
            if rel in TRANSIENT_CONTROL:
                transient.append(rel)
                continue
            backup = CONTROL_BACKUP_RE.match(rel)
            if backup and backup.group(1) in CONTROL_STATE_NAMES and not p.is_symlink():
                atomic_backups.append(rel)
                continue
            data = p.read_bytes()
            got[rel] = (hashlib.sha256(data).hexdigest(), len(data))
    probs = []
    mesh_delta = False
    refresh_note = ""
    # The C5c-1 signed-in store: never in the import manifest; allowed only in its hash-only
    # 0600 shape, and reported by row count (never values).
    refresh_path = root / "refresh.json"
    if "refresh.json" in want_map:
        finish(False, "import manifest lists refresh.json; control/refresh.json is hub-only and is never migrated (migrate-control-state skips it)")
    if refresh_path.exists() or refresh_path.is_symlink():
        ok, detail = refresh_store_check(refresh_path)
        if not ok:
            finish(False, f"control/refresh.json invalid: {detail}")
        got.pop("refresh.json", None)
        refresh_note = f"; control/refresh.json present after sign-in ({detail})"
    else:
        got.pop("refresh.json", None)
    for name in sorted(set(want_map) - set(got)):
        probs.append(f"missing {name}")
    for name in sorted(set(got) - set(want_map)):
        probs.append(f"unexpected {name}")
    for name in sorted(set(got) & set(want_map)):
        if (
            name == "workspace.json"
            and got[name] != want_map[name]
            and mesh_at_import is False
            and workspace_mesh_delta(root / name, want_map[name])
        ):
            # The documented post-import `--set-workspace-mesh` write: only the mesh record was
            # added, and the pre-mesh bytes still match the import manifest exactly.
            mesh_delta = True
            continue
        if got[name][0] != want_map[name][0]:
            probs.append(f"sha mismatch {name}")
        elif got[name][1] != want_map[name][1]:
            probs.append(f"size mismatch {name}")
    if probs:
        finish(False, "; ".join(probs[:8]))
    transient_note = f"; transient skipped: {', '.join(sorted(transient))} (not migrated state)" if transient else ""
    backup_note = f"; atomic-write backups: {', '.join(sorted(atomic_backups))}" if atomic_backups else ""
    if mesh_delta:
        finish(True, f"{len(got)} control files match the import report after-manifest; workspace.json's only delta is the verified post-import mesh record (pre-mesh bytes match){refresh_note}{transient_note}{backup_note}")
    finish(True, f"{len(got)} control files match the import report after-manifest (sha256 + bytes){refresh_note}{transient_note}{backup_note}")


def control_perms(control_dir, owner):
    root = Path(control_dir)
    probs = []
    modes = []
    transient = []
    for p in sorted(root.rglob("*")):
        st = p.lstat()
        rel = str(p.relative_to(root))
        if rel in TRANSIENT_CONTROL:
            if stat.S_ISREG(st.st_mode):
                transient.append(rel)
            else:
                probs.append(f"{rel} must be a regular file when present (transient control entry)")
            continue
        if rel == "refresh.json" and not stat.S_ISREG(st.st_mode):
            probs.append(f"{rel} must be a regular file (hash-only refresh store)")
            continue
        if stat.S_ISDIR(st.st_mode):
            if stat.S_IMODE(st.st_mode) != 0o700:
                probs.append(f"{rel}/ mode {oct(stat.S_IMODE(st.st_mode))}")
            continue
        m = stat.S_IMODE(st.st_mode)
        modes.append(f"{rel}:{m:04o}")
        if rel == "refresh.json":
            if m != 0o600:
                probs.append(f"{rel} mode {m:04o} != 0600 (hash-only refresh store)")
        elif m not in (0o600, 0o640):
            probs.append(f"{rel} mode {m:04o}")
        try:
            uname = pwd.getpwuid(st.st_uid).pw_name
        except KeyError:
            uname = str(st.st_uid)
        if uname != owner:
            probs.append(f"{rel} owner {uname} != {owner}")
    dm = stat.S_IMODE(root.stat().st_mode)
    if dm != 0o700:
        probs.append(f"dir mode {dm:04o} != 0700")
    try:
        dname = pwd.getpwuid(root.stat().st_uid).pw_name
    except KeyError:
        dname = str(root.stat().st_uid)
    if dname != owner:
        probs.append(f"dir owner {dname} != {owner}")
    if probs:
        finish(False, "; ".join(probs[:8]))
    transient_note = f"; transient skipped: {', '.join(sorted(transient))}" if transient else ""
    finish(True, f"dir 0700 owner {owner}; files {', '.join(modes)}{transient_note}")


def role_custody(hub_data, control_dir, role_json):
    hub = Path(hub_data)
    control = Path(control_dir).resolve()
    try:
        role = load_json(role_json)
    except Exception as exc:
        finish(False, f"role.json unreadable: {exc}")
    if not isinstance(role, dict) or role.get("role") != "hub":
        finish(False, f"role.json role={role.get('role') if isinstance(role, dict) else None!r} != 'hub'")
    ctl = role.get("control")
    if not isinstance(ctl, dict):
        finish(False, "role.json has no control object")
    probs = []
    store = ctl.get("store_dir")
    store_path = (hub / store).resolve() if store and not os.path.isabs(store) else Path(store or "").resolve()
    if store_path != control:
        probs.append(f"store_dir {store!r} resolves to {store_path}, not {control}")
    min_epoch = ctl.get("min_epoch")
    if not isinstance(min_epoch, int) or min_epoch < 0:
        probs.append(f"min_epoch={min_epoch!r}")
    try:
        ws = load_json(control / "workspace.json")
        grant_epoch = ws.get("grant_epoch")
    except Exception as exc:
        finish(False, f"cannot read control/workspace.json: {exc}")
    if min_epoch is not None and isinstance(grant_epoch, int) and min_epoch > grant_epoch:
        probs.append(f"min_epoch {min_epoch} > workspace grant_epoch {grant_epoch}")
    files = []
    def outside_control(p, label):
        try:
            rel_to_control = p.relative_to(control)
            probs.append(f"{label} is inside the control store ({rel_to_control})")
        except ValueError:
            pass
    # M4a root anchor: public 64-lowercase-hex key file, named by the role file or left to the
    # compiled build pin. Never a seed; refuse anything that is not the public key shape.
    root_rel = ctl.get("root_public_key_file")
    if root_rel is not None:
        if not isinstance(root_rel, str) or not root_rel.strip():
            probs.append("root_public_key_file must be a non-empty path")
        else:
            rp = (hub / root_rel).resolve() if not os.path.isabs(root_rel) else Path(root_rel).resolve()
            outside_control(rp, f"root_public_key_file {root_rel!r}")
            if not rp.is_file():
                probs.append(f"root_public_key_file {root_rel!r} does not exist")
            else:
                try:
                    rtext = rp.read_text(encoding="utf-8")
                except (OSError, UnicodeDecodeError) as exc:
                    probs.append(f"root_public_key_file {root_rel!r} unreadable: {exc}")
                else:
                    if not re.fullmatch(r"[0-9a-f]{64}\n?", rtext):
                        probs.append(f"root_public_key_file {root_rel!r} is not one 64-lowercase-hex Ed25519 public key")
                    else:
                        files.append(f"root_anchor:{root_rel}")
    cert_epoch = None
    for key in ("subkey_key_file", "subkey_certificate_file"):
        rel = ctl.get(key)
        if not rel:
            probs.append(f"{key} missing")
            continue
        p = (hub / rel).resolve() if not os.path.isabs(rel) else Path(rel).resolve()
        outside_control(p, f"{key} {rel!r}")
        if not p.is_file():
            probs.append(f"{key} {rel!r} does not exist")
            continue
        m = stat.S_IMODE(p.stat().st_mode)
        if m not in (0o600, 0o400):
            probs.append(f"{key} {rel!r} mode {m:04o} (owner-only required)")
        files.append(f"{rel}:{m:04o}")
        if key != "subkey_certificate_file":
            continue
        # M4a epoch certificate: {"epoch","public_key","issued_at_ms","signature"}; the
        # certificate must name the opened workspace epoch and live at most 7 days.
        try:
            cert = load_json(p)
        except Exception as exc:
            probs.append(f"subkey certificate unreadable: {exc}")
            continue
        if not isinstance(cert, dict):
            probs.append("subkey certificate is not a JSON object")
            continue
        c_epoch, c_pub, c_issued, c_sig = (cert.get(k) for k in ("epoch", "public_key", "issued_at_ms", "signature"))
        if isinstance(c_epoch, bool) or not isinstance(c_epoch, int):
            probs.append(f"certificate epoch={c_epoch!r}")
        else:
            cert_epoch = c_epoch
            if isinstance(grant_epoch, int) and c_epoch != grant_epoch:
                probs.append(f"certificate epoch {c_epoch} != workspace grant_epoch {grant_epoch}")
        if not isinstance(c_pub, str) or not re.fullmatch(r"[0-9a-f]{64}", c_pub):
            probs.append("certificate public_key is not 64 lowercase hex")
        if not isinstance(c_sig, str) or not re.fullmatch(r"[0-9a-f]{128}", c_sig):
            probs.append("certificate signature is not 128 lowercase hex")
        if isinstance(c_issued, bool) or not isinstance(c_issued, int):
            probs.append(f"certificate issued_at_ms={c_issued!r}")
        else:
            now_ms = int(time.time() * 1000)
            age_ms = now_ms - c_issued
            max_age_ms = 7 * 24 * 60 * 60 * 1000
            days_left = (max_age_ms - age_ms) / 86400000.0
            if age_ms < -5 * 60 * 1000:
                probs.append(f"certificate issued_at_ms is in the future (age {age_ms} ms)")
            elif age_ms > max_age_ms:
                probs.append(f"certificate age {age_ms} ms exceeds MAX_SUBKEY_CERT_AGE_MS {max_age_ms} (7 days); renew before start")
            else:
                files.append(f"cert_epoch:{cert_epoch}:age_h:{age_ms/3600000.0:.1f}:left_h:{max(days_left,0)*24:.1f}")
    if probs:
        finish(False, "; ".join(probs[:8]))
    finish(True, f"role=hub; store_dir={store}; min_epoch={min_epoch} <= grant_epoch={grant_epoch}; custody {', '.join(files)}")


def root_seed_scan(hub_data):
    root = Path(hub_data)
    bad = []
    seeds = []
    for p in sorted(root.rglob("*")):
        if not p.is_file():
            continue
        rel = str(p.relative_to(root))
        base = p.name.lower()
        if base in ("grant.key", "grant.seed", "root.seed", "root.key", "root_seed", "root-seed"):
            bad.append(rel)
            continue
        if base.endswith(".seed"):
            if re.fullmatch(r"secrets/epoch-[0-9]+\.seed", rel):
                seeds.append(rel)
            else:
                bad.append(rel + " (unexpected seed path)")
            continue
        if base.endswith(".key"):
            if rel in ("identity.key", "mesh/broker.key"):
                pass
            else:
                bad.append(rel + " (unexpected key path)")
            continue
        if base == "operator.token" and rel != "secrets/operator.token" and not re.fullmatch(r"secrets/epoch-[0-9]+\.token", rel):
            bad.append(rel + " (operator token outside secrets/)")
    if bad:
        finish(False, "root/foreign seed material under hub data: " + "; ".join(bad[:8]))
    finish(True, f"no root seed material under {root} (allowed subkey seeds: {', '.join(seeds) if seeds else 'none'}; broker key only under mesh/)")


def session_store_scan(hub_data):
    root = Path(hub_data)
    hits = []
    for p in sorted(root.rglob("*")):
        if p.is_file() and (p.name == "sessions.json" or p.name.startswith("sessions.db")):
            hits.append(str(p.relative_to(root)))
    if hits:
        finish(False, "console sessions store present: " + "; ".join(hits))
    finish(True, "no sessions.json / sessions.db* under hub data (console sessions not migrated; hub entry-sessions.json is the refresh store)")


def unit_scan(systemd_dir, expected_version, expected_release_sha, expected_release_channel):
    d = Path(systemd_dir)
    probs = []
    execs = []
    hub_release = ""
    for unit in ("summrise-hub.service", "summrise-broker.service", "summrise-relay.service"):
        p = d / unit
        if not p.is_file():
            probs.append(f"missing {unit}")
            continue
        text = p.read_text(encoding="utf-8", errors="replace")
        active_text = "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("#"))
        for pat in (r"grant\.seed", r"root\.seed", r"root_seed", r"--grant-key-file", r"--grant-seed-file",
                    r"SUMMRISE_CONSOLE_PAGE_DIR", r"--page-dir", r"--allow-public-bind", r"mesh-stun", r"MESH_STUN"):
            if re.search(pat, active_text):
                probs.append(f"{unit} matches {pat}")
        ex = [l.strip() for l in active_text.splitlines() if l.strip().startswith("ExecStart=")]
        if not ex:
            probs.append(f"{unit} has no ExecStart")
        if unit == "summrise-hub.service":
            if len(ex) != 1:
                probs.append(f"hub unit must have exactly one ExecStart (got {len(ex)})")
            if "__RELEASE_" in active_text or re.search(r"__[A-Z][A-Z0-9_]*__", active_text):
                probs.append("hub unit has unresolved template placeholders (re-run install-hub.sh)")
            line = ex[0] if ex else ""
            facts = []
            for flag, expected in (("--release-version", expected_version),
                                   ("--release-sha", expected_release_sha),
                                   ("--release-channel", expected_release_channel)):
                found = re.findall(re.escape(flag) + r"(?:\s+|=)(\S+)", line)
                if not found:
                    probs.append(f"hub ExecStart lacks {flag} (expected {expected})")
                elif len(found) != 1:
                    probs.append(f"hub ExecStart repeats {flag}: {found!r}")
                elif found[0] != expected:
                    probs.append(f"hub ExecStart {flag} {found[0]!r} != expected {expected!r}")
                facts.append(f"{flag}={','.join(found) or '<none>'}")
            hub_release = " ".join(facts)
        execs.extend(f"{unit}: {l}" for l in ex)
        if any(".seed" in l for l in ex):
            probs.append(f"{unit} ExecStart references a seed")
    if probs:
        finish(False, "; ".join(probs[:8]))
    finish(True, f"unit files contain no secret/root-seed/page-dir/public-bind/STUN flags; hub release facts: {hub_release}; ExecStart: " + " | ".join(execs))


def data_separate(hub_data, mirror_root):
    hub = os.path.abspath(hub_data).rstrip("/")
    mirror = os.path.abspath(mirror_root).rstrip("/")
    if hub == mirror or hub.startswith(mirror + "/"):
        finish(False, f"hub data {hub} is the mirror root {mirror} or inside it")
    if mirror.startswith(hub + "/"):
        finish(False, f"mirror root {mirror} is inside hub data {hub}")
    finish(True, f"hub data {hub} is separate from mirror root {mirror}")


def no_stun_scan(systemd_dir, hub_data):
    hits = []
    r = re.compile(r"mesh[-_]?stun|MESH_STUN", re.IGNORECASE)
    for p in sorted(Path(systemd_dir).glob("summrise-*")):
        if p.is_file() and r.search(p.read_text(encoding="utf-8", errors="replace")):
            hits.append(str(p))
    for p in sorted(Path(hub_data).rglob("*")):
        if p.is_file():
            try:
                if r.search(p.read_text(encoding="utf-8", errors="replace")):
                    hits.append(str(p))
            except OSError:
                pass
    if hits:
        finish(False, "mesh-stun/MESH_STUN configured: " + "; ".join(hits[:8]))
    finish(True, "no mesh-stun/MESH_STUN in systemd units or hub data; 2.1.0 known limit: no STUN/reflector deployed")


def broker_pin_parse(path):
    text = Path(path).read_text(encoding="utf-8", errors="replace")
    m = re.search(r"\b[0-9a-fA-F]{64}\b", text)
    if not m:
        finish(False, "broker --print-pin output has no 64-hex pin")
    finish(True, "pin " + m.group(0).lower())


def mesh_pin_check(workspace_path, pin, broker_url, expected_pin):
    try:
        ws = load_json(workspace_path)
    except Exception as exc:
        finish(False, f"workspace.json unreadable: {exc}")
    mesh = ws.get("mesh") if isinstance(ws, dict) else None
    if not isinstance(mesh, dict):
        finish(False, "workspace.json has no mesh record; set it offline with the hub stopped: "
                      "scripts/deploy/hub-ceremony.sh --set-mesh --broker <broker-url> --pin <pin> "
                      "(broker URL from install-mesh-infra.sh, pin from --print-pin), then restart the hub")
    probs = []
    if mesh.get("broker") != broker_url:
        probs.append(f"mesh.broker={mesh.get('broker')!r} != {broker_url!r}")
    pins = mesh.get("pins")
    if not isinstance(pins, list) or not pins:
        probs.append(f"mesh.pins={pins!r}")
    elif pin.lower() not in [str(x).lower() for x in pins]:
        probs.append(f"printed pin {pin[:16]}… not in mesh.pins ({len(pins)} entries)")
    if expected_pin and pin.lower() != expected_pin.lower():
        probs.append(f"printed pin {pin[:16]}… != expected {expected_pin[:16]}…")
    if probs:
        finish(False, "; ".join(probs) + f" | actual mesh: {compact(mesh)}")
    finish(True, f"mesh.broker={broker_url}; printed pin is in mesh.pins ({len(pins)}); pins public: {', '.join(str(x)[:16] + '…' for x in pins)}")


CMDS = {
    "health-hub": (health_hub, 4), "health-local": (health_local, 2),
    "session-local": (session_local, 2), "session-hub": (session_hub, 1),
    "page-meta": (page_meta, 2), "auth-error": (auth_error, 1), "next-check": (next_check, 2),
    "mcp-hub-only": (mcp_hub_only, 1), "broker-health": (broker_health, 1),
    "control-manifest": (control_manifest, 2), "control-perms": (control_perms, 2),
    "role-custody": (role_custody, 3), "root-seed-scan": (root_seed_scan, 1),
    "session-store-scan": (session_store_scan, 1), "unit-scan": (unit_scan, 4),
    "data-separate": (data_separate, 2), "no-stun-scan": (no_stun_scan, 2),
    "broker-pin-parse": (broker_pin_parse, 1), "mesh-pin-check": (mesh_pin_check, 4),
}
if len(sys.argv) < 2 or sys.argv[1] not in CMDS:
    print("fail: bad assert subcommand", file=sys.stderr)
    sys.exit(2)
fn, argc = CMDS[sys.argv[1]]
if len(sys.argv) != argc + 2:
    print(f"fail: {sys.argv[1]} expects {argc} args", file=sys.stderr)
    sys.exit(2)
try:
    fn(*sys.argv[2:])
except SystemExit:
    raise
except Exception as exc:
    print(f"fail: {sys.argv[1]} crashed: {exc}")
PY

# --- A1 unit states -----------------------------------------------------------
unit_state() { # unit_state <unit> <active|enabled>
  local unit="$1" field="$2"
  if [[ "$FIXTURE" -eq 1 ]]; then
    awk -v u="$unit" -v f="$field" '$1==u { if (f=="active") print $2; else if (f=="enabled") print $3 }' "$UNITS_FILE" | head -n 1
  elif [[ "$field" == "active" ]]; then
    "$SYSTEMCTL_CMD" is-active "$unit" 2>/dev/null | head -n 1 || true
  else
    "$SYSTEMCTL_CMD" is-enabled "$unit" 2>/dev/null | head -n 1 || true
  fi
}
hub_active="$(unit_state summrise-hub active)"; hub_enabled="$(unit_state summrise-hub enabled)"
[[ "$hub_active" == "active" ]] && record "A1-unit-hub-active" ok "systemctl is-active summrise-hub -> active" || record "A1-unit-hub-active" fail "summrise-hub active state is '${hub_active:-unknown}' (expected active)"
[[ "$hub_enabled" == "enabled" ]] && record "A1-unit-hub-enabled" ok "systemctl is-enabled summrise-hub -> enabled" || record "A1-unit-hub-enabled" fail "summrise-hub enabled state is '${hub_enabled:-unknown}' (expected enabled)"

# --- A2 loopback entry health -------------------------------------------------
fetch "$LOOPBACK_ENTRY/health" -H "Host: $HOST_HEADER"
if [[ "$CODE" != "200" ]]; then record "A2-health-loopback" fail "loopback /health with Host: $HOST_HEADER -> $CODE (expected 200)"
else cp "$TMP/body" "$TMP/health-loopback.json"; run_assert "A2-health-loopback" health-hub "$TMP/health-loopback.json" "$EXPECTED_VERSION" "$EXPECTED_RELEASE_SHA" "$EXPECTED_RELEASE_CHANNEL"; fi

# --- A3 local entry -----------------------------------------------------------
# The local entry's session is the hub listener's own device row; --device-id names the fleet
# node target used by /mcp/<id> and the token proof. Read the hub row from the opened control
# store (fixture stores without a workspace row keep the old --device-id fallback).
LOCAL_DEVICE_ID="$DEVICE_ID"
if [[ -f "$CONTROL_DIR/workspace.json" ]]; then
  hub_row="$(python3 -c 'import json,sys
try:
    row = json.load(open(sys.argv[1])).get("hub")
    print(row if isinstance(row, str) else "")
except Exception:
    print("")' "$CONTROL_DIR/workspace.json" 2>/dev/null || true)"
  [[ -n "$hub_row" ]] && LOCAL_DEVICE_ID="$hub_row"
fi

fetch "$LOCAL_ENTRY/api/health"
if [[ "$CODE" != "200" ]]; then record "A3-local-health" fail "local /api/health -> $CODE (expected 200)"
else cp "$TMP/body" "$TMP/local-health.json"; run_assert "A3-local-health" health-local "$TMP/local-health.json" "$EXPECTED_VERSION"; fi

fetch "$LOCAL_ENTRY/"
if [[ "$CODE" != "200" ]]; then record "A3-local-page" fail "local / -> $CODE (expected 200)"
else cp "$TMP/body" "$TMP/local-page.html"; run_assert "A3-local-page" page-meta "$TMP/local-page.html" "$EXPECTED_VERSION"; fi

fetch "$LOCAL_ENTRY/session"
if [[ "$CODE" != "200" ]]; then record "A3-local-session" fail "local /session -> $CODE (expected 200)"
else cp "$TMP/body" "$TMP/local-session.json"; run_assert "A3-local-session" session-local "$TMP/local-session.json" "$LOCAL_DEVICE_ID"; fi

local_ctrl=""; local_ctrl_bad=0
for p in /fleet /tokens /workspace /members; do
  fetch "$LOCAL_ENTRY$p"; local_ctrl="$local_ctrl $p=$CODE"
  if [[ "$CODE" != "403" && "$CODE" != "404" ]]; then local_ctrl_bad=1; fi
done
if [[ "$local_ctrl_bad" -eq 0 ]]; then record "A3-local-control-closed" ok "local control rows closed:$local_ctrl (403/404)"
else record "A3-local-control-closed" fail "local control rows not closed:$local_ctrl (expected 403/404)"; fi

fetch "$LOCAL_ENTRY/mcp/all"
if [[ "$CODE" == "403" ]]; then run_assert "A3-local-mcp-all" mcp-hub-only "$TMP/body"
elif [[ "$CODE" == "404" ]]; then record "A3-local-mcp-all" ok "local /mcp/all -> 404 (the aggregate door is not mounted on the local entry; hub-only)"
else record "A3-local-mcp-all" fail "local /mcp/all -> $CODE (expected 404 closed, or 403 hub_only)"; fi

fetch "$LOCAL_ENTRY/" -H "Host: $HOST_HEADER"
if [[ "$CODE" == "421" ]]; then record "A3-local-host-gate" ok "local entry with Host: $HOST_HEADER -> 421 (origin host refused on the local entry)"
else record "A3-local-host-gate" fail "local entry with Host: $HOST_HEADER -> $CODE (expected 421)"; fi

# --- A4 origin health + page --------------------------------------------------
fetch "$ORIGIN/health"
if [[ "$CODE" != "200" ]]; then record "A4-origin-health" fail "origin /health -> $CODE (expected 200)"
else cp "$TMP/body" "$TMP/origin-health.json"; run_assert "A4-origin-health" health-hub "$TMP/origin-health.json" "$EXPECTED_VERSION" "$EXPECTED_RELEASE_SHA" "$EXPECTED_RELEASE_CHANNEL"; fi

fetch "$ORIGIN/"
if [[ "$CODE" != "200" ]]; then record "A4-origin-page" fail "origin / -> $CODE (expected 200)"
else cp "$TMP/body" "$TMP/origin-page.html"; run_assert "A4-origin-page" page-meta "$TMP/origin-page.html" "$EXPECTED_VERSION"; fi

# --- A10 route ownership ------------------------------------------------------
fetch "$ORIGIN/session"
if [[ "$CODE" != "200" ]]; then record "A10-origin-session" fail "origin /session -> $CODE (expected 200 hub scope)"
else cp "$TMP/body" "$TMP/origin-session.json"; run_assert "A10-origin-session" session-hub "$TMP/origin-session.json"; fi

route_check() { # route_check <row> <path> [expected codes...]
  local row="$1" path="$2"; shift 2
  fetch "$ORIGIN$path"
  printf '%s %s\n' "$path" "$CODE" >>"$ROUTES"
  local c
  for c in "$@"; do [[ "$CODE" == "$c" ]] && { record "$row" ok "$path -> $CODE (retired/closed)"; return; }; done
  record "$row" fail "$path -> $CODE (expected $*)"
}
fetch "$ORIGIN/installer"
printf '%s %s\n' "/installer" "$CODE" >>"$ROUTES"
fetch "$ORIGIN/installer/latest.json"
printf '%s %s\n' "/installer/latest.json" "$CODE" >>"$ROUTES"
if [[ "$CODE" == "404" || "$CODE" == "410" ]]; then record "A10-route-installer" ok "/installer, /installer/latest.json -> 404/410 (retired)"
else record "A10-route-installer" fail "/installer/latest.json -> $CODE (expected 404/410)"; fi
route_check "A10-route-ops" "/ops/health" 404 410
route_check "A10-route-peer-resolve" "/peer/resolve" 404 410
route_check "A10-route-channel" "/devices/x/channel" 404 410

ctrl_codes=""; ctrl_bad=0
for p in /fleet /tokens /workspace /members; do
  fetch "$ORIGIN$p"; ctrl_codes="$ctrl_codes $p=$CODE"; printf '%s %s\n' "$p" "$CODE" >>"$ROUTES"
  [[ "$CODE" == "401" ]] || ctrl_bad=1
done
if [[ "$ctrl_bad" -eq 0 ]]; then record "A10-control-rows-unauth" ok "origin control rows require an operator session:$ctrl_codes (401, not 404)"
else record "A10-control-rows-unauth" fail "origin control rows unauth:$ctrl_codes (expected 401 on all)"; fi

fetch "$ORIGIN/auth" -X POST -H 'content-type: application/json' --data '{}'
printf '%s %s\n' "/auth POST" "$CODE" >>"$ROUTES"
if [[ "$CODE" == "200" || "$CODE" == "000" ]]; then record "A10-auth-post" fail "POST /auth -> $CODE (expected typed exchange error, not success)"
else run_assert "A10-auth-post" auth-error "$TMP/body"; fi

fetch "$ORIGIN/next"
printf '%s %s\n' "/next" "$CODE" >>"$ROUTES"
run_assert "A10-next" next-check "$TMP/body" "$CODE"

fetch "$ORIGIN/mcp/$DEVICE_ID" -X POST -H 'content-type: application/json' --data '{}'
printf '%s %s\n' "/mcp/$DEVICE_ID POST" "$CODE" >>"$ROUTES"
if [[ "$CODE" == "401" || "$CODE" == "403" ]]; then record "A10-mcp-unauth" ok "unauthenticated POST /mcp/$DEVICE_ID -> $CODE"
else record "A10-mcp-unauth" fail "unauthenticated POST /mcp/$DEVICE_ID -> $CODE (expected 401/403, never data)"; fi

fetch "$LOOPBACK_ENTRY/session" -H "Host: $HOST_HEADER"
if [[ "$CODE" != "200" ]]; then record "A10-loopback-session" fail "loopback /session with Host -> $CODE (expected 200 hub scope)"
else run_assert "A10-loopback-session" session-hub "$TMP/body"; fi

# --- A11 journal / unit / data-dir separation ---------------------------------
JOURNAL_TMP="$TMP/journal.txt"
if [[ "$FIXTURE" -eq 1 ]]; then
  cp "$JOURNAL_FILE" "$JOURNAL_TMP"
else
  if ! "$JOURNALCTL_CMD" -u summrise-hub -n 200 --no-pager -o cat >"$JOURNAL_TMP" 2>"$TMP/journal.err"; then
    record "A11-journal" fail "journalctl -u summrise-hub failed: $(head -n 1 "$TMP/journal.err")"
    JOURNAL_TMP=""
  fi
fi
if [[ -n "$JOURNAL_TMP" && -f "$JOURNAL_TMP" ]]; then
  seed_hits="$(grep -Eic 'grant\.seed|root\.seed|root_seed|--grant-key-file|grant-key-file|GRANT_KEY_FILE' "$JOURNAL_TMP" || true)"
  panic_hits="$(grep -Eic 'panicked|panic:|FATAL' "$JOURNAL_TMP" || true)"
  err_hits="$(grep -Eic '(^|[[ :])ERROR([ :]|$)' "$JOURNAL_TMP" || true)"
  page_hits="$(grep -Eic 'SUMMRISE_CONSOLE_PAGE_DIR|--page-dir' "$JOURNAL_TMP" || true)"
  jlines="$(wc -l <"$JOURNAL_TMP" | tr -d ' ')"
  jprobs=""
  [[ "${seed_hits:-0}" -eq 0 ]] || jprobs="$jprobs root-seed-patterns=$seed_hits"
  [[ "${panic_hits:-0}" -eq 0 ]] || jprobs="$jprobs panic/fatal=$panic_hits"
  [[ "${page_hits:-0}" -eq 0 ]] || jprobs="$jprobs page-dir=$page_hits"
  [[ "${err_hits:-0}" -le "$MAX_JOURNAL_ERRORS" ]] || jprobs="$jprobs ERROR-lines=$err_hits>$MAX_JOURNAL_ERRORS"
  {
    echo "journal lines: $jlines"
    echo "root/seed load pattern hits: ${seed_hits:-0}"
    echo "panic/FATAL hits: ${panic_hits:-0}"
    echo "ERROR lines: ${err_hits:-0} (limit $MAX_JOURNAL_ERRORS)"
    echo "page-dir override hits: ${page_hits:-0}"
    echo "redaction: counts only; raw journal lines are not included in evidence"
  } >"$TMP/journal-scan.txt"
  if [[ -z "$jprobs" ]]; then record "A11-journal" ok "$jlines lines: no root-seed load pattern, no panic/FATAL, $err_hits ERROR line(s) <= $MAX_JOURNAL_ERRORS, no page-dir override (counts only)"
  else record "A11-journal" fail "journal scan:$jprobs (counts only; inspect journalctl directly)"; fi
fi
run_assert "A11-unit-scan" unit-scan "$SYSTEMD_DIR" "$EXPECTED_VERSION" "$EXPECTED_RELEASE_SHA" "$EXPECTED_RELEASE_CHANNEL"
run_assert "A11-data-separate" data-separate "$HUB_DATA" "$MIRROR_ROOT"

# --- B1 inventory == import ---------------------------------------------------
cmp_rc=0
python3 "$SCRIPT_DIR/migrate-control-state.py" compare --before "$INVENTORY_REPORT" --after "$MIGRATION_REPORT" >"$TMP/compare.txt" 2>&1 || cmp_rc=$?
if [[ "$cmp_rc" -eq 0 ]]; then record "B1-inventory-equals-import" ok "migrate compare: inventory report == import report (counts/fields/mesh/grant_epoch)"
else record "B1-inventory-equals-import" fail "migrate compare failed (rc=$cmp_rc): $(tail -n 2 "$TMP/compare.txt" | tr '\n' ' ')"; fi

# --- B2 control dir files/perms/custody ---------------------------------------
run_assert "B2-control-hashes" control-manifest "$CONTROL_DIR" "$MIGRATION_REPORT"
run_assert "B2-control-perms" control-perms "$CONTROL_DIR" "$EXPECTED_OWNER"
run_assert "B2-role-custody" role-custody "$HUB_DATA" "$CONTROL_DIR" "$ROLE_JSON"
run_assert "B6-no-root-seed" root-seed-scan "$HUB_DATA"
run_assert "B8-no-sessions" session-store-scan "$HUB_DATA"

# --- B3 existing token call ---------------------------------------------------
proof_rc=0
python3 "$SCRIPT_DIR/hub-token-proof.py" --origin "$ORIGIN" --token-file "$TOKEN_FILE" \
  --device-id "$DEVICE_ID" --host-header "$HOST_HEADER" --out "$TMP/token-proof.json" >"$TMP/token-proof.log" 2>&1 || proof_rc=$?
if [[ "$proof_rc" -eq 0 ]]; then
  cp "$TMP/token-proof.json" "$TMP/token-proof.evidence.json"
  record "B3-token-call" ok "existing token accepted by origin /mcp/$DEVICE_ID (HTTP 200 JSON-RPC result; token never printed)"
else
  record "B3-token-call" fail "token proof failed (rc=$proof_rc): $(tail -n 2 "$TMP/token-proof.log" | tr '\n' ' ')"
fi

# --- C1 broker pin / workspace mesh record ------------------------------------
pin_rc=0
bash -c "$BROKER_PRINT_PIN_CMD" >"$TMP/broker-pin.txt" 2>"$TMP/broker-pin.err" || pin_rc=$?
if [[ "$pin_rc" -ne 0 ]]; then
  record "C1-print-pin" fail "broker --print-pin failed (rc=$pin_rc): $(head -n 1 "$TMP/broker-pin.err")"
else
  run_assert "C1-print-pin" broker-pin-parse "$TMP/broker-pin.txt"
  PIN="$(grep -Eo '[0-9a-fA-F]{64}' "$TMP/broker-pin.txt" | head -n 1 | tr 'A-F' 'a-f' || true)"
  if [[ -n "$PIN" ]]; then run_assert "C1-workspace-mesh" mesh-pin-check "$CONTROL_DIR/workspace.json" "$PIN" "$BROKER_URL" "$EXPECTED_PIN"
  else record "C1-workspace-mesh" fail "no pin parsed from broker --print-pin output"; fi
fi

# --- C2 mesh units / binds / broker TLS health --------------------------------
mesh_units_ok=1; mesh_units_detail=""
for u in summrise-broker summrise-relay; do
  a="$(unit_state "$u" active)"; e="$(unit_state "$u" enabled)"
  mesh_units_detail="$mesh_units_detail $u(active=$a,enabled=$e)"
  [[ "$a" == "active" && "$e" == "enabled" ]] || mesh_units_ok=0
done
if [[ "$mesh_units_ok" -eq 1 ]]; then record "C2-mesh-units" ok "mesh units:$mesh_units_detail"
else record "C2-mesh-units" fail "mesh units not active+enabled:$mesh_units_detail"; fi

if [[ "$FIXTURE" -eq 1 ]]; then SS_IN="$SS_FILE"; else SS_IN="$TMP/ss.txt"; ss -ltnp >"$SS_IN" 2>/dev/null || die "ss -ltnp failed"; fi
listen_addrs() {
  awk -v p=":$2" '
    /^LISTEN/ { state=1; local=$4 }
    /^tcp[[:space:]]+LISTEN/ { state=1; local=$5 }
    state==1 { if (length(local) >= length(p) && substr(local, length(local)-length(p)+1) == p) print local; state=0 }
  ' "$1"
}
binds_ok=1; binds_detail=""
for port in "$BROKER_PORT" "$RELAY_PORT"; do
  addrs="$(listen_addrs "$SS_IN" "$port" | sort -u | tr '\n' ' ' | sed 's/ $//')"
  binds_detail="$binds_detail :$port=[${addrs:-none}]"
  [[ "$addrs" == "$TAILNET_IP:$port" ]] || binds_ok=0
done
if [[ "$binds_ok" -eq 1 ]]; then record "C2-mesh-binds" ok "broker/relay bound only on the tailnet IP:$binds_detail"
else record "C2-mesh-binds" fail "broker/relay binds:$binds_detail (expected only $TAILNET_IP:$BROKER_PORT and $TAILNET_IP:$RELAY_PORT)"; fi

fetch "$BROKER_HEALTH_URL" -k
if [[ "$CODE" != "200" ]]; then record "C2-broker-health" fail "broker TLS /health -> $CODE (expected 200 JSON; URL $BROKER_HEALTH_URL)"
else cp "$TMP/body" "$TMP/broker-health.json"; run_assert "C2-broker-health" broker-health "$TMP/broker-health.json"; fi

# --- C5 STUN ------------------------------------------------------------------
run_assert "C5-no-stun" no-stun-scan "$SYSTEMD_DIR" "$HUB_DATA"

# --- evidence + summary -------------------------------------------------------
MODE_LABEL="deployment"; [[ "$FIXTURE" -eq 1 ]] && MODE_LABEL="fixture"
if [[ -n "$EVIDENCE_DIR" ]]; then
  mkdir -p "$EVIDENCE_DIR"; chmod 0700 "$EVIDENCE_DIR" 2>/dev/null || true
  TS="$(date -u +%Y%m%dT%H%M%SZ)"
  cp "$ROWS" "$EVIDENCE_DIR/acceptance-$TS.tsv"
  for f in health-loopback.json local-health.json local-session.json origin-health.json origin-session.json broker-health.json; do
    [[ -f "$TMP/$f" ]] && cp "$TMP/$f" "$EVIDENCE_DIR/$f"
  done
  for f in local-page.html origin-page.html routes.txt journal-scan.txt compare.txt; do
    [[ -f "$TMP/$f" ]] && cp "$TMP/$f" "$EVIDENCE_DIR/$f"
  done
  [[ -f "$TMP/token-proof.evidence.json" ]] && cp "$TMP/token-proof.evidence.json" "$EVIDENCE_DIR/token-proof.json"
  [[ -f "$TMP/journal-scan.txt" ]] && cp "$TMP/journal-scan.txt" "$EVIDENCE_DIR/journal-scan.txt"
  {
    echo "control files (mode owner bytes sha256 name):"
    (cd "$CONTROL_DIR" && for f in *; do [ -f "$f" ] && printf '%s %s %s\n' "$(stat -c '%a %U %s' "$f")" "$(sha256sum "$f" | awk '{print $1}')" "$f"; done)
  } >"$EVIDENCE_DIR/control-files-$TS.txt" 2>/dev/null || true
  python3 - "$ROWS" "$EVIDENCE_DIR/acceptance-$TS.json" "$MODE_LABEL" "$TS" "$EXPECTED_VERSION" "$EXPECTED_RELEASE_SHA" "$EXPECTED_RELEASE_CHANNEL" <<'PY'
import json, sys, datetime
rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    parts = line.rstrip("\n").split("\t")
    if len(parts) >= 2:
        rows.append({"id": parts[0], "status": parts[1], "detail": parts[2] if len(parts) > 2 else ""})
doc = {"schema": 1, "tool": "hub-acceptance", "mode": sys.argv[3], "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
       "rows": rows, "failed": any(r["status"] == "fail" for r in rows),
       "fixture_skips": [r["id"] for r in rows if r["status"] == "skip"],
       "expected": {"version": sys.argv[5], "release_sha256": sys.argv[6], "release_channel": sys.argv[7]}}
open(sys.argv[2], "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
  chmod 0600 "$EVIDENCE_DIR"/* 2>/dev/null || true
  printf 'hub-acceptance: evidence %s/acceptance-%s.{json,tsv}\n' "$EVIDENCE_DIR" "$TS"
fi
if [[ "$FAILED" -ne 0 ]]; then
  printf 'hub-acceptance: ACCEPTANCE_FAIL (mode=%s); see FAIL rows above\n' "$MODE_LABEL" >&2
  exit 1
fi
if [[ "$MODE_LABEL" == "fixture" ]]; then
  printf 'hub-acceptance: FIXTURE_OK (mode=fixture; never acceptance evidence)\n'
else
  printf 'hub-acceptance: ACCEPTANCE_OK (mode=deployment)\n'
fi
