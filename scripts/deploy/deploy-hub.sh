#!/usr/bin/env bash
# Upgrade or roll back the signed hub binary under systemd, with a health-checked rollback.
#
#   scripts/deploy/deploy-hub.sh --check-only [options]
#   scripts/deploy/deploy-hub.sh --deploy --binary FILE --sha256 HEX --version X.Y.Z [--sidecar ... --release-public-key ...]
#   scripts/deploy/deploy-hub.sh --rollback --previous [--version X.Y.Z]
#   scripts/deploy/deploy-hub.sh --rollback --to /opt/summrise-hub/summrise-device.bak-2.1.0 --version 2.1.0
#
# What it does: verifies the candidate's sha256 (and optional signed sidecar through
# `summrise-release verify-artifact`), keeps the current binary as
# `summrise-device.bak-<prev-version>`, updates the installed unit's release facts
# (`--release-version`, `--release-sha`, `--release-channel`; backup
# `summrise-hub.service.bak-<prev-version>`), atomically installs the new bytes, reloads/restarts the
# unit, and polls the loopback hub health endpoint with `Host: <allowed host>` until `status=ok`,
# the expected `version`, `role=hub` and `scope=hub`. On a failed poll it restores the previous
# binary and unit, reloads/restarts and re-polls (auto-rollback), records the outcome and exits
# non-zero. Rollback restores the target version's binary and unit (recording the current unit as
# `summrise-hub.service.rollback-<version>`).
#
# What it does NOT do: migrate or edit the control store, edit nginx, touch custody/operator-token
# files, run the epoch ceremony, or install a first-time binary (use install-hub.sh). No secret is
# read or printed. `--check-only` is read-only.
#
# Exit codes: 0 success/healthy, 1 failure (including a completed auto-rollback), 2 usage or a
# rollback that also failed, 75 not applicable/refused before changes (no changes made), 76 deployment
# refused because the service could not be restarted / health state is contradictory.
# In practice: refusals before a change exit 1; read the message and evidence.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/hub-unit.sh
. "$SCRIPT_DIR/lib/hub-unit.sh"

MODE="" # check | deploy | rollback
BINARY="" SHA256="" VERSION="" SIDECAR="" RELEASE_PUBLIC_KEY="" CHANNEL="canary" RELEASE_CMD="summrise-release"
INSTALL_DIR="/opt/summrise-hub" BINARY_NAME="summrise-device" DATA_DIR="/var/lib/summrise-hub"
UNIT_DIR="/etc/systemd/system"
SERVICE="summrise-hub" HEALTH_URL="http://127.0.0.1:7736/health" HOST_HEADER="console.saisi.online"
POLL_SECONDS=30 POLL_INTERVAL=1 CHECK_TIMEOUT=5 CURL_CMD="curl" SYSTEMCTL_CMD="${SYSTEMCTL_CMD:-systemctl}"
EVIDENCE_DIR="" STATE_FILE="" TO_PATH="" USE_PREVIOUS=0
AUTO_ROLLBACK=1 FORCE=0 ALLOW_UNPRIVILEGED=0

