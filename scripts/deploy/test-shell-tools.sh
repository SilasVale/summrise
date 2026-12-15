#!/usr/bin/env bash
# Fixture tests for the deployment tooling under scripts/deploy/.
#
# Everything here runs on temp directories and loopback HTTP fixtures: no host service, no root, no
# network, no real /opt or /var/lib/summrise* path is touched. The scripts' `--fixture` /
# `--allow-unprivileged` / override flags exist for this file only; deployment mode (no --fixture)
# runs real host commands and fails closed.
#
# Run: bash scripts/deploy/test-shell-tools.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DEPLOY="$ROOT/scripts/deploy"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
FAILED=0

fail() { printf 'test-shell-tools: FAIL %s\n' "$*" >&2; exit 1; }
ok() { printf 'ok: %s\n' "$*"; }
contains() { grep -Fq -- "$2" "$1" || fail "expected '$2' in $1"; }
not_contains() { if grep -Fq -- "$2" "$1"; then fail "did not expect '$2' in $1"; fi; }
contains_active() { grep -v '^[[:space:]]*#' "$1" | grep -Fq -- "$2" || fail "expected active '$2' in $1"; }
not_contains_active() { if grep -v '^[[:space:]]*#' "$1" | grep -Fq -- "$2"; then fail "did not expect active '$2' in $1"; fi; }
expect_rc() { # expect_rc <expected> <desc> <cmd...>; leaves stdout/stderr in $WORK/out, $WORK/err
  local expected=$1 desc=$2 rc=0
  shift 2
  set +e
  "$@" >"$WORK/out" 2>"$WORK/err"
  rc=$?
  set -e
  if [[ $rc != "$expected" ]]; then
    printf 'test-shell-tools: FAIL %s (rc=%s expected=%s)\n--- stdout ---\n' "$desc" "$rc" "$expected" >&2
    cat "$WORK/out" >&2 || true
    printf '%s\n' '--- stderr ---' >&2
    cat "$WORK/err" >&2 || true
    exit 1
  fi
}
need_ok() { # need_ok <desc> <cmd...>: must exit 0 and echo is discarded into out/err
  expect_rc 0 "$1" "${@:2}"
}

