#!/usr/bin/env bash
# Hub custody ceremony helper for the M4a one-shot CLI (subkey init, holder signing, cert
# install/renewal, stopped-hub epoch bump) and the B-7 stopped-hub workspace mesh record write
# (`--set-mesh`/`--clear-mesh`). No listener, no network; secrets are read from or written to
# owner-only files and never printed or passed in argv except the public key/pin.
#
#   scripts/deploy/hub-ceremony.sh --check [--hub-data DIR] [--role-json PATH] [--device-binary PATH]
#   scripts/deploy/hub-ceremony.sh --init --epoch N [--hub-data DIR] [--user USER] [--device-binary PATH] [--key-out PATH] [--pub-out PATH]
#   scripts/deploy/hub-ceremony.sh --sign --epoch N (--subkey-public-key HEX | --from-cert CERT) --root-key-file FILE --out FILE [--device-binary PATH] [--issued-at-ms MS]
#   scripts/deploy/hub-ceremony.sh --install-cert --epoch N --cert FILE [--hub-data DIR] [--role-json PATH] [--cert-dest PATH] [--user USER]
#   scripts/deploy/hub-ceremony.sh --bump --expect-epoch N [--hub-data DIR] [--role-json PATH] [--next-key-file PATH] [--next-cert-file PATH] [--user USER] [--device-binary PATH] [--apply]
#   scripts/deploy/hub-ceremony.sh --set-mesh --broker URL --pin HEX [--pin HEX] [--hub-data DIR] [--role-json PATH] [--user USER] [--device-binary PATH]
#   scripts/deploy/hub-ceremony.sh --clear-mesh [--hub-data DIR] [--role-json PATH] [--user USER] [--device-binary PATH]
#
# Modes:
#   --check         Read-only preflight: the binary exposes the M4a/B-7 flags (`--help`), role.json is a
#                   valid hub role with a safe root anchor, the epoch seed/cert obey the custody
#                   modes, and the certificate names the workspace epoch and is inside its 7-day
#                   lifetime (MAX_SUBKEY_CERT_AGE_MS). Warns when < 24h remain.
#   --init          Run `--subkey-init` as the service user: creates `secrets/epoch-N.seed` (0600,
#                   refuses an existing seed) and writes the public key (`--pub-out`, default
#                   `/tmp/epoch-N.pub`) for the offline holder. The seed is never printed.
#   --sign          Holder-side (offline) `--sign-subkey`: signs the epoch certificate with the
#                   holder's root seed; `--from-cert` reads the public key from an existing cert
#                   (same-epoch renewal) instead of passing the hex. The root seed is never printed.
#   --install-cert  Validate a holder-signed certificate JSON (`epoch`, `public_key`,
#                   `issued_at_ms`, `signature`), enforce the 7-day age, back up an existing cert at
#                   the destination and install the new one 0600 (owner service user). Renewal of the
#                   current epoch and installation of the pre-signed N+1 cert both use this.
#   --bump          Stopped-hub epoch rotation: verify the N+1 seed/cert are present and valid, the
#                   store is bound at epoch N, back up and point role.json at epoch N+1 with
#                   `min_epoch: N+1`, then run `--control-bump-epoch --expect-epoch N` (the device
#                   takes control.lock and refuses a running hub). Dry-run unless `--apply`; on a
#                   failed bump role.json is restored. Restart (not hot reload) is required after.
#   --set-mesh      Stopped-hub workspace mesh record write: validate the broker URL and 1-2 public
#                   pins, run the offline `--set-workspace-mesh` one-shot (the device takes
#                   control.lock and refuses a running hub, validates the record through the mesh
#                   crate's policy, persists workspace.json atomically and appends one
#                   `workspace.mesh` audit row), then read workspace.json back and print the
#                   public broker and pins. No root anchor or subkey chain is required; the write
#                   relies on the device's atomic persist (take a hub-state.py kit before
#                   maintenance for a rollback copy).
#   --clear-mesh    Stopped-hub workspace mesh record clear through the same one-shot (`--clear`);
#                   idempotent when the record is already absent (no file write, no audit row).
#
# Exit codes: 0 ok / check passed; 1 refusal or failure; 2 usage.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HUB_DATA="/var/lib/summrise-hub"
ROLE_JSON=""
DEVICE_BINARY="/opt/summrise-hub/summrise-device"
SERVICE_USER=""
MODE=""
EPOCH=""
EXPECT_EPOCH=""
KEY_OUT=""
PUB_OUT=""
ROOT_KEY_FILE=""
SUBKEY_PUBLIC_KEY=""
FROM_CERT=""
OUT=""
ISSUED_AT_MS=""
CERT_FILE=""
CERT_DEST=""
NEXT_KEY_FILE=""
NEXT_CERT_FILE=""
BROKER=""
PINS=()
APPLY=0
MIN_CERT_HOURS=24

die() { printf 'hub-ceremony: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'hub-ceremony: %s\n' "$*" >&2; exit 2; }
usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }
ts_utc() { date -u +%Y%m%dT%H%M%SZ; }
is_uint() { [[ "$1" =~ ^[0-9]+$ ]]; }

