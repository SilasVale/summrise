#!/usr/bin/env bash
# First install (or re-provision) of the Linux hub role on the always-on host (`vm2`).
#
# What it does (in apply mode): verifies the signed artifact's sha256 (and optional release sidecar),
# creates the system user/dirs, installs the verified hub binary, renders the systemd unit and
# role.json, enables (but NEVER starts) summrise-hub.service. The unit is rendered from the
# packaging template with the release facts (`--release-version`, `--release-sha`,
# `--release-channel`) so `/health.version` reports `$VERSION`; the hub must not start before the
# control store is migrated and designated (the removed M6 migration runbook (git history)).
#
# It deliberately does not: create or edit `/var/lib/summrise` (the static mirror root), touch
# custody contents or the operator token, start the service, install broker/relay, or edit nginx.
# Those are separate scripts/steps (install-mesh-infra.sh, migrate-control-state.py,
# hub-nginx-switch.sh) run by the operator per the M6 runbook.
#
# Usage:
#   scripts/deploy/install-hub.sh --check-only --binary FILE --sha256 HEX --version X.Y.Z --min-epoch N
#   scripts/deploy/install-hub.sh --render-role-json [--role-json-out PATH] --min-epoch N [...]
#   scripts/deploy/install-hub.sh --dry-run --binary FILE --sha256 HEX --version X.Y.Z --min-epoch N
#   sudo scripts/deploy/install-hub.sh --binary FILE --sha256 HEX --version X.Y.Z --min-epoch N [...]
#
# The hub role file names the root anchor (`control.root_public_key_file`, default
# `secrets/root.pub`, relative to the data dir). `--root-public-key-file FILE` installs a
# 64-lowercase-hex anchor file as `<data>/secrets/root.pub` (0600, owner summrise); without it the
# operator must place that file before the hub starts (or pass `--no-root-anchor` for a build whose
# compiled build pin is the only anchor). The anchor is public; the root seed is never on the hub.
#
# Exit codes: 0 ok (check/dry-run passed, or apply succeeded), 1 refusal/failure, 2 usage error.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/hub-unit.sh
. "$SCRIPT_DIR/lib/hub-unit.sh"
TEMPLATE="$ROOT/deploy/hub/role.json.template"
UNIT_SOURCE="$ROOT/packaging/linux/summrise-hub.service"

MODE="apply" # apply | check | dry-run | render
BINARY="" SHA256="" VERSION="" SIDECAR="" RELEASE_PUBLIC_KEY="" CHANNEL="canary" RELEASE_CMD="summrise-release"
ROOT_PUBLIC_KEY_FILE="" ROOT_ANCHOR_REL="secrets/root.pub" NO_ROOT_ANCHOR=0 FORCE_ROOT_ANCHOR=0
INSTALL_DIR="/opt/summrise-hub" DATA_DIR="/var/lib/summrise-hub" MIRROR_ROOT="/var/lib/summrise"
SERVICE_USER="summrise" SERVICE_GROUP="summrise"
ENTRY_BIND="127.0.0.1:7736" ALLOWED_HOST="console.saisi.online" TRUSTED_PROXY="127.0.0.1"
STORE_DIR="control" SUBKEY_KEY_FILE="" SUBKEY_CERT_FILE="" MIN_EPOCH="" LOCAL_PORT="7737"
RELAY="100.85.163.159:8444" NO_RELAY=0
ROLE_JSON="" FORCE_ROLE_JSON=0 ROLE_JSON_OUT=""
UNIT_DIR="/etc/systemd/system" NO_ENABLE=0 ALLOW_UNPRIVILEGED=0
EVIDENCE_DIR=""
SYSTEMCTL_CMD="${SYSTEMCTL_CMD:-systemctl}"