die() { printf 'deploy-hub: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'deploy-hub: %s\n' "$*" >&2; exit 2; }
usage() {
  sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
}
is_hex64() { [[ "$1" =~ ^[0-9a-fA-F]{64}$ ]]; }
is_version() { [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; }
sha_of() { sha256sum "$1" | awk '{print $1}'; }
ts_utc() { date -u +%Y%m%dT%H%M%SZ; }

while [ $# -gt 0 ]; do
  case "$1" in
    --check-only) MODE="check" ;;
    --deploy) MODE="deploy" ;;
    --rollback) MODE="rollback" ;;
    --binary) [ $# -ge 2 ] || usage_err "--binary needs a path"; BINARY="$2"; shift ;;
    --sha256) [ $# -ge 2 ] || usage_err "--sha256 needs hex"; SHA256="$2"; shift ;;
    --version) [ $# -ge 2 ] || usage_err "--version needs X.Y.Z"; VERSION="$2"; shift ;;
    --sidecar) [ $# -ge 2 ] || usage_err "--sidecar needs a path"; SIDECAR="$2"; shift ;;
    --release-public-key) [ $# -ge 2 ] || usage_err "--release-public-key needs 64-hex"; RELEASE_PUBLIC_KEY="$2"; shift ;;
    --channel) [ $# -ge 2 ] || usage_err "--channel needs canary|stable"; CHANNEL="$2"; shift ;;
    --release-cmd) [ $# -ge 2 ] || usage_err "--release-cmd needs a command"; RELEASE_CMD="$2"; shift ;;
    --install-dir) [ $# -ge 2 ] || usage_err "--install-dir needs a path"; INSTALL_DIR="$2"; shift ;;
    --binary-name) [ $# -ge 2 ] || usage_err "--binary-name needs a name"; BINARY_NAME="$2"; shift ;;
    --data-dir) [ $# -ge 2 ] || usage_err "--data-dir needs a path"; DATA_DIR="$2"; shift ;;
    --unit-dir) [ $# -ge 2 ] || usage_err "--unit-dir needs a path"; UNIT_DIR="$2"; shift ;;
    --service) [ $# -ge 2 ] || usage_err "--service needs a unit name"; SERVICE="$2"; shift ;;
    --health-url) [ $# -ge 2 ] || usage_err "--health-url needs a URL"; HEALTH_URL="$2"; shift ;;
    --host-header) [ $# -ge 2 ] || usage_err "--host-header needs a host"; HOST_HEADER="$2"; shift ;;
    --poll-seconds) [ $# -ge 2 ] || usage_err "--poll-seconds needs a number"; POLL_SECONDS="$2"; shift ;;
    --poll-interval) [ $# -ge 2 ] || usage_err "--poll-interval needs a number"; POLL_INTERVAL="$2"; shift ;;
    --check-timeout) [ $# -ge 2 ] || usage_err "--check-timeout needs a number"; CHECK_TIMEOUT="$2"; shift ;;
    --curl-cmd) [ $# -ge 2 ] || usage_err "--curl-cmd needs a command"; CURL_CMD="$2"; shift ;;
    --systemctl-cmd) [ $# -ge 2 ] || usage_err "--systemctl-cmd needs a command"; SYSTEMCTL_CMD="$2"; shift ;;
    --evidence-dir) [ $# -ge 2 ] || usage_err "--evidence-dir needs a path"; EVIDENCE_DIR="$2"; shift ;;
    --state-file) [ $# -ge 2 ] || usage_err "--state-file needs a path"; STATE_FILE="$2"; shift ;;
    --to) [ $# -ge 2 ] || usage_err "--to needs a backup path"; TO_PATH="$2"; shift ;;
    --previous) USE_PREVIOUS=1 ;;
    --no-auto-rollback) AUTO_ROLLBACK=0 ;;
    --force) FORCE=1 ;;
    --allow-unprivileged) ALLOW_UNPRIVILEGED=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

[[ -n "$MODE" ]] || usage_err "one of --check-only, --deploy, --rollback is required"
[[ "$POLL_SECONDS" =~ ^[0-9]+$ ]] || usage_err "--poll-seconds must be an integer"
[[ "$POLL_INTERVAL" =~ ^[0-9]+$ ]] || usage_err "--poll-interval must be an integer"
[[ "$CHECK_TIMEOUT" =~ ^[0-9]+$ ]] || usage_err "--check-timeout must be an integer"
[[ "$HOST_HEADER" =~ ^[a-z0-9.-]+$ ]] || usage_err "--host-header must be a hostname"
[[ "$CHANNEL" == "canary" || "$CHANNEL" == "stable" ]] || usage_err "--channel must be canary or stable"

TARGET="$INSTALL_DIR/$BINARY_NAME"
if [[ -z "$STATE_FILE" ]]; then STATE_FILE="$INSTALL_DIR/.deploy-state.json"; fi
if [[ -z "$EVIDENCE_DIR" && -d "$DATA_DIR/evidence" ]]; then EVIDENCE_DIR="$DATA_DIR/evidence"; fi
UNIT_NAME="${SERVICE%.service}"
UNIT_PATH="$UNIT_DIR/$UNIT_NAME.service"
RUN_TS="$(ts_utc)"

# --- helpers -----------------------------------------------------------------
# health_probe sets HEALTH_LAST to "version|role|scope|status" and returns 0 only on HTTP 200 + JSON.
HEALTH_LAST=""
health_probe() {
  local body parsed
  body="$("$CURL_CMD" -fsS --max-time "$CHECK_TIMEOUT" -H "Host: $HOST_HEADER" "$HEALTH_URL" 2>/dev/null)" || return 1
  parsed="$(printf '%s' "$body" | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(1)
if not isinstance(d, dict):
    sys.exit(1)
print("|".join(str(d.get(k, "")) for k in ("version", "role", "scope", "status")))
' 2>/dev/null)" || return 1
  HEALTH_LAST="$parsed"
  local hv hr hs hst
  IFS='|' read -r hv hr hs hst <<<"$parsed"
  [[ "$hst" == "ok" && "$hr" == "hub" && "$hs" == "hub" ]]
}

