#!/usr/bin/env bash
# Install the standalone mesh infrastructure (B4) on the hub host: `summrise-broker` + `summrise-relay`.
#
#   scripts/deploy/install-mesh-infra.sh --check-only --broker-binary ... --relay-binary ... [...]
#   scripts/deploy/install-mesh-infra.sh --dry-run | apply (root) ...
#
# Verifies both binary sha256s (and optional release sidecars), installs them alongside the hub
# binary under /opt/summrise-hub, mints the broker TLS identity **once** (never overwrites an
# existing identity; a second run only prints the pin), verifies an expected pin when given, records
# the public pin, renders/enables/starts summrise-broker.service and summrise-relay.service.
#
# Tailnet-only: both binds must be a non-wildcard, non-loopback host:port; `--allow-public-bind` is
# never emitted. No STUN reflector exists in 2.1.0 (D8): none is installed or claimed.
# No identity bytes are ever printed; only the public pin.
#
# Exit codes: 0 ok, 1 refusal/failure, 2 usage error.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MODE="apply" # apply | check | dry-run

BROKER_BIN="" BROKER_SHA="" RELAY_BIN="" RELAY_SHA="" VERSION=""
BROKER_SIDECAR="" RELAY_SIDECAR="" RELEASE_PUBLIC_KEY="" CHANNEL="canary" RELEASE_CMD="summrise-release"
INSTALL_DIR="/opt/summrise-hub" DATA_DIR="/var/lib/summrise-hub" MESH_DIR="" IDENTITY=""
BROKER_BIND="100.85.163.159:8443" RELAY_BIND="100.85.163.159:8444"
SERVICE_USER="summrise" SERVICE_GROUP="summrise" UNIT_DIR="/etc/systemd/system"
EXPECT_PIN="" PIN_OUT="" NO_START=0 FORCE=0 ALLOW_UNPRIVILEGED=0
SYSTEMCTL_CMD="${SYSTEMCTL_CMD:-systemctl}"

die() { printf 'install-mesh-infra: %s\n' "$*" >&2; exit 1; }
usage_err() { printf 'install-mesh-infra: %s\n' "$*" >&2; exit 2; }
usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }
is_hex64() { [[ "$1" =~ ^[0-9a-fA-F]{64}$ ]]; }
is_version() { [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; }
sha_of() { sha256sum "$1" | awk '{print $1}'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --check-only) MODE="check" ;;
    --dry-run) MODE="dry-run" ;;
    --broker-binary) [ $# -ge 2 ] || usage_err "--broker-binary needs a path"; BROKER_BIN="$2"; shift ;;
    --broker-sha256) [ $# -ge 2 ] || usage_err "--broker-sha256 needs hex"; BROKER_SHA="$2"; shift ;;
    --relay-binary) [ $# -ge 2 ] || usage_err "--relay-binary needs a path"; RELAY_BIN="$2"; shift ;;
    --relay-sha256) [ $# -ge 2 ] || usage_err "--relay-sha256 needs hex"; RELAY_SHA="$2"; shift ;;
    --version) [ $# -ge 2 ] || usage_err "--version needs X.Y.Z"; VERSION="$2"; shift ;;
    --broker-sidecar) [ $# -ge 2 ] || usage_err "--broker-sidecar needs a path"; BROKER_SIDECAR="$2"; shift ;;
    --relay-sidecar) [ $# -ge 2 ] || usage_err "--relay-sidecar needs a path"; RELAY_SIDECAR="$2"; shift ;;
    --release-public-key) [ $# -ge 2 ] || usage_err "--release-public-key needs 64-hex"; RELEASE_PUBLIC_KEY="$2"; shift ;;
    --channel) [ $# -ge 2 ] || usage_err "--channel needs canary|stable"; CHANNEL="$2"; shift ;;
    --release-cmd) [ $# -ge 2 ] || usage_err "--release-cmd needs a command"; RELEASE_CMD="$2"; shift ;;
    --install-dir) [ $# -ge 2 ] || usage_err "--install-dir needs a path"; INSTALL_DIR="$2"; shift ;;
    --data-dir) [ $# -ge 2 ] || usage_err "--data-dir needs a path"; DATA_DIR="$2"; shift ;;
    --mesh-dir) [ $# -ge 2 ] || usage_err "--mesh-dir needs a path"; MESH_DIR="$2"; shift ;;
    --identity) [ $# -ge 2 ] || usage_err "--identity needs a path"; IDENTITY="$2"; shift ;;
    --broker-bind) [ $# -ge 2 ] || usage_err "--broker-bind needs host:port"; BROKER_BIND="$2"; shift ;;
    --relay-bind) [ $# -ge 2 ] || usage_err "--relay-bind needs host:port"; RELAY_BIND="$2"; shift ;;
    --user) [ $# -ge 2 ] || usage_err "--user needs a name"; SERVICE_USER="$2"; shift ;;
    --group) [ $# -ge 2 ] || usage_err "--group needs a name"; SERVICE_GROUP="$2"; shift ;;
    --unit-dir) [ $# -ge 2 ] || usage_err "--unit-dir needs a path"; UNIT_DIR="$2"; shift ;;
    --expect-pin) [ $# -ge 2 ] || usage_err "--expect-pin needs 64-hex"; EXPECT_PIN="$2"; shift ;;
    --pin-out) [ $# -ge 2 ] || usage_err "--pin-out needs a path"; PIN_OUT="$2"; shift ;;
    --systemctl-cmd) [ $# -ge 2 ] || usage_err "--systemctl-cmd needs a command"; SYSTEMCTL_CMD="$2"; shift ;;
    --no-start) NO_START=1 ;;
    --force) FORCE=1 ;;
    --allow-unprivileged) ALLOW_UNPRIVILEGED=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage_err "unknown argument: $1" ;;
  esac
  shift