while [ $# -gt 0 ]; do
  case "$1" in
    --check) MODE="check" ;;
    --init) MODE="init" ;;
    --sign) MODE="sign" ;;
    --install-cert) MODE="install-cert" ;;
    --bump) MODE="bump" ;;
    --set-mesh) MODE="set-mesh" ;;
    --clear-mesh) MODE="clear-mesh" ;;
    --epoch) [ $# -ge 2 ] || usage_err "--epoch needs an integer"; EPOCH="$2"; shift ;;
    --expect-epoch) [ $# -ge 2 ] || usage_err "--expect-epoch needs an integer"; EXPECT_EPOCH="$2"; shift ;;
    --hub-data) [ $# -ge 2 ] || usage_err "--hub-data needs a path"; HUB_DATA="$2"; shift ;;
    --role-json) [ $# -ge 2 ] || usage_err "--role-json needs a path"; ROLE_JSON="$2"; shift ;;
    --device-binary) [ $# -ge 2 ] || usage_err "--device-binary needs a path"; DEVICE_BINARY="$2"; shift ;;
    --user) [ $# -ge 2 ] || usage_err "--user needs a name"; SERVICE_USER="$2"; shift ;;
    --key-out) [ $# -ge 2 ] || usage_err "--key-out needs a path"; KEY_OUT="$2"; shift ;;
    --pub-out) [ $# -ge 2 ] || usage_err "--pub-out needs a path"; PUB_OUT="$2"; shift ;;
    --root-key-file) [ $# -ge 2 ] || usage_err "--root-key-file needs a path"; ROOT_KEY_FILE="$2"; shift ;;
    --subkey-public-key) [ $# -ge 2 ] || usage_err "--subkey-public-key needs 64 hex"; SUBKEY_PUBLIC_KEY="$2"; shift ;;
    --from-cert) [ $# -ge 2 ] || usage_err "--from-cert needs a path"; FROM_CERT="$2"; shift ;;
    --out) [ $# -ge 2 ] || usage_err "--out needs a path"; OUT="$2"; shift ;;
    --issued-at-ms) [ $# -ge 2 ] || usage_err "--issued-at-ms needs an integer"; ISSUED_AT_MS="$2"; shift ;;
    --cert) [ $# -ge 2 ] || usage_err "--cert needs a path"; CERT_FILE="$2"; shift ;;
    --cert-dest) [ $# -ge 2 ] || usage_err "--cert-dest needs a path"; CERT_DEST="$2"; shift ;;
    --next-key-file) [ $# -ge 2 ] || usage_err "--next-key-file needs a path"; NEXT_KEY_FILE="$2"; shift ;;
    --next-cert-file) [ $# -ge 2 ] || usage_err "--next-cert-file needs a path"; NEXT_CERT_FILE="$2"; shift ;;
    --broker) [ $# -ge 2 ] || usage_err "--broker needs a URL"; BROKER="$2"; shift ;;
    --pin) [ $# -ge 2 ] || usage_err "--pin needs 64 lowercase hex"; PINS+=("$2"); shift ;;
    --min-cert-hours) [ $# -ge 2 ] || usage_err "--min-cert-hours needs a number"; MIN_CERT_HOURS="$2"; shift ;;
    --apply) APPLY=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

[[ -n "$MODE" ]] || { usage >&2; exit 2; }
[[ -z "$ROLE_JSON" ]] && ROLE_JSON="$HUB_DATA/role.json"
is_uint "$MIN_CERT_HOURS" || usage_err "--min-cert-hours must be a non-negative integer"

if [[ -z "$SERVICE_USER" ]]; then
  if [[ "$(id -u)" -eq 0 ]]; then SERVICE_USER="summrise"; else SERVICE_USER="$(id -un)"; fi
fi
if [[ "$(id -u)" -ne 0 && "$SERVICE_USER" != "$(id -un)" ]]; then
  die "running as $(id -un): cannot switch to --user $SERVICE_USER; run as root or pass your own user"
fi

resolve_under() { # resolve_under <path> -> absolute under HUB_DATA when relative
  case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s\n' "$HUB_DATA/$1" ;;
  esac
}

# Run the device binary as the service user when root so files are created with the right owner.
run_device() {
  if [[ "$(id -u)" -eq 0 ]]; then
    command -v runuser >/dev/null 2>&1 || die "runuser is required to run the device as $SERVICE_USER"
    id "$SERVICE_USER" >/dev/null 2>&1 || die "service user '$SERVICE_USER' does not exist"
    runuser -u "$SERVICE_USER" -- "$DEVICE_BINARY" "$@"
  else
    "$DEVICE_BINARY" "$@"
  fi
}

make_dirs() { # make_dirs <dir>...: create with service-user ownership when root
  local d
  for d in "$@"; do
    [[ -d "$d" ]] && continue
    if [[ "$(id -u)" -eq 0 ]]; then
      install -d -m 0700 -o "$SERVICE_USER" -g "$SERVICE_USER" "$d"
    else
      install -d -m 0700 "$d"
    fi
  done
}