# health_matches <version>: polls until health answers status=ok/role=hub/scope=hub/version=<version>.
health_matches() {
  local want="$1" deadline=$(( $(date +%s) + POLL_SECONDS )) hv hr hs hst
  while :; do
    if health_probe; then
      IFS='|' read -r hv hr hs hst <<<"$HEALTH_LAST"
      if [[ "$hv" == "$want" ]]; then return 0; fi
      LAST_HEALTH="$HEALTH_LAST"
    fi
    if (( $(date +%s) >= deadline )); then return 1; fi
    sleep "$POLL_INTERVAL"
  done
}

state_get() { # state_get <dot.path> -> value or empty
  [[ -f "$STATE_FILE" ]] || return 0
  python3 - "$STATE_FILE" "$1" <<'PY' 2>/dev/null || true
import json, sys
try:
    doc = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    sys.exit(0)
cur = doc
for part in sys.argv[2].split("."):
    if not isinstance(cur, dict) or part not in cur:
        cur = None
        break
    cur = cur[part]
if cur is not None:
    print(cur)
PY
}

write_state() { # write_state <version> <sha> <previous_json_or_empty>
  local version="$1" sha="$2" previous="$3" tmp="$STATE_FILE.tmp.$$"
  mkdir -p "$(dirname "$STATE_FILE")"
  python3 - "$tmp" "$version" "$sha" "$TARGET" "$previous" "$RUN_TS" <<'PY'
import json, sys, datetime
out, version, sha, target, previous, ts = sys.argv[1:7]
doc = {"binary": target, "version": version, "sha256": sha,
       "installed_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
       "updated_by": "deploy-hub.sh"}
if previous:
    doc["previous"] = json.loads(previous)
open(out, "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
  chmod 0644 "$tmp"
  mv -f "$tmp" "$STATE_FILE"
}

write_evidence() { # write_evidence <action> <exit_code> <json-extra-file-or-empty>
  [[ -n "$EVIDENCE_DIR" ]] || return 0
  mkdir -p "$EVIDENCE_DIR"
  local out="$EVIDENCE_DIR/deploy-$RUN_TS-$1.json" extra=""
  if [[ -n "${3:-}" && -f "$3" ]]; then extra="$(cat "$3")"; fi
  python3 - "$out" "$1" "$2" "$extra" <<'PY'
import json, sys, datetime
out, action, code, extra = sys.argv[1:5]
doc = {"action": action, "exit_code": int(code), "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
       "tool": "deploy-hub.sh"}
if extra:
    try:
        doc.update(json.loads(extra))
    except Exception:
        doc["extra_raw"] = extra
open(out, "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
  chmod 0600 "$out"
  echo "deploy-hub: evidence $out"
}

verify_sidecar() {
  [[ -n "$SIDECAR" ]] || return 0
  [[ -n "$RELEASE_PUBLIC_KEY" ]] || die "--sidecar requires --release-public-key (64-hex)"
  is_hex64 "$RELEASE_PUBLIC_KEY" || die "--release-public-key must be 64 hex"
  [[ "$CHANNEL" == "canary" || "$CHANNEL" == "stable" ]] || die "--channel must be canary or stable"
  local cmd="$RELEASE_CMD"
  if [[ "$cmd" == */* ]]; then [[ -x "$cmd" ]] || die "release verifier '$cmd' is not executable"; else command -v "$cmd" >/dev/null 2>&1 || die "release verifier '$cmd' not found on PATH (pass --release-cmd PATH)"; fi
  "$cmd" verify-artifact --artifact "$BINARY" --sidecar "$SIDECAR" --public-key "$RELEASE_PUBLIC_KEY" --version "$VERSION" --channel "$CHANNEL" >/dev/null \
    || die "signed sidecar verification failed for $(basename "$BINARY")"
}

install_atomic() { # install_atomic <source> <dest> <mode>
  local src="$1" dest="$2" mode="$3" tmp
  tmp="$(dirname "$dest")/.$(basename "$dest").new.$$"
  install -m "$mode" "$src" "$tmp"
  if [[ "$(id -u)" -eq 0 ]]; then chown root:root "$tmp"; fi
  mv -f "$tmp" "$dest"
}

# --- check-only --------------------------------------------------------------
if [[ "$MODE" == "check" ]]; then
  echo "deploy-hub: install_dir=$INSTALL_DIR binary=$TARGET unit=$UNIT_PATH state=$STATE_FILE health=$HEALTH_URL (Host: $HOST_HEADER)"
  [[ -f "$TARGET" ]] || { echo "deploy-hub: CHECK_FAIL no installed binary at $TARGET (use install-hub.sh for first install)"; exit 1; }
  chk_sha="$(sha_of "$TARGET")"
  echo "deploy-hub: installed binary sha $chk_sha size $(wc -c <"$TARGET")"
  state_v="$(state_get version || true)"
  [[ -n "$state_v" ]] && echo "deploy-hub: recorded state version=$state_v previous=$(state_get previous.version || true)"
  backups="$(find "$INSTALL_DIR" -maxdepth 1 -name "$BINARY_NAME.bak-*" -type f -printf '%f\n' 2>/dev/null | sort || true)"
  [[ -n "$backups" ]] && echo "deploy-hub: backups: $(printf '%s' "$backups" | tr '\n' ' ')"
  if [[ ! -f "$UNIT_PATH" ]]; then
    echo "deploy-hub: CHECK_FAIL no installed unit at $UNIT_PATH (run install-hub.sh first)"
    exit 1
  fi
  IFS='|' read -r chk_uv chk_us chk_uc <<<"$(hub_unit_facts "$UNIT_PATH")"
  echo "deploy-hub: unit release facts: release-version=${chk_uv:-<none>} release-sha=${chk_us:-<none>} release-channel=${chk_uc:-<none>} (path $UNIT_PATH)"
  if health_probe; then
    IFS='|' read -r chk_hv chk_hr chk_hs chk_hst <<<"$HEALTH_LAST"
    echo "deploy-hub: health: version=$chk_hv (role=hub scope=hub status=ok)"
    chk_bad=""
    if [[ -z "$chk_uv" || -z "$chk_us" || ( "$chk_uc" != "canary" && "$chk_uc" != "stable" ) ]]; then
      chk_bad="unit lacks valid --release-version/--release-sha/--release-channel"
    fi
    [[ -z "$chk_bad" && "$chk_hv" != "$chk_uv" ]] && chk_bad="unit release-version $chk_uv != health version $chk_hv"
    [[ -z "$chk_bad" && "$chk_us" != "$chk_sha" ]] && chk_bad="unit release-sha $chk_us != installed binary sha $chk_sha"
    if [[ -n "$chk_bad" ]]; then
      echo "deploy-hub: CHECK_FAIL $chk_bad"
      exit 1
    fi
    echo 'deploy-hub: CHECK_OK'
    exit 0
  fi
  echo "deploy-hub: health: unreachable or unexpected shape${HEALTH_LAST:+ (last: $HEALTH_LAST)}"
  echo 'deploy-hub: CHECK_FAIL'
  exit 1
fi

if [[ "$(id -u)" -ne 0 && "$ALLOW_UNPRIVILEGED" -ne 1 ]]; then
  die "run as root (installs under $INSTALL_DIR and restarts $SERVICE); tests use --allow-unprivileged with temp dirs"
fi
[[ -d "$INSTALL_DIR" ]] || die "install dir '$INSTALL_DIR' does not exist (first install is scripts/deploy/install-hub.sh)"
[[ -f "$TARGET" ]] || die "no installed binary at $TARGET (first install is scripts/deploy/install-hub.sh)"
CUR_SHA="$(sha_of "$TARGET")"
CUR_VERSION="$(state_get version || true)"
if health_probe; then
  IFS='|' read -r hv hr hs hst <<<"$HEALTH_LAST"
  CUR_VERSION="$hv"
fi

if [[ "$MODE" == "deploy" ]]; then
  [[ -n "$BINARY" ]] || usage_err "--deploy requires --binary PATH"
  [[ -f "$BINARY" ]] || die "no candidate binary at '$BINARY'"
  is_hex64 "$SHA256" || usage_err "--deploy requires --sha256 HEX"
  is_version "$VERSION" || usage_err "--deploy requires --version X.Y.Z"
  SHA256="$(printf '%s' "$SHA256" | tr 'A-F' 'a-f')"
  new_sha="$(sha_of "$BINARY")"
  [[ "$new_sha" == "$SHA256" ]] || die "candidate sha256 mismatch: got $new_sha, expected $SHA256 (nothing changed)"
  verify_sidecar
  [[ "$new_sha" != "$CUR_SHA" ]] || die "candidate is byte-identical to the installed binary ($CUR_SHA); nothing to deploy"
  [[ -f "$UNIT_PATH" ]] || die "no installed unit at $UNIT_PATH (run install-hub.sh first)"

  # Validate/render the updated unit before any change; the current unit is kept as .bak-<prev>.
  IFS='|' read -r cur_uv cur_us cur_uc <<<"$(hub_unit_facts "$UNIT_PATH")"
  if [[ -z "$cur_uv" || -z "$cur_us" || ( "$cur_uc" != "canary" && "$cur_uc" != "stable" ) ]]; then
    echo "deploy-hub: warning: installed unit has incomplete release facts (release-version=${cur_uv:-<none>} release-sha=${cur_us:-<none>} release-channel=${cur_uc:-<none>}); deploy will add them" >&2
  fi
  cur_unit_channel="$cur_uc"
  [[ "$cur_unit_channel" == "canary" || "$cur_unit_channel" == "stable" ]] || cur_unit_channel="$CHANNEL"
  unit_candidate="$(mktemp)"
  if ! hub_unit_set_release "$UNIT_PATH" "$unit_candidate" "$VERSION" "$new_sha" "$CHANNEL"; then
    rm -f "$unit_candidate"
    die "cannot update the installed unit's release facts at $UNIT_PATH (if it is an unrendered template, re-run install-hub.sh)"
  fi

  PREV_VERSION="$CUR_VERSION"
  if [[ -z "$PREV_VERSION" ]]; then
    if [[ "$FORCE" -eq 1 ]]; then PREV_VERSION="unknown-${CUR_SHA:0:8}"; else rm -f "$unit_candidate"; die "cannot determine the current version (health down and no state file); refusing to name .bak without --force"; fi
  fi
  backup="$TARGET.bak-$PREV_VERSION"
  if [[ -e "$backup" && "$(sha_of "$backup")" != "$CUR_SHA" ]]; then backup="$TARGET.bak-$PREV_VERSION-$RUN_TS"; fi
  if [[ ! -e "$backup" ]]; then cp -p "$TARGET" "$backup"; fi
  backup_sha="$(sha_of "$backup")"
  [[ "$backup_sha" == "$CUR_SHA" ]] || { rm -f "$unit_candidate"; die "backup at $backup does not match the current binary; refusing to continue"; }
  echo "deploy-hub: backed up current binary to $backup (sha $backup_sha)"

  unit_backup="$UNIT_DIR/$UNIT_NAME.service.bak-$PREV_VERSION"
  if [[ -e "$unit_backup" ]] && ! cmp -s "$unit_backup" "$UNIT_PATH"; then unit_backup="$unit_backup-$RUN_TS"; fi
  if [[ ! -e "$unit_backup" ]]; then cp -p "$UNIT_PATH" "$unit_backup"; fi
  cmp -s "$unit_backup" "$UNIT_PATH" || { rm -f "$unit_candidate"; die "unit backup at $unit_backup does not match the current unit; refusing to continue"; }
  echo "deploy-hub: backed up current unit to $unit_backup"

  install_atomic "$BINARY" "$TARGET" 0755
  install_atomic "$unit_candidate" "$UNIT_PATH" 0644
  rm -f "$unit_candidate"
  echo "deploy-hub: installed candidate version $VERSION sha $new_sha and unit release facts (channel $CHANNEL); reloading/restarting $SERVICE"
  extra_file="$(mktemp)"
  printf '{"candidate":{"version":"%s","sha256":"%s","source":"%s","unit":{"path":"%s","release_version":"%s","release_sha256":"%s","release_channel":"%s"}},"previous":{"version":"%s","sha256":"%s","backup":"%s","channel":"%s","unit_backup":"%s"}}' \
    "$VERSION" "$new_sha" "$BINARY" "$UNIT_PATH" "$VERSION" "$new_sha" "$CHANNEL" "$PREV_VERSION" "$CUR_SHA" "$backup" "$cur_unit_channel" "$unit_backup" >"$extra_file"

  restart_ok=1
  "$SYSTEMCTL_CMD" daemon-reload || restart_ok=0
  if [[ "$restart_ok" -eq 1 ]]; then "$SYSTEMCTL_CMD" restart "$SERVICE" || restart_ok=0; fi
  if [[ "$restart_ok" -eq 1 ]] && health_matches "$VERSION"; then
    prev_json="$(python3 -c 'import json,sys; print(json.dumps({"version":sys.argv[1],"sha256":sys.argv[2],"path":sys.argv[3],"channel":sys.argv[4],"unit_backup":sys.argv[5]}))' "$PREV_VERSION" "$CUR_SHA" "$backup" "$cur_unit_channel" "$unit_backup")"
    write_state "$VERSION" "$new_sha" "$prev_json"
    echo "deploy-hub: DEPLOY_OK version=$VERSION sha=$new_sha (unit release facts updated; health verified)"
    write_evidence "deploy" 0 "$extra_file"
    rm -f "$extra_file"
    exit 0
  fi

  # Failure: restore the previous binary and unit (default) and re-verify.
  failed_health="${HEALTH_LAST:-unreachable}"
  echo "deploy-hub: candidate did not come up healthy (version=$VERSION; last health: $failed_health)" >&2
  if [[ "$AUTO_ROLLBACK" -ne 1 ]]; then
    echo "deploy-hub: --no-auto-rollback: leaving candidate binary and unit in place; restore with: install_atomic $backup $TARGET; install_atomic $unit_backup $UNIT_PATH; systemctl daemon-reload; systemctl restart $SERVICE" >&2
    printf '{"candidate":{"version":"%s","sha256":"%s","unit":{"path":"%s","release_version":"%s","release_sha256":"%s","release_channel":"%s"}},"failure":"health","last_health":"%s","rolled_back":false,"previous":{"version":"%s","sha256":"%s","unit_backup":"%s"}}' "$VERSION" "$new_sha" "$UNIT_PATH" "$VERSION" "$new_sha" "$CHANNEL" "$failed_health" "$PREV_VERSION" "$CUR_SHA" "$unit_backup" >"$extra_file"
    write_evidence "deploy-failed" 1 "$extra_file"
    rm -f "$extra_file"
    exit 1
  fi
  echo "deploy-hub: auto-rolling back to $backup and $unit_backup (version $PREV_VERSION)" >&2
  install_atomic "$backup" "$TARGET" 0755
  install_atomic "$unit_backup" "$UNIT_PATH" 0644
  rb_ok=0
  if "$SYSTEMCTL_CMD" daemon-reload && "$SYSTEMCTL_CMD" restart "$SERVICE"; then
    if [[ "$PREV_VERSION" == unknown-* ]]; then
      if health_probe; then rb_ok=1; fi
    elif health_matches "$PREV_VERSION"; then rb_ok=1; fi
  fi
  if [[ "$rb_ok" -eq 1 ]]; then
    write_state "$PREV_VERSION" "$CUR_SHA" ""
    echo "deploy-hub: ROLLED_BACK to $PREV_VERSION (sha $CUR_SHA); candidate $VERSION failed health (binary and unit restored)" >&2
    printf '{"candidate":{"version":"%s","sha256":"%s"},"failure":"health","last_health":"%s","rolled_back":true,"restored":{"version":"%s","sha256":"%s","backup":"%s","unit_backup":"%s"}}' "$VERSION" "$new_sha" "$failed_health" "$PREV_VERSION" "$CUR_SHA" "$backup" "$unit_backup" >"$extra_file"
    write_evidence "deploy-failed-rolled-back" 1 "$extra_file"
    rm -f "$extra_file"
    exit 1
  fi
  echo "deploy-hub: ROLLBACK_FAILED: $PREV_VERSION did not answer healthy either; service=$SERVICE is in an unknown state (unit backup $unit_backup)" >&2
  printf '{"candidate":{"version":"%s","sha256":"%s"},"failure":"health","last_health":"%s","rolled_back":false,"rollback_failed":true,"backup":"%s","unit_backup":"%s"}' "$VERSION" "$new_sha" "$failed_health" "$backup" "$unit_backup" >"$extra_file"
  write_evidence "deploy-failed-rollback-failed" 2 "$extra_file"
  rm -f "$extra_file"
  exit 2
fi

# --- rollback ----------------------------------------------------------------
if [[ -n "$TO_PATH" && "$USE_PREVIOUS" -eq 1 ]]; then usage_err "--to and --previous are mutually exclusive"; fi
if [[ -z "$TO_PATH" && "$USE_PREVIOUS" -ne 1 ]]; then usage_err "--rollback requires --to PATH or --previous"; fi
rollback_channel="$CHANNEL"
unit_backup_from_state=""
if [[ "$USE_PREVIOUS" -eq 1 ]]; then
  [[ -f "$STATE_FILE" ]] || die "--previous needs a state file at $STATE_FILE (pass --state-file)"
  TO_PATH="$(state_get previous.path || true)"
  [[ -n "$TO_PATH" ]] || die "state file has no previous.path; pass --rollback --to PATH --version X.Y.Z"
  if [[ -z "$VERSION" ]]; then VERSION="$(state_get previous.version || true)"; fi
  expected_prev_sha="$(state_get previous.sha256 || true)"
  prev_channel="$(state_get previous.channel || true)"
  [[ -n "$prev_channel" ]] && rollback_channel="$prev_channel"
  unit_backup_from_state="$(state_get previous.unit_backup || true)"
else
  expected_prev_sha=""
fi
[[ -n "$TO_PATH" ]] || die "no rollback target (--to PATH resolves empty)"
[[ -f "$TO_PATH" ]] || die "rollback target '$TO_PATH' does not exist"
[[ -n "$VERSION" ]] || usage_err "--rollback needs --version X.Y.Z (or --previous with recorded state)"
is_version "$VERSION" || usage_err "--version must be X.Y.Z"
[[ "$rollback_channel" == "canary" || "$rollback_channel" == "stable" ]] || die "rollback channel '$rollback_channel' is not canary|stable"
target_sha="$(sha_of "$TO_PATH")"
if [[ -n "$expected_prev_sha" && "$target_sha" != "$expected_prev_sha" ]]; then die "rollback target sha $target_sha != recorded previous sha $expected_prev_sha (refusing)"; fi
if [[ -n "$SHA256" ]]; then SHA256="$(printf '%s' "$SHA256" | tr 'A-F' 'a-f')"; [[ "$target_sha" == "$SHA256" ]] || die "rollback target sha mismatch: got $target_sha expected $SHA256"; fi
[[ -f "$UNIT_PATH" ]] || die "no installed unit at $UNIT_PATH (run install-hub.sh first)"
IFS='|' read -r cur_uv cur_us cur_uc <<<"$(hub_unit_facts "$UNIT_PATH")"
cur_unit_channel="$cur_uc"
[[ "$cur_unit_channel" == "canary" || "$cur_unit_channel" == "stable" ]] || cur_unit_channel="$CHANNEL"

# Target unit: a matching recorded/versioned unit backup, else derived from the installed unit
# (preserves install paths/user/port/root-key configuration).
unit_src=""
if [[ -n "$unit_backup_from_state" && -f "$unit_backup_from_state" ]]; then unit_src="$unit_backup_from_state"; fi
if [[ -z "$unit_src" && -f "$UNIT_DIR/$UNIT_NAME.service.bak-$VERSION" ]]; then unit_src="$UNIT_DIR/$UNIT_NAME.service.bak-$VERSION"; fi
unit_candidate="$(mktemp)"
if [[ -n "$unit_src" ]]; then
  IFS='|' read -r tu_uv tu_us tu_uc <<<"$(hub_unit_facts "$unit_src")"
  if [[ "$tu_uv" == "$VERSION" && "$tu_us" == "$target_sha" && ( "$tu_uc" == "canary" || "$tu_uc" == "stable" ) ]]; then
    cp -p "$unit_src" "$unit_candidate"
    chmod 0644 "$unit_candidate"
    rollback_channel="$tu_uc"
  elif [[ -n "$tu_uv$tu_us$tu_uc" ]]; then
    rm -f "$unit_candidate"
    die "unit backup $unit_src records release $tu_uv/$tu_us/$tu_uc, not rollback target $VERSION/$target_sha; refusing"
  else
    unit_src="" # pre-release-facts unit backup: derive the flags from the installed unit below
  fi
fi
if [[ -z "$unit_src" ]]; then
  if ! hub_unit_set_release "$UNIT_PATH" "$unit_candidate" "$VERSION" "$target_sha" "$rollback_channel"; then
    rm -f "$unit_candidate"
    die "cannot derive rollback unit release facts (current unit at $UNIT_PATH has no usable ExecStart)"
  fi
fi
IFS='|' read -r v_uv v_us v_uc <<<"$(hub_unit_facts "$unit_candidate")"
if [[ "$v_uv" != "$VERSION" || "$v_us" != "$target_sha" || "$v_uc" != "$rollback_channel" ]]; then
  rm -f "$unit_candidate"
  die "rollback unit does not carry release facts $VERSION/$target_sha/$rollback_channel (got $v_uv/$v_us/$v_uc)"
fi

cur_label="${CUR_VERSION:-unknown-${CUR_SHA:0:8}}"
cur_backup="$TARGET.rollback-$cur_label"
if [[ ! -e "$cur_backup" ]]; then cp -p "$TARGET" "$cur_backup"; fi
cur_unit_backup="$UNIT_DIR/$UNIT_NAME.service.rollback-$cur_label"
if [[ ! -e "$cur_unit_backup" ]]; then cp -p "$UNIT_PATH" "$cur_unit_backup"; fi
cmp -s "$cur_unit_backup" "$UNIT_PATH" || { rm -f "$unit_candidate"; die "current unit backup at $cur_unit_backup does not match $UNIT_PATH"; }
echo "deploy-hub: rolling back $TARGET from $cur_label (sha $CUR_SHA) to $TO_PATH (version $VERSION, sha $target_sha) with unit release facts (channel $rollback_channel)"
extra_file="$(mktemp)"
printf '{"rollback_to":{"version":"%s","sha256":"%s","path":"%s","unit":{"path":"%s","release_version":"%s","release_sha256":"%s","release_channel":"%s","source":"%s"}},"from":{"version":"%s","sha256":"%s","backup":"%s","unit_backup":"%s"}}' "$VERSION" "$target_sha" "$TO_PATH" "$UNIT_PATH" "$VERSION" "$target_sha" "$rollback_channel" "${unit_src:-derived}" "$cur_label" "$CUR_SHA" "$cur_backup" "$cur_unit_backup" >"$extra_file"

install_atomic "$TO_PATH" "$TARGET" 0755
install_atomic "$unit_candidate" "$UNIT_PATH" 0644
rm -f "$unit_candidate"
restart_ok=1
"$SYSTEMCTL_CMD" daemon-reload || restart_ok=0
if [[ "$restart_ok" -eq 1 ]]; then "$SYSTEMCTL_CMD" restart "$SERVICE" || restart_ok=0; fi
if [[ "$restart_ok" -eq 1 ]] && health_matches "$VERSION"; then
  prev_json="$(python3 -c 'import json,sys; print(json.dumps({"version":sys.argv[1],"sha256":sys.argv[2],"path":sys.argv[3],"channel":sys.argv[4],"unit_backup":sys.argv[5]}))' "$cur_label" "$CUR_SHA" "$cur_backup" "$cur_unit_channel" "$cur_unit_backup")"
  write_state "$VERSION" "$target_sha" "$prev_json"
  echo "deploy-hub: ROLLBACK_OK version=$VERSION sha=$target_sha (unit release facts restored; health verified)"
  write_evidence "rollback" 0 "$extra_file"
  rm -f "$extra_file"
  exit 0
fi

failed_health="${HEALTH_LAST:-unreachable}"
echo "deploy-hub: rollback target did not answer healthy (version=$VERSION; last health: $failed_health)" >&2
if [[ "$AUTO_ROLLBACK" -ne 1 ]]; then
  echo "deploy-hub: --no-auto-rollback: leaving rollback target binary and unit in place; restore with: install_atomic $cur_backup $TARGET; install_atomic $cur_unit_backup $UNIT_PATH; systemctl daemon-reload; systemctl restart $SERVICE" >&2
  printf '{"rollback_to":{"version":"%s","sha256":"%s"},"failure":"health","last_health":"%s","rolled_back":false,"from":{"version":"%s","sha256":"%s","backup":"%s","unit_backup":"%s"}}' "$VERSION" "$target_sha" "$failed_health" "$cur_label" "$CUR_SHA" "$cur_backup" "$cur_unit_backup" >"$extra_file"
  write_evidence "rollback-failed" 1 "$extra_file"
  rm -f "$extra_file"
  exit 1
fi
echo "deploy-hub: auto-restoring $cur_label from $cur_backup and $cur_unit_backup" >&2
install_atomic "$cur_backup" "$TARGET" 0755
install_atomic "$cur_unit_backup" "$UNIT_PATH" 0644
rb_ok=0
if "$SYSTEMCTL_CMD" daemon-reload && "$SYSTEMCTL_CMD" restart "$SERVICE"; then
  if [[ -n "${CUR_VERSION:-}" ]]; then
    if health_matches "$CUR_VERSION"; then rb_ok=1; fi
  else
    if health_probe; then rb_ok=1; fi
  fi
fi
if [[ "$rb_ok" -eq 1 ]]; then
  echo "deploy-hub: ROLLBACK_REVERTED: restored $cur_label (sha $CUR_SHA) after failed rollback to $VERSION (binary and unit restored)" >&2
  printf '{"rollback_to":{"version":"%s","sha256":"%s"},"failure":"health","last_health":"%s","rolled_back":true,"restored":{"version":"%s","sha256":"%s","backup":"%s","unit_backup":"%s"}}' "$VERSION" "$target_sha" "$failed_health" "$cur_label" "$CUR_SHA" "$cur_backup" "$cur_unit_backup" >"$extra_file"
  write_evidence "rollback-failed-reverted" 1 "$extra_file"
  rm -f "$extra_file"
  exit 1
fi
echo "deploy-hub: ROLLBACK_FAILED: could not restore a healthy service; service=$SERVICE unknown (unit backup $cur_unit_backup)" >&2
printf '{"rollback_to":{"version":"%s","sha256":"%s"},"failure":"health","last_health":"%s","rolled_back":false,"rollback_failed":true,"backup":"%s","unit_backup":"%s"}' "$VERSION" "$target_sha" "$failed_health" "$cur_backup" "$cur_unit_backup" >"$extra_file"
write_evidence "rollback-failed-revert-failed" 2 "$extra_file"
rm -f "$extra_file"
exit 2