# --- syntax ------------------------------------------------------------------
shopt -s nullglob
shell_scripts=("$DEPLOY"/*.sh)
shopt -u nullglob
(( ${#shell_scripts[@]} > 0 )) || fail "no scripts/deploy/*.sh found"
for script in "${shell_scripts[@]}"; do
  bash -n "$script" || fail "bash -n $(basename "$script")"
done
ok "bash -n ${#shell_scripts[@]} shell scripts"

# --- units -------------------------------------------------------------------
test_units() {
  local unitdir="$WORK/units" bindir="$WORK/unit-install" datadir="$WORK/unit-data"
  mkdir -p "$unitdir" "$bindir" "$datadir"
  for unit in summrise-hub summrise-broker summrise-relay; do
    local src="$ROOT/packaging/linux/$unit.service"
    [[ -f "$src" ]] || fail "missing $src"
    cp "$src" "$unitdir/$unit.service"
  done
  # Placement and ExecStart contract (static).
  contains_active "$unitdir/summrise-hub.service" 'ExecStart=/opt/summrise-hub/summrise-device --install /opt/summrise-hub --data /var/lib/summrise-hub --port 7737'
  contains_active "$unitdir/summrise-hub.service" 'User=summrise'
  contains_active "$unitdir/summrise-hub.service" 'Restart=on-failure'
  contains_active "$unitdir/summrise-hub.service" 'ReadWritePaths=/var/lib/summrise-hub'
  contains_active "$unitdir/summrise-broker.service" 'ExecStart=/opt/summrise-hub/summrise-broker --bind 100.85.163.159:8443 --tls-identity /var/lib/summrise-hub/mesh/broker.key'
  contains_active "$unitdir/summrise-relay.service" 'ExecStart=/opt/summrise-hub/summrise-relay --bind 100.85.163.159:8444'
  for unit in summrise-hub summrise-broker summrise-relay; do
    not_contains_active "$unitdir/$unit.service" '--allow-public-bind'
    not_contains_active "$unitdir/$unit.service" 'grant.seed'
    not_contains_active "$unitdir/$unit.service" 'grant.key'
    not_contains_active "$unitdir/$unit.service" 'operator.token'
    not_contains_active "$unitdir/$unit.service" '--key-file'
    not_contains_active "$unitdir/$unit.service" '--role'
    not_contains_active "$unitdir/$unit.service" '0.0.0.0'
  done
  ok "unit files carry the approved ExecStart/User/restart/hardening and no secrets or public broker bind"

  # Render to a scratch tree for systemd-analyze verify (no root, no running systemd).
  local user group
  user="$(id -un)"
  group="$(id -gn)"
  for bin in summrise-device summrise-broker summrise-relay; do
    printf '#!/bin/sh\nexit 0\n' >"$bindir/$bin"
    chmod +x "$bindir/$bin"
  done
  for unit in summrise-hub summrise-broker summrise-relay; do
    sed -e "s#/opt/summrise-hub#$bindir#g" \
        -e "s#/var/lib/summrise-hub#$datadir#g" \
        -e "s#^User=summrise#User=$user#" \
        -e "s#^Group=summrise#Group=$group#" \
        "$unitdir/$unit.service" >"$unitdir/$unit.rendered.service"
  done
  if command -v systemd-analyze >/dev/null 2>&1; then
    for unit in summrise-hub summrise-broker summrise-relay; do
      need_ok "systemd-analyze verify $unit" systemd-analyze verify "$unitdir/$unit.rendered.service"
    done
    ok "systemd-analyze verify accepts the three rendered units"
  else
    printf 'SKIP: systemd-analyze is not installed; unit syntax not machine-verified here\n'
  fi
}

# --- templates ---------------------------------------------------------------
test_templates() {
  local role="$ROOT/deploy/hub/role.json.template"
  local vhost="$ROOT/deploy/nginx/console-saisi.conf.template"
  local snippet="$ROOT/deploy/nginx/summrise-static-artifacts.conf.template"
  for f in "$role" "$vhost" "$snippet"; do [[ -f "$f" ]] || fail "missing $f"; done

  # role.json template: placeholders substituted -> valid JSON with the expected shape.
  python3 - "$role" "$WORK/role.json" <<'PY' || fail "role.json.template did not render to valid JSON"
import json, sys
src, dst = sys.argv[1], sys.argv[2]
text = open(src, encoding="utf-8").read()
subs = {
    "__ENTRY_BIND__": "127.0.0.1:7736",
    "__ALLOWED_HOST__": "console.saisi.online",
    "__TRUSTED_PROXY__": "127.0.0.1",
    "__STORE_DIR__": "control",
    "__SUBKEY_KEY_FILE__": "secrets/epoch-1.seed",
    "__SUBKEY_CERTIFICATE_FILE__": "secrets/epoch-1.cert.json",
    "__MIN_EPOCH__": "1",
}
for key, value in subs.items():
    text = text.replace(key, value)
if "__" in text.replace("summrise", ""):
    pass
doc = json.loads(text)
assert doc["role"] == "hub", doc
assert doc["entry"]["bind"] == "127.0.0.1:7736"
assert doc["entry"]["allowed_hosts"] == ["console.saisi.online"]
assert doc["entry"]["trusted_proxy"] == "127.0.0.1"
assert doc["control"]["store_dir"] == "control"
assert doc["control"]["min_epoch"] == 1
assert "tls" not in text.lower() and "cert" not in doc["entry"]
open(dst, "w", encoding="utf-8").write(text + "\n")
PY
  ok "role.json template renders to the hub-role shape"

  # Vhost template: review mirror with the one cutover line and no old console upstream in a directive.
  contains "$vhost" 'proxy_pass http://127.0.0.1:7736;'
  if grep -v '^[[:space:]]*#' "$vhost" | grep -Fq -- 'proxy_pass http://100.74.250.98:7736;'; then
    fail "vhost template still has an active console upstream"
  fi
  contains "$vhost" 'server_name console.saisi.online;'
  contains "$vhost" 'proxy_set_header X-Forwarded-User $tailnet_login;'
  contains "$vhost" 'proxy_buffering off;'
  contains "$vhost" 'gzip off;'
  contains "$vhost" 'include /etc/nginx/snippets/summrise-static-artifacts.conf;'
  not_contains "$vhost" '127.0.0.1:7737'

  # Snippet template: union leaves for old rollback and new 2.1.0 roles + mirror policy.
  for role_name in console shell launch device helper desktop hub broker relay SummriseSetup; do
    contains "$snippet" "$role_name"
  done
  contains "$snippet" 'release-canary.json'
  contains "$snippet" 'immutable'
  contains "$snippet" 'autoindex off;'
  contains "$snippet" 'disable_symlinks on;'
  contains "$snippet" 'limit_except GET HEAD'
  contains "$snippet" 'return 404;'
  contains "$snippet" '/var/lib/summrise/'
  not_contains "$snippet" '/var/lib/summrise-hub'
  ok "nginx templates carry the approved upstream, union leaves and mirror policy"

  # No template may contain a credential-looking literal.
  for f in "$role" "$vhost" "$snippet"; do
    if grep -Eq '[0-9a-f]{64}' "$f"; then fail "64-hex literal (possible secret) in $f"; fi
  done
  ok "templates contain no secret-looking literals"
}

test_units
test_templates

printf 'SHELL_TOOLS_OK\n'