chown_service() {
  if [[ "$(id -u)" -eq 0 ]]; then chown "$SERVICE_USER:$SERVICE_USER" "$@"; fi
}

require_device() {
  [[ -f "$DEVICE_BINARY" && -x "$DEVICE_BINARY" ]] || die "device binary not executable: $DEVICE_BINARY"
}

# The M4a one-shot CLI must be present on the candidate binary before any ceremony step.
check_device_flags() {
  require_device
  local help out rc=0
  out="$("$DEVICE_BINARY" --help 2>&1)" || rc=$?
  [[ "$rc" -eq 0 ]] || die "device --help failed (rc=$rc); the candidate binary is unusable"
  for flag in --subkey-init --sign-subkey --control-bump-epoch --set-workspace-mesh --designate-hub --root-public-key-file; do
    if ! printf '%s' "$out" | grep -Fq -- "$flag"; then
      die "device --help lacks $flag: the candidate predates the M4a custody CLI or B-7 mesh CLI (STOP)"
    fi
  done
}

# validate_cert <file> <expected-epoch>: shape, epochs, 7-day lifetime; prints a public summary.
validate_cert() {
  python3 - "$1" "$2" <<'PY'
import json, re, sys, time
path, want = sys.argv[1], int(sys.argv[2])
try:
    cert = json.load(open(path, encoding="utf-8"))
except OSError as exc:
    sys.exit(f"cannot read certificate {path}: {exc}")
except Exception as exc:
    sys.exit(f"certificate {path} is not valid JSON: {exc}")
if not isinstance(cert, dict):
    sys.exit("certificate is not a JSON object")
probs = []
epoch, pub, issued, sig = (cert.get(k) for k in ("epoch", "public_key", "issued_at_ms", "signature"))
if isinstance(epoch, bool) or not isinstance(epoch, int):
    probs.append(f"epoch={epoch!r}")
elif epoch != want:
    probs.append(f"epoch {epoch} != expected {want}")
if not isinstance(pub, str) or not re.fullmatch(r"[0-9a-f]{64}", pub):
    probs.append("public_key is not 64 lowercase hex")
if not isinstance(sig, str) or not re.fullmatch(r"[0-9a-f]{128}", sig):
    probs.append("signature is not 128 lowercase hex")
now = int(time.time() * 1000)
max_age = 7 * 24 * 60 * 60 * 1000
left_h = 0.0
if isinstance(issued, bool) or not isinstance(issued, int):
    probs.append(f"issued_at_ms={issued!r}")
else:
    age = now - issued
    left_h = (max_age - age) / 3600000.0
    if age < -5 * 60 * 1000:
        probs.append(f"issued_at_ms is in the future by {-age} ms")
    elif age > max_age:
        probs.append(f"certificate is {age/3600000.0:.1f}h old; MAX_SUBKEY_CERT_AGE_MS is 7 days (168h)")
if probs:
    sys.exit("; ".join(probs))
print(f"epoch={epoch} issued_at_ms={issued} age_h={(now-issued)/3600000.0:.1f} left_h={left_h:.1f}")
PY
}

# validate_role <role-json> <hub-data>: prints role facts; validates the M4a shape and anchor.
role_field() { # role_field <role-json> <dot-path>
  python3 - "$1" "$2" <<'PY'
import json, sys
try:
    doc = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    sys.exit(0)
cur = doc
for part in sys.argv[2].split("."):
    if not isinstance(cur, dict) or part not in cur:
        sys.exit(0)
    cur = cur[part]
print(cur if cur is not None else "")
PY
}

validate_role_and_anchor() { # validate_role_and_anchor [require_anchor=1]
  local role="$ROLE_JSON" need_anchor="${1:-1}"
  [[ -f "$role" ]] || die "role.json not found: $role (run scripts/deploy/install-hub.sh first)"
  python3 - "$role" "$HUB_DATA" "$need_anchor" <<'PY' || exit 1
import json, os, re, sys
role_path, hub, need_anchor = sys.argv[1], sys.argv[2], sys.argv[3] != "0"
try:
    doc = json.load(open(role_path, encoding="utf-8"))
except Exception as exc:
    sys.exit(f"role.json unreadable: {exc}")
if not isinstance(doc, dict) or doc.get("role") != "hub":
    sys.exit("role.json: role must be 'hub'")
entry, control = doc.get("entry"), doc.get("control")
if not isinstance(entry, dict) or not isinstance(control, dict):
    sys.exit("role.json: entry and control objects are required")
if not re.match(r"^(127\.\d+\.\d+\.\d+|\[::1\]):\d+$", str(entry.get("bind", ""))):
    sys.exit("role.json: entry.bind must be loopback (the reverse proxy owns TLS)")
store = str(control.get("store_dir") or "")
if not store or store.startswith("/") or "/" in store or store in (".", ".."):
    sys.exit(f"role.json: control.store_dir must be a simple relative name (got {store!r})")
if not isinstance(control.get("min_epoch"), int) or isinstance(control.get("min_epoch"), bool):
    sys.exit("role.json: control.min_epoch must be an integer")
for key in ("subkey_key_file", "subkey_certificate_file"):
    if not isinstance(control.get(key), str) or not control.get(key):
        sys.exit(f"role.json: control.{key} is required")
root = control.get("root_public_key_file")
if root is not None:
    if not isinstance(root, str) or not root.strip():
        sys.exit("role.json: control.root_public_key_file must be a non-empty path")
    p = root if os.path.isabs(root) else os.path.join(hub, root)
    if os.path.isdir(os.path.join(hub, store)) and os.path.realpath(p).startswith(os.path.realpath(os.path.join(hub, store)) + os.sep):
        sys.exit("role.json: root_public_key_file must not be inside the control store")
    if not os.path.isfile(p):
        if need_anchor:
            sys.exit(f"role.json: root anchor file does not exist: {p} (place the holder public key before start)")
    else:
        text = open(p, encoding="utf-8").read()
        if not re.fullmatch(r"[0-9a-f]{64}\n?", text):
            sys.exit(f"root anchor {p} must hold one 64-lowercase-hex Ed25519 public key (optional trailing newline)")
PY
  : # anchor validity is enforced above
}