usage() {
  sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
}
die() { printf 'install-hub: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'install-hub: %s\n' "$*" >&2; exit 2; }
is_hex64() { [[ "$1" =~ ^[0-9a-fA-F]{64}$ ]]; }
is_version() { [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; }
is_loopback() { [[ "$1" =~ ^127\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}:[0-9]{1,5}$ || "$1" =~ ^\[::1\]:[0-9]{1,5}$ ]]; }
is_loopback_host() { [[ "$1" =~ ^127\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}$ || "$1" == "::1" || "$1" == "[::1]" ]]; }
is_host() { [[ "$1" =~ ^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$ ]] && [[ "$1" != *..* ]]; }
sha_of() { sha256sum "$1" | awk '{print $1}'; }
canon() { python3 -c 'import os,sys; print(os.path.realpath(os.path.abspath(sys.argv[1])))' "$1"; }
anchor_error() { validate_anchor_file "$1" 2>&1; }
validate_anchor_file() { # validate_anchor_file <path>: one 64-lowercase-hex public key, optional newline
  python3 - "$1" <<'PY'
import re, sys
path = sys.argv[1]
try:
    text = open(path, encoding="utf-8").read()
except OSError as exc:
    sys.exit(f"cannot read root anchor {path}: {exc}")
if not re.fullmatch(r"[0-9a-f]{64}\n?", text):
    sys.exit(f"root anchor {path} must hold one 64-lowercase-hex Ed25519 public key (optional trailing newline)")
PY
}