done

[[ -n "$BROKER_BIN" ]] || usage_err "--broker-binary PATH is required"
[[ -n "$RELAY_BIN" ]] || usage_err "--relay-binary PATH is required"
[[ -f "$BROKER_BIN" ]] || die "no broker binary at '$BROKER_BIN'"
[[ -f "$RELAY_BIN" ]] || die "no relay binary at '$RELAY_BIN'"
is_hex64 "$BROKER_SHA" || usage_err "--broker-sha256 must be 64-hex"
is_hex64 "$RELAY_SHA" || usage_err "--relay-sha256 must be 64-hex"
is_version "$VERSION" || usage_err "--version X.Y.Z is required"
BROKER_SHA="$(printf '%s' "$BROKER_SHA" | tr 'A-F' 'a-f')"
RELAY_SHA="$(printf '%s' "$RELAY_SHA" | tr 'A-F' 'a-f')"
[[ "$(sha_of "$BROKER_BIN")" == "$BROKER_SHA" ]] || die "broker binary sha mismatch: got $(sha_of "$BROKER_BIN"), expected $BROKER_SHA"
[[ "$(sha_of "$RELAY_BIN")" == "$RELAY_SHA" ]] || die "relay binary sha mismatch: got $(sha_of "$RELAY_BIN"), expected $RELAY_SHA"
if [[ -n "$EXPECT_PIN" ]]; then is_hex64 "$EXPECT_PIN" || usage_err "--expect-pin must be 64-hex"; EXPECT_PIN="$(printf '%s' "$EXPECT_PIN" | tr 'A-F' 'a-f')"; fi

if [[ -z "$MESH_DIR" ]]; then MESH_DIR="$DATA_DIR/mesh"; fi
if [[ -z "$IDENTITY" ]]; then IDENTITY="$MESH_DIR/broker.key"; fi
if [[ -z "$PIN_OUT" ]]; then PIN_OUT="$DATA_DIR/evidence/mesh-broker-pin.txt"; fi