check_role_custody() { # prints ok; validates modes/files/store/epoch certificate
  local role="$ROLE_JSON" store_dir cert_path cert_epoch
  [[ -f "$role" ]] || die "role.json not found: $role (run scripts/deploy/install-hub.sh first)"
  store_dir="$(role_field "$role" control.store_dir)"
  [[ -n "$store_dir" ]] || die "role.json: control.store_dir missing"
  local seed_rel cert_rel
  seed_rel="$(role_field "$role" control.subkey_key_file)"
  cert_rel="$(role_field "$role" control.subkey_certificate_file)"
  [[ -n "$seed_rel" && -n "$cert_rel" ]] || die "role.json: subkey key/certificate paths missing"
  local seed_path cert_path
  seed_path="$(resolve_under "$seed_rel")"; cert_path="$(resolve_under "$cert_rel")"
  local c_seed c_cert c_store
  c_store="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$HUB_DATA/$store_dir")"
  for pair in "subkey seed:$seed_path:600,400" "subkey certificate:$cert_path:600,400,640"; do
    local label rest p modes
    label="${pair%%:*}"; rest="${pair#*:}"; p="${rest%%:*}"; modes="${rest##*:}"
    [[ -f "$p" ]] || die "$label does not exist: $p"
    local canon mode
    canon="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$p")"
    case "$canon" in "$c_store"/*) die "$label $p is inside the control store";; esac
    mode="$(stat -c '%a' "$p")"
    local ok=0 m
    IFS=',' read -ra _modes <<<"$modes"
    for m in "${_modes[@]}"; do [[ "$mode" == "$m" ]] && ok=1; done
    [[ "$ok" -eq 1 ]] || die "$label $p is mode $mode; expected one of $modes (owner-only)"
    if [[ "$label" == "subkey seed" ]]; then
      chown_check "$p" || die "$label $p is not owned by $SERVICE_USER (owner-only custody)"
    fi
  done
  cert_epoch="$(role_field "$role" control.min_epoch)"
  local ws="$HUB_DATA/$store_dir/workspace.json" wepoch="" want_epoch="$cert_epoch" summary
  if [[ -f "$ws" ]]; then
    wepoch="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("grant_epoch",""))' "$ws" 2>/dev/null || true)"
    if [[ -n "$wepoch" ]]; then want_epoch="$wepoch"; fi
  fi
  if ! summary="$(validate_cert "$cert_path" "$want_epoch" 2>&1)"; then
    die "subkey certificate invalid (workspace grant_epoch=${wepoch:-pending}): $summary"
  fi
  if [[ -n "$wepoch" ]]; then
    echo "hub-ceremony: workspace grant_epoch=$wepoch; $summary"
  else
    echo "hub-ceremony: workspace store pending at $ws; certificate $summary"
  fi
  local left seconds_left
  left="$(printf '%s' "$summary" | sed -n 's/.*left_h=\([0-9.]*\).*/\1/p')"
  if [[ -n "$left" ]]; then
    seconds_left="$(python3 -c 'import sys; print(int(float(sys.argv[1])*3600))' "$left")"
    if (( seconds_left < MIN_CERT_HOURS * 3600 )); then
      echo "hub-ceremony: WARNING certificate has ${left}h left (< ${MIN_CERT_HOURS}h): re-sign and --install-cert with the holder before it expires (7-day lifetime)" >&2
    fi
  fi
  echo "hub-ceremony: custody role=$role store=$store_dir seed=$(basename "$seed_path") cert=$(basename "$cert_path")"
}

chown_check() { # chown_check <path>: true when owned by SERVICE_USER (or non-root cannot tell)
  if [[ "$(id -u)" -ne 0 ]]; then return 0; fi
  [[ "$(stat -c '%U' "$1")" == "$SERVICE_USER" ]]
}