while [ $# -gt 0 ]; do
  case "$1" in
    --check-only) MODE="check" ;;
    --dry-run) MODE="dry-run" ;;
    --render-role-json) MODE="render" ;;
    --role-json-out) [ $# -ge 2 ] || usage_err "--role-json-out needs a path"; ROLE_JSON_OUT="$2"; shift ;;
    --binary) [ $# -ge 2 ] || usage_err "--binary needs a path"; BINARY="$2"; shift ;;
    --sha256) [ $# -ge 2 ] || usage_err "--sha256 needs hex"; SHA256="$2"; shift ;;
    --version) [ $# -ge 2 ] || usage_err "--version needs X.Y.Z"; VERSION="$2"; shift ;;
    --sidecar) [ $# -ge 2 ] || usage_err "--sidecar needs a path"; SIDECAR="$2"; shift ;;
    --release-public-key) [ $# -ge 2 ] || usage_err "--release-public-key needs 64-hex"; RELEASE_PUBLIC_KEY="$2"; shift ;;
    --channel) [ $# -ge 2 ] || usage_err "--channel needs a value"; CHANNEL="$2"; shift ;;
    --release-cmd) [ $# -ge 2 ] || usage_err "--release-cmd needs a command"; RELEASE_CMD="$2"; shift ;;
    --root-public-key-file) [ $# -ge 2 ] || usage_err "--root-public-key-file needs a path"; ROOT_PUBLIC_KEY_FILE="$2"; shift ;;
    --no-root-anchor) NO_ROOT_ANCHOR=1 ;;
    --force-root-anchor) FORCE_ROOT_ANCHOR=1 ;;
    --install-dir) [ $# -ge 2 ] || usage_err "--install-dir needs a path"; INSTALL_DIR="$2"; shift ;;
    --data-dir) [ $# -ge 2 ] || usage_err "--data-dir needs a path"; DATA_DIR="$2"; shift ;;
    --mirror-root) [ $# -ge 2 ] || usage_err "--mirror-root needs a path"; MIRROR_ROOT="$2"; shift ;;
    --user) [ $# -ge 2 ] || usage_err "--user needs a name"; SERVICE_USER="$2"; shift ;;
    --group) [ $# -ge 2 ] || usage_err "--group needs a name"; SERVICE_GROUP="$2"; shift ;;
    --entry-bind) [ $# -ge 2 ] || usage_err "--entry-bind needs addr"; ENTRY_BIND="$2"; shift ;;
    --allowed-host) [ $# -ge 2 ] || usage_err "--allowed-host needs a hostname"; ALLOWED_HOST="$2"; shift ;;
    --trusted-proxy) [ $# -ge 2 ] || usage_err "--trusted-proxy needs an address"; TRUSTED_PROXY="$2"; shift ;;
    --store-dir) [ $# -ge 2 ] || usage_err "--store-dir needs a relative name"; STORE_DIR="$2"; shift ;;
    --subkey-key-file) [ $# -ge 2 ] || usage_err "--subkey-key-file needs a path"; SUBKEY_KEY_FILE="$2"; shift ;;
    --subkey-certificate-file) [ $# -ge 2 ] || usage_err "--subkey-certificate-file needs a path"; SUBKEY_CERT_FILE="$2"; shift ;;
    --min-epoch) [ $# -ge 2 ] || usage_err "--min-epoch needs an integer"; MIN_EPOCH="$2"; shift ;;
    --local-port) [ $# -ge 2 ] || usage_err "--local-port needs a port"; LOCAL_PORT="$2"; shift ;;
    --relay) [ $# -ge 2 ] || usage_err "--relay needs host:port"; RELAY="$2"; shift ;;
    --no-relay) NO_RELAY=1 ;;
    --role-json) [ $# -ge 2 ] || usage_err "--role-json needs a path"; ROLE_JSON="$2"; shift ;;
    --force-role-json) FORCE_ROLE_JSON=1 ;;
    --systemd-dir) [ $# -ge 2 ] || usage_err "--systemd-dir needs a path"; UNIT_DIR="$2"; shift ;;
    --unit-dir) [ $# -ge 2 ] || usage_err "--unit-dir needs a path"; UNIT_DIR="$2"; shift ;;
    --no-enable) NO_ENABLE=1 ;;
    --systemctl-cmd) [ $# -ge 2 ] || usage_err "--systemctl-cmd needs a command"; SYSTEMCTL_CMD="$2"; shift ;;
    --allow-unprivileged) ALLOW_UNPRIVILEGED=1 ;;
    --evidence-dir) [ $# -ge 2 ] || usage_err "--evidence-dir needs a path"; EVIDENCE_DIR="$2"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

# --- argument validation -----------------------------------------------------
is_loopback "$ENTRY_BIND" || die "--entry-bind must be a loopback address (got '$ENTRY_BIND'); the reverse proxy owns TLS"
is_loopback_host "$TRUSTED_PROXY" || die "--trusted-proxy must be loopback (got '$TRUSTED_PROXY')"
is_host "$ALLOWED_HOST" || die "--allowed-host must be a lowercase hostname without scheme/port (got '$ALLOWED_HOST')"
[[ "$STORE_DIR" =~ ^[A-Za-z0-9._-]+$ && "$STORE_DIR" != "." && "$STORE_DIR" != ".." ]] || die "--store-dir must be a simple relative directory name (got '$STORE_DIR')"
[[ "$LOCAL_PORT" =~ ^[0-9]+$ ]] && (( LOCAL_PORT >= 1 && LOCAL_PORT <= 65535 )) || die "--local-port must be 1-65535 (got '$LOCAL_PORT')"
[[ "$ENTRY_BIND" =~ :([0-9]+)$ ]] && { p="${BASH_REMATCH[1]}"; (( p >= 1 && p <= 65535 )) || die "entry port out of range in '$ENTRY_BIND'"; }
if [[ -n "$RELAY" ]]; then
  [[ "$RELAY" =~ ^[^:]+:[0-9]+$ ]] || die "--relay must be host:port (got '$RELAY')"
  rp="${RELAY##*:}"; (( rp >= 1 && rp <= 65535 )) || die "relay port out of range in '$RELAY'"
fi
[[ -n "$MIN_EPOCH" ]] || die "--min-epoch N is required (migrated workspace grant_epoch; running install-hub without it would render an invalid role.json)"
[[ "$MIN_EPOCH" =~ ^[0-9]+$ ]] || die "--min-epoch must be a non-negative integer (got '$MIN_EPOCH')"
[[ "$CHANNEL" == "canary" || "$CHANNEL" == "stable" ]] || die "--channel must be canary or stable (got '$CHANNEL')"
[[ "$NO_ROOT_ANCHOR" -eq 0 || "$FORCE_ROOT_ANCHOR" -eq 0 ]] || usage_err "--no-root-anchor and --force-root-anchor are mutually exclusive"
[[ -z "$ROOT_PUBLIC_KEY_FILE" || "$NO_ROOT_ANCHOR" -eq 0 ]] || usage_err "--root-public-key-file and --no-root-anchor are mutually exclusive"
[[ -z "$ROLE_JSON" || -z "$ROOT_PUBLIC_KEY_FILE" ]] || usage_err "--role-json cannot be combined with --root-public-key-file (place the anchor at the path role.json names)"
[[ -z "$ROLE_JSON" || "$NO_ROOT_ANCHOR" -eq 0 ]] || usage_err "--role-json cannot be combined with --no-root-anchor (role.json owns the anchor field)"
if [[ -z "$SUBKEY_KEY_FILE" ]]; then SUBKEY_KEY_FILE="secrets/epoch-${MIN_EPOCH}.seed"; fi
if [[ -z "$SUBKEY_CERT_FILE" ]]; then SUBKEY_CERT_FILE="secrets/epoch-${MIN_EPOCH}.cert.json"; fi
[[ "$SUBKEY_KEY_FILE" != "$SUBKEY_CERT_FILE" ]] || die "--subkey-key-file and --subkey-certificate-file must differ"
[[ "$ROLE_JSON" != "" || "$MIN_EPOCH" != "" ]] || usage_err "missing --min-epoch"

# Mirror-root collision: the hub data dir must never be /var/lib/summrise or inside it.
C_INSTALL="$(canon "$INSTALL_DIR")"; C_DATA="$(canon "$DATA_DIR")"; C_MIRROR="$(canon "$MIRROR_ROOT")"
case "$C_DATA/" in
  "$C_MIRROR/"*) die "hub data dir '$DATA_DIR' is inside the static mirror root '$MIRROR_ROOT'; choose a separate dir" ;;