valid_tailnet_bind() { # valid_tailnet_bind <addr> <label>
  local addr="$1" label="$2" host port
  [[ "$addr" =~ ^(.+):([0-9]+)$ ]] || die "$label must be host:port (got '$addr')"
  host="${BASH_REMATCH[1]}"; port="${BASH_REMATCH[2]}"
  (( port >= 1 && port <= 65535 )) || die "$label port out of range (got '$addr')"
  case "$host" in
    0.0.0.0|'*'|::|'[::]'|'') die "$label must not bind a wildcard address (got '$addr'); B4 is tailnet-bound only" ;;
    localhost|127.*|'[::1]') die "$label must not bind loopback (got '$addr'); the mesh infra is tailnet-bound only" ;;
  esac
}
valid_tailnet_bind "$BROKER_BIND" "--broker-bind"
valid_tailnet_bind "$RELAY_BIND" "--relay-bind"
[[ "$BROKER_BIND" != "$RELAY_BIND" ]] || die "--broker-bind and --relay-bind must differ"
case "$IDENTITY" in *..*) die "--identity must not contain '..'" ;; esac

verify_sidecar() { # verify_sidecar <artifact> <sidecar>
  local artifact="$1" sidecar="$2"
  [[ -n "$sidecar" ]] || return 0
  [[ -n "$RELEASE_PUBLIC_KEY" ]] || die "--broker-sidecar/--relay-sidecar require --release-public-key (64-hex)"
  is_hex64 "$RELEASE_PUBLIC_KEY" || die "--release-public-key must be 64 hex"
  [[ "$CHANNEL" == "canary" || "$CHANNEL" == "stable" ]] || die "--channel must be canary or stable"
  local cmd="$RELEASE_CMD"
  if [[ "$cmd" == */* ]]; then [[ -x "$cmd" ]] || die "release verifier '$cmd' is not executable"; else command -v "$cmd" >/dev/null 2>&1 || die "release verifier '$cmd' not found on PATH"; fi
  "$cmd" verify-artifact --artifact "$artifact" --sidecar "$sidecar" --public-key "$RELEASE_PUBLIC_KEY" --version "$VERSION" --channel "$CHANNEL" >/dev/null \
    || die "signed sidecar verification failed for $(basename "$artifact")"
}
verify_sidecar "$BROKER_BIN" "$BROKER_SIDECAR"
verify_sidecar "$RELAY_BIN" "$RELAY_SIDECAR"

if [[ "$MODE" == "apply" && "$(id -u)" -ne 0 && "$ALLOW_UNPRIVILEGED" -ne 1 ]]; then
  die "run as root (installs under $INSTALL_DIR, units and systemd services); tests use --allow-unprivileged with temp dirs"
fi

# Existing installed binaries: same sha -> keep; differing -> refuse unless --force.
check_existing() { # check_existing <path> <sha> <label>
  local path="$1" sha="$2" label="$3"
  if [[ -f "$path" ]]; then
    local cur; cur="$(sha_of "$path")"
    if [[ "$cur" != "$sha" && "$FORCE" -ne 1 ]]; then
      die "a different $label binary already exists at $path (sha $cur); pass --force to replace it"
    fi
    echo "install-mesh-infra: existing $label binary at $path sha $cur"
  fi
}
check_existing "$INSTALL_DIR/summrise-broker" "$BROKER_SHA" broker
check_existing "$INSTALL_DIR/summrise-relay" "$RELAY_SHA" relay

if [[ "$MODE" == "check" || "$MODE" == "dry-run" ]]; then
  echo "install-mesh-infra: broker=$BROKER_BIN version=$VERSION sha=$BROKER_SHA bind=$BROKER_BIND"
  echo "install-mesh-infra: relay=$RELAY_BIN version=$VERSION sha=$RELAY_SHA bind=$RELAY_BIND"
  echo "install-mesh-infra: install_dir=$INSTALL_DIR mesh_dir=$MESH_DIR identity=$IDENTITY pin_out=$PIN_OUT"
  echo "install-mesh-infra: identity $([[ -f "$IDENTITY" ]] && echo "exists (pin will be read; never re-minted)" || echo "absent (will be minted once)")"
  echo "install-mesh-infra: units $UNIT_DIR/summrise-broker.service $UNIT_DIR/summrise-relay.service; enable/start: $([[ "$NO_START" -eq 1 ]] && echo no || echo yes)"
  if [[ "$MODE" == "check" ]]; then echo 'install-mesh-infra: CHECK_OK (no changes made)'; else echo 'install-mesh-infra: DRY-RUN_OK (no changes made)'; fi
  exit 0
fi

# --- apply -------------------------------------------------------------------
ensure_owner() { if [[ "$(id -u)" -eq 0 ]]; then chown "$SERVICE_USER:$SERVICE_GROUP" "$@"; fi; }
if ! id "$SERVICE_USER" >/dev/null 2>&1; then
  if [[ "$(id -u)" -eq 0 ]]; then
    getent group "$SERVICE_GROUP" >/dev/null 2>&1 || groupadd --system "$SERVICE_GROUP"
    useradd --system --home-dir "$DATA_DIR" --shell /usr/sbin/nologin --gid "$SERVICE_GROUP" "$SERVICE_USER"
    echo "install-mesh-infra: created system user $SERVICE_USER"
  else
    die "user '$SERVICE_USER' does not exist and this is not root"
  fi
fi
install -d -m 0755 "$INSTALL_DIR"
install -d -m 0700 "$DATA_DIR" "$MESH_DIR" "$(dirname "$PIN_OUT")"
ensure_owner "$DATA_DIR" "$MESH_DIR" "$(dirname "$PIN_OUT")"

install_atomic() { # install_atomic <src> <dest> <mode>
  local src="$1" dest="$2" mode="$3" tmp
  tmp="$(dirname "$dest")/.$(basename "$dest").new.$$"
  install -m "$mode" "$src" "$tmp"
  if [[ "$(id -u)" -eq 0 ]]; then chown root:root "$tmp"; fi
  mv -f "$tmp" "$dest"
}
install_atomic "$BROKER_BIN" "$INSTALL_DIR/summrise-broker" 0755
install_atomic "$RELAY_BIN" "$INSTALL_DIR/summrise-relay" 0755
echo "install-mesh-infra: installed broker sha $BROKER_SHA and relay sha $RELAY_SHA under $INSTALL_DIR"

# Broker identity: mint once, never overwrite; the pin is public, the identity file is not.
BROKER_RUN="$INSTALL_DIR/summrise-broker"
if [[ ! -f "$IDENTITY" ]]; then
  init_out="$("$BROKER_RUN" --init-identity "$IDENTITY" 2>&1)" || die "summrise-broker --init-identity failed: $(printf '%s' "$init_out" | tail -n 3)"
  [[ -f "$IDENTITY" ]] || die "summrise-broker --init-identity did not create $IDENTITY"
  chmod 0600 "$IDENTITY"; ensure_owner "$IDENTITY"
  pin="$(printf '%s\n' "$init_out" | sed -n 's/^pin \([0-9a-f]\{64\}\)$/\1/p' | tail -n 1)"
  [[ -n "$pin" ]] || die "could not read 'pin <64-hex>' from --init-identity output (identity created at $IDENTITY; not starting units)"
  echo "install-mesh-infra: minted broker identity at $IDENTITY (0600); pin $pin"
else
  mode="$(stat -c '%a' "$IDENTITY" 2>/dev/null || echo '?')"
  [[ "$mode" == "600" || "$mode" == "400" ]] || { chmod 0600 "$IDENTITY"; ensure_owner "$IDENTITY"; echo "install-mesh-infra: narrowed broker identity mode $mode -> 0600" >&2; }
  pin_out_run="$("$BROKER_RUN" --print-pin --tls-identity "$IDENTITY" 2>&1)" || die "summrise-broker --print-pin failed for existing identity: $(printf '%s' "$pin_out_run" | tail -n 3)"
  pin="$(printf '%s\n' "$pin_out_run" | sed -n 's/^pin \([0-9a-f]\{64\}\)$/\1/p' | tail -n 1)"
  [[ -n "$pin" ]] || die "could not read 'pin <64-hex>' from --print-pin output"
  echo "install-mesh-infra: broker identity already exists at $IDENTITY (not re-minted); pin $pin"
fi
if [[ -n "$EXPECT_PIN" && "$pin" != "$EXPECT_PIN" ]]; then
  die "broker pin mismatch: identity gives $pin, expected $EXPECT_PIN (units NOT installed/started)"
fi
pin_tmp="$(dirname "$PIN_OUT")/.pin.new.$$"
printf '%s\n' "$pin" >"$pin_tmp"
chmod 0644 "$pin_tmp"
ensure_owner "$pin_tmp"
mv -f "$pin_tmp" "$PIN_OUT"
echo "install-mesh-infra: wrote public pin to $PIN_OUT"

render_unit() { # render_unit <unit-file> <dest>; sed substitutions for broker/relay
  local src="$ROOT/packaging/linux/$1" dest="$UNIT_DIR/$2" tmp
  [[ -f "$src" ]] || die "missing unit source $src"
  mkdir -p "$UNIT_DIR"
  tmp="$UNIT_DIR/.$2.new.$$"
  sed -e "s#/opt/summrise-hub#$INSTALL_DIR#g" \
      -e "s#/var/lib/summrise-hub/mesh/broker.key#$IDENTITY#g" \
      -e "s#/var/lib/summrise-hub#$DATA_DIR#g" \
      -e "s#100.85.163.159:8443#$BROKER_BIND#g" \
      -e "s#100.85.163.159:8444#$RELAY_BIND#g" \
      -e "s#^User=summrise#User=$SERVICE_USER#" \
      -e "s#^Group=summrise#Group=$SERVICE_GROUP#" \
      "$src" >"$tmp"
  chmod 0644 "$tmp"
  if [[ -f "$dest" ]] && ! cmp -s "$dest" "$tmp"; then
    cp -p "$dest" "$dest.bak-$(date -u +%Y%m%dT%H%M%SZ)"
  fi
  mv -f "$tmp" "$dest"
  echo "install-mesh-infra: installed $dest"
}
render_unit summrise-broker.service summrise-broker.service
render_unit summrise-relay.service summrise-relay.service

"$SYSTEMCTL_CMD" daemon-reload
if [[ "$NO_START" -ne 1 ]]; then
  "$SYSTEMCTL_CMD" enable --now summrise-broker.service summrise-relay.service
  echo "install-mesh-infra: enabled and started summrise-broker.service summrise-relay.service"
else
  echo "install-mesh-infra: --no-start given; units installed but not enabled/started"
fi

mkdir -p "$DATA_DIR/evidence"
ev="$DATA_DIR/evidence/mesh-install-$(date -u +%Y%m%dT%H%M%SZ).json"
python3 - "$ev" "$VERSION" "$BROKER_SHA" "$RELAY_SHA" "$BROKER_BIND" "$RELAY_BIND" "$IDENTITY" "$PIN_OUT" "$pin" "$([[ "$NO_START" -eq 1 ]] && echo false || echo true)" <<'PY'
import json, sys, datetime
out, version, bsha, rsha, bbind, rbind, identity, pout, pin, started = sys.argv[1:11]
doc = {"action": "install-mesh-infra", "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
       "version": version, "broker_sha256": bsha, "relay_sha256": rsha, "broker_bind": bbind, "relay_bind": rbind,
       "identity_path": identity, "pin_out": pout, "pin": pin, "started": started == "true"}
open(out, "w", encoding="utf-8").write(json.dumps(doc, indent=2) + "\n")
PY
chmod 0600 "$ev"
echo "install-mesh-infra: evidence $ev"

cat <<EOF
install-mesh-infra: OK (no STUN installed; 2.1.0 records the STUN/reflector absence as a known limit)
next (see the removed M6 cutover runbook (git history) Phase D):
  systemctl is-active summrise-broker summrise-relay
  ss -ltnp | grep -E ':8443|:8444'              # tailnet address only, never 0.0.0.0
  curl -k https://$BROKER_BIND/health
  # with the hub stopped (after import/designate), write the workspace mesh record (B-7):
  #   scripts/deploy/hub-ceremony.sh --set-mesh --broker https://$BROKER_BIND --pin $pin
  # verify C1 with hub-acceptance.sh (mesh.broker == https://$BROKER_BIND; printed pin in pins)
EOF