mode_check_600() { # mode_check_600 <path>: true for 0600 or 0400
  local m; m="$(stat -c '%a' "$1")"; [[ "$m" == "600" || "$m" == "400" ]]
}

# ---------------------------------------------------------------------------
# Modes
# ---------------------------------------------------------------------------
case "$MODE" in
  check)
    check_device_flags
    validate_role_and_anchor
    check_role_custody
    echo 'hub-ceremony: CHECK_OK'
    ;;

  init)
    [[ -n "$EPOCH" ]] || usage_err "--init requires --epoch N"
    is_uint "$EPOCH" && (( EPOCH >= 1 )) || usage_err "--epoch must be an integer >= 1"
    check_device_flags
    [[ -d "$HUB_DATA" ]] || die "hub data dir does not exist: $HUB_DATA (run install-hub.sh first)"
    [[ -n "$KEY_OUT" ]] || KEY_OUT="$HUB_DATA/secrets/epoch-$EPOCH.seed"
    [[ -n "$PUB_OUT" ]] || PUB_OUT="/tmp/epoch-$EPOCH.pub"
    [[ "$KEY_OUT" != "$PUB_OUT" ]] || usage_err "--key-out and --pub-out must differ"
    [[ ! -e "$KEY_OUT" ]] || die "refusing: subkey seed already exists at $KEY_OUT (a new seed needs a new epoch; never overwrite a seed)"
    make_dirs "$(dirname "$KEY_OUT")" "$(dirname "$PUB_OUT")"
    out="$(run_device --subkey-init --epoch "$EPOCH" --key-out "$KEY_OUT" --pub-out "$PUB_OUT")" || {
      rc=$?; die "device --subkey-init failed (rc=$rc); no seed was written"; }
    printf '%s\n' "$out"
    mode_check_600 "$KEY_OUT" || die "subkey seed $KEY_OUT was not created owner-only (mode $(stat -c '%a' "$KEY_OUT"))"
    [[ -f "$PUB_OUT" ]] || die "public key file not written: $PUB_OUT"
    grep -Eq '^subkey-init: epoch=[0-9]+ public_key=[0-9a-f]{64} ' <<<"$out" || die "unexpected --subkey-init output: $out"
    echo "hub-ceremony: INIT_OK key=$KEY_OUT (0600) pub=$PUB_OUT (public only)"
    echo "hub-ceremony: next: take ONLY $PUB_OUT to the offline holder, run --sign (holder), then --install-cert on this host"
    ;;

  sign)
    [[ -n "$EPOCH" ]] || usage_err "--sign requires --epoch N"
    is_uint "$EPOCH" && (( EPOCH >= 1 )) || usage_err "--epoch must be an integer >= 1"
    require_device
    [[ -n "$ROOT_KEY_FILE" ]] || usage_err "--sign requires --root-key-file FILE (holder root seed; never copied)"
    [[ -f "$ROOT_KEY_FILE" ]] || die "root key file not found: $ROOT_KEY_FILE"
    [[ -n "$OUT" ]] || usage_err "--sign requires --out FILE"
    [[ -n "$SUBKEY_PUBLIC_KEY" && -n "$FROM_CERT" ]] && usage_err "use either --subkey-public-key or --from-cert, not both"
    if [[ -z "$SUBKEY_PUBLIC_KEY" && -z "$FROM_CERT" ]]; then usage_err "--sign requires --subkey-public-key HEX or --from-cert CERT"; fi
    if [[ -n "$FROM_CERT" ]]; then
      [[ -f "$FROM_CERT" ]] || die "certificate not found: $FROM_CERT"
      SUBKEY_PUBLIC_KEY="$(python3 - "$FROM_CERT" "$EPOCH" <<'PY'
import json, re, sys
try:
    c = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception as exc:
    sys.exit(f"cannot read {sys.argv[1]}: {exc}")
if c.get("epoch") != int(sys.argv[2]):
    sys.exit(f"certificate epoch {c.get('epoch')!r} != --epoch {sys.argv[2]}")
pk = c.get("public_key")
if not isinstance(pk, str) or not re.fullmatch(r"[0-9a-f]{64}", pk):
    sys.exit("certificate has no valid public_key")