esac
case "$C_MIRROR/" in
  "$C_DATA/"*) die "static mirror root '$MIRROR_ROOT' is inside the hub data dir '$DATA_DIR'" ;;
esac
[[ "$C_INSTALL" != "$C_DATA" ]] || die "install dir and data dir must differ"
case "$C_INSTALL/" in "$C_DATA/"*) die "install dir '$INSTALL_DIR' must not be inside data dir '$DATA_DIR'" ;; esac
[[ -f "$UNIT_SOURCE" ]] || die "missing unit source $UNIT_SOURCE"

sidecar_verify() {
  local artifact="$1" sidecar="$2" pubkey="$3" version="$4" channel="$5"
  [[ -n "$sidecar" ]] || return 0
  [[ -n "$pubkey" ]] || die "--sidecar requires --release-public-key (64-hex)"
  is_hex64 "$pubkey" || die "--release-public-key must be 64 hex (got '$pubkey')"
  [[ "$channel" == "canary" || "$channel" == "stable" ]] || die "--channel must be canary or stable"
  local cmd="$RELEASE_CMD"
  if [[ "$cmd" == */* ]]; then [[ -x "$cmd" ]] || die "release verifier '$cmd' is not executable"; else command -v "$cmd" >/dev/null 2>&1 || die "release verifier '$cmd' not found on PATH (pass --release-cmd PATH)"; fi
  "$cmd" verify-artifact --artifact "$artifact" --sidecar "$sidecar" --public-key "$pubkey" --version "$version" --channel "$channel" >/dev/null \
    || die "signed sidecar verification failed for $(basename "$artifact") (summrise-release verify-artifact)"
}

# --- role.json rendering -----------------------------------------------------
if [[ "$NO_ROOT_ANCHOR" -eq 1 ]]; then ROOT_ANCHOR_REL=""; fi

render_role_json() {
  python3 - "$TEMPLATE" "$ENTRY_BIND" "$ALLOWED_HOST" "$TRUSTED_PROXY" "$STORE_DIR" "$SUBKEY_KEY_FILE" "$SUBKEY_CERT_FILE" "$MIN_EPOCH" "$ROOT_ANCHOR_REL" <<'PY'
import json, sys
tpl, bind, host, proxy, store, key, cert, epoch, root = sys.argv[1:10]
text = open(tpl, encoding="utf-8").read()
if not root:
    text = "\n".join(line for line in text.splitlines() if "__ROOT_PUBLIC_KEY_FILE__" not in line) + "\n"
for placeholder, value in (
    ("__ENTRY_BIND__", bind), ("__ALLOWED_HOST__", host), ("__TRUSTED_PROXY__", proxy),
    ("__STORE_DIR__", store), ("__SUBKEY_KEY_FILE__", key),
    ("__SUBKEY_CERTIFICATE_FILE__", cert), ("__ROOT_PUBLIC_KEY_FILE__", root),
    ("__MIN_EPOCH__", epoch),
):
    text = text.replace(placeholder, value)
doc = json.loads(text)
assert doc["role"] == "hub"
assert doc["entry"]["bind"] == bind and doc["entry"]["allowed_hosts"] == [host]
assert doc["control"]["store_dir"] == store and doc["control"]["min_epoch"] == int(epoch)
if root:
    assert doc["control"]["root_public_key_file"] == root
else:
    assert "root_public_key_file" not in doc["control"]
print(json.dumps(doc, indent=2))
PY
}

if [[ "$MODE" == "render" ]]; then
  rendered="$(render_role_json)"
  if [[ -n "$ROLE_JSON_OUT" ]]; then
    umask 077
    printf '%s\n' "$rendered" >"$ROLE_JSON_OUT"
    chmod 0600 "$ROLE_JSON_OUT"
    printf 'install-hub: wrote role template to %s (0600)\n' "$ROLE_JSON_OUT" >&2
  else
    printf '%s\n' "$rendered"
  fi
  exit 0
fi

# --- binary / sidecar verification (always required, before any host action) --
[[ -n "$BINARY" ]] || usage_err "--binary PATH is required"
[[ -f "$BINARY" ]] || die "no binary at '$BINARY'"
is_hex64 "$SHA256" || usage_err "--sha256 must be the artifact's 64-hex sha256"
is_version "$VERSION" || usage_err "--version must be X.Y.Z"
SHA256="$(printf '%s' "$SHA256" | tr 'A-F' 'a-f')"
actual_sha="$(sha_of "$BINARY")"
[[ "$actual_sha" == "$SHA256" ]] || die "binary sha256 mismatch: got $actual_sha, expected $SHA256 (refusing before any change)"
sidecar_verify "$BINARY" "$SIDECAR" "$RELEASE_PUBLIC_KEY" "$VERSION" "$CHANNEL"

if [[ -n "$ROLE_JSON" ]]; then
  [[ -f "$ROLE_JSON" ]] || die "--role-json '$ROLE_JSON' does not exist"
  python3 - "$ROLE_JSON" <<'PY' || die "--role-json is not a valid hub role file: $ROLE_JSON"
import json, re, sys
doc = json.load(open(sys.argv[1], encoding="utf-8"))
assert doc.get("role") == "hub", "role must be hub"
entry, control = doc.get("entry"), doc.get("control")
assert isinstance(entry, dict) and isinstance(control, dict), "entry and control are required"
assert re.match(r"^(127\.\d+\.\d+\.\d+|\[::1\]):\d+$", str(entry.get("bind", ""))), "entry.bind must be loopback"
assert isinstance(entry.get("allowed_hosts"), list) and entry["allowed_hosts"], "entry.allowed_hosts must be non-empty"
assert control.get("store_dir"), "control.store_dir is required"
assert "min_epoch" in control and isinstance(control["min_epoch"], int), "control.min_epoch is required"
root = control.get("root_public_key_file")
if root is not None:
    assert isinstance(root, str) and root.strip(), "control.root_public_key_file must be a non-empty path"
    store = str(control["store_dir"]).rstrip("/")
    if not root.startswith("/") and (root == store or root.startswith(store + "/")):
        raise SystemExit("control.root_public_key_file must not be inside control.store_dir")
PY
  echo "install-hub: using operator-provided $ROLE_JSON (its control/custody paths take precedence over flags)"
fi

# --- root anchor plan (before any change) ------------------------------------
# The anchor is public (64 lowercase hex); the root seed never lives on the hub. Without
# `--no-root-anchor`, role.json names `<data>/secrets/root.pub`. `--root-public-key-file FILE`
# installs that source there (0600); otherwise the operator places it before the hub starts.
ANCHOR_TARGET="" ANCHOR_SOURCE="" ANCHOR_MISSING=0
if [[ -z "$ROLE_JSON" && -n "$ROOT_ANCHOR_REL" ]]; then
  ANCHOR_TARGET="$DATA_DIR/$ROOT_ANCHOR_REL"
  if [[ -n "$ROOT_PUBLIC_KEY_FILE" ]]; then
    [[ -f "$ROOT_PUBLIC_KEY_FILE" ]] || die "--root-public-key-file '$ROOT_PUBLIC_KEY_FILE' does not exist"
    if ! err="$(anchor_error "$ROOT_PUBLIC_KEY_FILE")"; then die "$err"; fi
    c_src="$(canon "$ROOT_PUBLIC_KEY_FILE")"; c_tgt="$(canon "$ANCHOR_TARGET")"
    if [[ "$c_src" != "$c_tgt" ]]; then
      ANCHOR_SOURCE="$ROOT_PUBLIC_KEY_FILE"
      if [[ -f "$ANCHOR_TARGET" ]] && ! cmp -s "$ROOT_PUBLIC_KEY_FILE" "$ANCHOR_TARGET" && [[ "$FORCE_ROOT_ANCHOR" -ne 1 ]]; then
        die "existing root anchor at $ANCHOR_TARGET differs from --root-public-key-file; refusing to replace custody facts without --force-root-anchor"
      fi
    elif [[ "$MODE" != "render" ]]; then
      if ! err="$(anchor_error "$ANCHOR_TARGET")"; then die "$err"; fi
    fi
  elif [[ -f "$ANCHOR_TARGET" ]]; then
    if ! err="$(anchor_error "$ANCHOR_TARGET")"; then die "$err"; fi
  else
    ANCHOR_MISSING=1
  fi
elif [[ -n "$ROLE_JSON" ]]; then
  ANCHOR_REL_FROM_ROLE="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["control"].get("root_public_key_file") or "")' "$ROLE_JSON")"
  if [[ -n "$ANCHOR_REL_FROM_ROLE" ]]; then
    case "$ANCHOR_REL_FROM_ROLE" in
      /*) ANCHOR_TARGET="$ANCHOR_REL_FROM_ROLE" ;;
      *) ANCHOR_TARGET="$DATA_DIR/$ANCHOR_REL_FROM_ROLE" ;;
    esac
    if [[ -f "$ANCHOR_TARGET" ]]; then
      if ! err="$(anchor_error "$ANCHOR_TARGET")"; then die "$err"; fi
    else
      ANCHOR_MISSING=1
    fi
  fi
fi

# --- existing install state --------------------------------------------------
if [[ -f "$INSTALL_DIR/summrise-device" ]]; then
  existing_sha="$(sha_of "$INSTALL_DIR/summrise-device")"
  if [[ "$existing_sha" != "$SHA256" ]]; then
    die "a different binary already exists at $INSTALL_DIR/summrise-device (sha $existing_sha); upgrades/rollbacks use scripts/deploy/deploy-hub.sh"
  fi
  echo "install-hub: $INSTALL_DIR/summrise-device already has sha $SHA256 (re-provisioning unit/role only)"
fi

if [[ "$MODE" == "apply" && "$(id -u)" -ne 0 && "$ALLOW_UNPRIVILEGED" -ne 1 ]]; then
  die "run as root (creates a system user, /opt and /var/lib dirs, and systemd units); tests use --allow-unprivileged with temp dirs"
fi

# --- plan / dry-run ----------------------------------------------------------
if [[ "$MODE" == "check" || "$MODE" == "dry-run" ]]; then
  unit_preview="$(mktemp "${TMPDIR:-/tmp}/summrise-hub-unit.XXXXXX")"
  hub_unit_render "$UNIT_SOURCE" "$unit_preview" "$INSTALL_DIR" "$DATA_DIR" "$SERVICE_USER" \
    "$SERVICE_GROUP" "$LOCAL_PORT" "$RELAY" "$NO_RELAY" "" \
    "$VERSION" "$SHA256" "$CHANNEL" || { rm -f "$unit_preview"; die "unit template render failed"; }
  echo "install-hub: unit release facts: --release-version $VERSION --release-sha $SHA256 --release-channel $CHANNEL"
  rm -f "$unit_preview"
  echo "install-hub: binary $BINARY version $VERSION sha256 $SHA256"
  echo "install-hub: install=$INSTALL_DIR data=$DATA_DIR user=$SERVICE_USER group=$SERVICE_GROUP"
  echo "install-hub: entry=$ENTRY_BIND allowed_host=$ALLOWED_HOST trusted_proxy=$TRUSTED_PROXY store_dir=$STORE_DIR min_epoch=$MIN_EPOCH"
  echo "install-hub: subkey_key_file=${SUBKEY_KEY_FILE} subkey_certificate_file=${SUBKEY_CERT_FILE} local_port=$LOCAL_PORT relay=${RELAY:-<none>}"
  if [[ -n "$ANCHOR_TARGET" ]]; then
    if [[ -n "$ANCHOR_SOURCE" ]]; then echo "install-hub: root_anchor_file=$ROOT_ANCHOR_REL (source $ANCHOR_SOURCE; will install 0600 at $ANCHOR_TARGET)"
    elif [[ -f "$ANCHOR_TARGET" ]]; then echo "install-hub: root_anchor_file=$ROOT_ANCHOR_REL (present at $ANCHOR_TARGET)"
    else echo "install-hub: root_anchor_file=$ROOT_ANCHOR_REL (ABSENT at $ANCHOR_TARGET: place it before the hub starts)"; fi
  else
    echo "install-hub: root_anchor_file=(none: compiled build pin is the anchor)"
  fi
  echo "install-hub: unit=$UNIT_DIR/summrise-hub.service; role.json=$DATA_DIR/role.json; will NOT start the service"
  if [[ -n "$ROLE_JSON" ]]; then echo "install-hub: role.json source=$ROLE_JSON"; else echo "install-hub: role.json rendered from $TEMPLATE"; fi
  if [[ -f "$DATA_DIR/role.json" ]]; then
    if [[ -n "$ROLE_JSON" ]]; then new_role="$(cat "$ROLE_JSON")"; else new_role="$(render_role_json)"; fi
    if [[ "$(printf '%s' "$new_role" | sha256sum | awk '{print $1}')" != "$(sha_of "$DATA_DIR/role.json")" ]]; then
      if [[ "$FORCE_ROLE_JSON" -eq 1 ]]; then echo "install-hub: existing $DATA_DIR/role.json differs; --force-role-json would replace it"
      else
        printf 'install-hub: existing %s differs; apply would refuse (pass --force-role-json to replace)\n' "$DATA_DIR/role.json" >&2
        if [[ "$MODE" == "check" ]]; then exit 1; fi
      fi
    fi
  fi
  if [[ "$MODE" == "check" ]]; then echo 'install-hub: CHECK_OK (no changes made)'; exit 0; fi
  echo 'install-hub: DRY-RUN_OK (no changes made)'
  exit 0
fi

# --- apply -------------------------------------------------------------------
if ! id "$SERVICE_USER" >/dev/null 2>&1; then
  if [[ "$(id -u)" -eq 0 ]]; then
    getent group "$SERVICE_GROUP" >/dev/null 2>&1 || groupadd --system "$SERVICE_GROUP"
    useradd --system --home-dir "$DATA_DIR" --shell /usr/sbin/nologin --gid "$SERVICE_GROUP" "$SERVICE_USER"
    echo "install-hub: created system user $SERVICE_USER"
  else
    die "user '$SERVICE_USER' does not exist and this is not root"
  fi
fi
chown_target() { if [[ "$(id -u)" -eq 0 ]]; then chown "$SERVICE_USER:$SERVICE_GROUP" "$@"; fi; }

install -d -m 0755 "$INSTALL_DIR"
install -d -m 0700 "$DATA_DIR"
for sub in "$STORE_DIR" secrets mesh import evidence; do
  install -d -m 0700 "$DATA_DIR/$sub"
  chown_target "$DATA_DIR/$sub"
done
chown_target "$DATA_DIR"

# Root anchor (public key; never the root seed). Copy before the binary/role so a failed copy
# leaves no half-installed role file pointing at an older anchor.
if [[ -n "$ANCHOR_SOURCE" ]]; then
  anchor_tmp="$DATA_DIR/.root.pub.new.$$"
  install -m 0600 "$ANCHOR_SOURCE" "$anchor_tmp"
  chown_target "$anchor_tmp"
  mv -f "$anchor_tmp" "$ANCHOR_TARGET"
  echo "install-hub: installed root anchor $(basename "$ANCHOR_TARGET") (0600) from $ANCHOR_SOURCE"
elif [[ "$ANCHOR_MISSING" -eq 1 ]]; then
  echo "install-hub: NOTE root anchor absent at $ANCHOR_TARGET; place the holder public key there (0600, owner $SERVICE_USER) before the hub starts" >&2
fi

# Binary: atomic replace (only reachable when absent or identical; the differing case refused above).
tmp_bin="$INSTALL_DIR/.summrise-device.new.$$"
install -m 0755 "$BINARY" "$tmp_bin"
chown_target "$tmp_bin"
mv -f "$tmp_bin" "$INSTALL_DIR/summrise-device"
echo "install-hub: installed $INSTALL_DIR/summrise-device sha $SHA256 (version $VERSION)"

# role.json
role_tmp="$DATA_DIR/.role.json.new.$$"
if [[ -n "$ROLE_JSON" ]]; then
  install -m 0600 "$ROLE_JSON" "$role_tmp"
else
  umask 077
  render_role_json >"$role_tmp"
  chmod 0600 "$role_tmp"
fi
chown_target "$role_tmp"
if [[ -f "$DATA_DIR/role.json" ]] && ! cmp -s "$DATA_DIR/role.json" "$role_tmp"; then
  if [[ "$FORCE_ROLE_JSON" -ne 1 ]]; then rm -f "$role_tmp"; die "existing $DATA_DIR/role.json differs; refusing to overwrite without --force-role-json"; fi
  echo "install-hub: replacing differing $DATA_DIR/role.json (--force-role-json)" >&2
fi
mv -f "$role_tmp" "$DATA_DIR/role.json"
chmod 0600 "$DATA_DIR/role.json"
echo "install-hub: wrote $DATA_DIR/role.json (0600)"

# Unit render
unit_tmp="$UNIT_DIR/.summrise-hub.service.new.$$"
mkdir -p "$UNIT_DIR"
hub_unit_render "$UNIT_SOURCE" "$unit_tmp" "$INSTALL_DIR" "$DATA_DIR" "$SERVICE_USER" \
  "$SERVICE_GROUP" "$LOCAL_PORT" "$RELAY" "$NO_RELAY" "" \
  "$VERSION" "$SHA256" "$CHANNEL" || { rm -f "$unit_tmp"; die "unit template render failed"; }
chmod 0644 "$unit_tmp"
if [[ -f "$UNIT_DIR/summrise-hub.service" ]] && ! cmp -s "$UNIT_DIR/summrise-hub.service" "$unit_tmp"; then
  cp -p "$UNIT_DIR/summrise-hub.service" "$UNIT_DIR/summrise-hub.service.bak-$(date -u +%Y%m%dT%H%M%SZ)"
fi
mv -f "$unit_tmp" "$UNIT_DIR/summrise-hub.service"
echo "install-hub: installed $UNIT_DIR/summrise-hub.service (release-version $VERSION release-sha $SHA256 release-channel $CHANNEL)"

"$SYSTEMCTL_CMD" daemon-reload
if [[ "$NO_ENABLE" -ne 1 ]]; then
  "$SYSTEMCTL_CMD" enable summrise-hub.service
  echo "install-hub: enabled summrise-hub.service (NOT started: migrate + designate first)"
else
  echo "install-hub: --no-enable given; unit installed but not enabled"
fi

if [[ -z "$EVIDENCE_DIR" && -d "$DATA_DIR/evidence" ]]; then EVIDENCE_DIR="$DATA_DIR/evidence"; fi
if [[ -n "$EVIDENCE_DIR" ]]; then
  mkdir -p "$EVIDENCE_DIR"
  ts="$(date -u +%Y%m%dT%H%M%SZ)"
  anchor_evidence="${ROOT_ANCHOR_REL:-}"
  if [[ -n "$ROLE_JSON" ]]; then anchor_evidence="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["control"].get("root_public_key_file") or "")' "$ROLE_JSON")"; fi
  anchor_present="false"; [[ -n "$ANCHOR_TARGET" && -f "$ANCHOR_TARGET" ]] && anchor_present="true"
  python3 - "$EVIDENCE_DIR/install-$ts.json" "$VERSION" "$SHA256" "$INSTALL_DIR" "$DATA_DIR" "$SERVICE_USER" "$SERVICE_GROUP" "$ENTRY_BIND" "$ALLOWED_HOST" "$STORE_DIR" "$MIN_EPOCH" "$LOCAL_PORT" "$ROLE_JSON" "$CHANNEL" "$UNIT_DIR/summrise-hub.service" "$anchor_evidence" "$anchor_present" <<'PY'
import json, sys, datetime
out, version, sha, install, data, user, group, bind, host, store, epoch, port, role, channel, unit, anchor, anchor_present = sys.argv[1:18]
doc = {"action": "install-hub", "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
       "version": version, "binary_sha256": sha, "install_dir": install, "data_dir": data,
       "user": user, "group": group, "entry_bind": bind, "allowed_host": host, "store_dir": store,
       "min_epoch": int(epoch), "local_port": int(port), "role_json_source": role or "rendered",
       "root_anchor_file": anchor or None, "root_anchor_present": anchor_present == "true",
       "release_version": version, "release_sha256": sha, "release_channel": channel,
       "unit": unit}
open(out, "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
  chmod 0600 "$EVIDENCE_DIR"/install-"$ts".json 2>/dev/null || true
  echo "install-hub: wrote evidence $EVIDENCE_DIR/install-$ts.json"
fi

cat <<EOF
install-hub: OK
next steps (see the removed M6 migration runbook (git history)):
  1. place custody files under $DATA_DIR/secrets (0600, owner $SERVICE_USER): epoch-$MIN_EPOCH.seed/.cert.json
     and the public root anchor at ${ANCHOR_TARGET:-$DATA_DIR/secrets/root.pub} unless --no-root-anchor
  2. copy the 7 console state files into $DATA_DIR/$STORE_DIR with scripts/deploy/migrate-control-state.py
  3. run: $INSTALL_DIR/summrise-device --designate-hub --data $DATA_DIR   (service stopped)
  4. start: systemctl enable --now summrise-hub.service
  5. verify: curl -sS -H 'Host: $ALLOWED_HOST' http://$ENTRY_BIND/health
EOF