print(pk)
PY
)" || die "cannot renew from $FROM_CERT"
    fi
    [[ "$SUBKEY_PUBLIC_KEY" =~ ^[0-9a-f]{64}$ ]] || usage_err "--subkey-public-key must be 64 lowercase hex"
    case "$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$OUT")" in
      "$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$ROOT_KEY_FILE")")
        die "--out must not be the root key file" ;;
    esac
    mkdir -p "$(dirname "$OUT")"
    args=(--sign-subkey --root-key-file "$ROOT_KEY_FILE" --epoch "$EPOCH" --subkey-public-key "$SUBKEY_PUBLIC_KEY" --out "$OUT")
    [[ -n "$ISSUED_AT_MS" ]] && args+=(--issued-at-ms "$ISSUED_AT_MS")
    out="$("$DEVICE_BINARY" "${args[@]}")" || { rc=$?; die "device --sign-subkey failed (rc=$rc)"; }
    printf '%s\n' "$out"
    grep -Eq '^sign-subkey: epoch=[0-9]+ public_key=[0-9a-f]{64} issued_at_ms=[0-9]+ out=' <<<"$out" || die "unexpected --sign-subkey output: $out"
    if ! local_summary="$(validate_cert "$OUT" "$EPOCH" 2>&1)"; then die "freshly signed certificate failed validation: $local_summary"; fi
    echo "hub-ceremony: SIGN_OK cert=$OUT ($(stat -c '%a' "$OUT")) epoch=$EPOCH"
    echo "hub-ceremony: move ONLY the public certificate to the hub host and run --install-cert --epoch $EPOCH --cert $OUT"
    ;;

  install-cert)
    [[ -n "$EPOCH" ]] || usage_err "--install-cert requires --epoch N"
    is_uint "$EPOCH" && (( EPOCH >= 1 )) || usage_err "--epoch must be an integer >= 1"
    [[ -n "$CERT_FILE" ]] || usage_err "--install-cert requires --cert FILE"
    [[ -f "$CERT_FILE" ]] || die "certificate file not found: $CERT_FILE"
    validate_role_and_anchor 0
    if ! cert_summary="$(validate_cert "$CERT_FILE" "$EPOCH" 2>&1)"; then die "certificate invalid: $cert_summary"; fi
    if [[ -n "$CERT_DEST" ]]; then
      CERT_DEST="$(resolve_under "$CERT_DEST")"
    else
      # Same-epoch renewal replaces the path role.json already names; installing a pre-signed
      # N+1 cert for a later --bump uses the secrets/epoch-<N>.cert.json convention.
      role_cert="$(role_field "$ROLE_JSON" control.subkey_certificate_file)"
      role_min="$(role_field "$ROLE_JSON" control.min_epoch)"
      if [[ -n "$role_cert" && ( "$(basename "$role_cert")" == "epoch-$EPOCH.cert.json" || "$role_min" == "$EPOCH" ) ]]; then
        CERT_DEST="$(resolve_under "$role_cert")"
      else
        CERT_DEST="$HUB_DATA/secrets/epoch-$EPOCH.cert.json"
      fi
    fi
    store_abs="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$HUB_DATA/$(role_field "$ROLE_JSON" control.store_dir)")"
    dest_abs="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$CERT_DEST")"
    case "$dest_abs" in "$store_abs"/*) die "certificate destination must not be inside the control store: $CERT_DEST";; esac
    make_dirs "$(dirname "$CERT_DEST")"
    backup=""
    if [[ -f "$CERT_DEST" ]]; then
      if cmp -s "$CERT_FILE" "$CERT_DEST"; then
        echo "hub-ceremony: certificate already installed at $CERT_DEST (unchanged) $cert_summary"
        echo 'hub-ceremony: INSTALL_CERT_OK'
        exit 0
      fi
      backup="$CERT_DEST.bak-$(ts_utc)"
      install -m 0600 "$CERT_DEST" "$backup"; chown_service "$backup"
      echo "hub-ceremony: backed up previous certificate to $backup"
    fi
    tmp="$CERT_DEST.new.$$"
    install -m 0600 "$CERT_FILE" "$tmp"; chown_service "$tmp"
    mv -f "$tmp" "$CERT_DEST"
    validate_cert "$CERT_DEST" "$EPOCH" >/dev/null || die "installed certificate failed validation: $CERT_DEST"
    echo "hub-ceremony: installed certificate $CERT_DEST (0600, owner $SERVICE_USER) epoch=$EPOCH; $cert_summary"
    role_min="$(role_field "$ROLE_JSON" control.min_epoch)"
    if [[ "$role_min" != "$EPOCH" ]]; then
      echo "hub-ceremony: note: role.json min_epoch=$role_min; for a rotation run --bump --expect-epoch $role_min --apply (installs epoch $EPOCH and bumps the store, hub stopped), then restart the hub"
    fi
    echo 'hub-ceremony: INSTALL_CERT_OK'
    ;;

  bump)
    [[ -n "$EXPECT_EPOCH" ]] || usage_err "--bump requires --expect-epoch N"
    is_uint "$EXPECT_EPOCH" && (( EXPECT_EPOCH >= 1 )) || usage_err "--expect-epoch must be an integer >= 1"
    check_device_flags
    validate_role_and_anchor
    N="$EXPECT_EPOCH"; N1=$((N + 1))
    store_rel="$(role_field "$ROLE_JSON" control.store_dir)"
    min_now="$(role_field "$ROLE_JSON" control.min_epoch)"
    [[ -n "$store_rel" ]] || die "role.json: control.store_dir missing"
    [[ "$min_now" == "$N" ]] || die "role.json min_epoch=$min_now != --expect-epoch $N; fix the role file or pass the current epoch"
    ws="$HUB_DATA/$store_rel/workspace.json"
    [[ -f "$ws" ]] || die "control store not migrated: $ws missing (import before bumping)"
    wepoch="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("grant_epoch",""))' "$ws" 2>/dev/null || true)"
    [[ "$wepoch" == "$N" ]] || die "workspace grant_epoch=${wepoch:-<missing>} != --expect-epoch $N (bump is one epoch at a time)"
    [[ -n "$NEXT_KEY_FILE" ]] || NEXT_KEY_FILE="$HUB_DATA/secrets/epoch-$N1.seed"
    [[ -n "$NEXT_CERT_FILE" ]] || NEXT_CERT_FILE="$HUB_DATA/secrets/epoch-$N1.cert.json"
    [[ -f "$NEXT_KEY_FILE" ]] || die "next epoch seed not found: $NEXT_KEY_FILE (place the pre-generated epoch-$N1 seed first)"
    [[ -f "$NEXT_CERT_FILE" ]] || die "next epoch certificate not found: $NEXT_CERT_FILE (run --install-cert --epoch $N1 with the holder cert, or pass --next-cert-file)"
    mode_check_600 "$NEXT_KEY_FILE" || die "next epoch seed $NEXT_KEY_FILE is mode $(stat -c '%a' "$NEXT_KEY_FILE"); expected owner-only (0600)"
    if ! cert_summary="$(validate_cert "$NEXT_CERT_FILE" "$N1" 2>&1)"; then die "next epoch certificate invalid: $cert_summary"; fi
    chown_check "$NEXT_KEY_FILE" || die "next epoch seed $NEXT_KEY_FILE is not owned by $SERVICE_USER"
    # Preserve relative form when the file is under the hub data dir (written as role.json paths).
    next_key_rel="$(python3 - "$HUB_DATA" "$NEXT_KEY_FILE" <<'PY'
import os, sys
hub, p = os.path.realpath(sys.argv[1]), os.path.realpath(sys.argv[2])
print(os.path.relpath(p, hub) if p.startswith(hub + os.sep) else p)
PY
)"
    next_cert_rel="$(python3 - "$HUB_DATA" "$NEXT_CERT_FILE" <<'PY'
import os, sys
hub, p = os.path.realpath(sys.argv[1]), os.path.realpath(sys.argv[2])
print(os.path.relpath(p, hub) if p.startswith(hub + os.sep) else p)
PY
)"
    echo "hub-ceremony: bump plan: store $ws epoch $N -> $N1; role.json subkey_key_file=$next_key_rel subkey_certificate_file=$next_cert_rel min_epoch=$N1; next cert $cert_summary"
    if [[ "$APPLY" -ne 1 ]]; then
      echo 'hub-ceremony: BUMP_DRY_RUN (pass --apply with the hub stopped to update role.json and run --control-bump-epoch)'
      exit 0
    fi
    backup="$ROLE_JSON.bak-epoch-$N-$(ts_utc)"
    install -m 0600 "$ROLE_JSON" "$backup"; chown_service "$backup"
    echo "hub-ceremony: backed up role.json to $backup"
    tmp="$ROLE_JSON.new.$$"
    python3 - "$ROLE_JSON" "$tmp" "$next_key_rel" "$next_cert_rel" "$N1" <<'PY'
import json, os, sys
src, dst, key, cert, epoch = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5])
doc = json.load(open(src, encoding="utf-8"))
doc["control"]["subkey_key_file"] = key
doc["control"]["subkey_certificate_file"] = cert
doc["control"]["min_epoch"] = epoch
with open(dst, "w", encoding="utf-8") as fh:
    json.dump(doc, fh, indent=2); fh.write("\n")
os.chmod(dst, 0o600)
PY
    chown_service "$tmp"; mv -f "$tmp" "$ROLE_JSON"
    echo "hub-ceremony: role.json now points at epoch $N1 (min_epoch=$N1); running --control-bump-epoch --data $HUB_DATA --expect-epoch $N"
    bump_out=""
    rc=0
    bump_out="$(run_device --control-bump-epoch --data "$HUB_DATA" --expect-epoch "$N" 2>&1)" || rc=$?
    if [[ "$rc" -ne 0 ]]; then
      echo "$bump_out" >&2 || true
      # The store was not bumped; restore the previous role file so it matches the store.
      restore_tmp="$ROLE_JSON.restore.$$"
      install -m 0600 "$backup" "$restore_tmp"; chown_service "$restore_tmp"; mv -f "$restore_tmp" "$ROLE_JSON"
      die "device --control-bump-epoch failed (rc=$rc); role.json restored from $backup; store epoch is unchanged (hub must be stopped)"
    fi
    printf '%s\n' "$bump_out"
    grep -Fq "epoch $N -> $N1" <<<"$bump_out" || die "device --control-bump-epoch exited 0 but did not report 'epoch $N -> $N1'; inspect the store before starting the hub"
    new_epoch="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("grant_epoch",""))' "$ws")"
    [[ "$new_epoch" == "$N1" ]] || die "workspace grant_epoch is ${new_epoch:-<missing>} after bump, expected $N1; do not start the hub"
    check_role_custody || die "post-bump custody check failed; inspect before starting the hub"
    echo "hub-ceremony: BUMP_OK epoch $N -> $N1; restart the hub (systemctl restart summrise-hub) so it opens epoch $N1 and publishes the control fact"
    ;;

  set-mesh|clear-mesh)
    if [[ "$MODE" == "set-mesh" ]]; then
      [[ -n "$BROKER" ]] || usage_err "--set-mesh requires --broker <URL>"
      [[ "${#PINS[@]}" -ge 1 ]] || usage_err "--set-mesh requires at least one --pin <64 lowercase hex>"
      [[ "${#PINS[@]}" -le 2 ]] || usage_err "--set-mesh accepts at most two --pin values (the broker key and its rotation key)"
      [[ "$BROKER" =~ ^https?://[^[:space:]]+$ ]] || usage_err "--broker must be an http(s) origin URL (the value from install-mesh-infra.sh)"
      for p in "${PINS[@]}"; do
        [[ "$p" =~ ^[0-9a-f]{64}$ ]] || usage_err "--pin must be 64 lowercase hex (the broker's public key from --print-pin)"
      done
    else
      [[ -z "$BROKER" && "${#PINS[@]}" -eq 0 ]] || usage_err "--clear-mesh takes no --broker or --pin"
    fi
    check_device_flags
    # The mesh record is admin state, not custody: the root anchor is not required for this
    # mode. A configured anchor is still shape-checked when its file is present.
    validate_role_and_anchor 0
    store_rel="$(role_field "$ROLE_JSON" control.store_dir)"
    [[ -n "$store_rel" ]] || die "role.json: control.store_dir missing"
    ws="$HUB_DATA/$store_rel/workspace.json"
    [[ -f "$ws" ]] || die "control store not migrated: $ws missing (import and designate before setting the mesh record)"
    dev_args=(--set-workspace-mesh --data "$HUB_DATA")
    if [[ "$MODE" == "set-mesh" ]]; then
      dev_args+=(--broker "$BROKER")
      for p in "${PINS[@]}"; do dev_args+=(--pin "$p"); done
    else
      dev_args+=(--clear)
    fi
    mesh_out=""
    rc=0
    mesh_out="$(run_device "${dev_args[@]}" 2>&1)" || rc=$?
    if [[ "$rc" -ne 0 ]]; then
      echo "$mesh_out" >&2 || true
      die "device --set-workspace-mesh failed (rc=$rc); stop the hub (control.lock) and ensure the store is hub-bound"
    fi
    printf '%s\n' "$mesh_out"
    if [[ "$MODE" == "set-mesh" ]]; then
      grep -Fq 'workspace mesh set: workspace=' <<<"$mesh_out" || die "unexpected --set-workspace-mesh output: $mesh_out"
      mesh_summary="$(python3 - "$ws" "$BROKER" "${PINS[@]}" <<'PY'
import json, sys
path, broker = sys.argv[1], sys.argv[2]
pins = sys.argv[3:]
try:
    doc = json.load(open(path, encoding="utf-8"))
except Exception as exc:
    sys.exit(f"cannot read {path}: {exc}")
mesh = doc.get("mesh") if isinstance(doc, dict) else None
if not isinstance(mesh, dict):
    sys.exit("workspace.json has no mesh record after the one-shot reported success")
got_broker = mesh.get("broker")
got_pins = mesh.get("pins")
want_broker = broker.rstrip("/")
if got_broker != want_broker:
    sys.exit(f"mesh.broker={got_broker!r} != requested {want_broker!r}")
if got_pins != pins:
    sys.exit(f"mesh.pins={got_pins!r} != requested {pins!r}")
print(f"workspace={doc.get('id', '')} broker={got_broker} pins={','.join(got_pins)}")
PY
)" || die "workspace mesh record did not verify after the one-shot; inspect $ws before starting the hub"
      echo "hub-ceremony: MESH_OK $mesh_summary (record persisted; hub stopped; audit row workspace.mesh)"
      echo "hub-ceremony: next: verify C1 with hub-acceptance.sh; restart the hub (systemctl start summrise-hub) when the window allows"
    else
      grep -Fq 'workspace mesh clear: workspace=' <<<"$mesh_out" || die "unexpected --set-workspace-mesh --clear output: $mesh_out"
      mesh_summary="$(python3 - "$ws" <<'PY'
import json, sys
path = sys.argv[1]
try:
    doc = json.load(open(path, encoding="utf-8"))
except Exception as exc:
    sys.exit(f"cannot read {path}: {exc}")
if not isinstance(doc, dict) or doc.get("mesh") is not None:
    sys.exit("workspace.json still carries a mesh record after --clear")
print(f"workspace={doc.get('id', '')}")
PY
)" || die "workspace mesh record did not clear; inspect $ws before starting the hub"
      if grep -Fq 'cleared=true' <<<"$mesh_out"; then
        echo "hub-ceremony: MESH_CLEARED $mesh_summary (record removed; audit row workspace.mesh)"
      else
        echo "hub-ceremony: MESH_ALREADY_CLEAR $mesh_summary (no record was present; nothing written)"
      fi
    fi
    ;;

  *) usage_err "unknown mode: $MODE" ;;
esac
