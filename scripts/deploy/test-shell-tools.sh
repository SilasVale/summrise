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
FIXTURE_PIDS=()
cleanup() {
  local p
  for p in "${FIXTURE_PIDS[@]:-}"; do [[ -n "$p" ]] && kill "$p" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT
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

# Start a loopback fixture HTTP server; echoes the port. Pass mode as first fixture arg.
start_fixture() { # start_fixture <name> <fixture_http args...>
  local name="$1"; shift
  local pf="$WORK/$name.port"
  rm -f "$pf"
  python3 "$DEPLOY/tests/fixture_http.py" --port-file "$pf" "$@" >"$WORK/$name.log" 2>&1 &
  FIXTURE_PIDS+=("$!")
  local i
  for i in $(seq 1 100); do [[ -f "$pf" ]] && break; sleep 0.05; done
  [[ -f "$pf" ]] || fail "fixture $name did not start: $(cat "$WORK/$name.log" 2>/dev/null || true)"
  cat "$pf"
}

make_fake_systemctl() {
  mkdir -p "$WORK/bin"
  cat >"$WORK/bin/systemctl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${FAKE_SYSTEMCTL_LOG:?}"
case "${1:-}" in
  daemon-reload|enable) exit 0 ;;
  restart)
    if [[ -n "${FAKE_FAIL_SHA:-}" && -f "${FAKE_SYSTEMCTL_INSTALL_DIR:?}/summrise-device" ]]; then
      cur="$(sha256sum "$FAKE_SYSTEMCTL_INSTALL_DIR/summrise-device" | awk '{print $1}')"
      if [[ "$cur" == "$FAKE_FAIL_SHA" ]]; then exit 1; fi
    fi
    if [[ -f "${FAKE_SYSTEMCTL_INSTALL_DIR:-}/summrise-device" && -n "${FAKE_SYSTEMCTL_VERSION_MAP:-}" ]]; then
      cur="$(sha256sum "$FAKE_SYSTEMCTL_INSTALL_DIR/summrise-device" | awk '{print $1}')"
      version="$(awk -v s="$cur" '$1==s {print $2}' "$FAKE_SYSTEMCTL_VERSION_MAP" || true)"
      if [[ -n "$version" ]]; then printf '%s|hub|hub|ok\n' "$version" >"${FAKE_SYSTEMCTL_HEALTH_STATE:?}"; else printf 'unknown|hub|hub|bad\n' >"${FAKE_SYSTEMCTL_HEALTH_STATE:?}"; fi
    fi
    exit 0 ;;
  *) exit 0 ;;
esac
SH
  chmod +x "$WORK/bin/systemctl"
}

# --- syntax ------------------------------------------------------------------
shopt -s nullglob
shell_scripts=("$DEPLOY"/*.sh "$DEPLOY"/lib/*.sh)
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
  contains_active "$unitdir/summrise-hub.service" '--release-version __RELEASE_VERSION__ --release-sha __RELEASE_SHA__ --release-channel __RELEASE_CHANNEL__'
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
        -e "s#__RELEASE_VERSION__#2.1.0#g" \
        -e "s#__RELEASE_SHA__#$(printf 'b%.0s' {1..64})#g" \
        -e "s#__RELEASE_CHANNEL__#canary#g" \
        "$unitdir/$unit.service" >"$unitdir/$unit.rendered.service"
  done
  contains "$unitdir/summrise-hub.rendered.service" "--release-version 2.1.0 --release-sha $(printf 'b%.0s' {1..64}) --release-channel canary"
  not_contains "$unitdir/summrise-hub.rendered.service" '__RELEASE_'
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
    "__ROOT_PUBLIC_KEY_FILE__": "secrets/root.pub",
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
assert doc["control"]["root_public_key_file"] == "secrets/root.pub"
assert doc["control"]["operator_token_file"] == "secrets/operator.token"
assert "tls" not in text.lower() and "cert" not in doc["entry"]
open(dst, "w", encoding="utf-8").write(text + "\n")
PY
  ok "role.json template renders to the hub-role shape (entry/control/root anchor/operator token)"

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

  # The union regex accepts the canonical sidecar names (extension replaced, Linux appended) and
  # rejects the old appended suffixes and mixed Linux/.exe shapes.
  python3 - "$snippet" <<'PY' || fail "nginx snippet union regex does not enforce canonical sidecar names"
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'location ~ "(\^/installers/releases/.*?)" \{', text)
assert m, "no versioned-leaves location regex in the snippet template"
rx = re.compile(m.group(1))
prefix = "/installers/releases/2.1.0/canary/"
good = [
    "summrise-launch-2.1.0-canary.exe", "summrise-launch-2.1.0-canary.sidecar.json",
    "summrise-device-2.1.0-canary.sidecar.json", "summrise-helper-2.1.0-canary.sidecar.json",
    "summrise-console-2.1.0-canary.exe", "summrise-console-2.1.0-canary.sidecar.json",
    "summrise-shell-2.1.0-canary.sidecar.json",
    "SummriseSetup-2.1.0-canary.exe", "SummriseSetup-2.1.0-canary.sidecar.json",
    "SummriseDesktop-2.1.0-canary.zip", "SummriseDesktop-2.1.0-canary.sidecar.json",
    "summrise-hub-2.1.0-canary-linux-x86_64",
    "summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json",
    "summrise-broker-2.1.0-canary-linux-x86_64.sidecar.json",
    "summrise-relay-2.1.0-canary-linux-x86_64.sidecar.json",
    "release-2.1.0-canary.json", "release-2.1.0-canary.sidecar.json",
    "inventory.json", "inventory.sidecar.json", "SHA256SUMS", "READY",
]
for n in good:
    assert rx.fullmatch(prefix + n), n
bad = [
    "summrise-launch-2.1.0-canary.exe.sidecar.json",
    "summrise-console-2.1.0-canary.exe.sidecar.json",
    "SummriseSetup-2.1.0-canary.exe.sidecar.json",
    "SummriseDesktop-2.1.0-canary.zip.sidecar.json",
    "release-2.1.0-canary.json.sidecar.json", "inventory.json.sidecar.json",
    "summrise-hub-2.1.0-canary-linux-x86_64.exe", "summrise-hub-2.1.0-canary.sidecar.json",
    "summrise-hub-2.1.0-canary-linux-x86_64.sidecar",
]
for n in bad:
    assert not rx.search(prefix + n), n
PY
  ok "nginx snippet union regex accepts canonical sidecars and rejects old appended suffixes"

  # No template may contain a credential-looking literal.
  for f in "$role" "$vhost" "$snippet"; do
    if grep -Eq '[0-9a-f]{64}' "$f"; then fail "64-hex literal (possible secret) in $f"; fi
  done
  ok "templates contain no secret-looking literals"
}

# --- install-hub.sh ----------------------------------------------------------
test_install_hub() {
  local t="$WORK/install-hub"
  mkdir -p "$t"
  make_fake_systemctl
  export FAKE_SYSTEMCTL_LOG="$WORK/systemctl.log"
  local bin="$t/hub-device" sha
  printf '#!/bin/sh\necho hub 2.1.0\n' >"$bin"; chmod +x "$bin"
  sha="$(sha256sum "$bin" | awk '{print $1}')"
  local opt="$t/opt" data="$t/data" unitdir="$t/systemd" mirror="$t/mirror"
  local user group
  user="$(id -un)"; group="$(id -gn)"
  local common=(--binary "$bin" --sha256 "$sha" --version 2.1.0 --min-epoch 1
    --install-dir "$opt" --data-dir "$data" --mirror-root "$mirror" --systemd-dir "$unitdir"
    --user "$user" --group "$group")

  # render-role-json: valid JSON with only the approved fields.
  need_ok "install-hub --render-role-json" "$DEPLOY/install-hub.sh" --render-role-json --role-json-out "$t/role.json" "${common[@]}"
  python3 - "$t/role.json" <<'PY' || fail "rendered role.json shape"
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
assert d["role"] == "hub", d
assert d["entry"] == {"bind": "127.0.0.1:7736", "allowed_hosts": ["console.saisi.online"], "trusted_proxy": "127.0.0.1"}, d["entry"]
assert d["control"] == {"store_dir": "control", "subkey_key_file": "secrets/epoch-1.seed",
                        "subkey_certificate_file": "secrets/epoch-1.cert.json",
                        "root_public_key_file": "secrets/root.pub",
                        "operator_token_file": "secrets/operator.token", "min_epoch": 1}, d["control"]
PY
  ok "install-hub renders the approved role.json (secrets outside control/, M4a root anchor field, secrets/operator.token)"

  # --no-root-anchor omits the field (compiled build pin is the only anchor).
  need_ok "install-hub --render-role-json --no-root-anchor" "$DEPLOY/install-hub.sh" --render-role-json \
    --role-json-out "$t/role-noroot.json" "${common[@]}" --no-root-anchor
  python3 - "$t/role-noroot.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
assert "root_public_key_file" not in d["control"], d["control"]
PY
  expect_rc 2 "install-hub --root-public-key-file conflicts with --no-root-anchor" "$DEPLOY/install-hub.sh" \
    --render-role-json --min-epoch 1 --root-public-key-file "$t/nope" --no-root-anchor
  contains "$WORK/err" 'mutually exclusive'
  ok "install-hub --no-root-anchor renders a build-pin role.json and refuses contradictory flags"

  # refusals: non-loopback bind, mirror collision, wrong sha, sidecar without key, root required.
  expect_rc 1 "non-loopback entry bind" "$DEPLOY/install-hub.sh" --render-role-json --min-epoch 1 --entry-bind 0.0.0.0:7736
  contains "$WORK/err" 'loopback'
  expect_rc 1 "data dir inside mirror" "$DEPLOY/install-hub.sh" --check-only "${common[@]}" --data-dir "$mirror/hub"
  contains "$WORK/err" 'inside the static mirror root'
  expect_rc 1 "sha256 mismatch" "$DEPLOY/install-hub.sh" --check-only "${common[@]}" --sha256 "$(printf '0%.0s' {1..64})"
  contains "$WORK/err" 'sha256 mismatch'
  expect_rc 1 "invalid channel" "$DEPLOY/install-hub.sh" --check-only "${common[@]}" --channel nightly
  contains "$WORK/err" '--channel must be canary or stable'
  printf '{"x":1}\n' >"$t/dummy.sidecar.json"
  expect_rc 1 "sidecar without release key" "$DEPLOY/install-hub.sh" --check-only "${common[@]}" --sidecar "$t/dummy.sidecar.json"
  contains "$WORK/err" '--sidecar requires --release-public-key'
  [[ ! -e "$opt" && ! -e "$data" && ! -e "$unitdir" ]] || fail "refused install-hub invocations created state"
  if [[ "$(id -u)" -ne 0 ]]; then
    expect_rc 1 "apply refuses non-root without --allow-unprivileged" "$DEPLOY/install-hub.sh" "${common[@]}"
    contains "$WORK/err" 'run as root'
    [[ ! -e "$opt" ]] || fail "root refusal created install dir"
  fi
  ok "install-hub refuses unsafe arguments before changing anything"

  # check-only / dry-run write nothing.
  need_ok "install-hub --check-only" "$DEPLOY/install-hub.sh" --check-only "${common[@]}"
  contains "$WORK/out" 'CHECK_OK'
  contains "$WORK/out" "unit release facts: --release-version 2.1.0 --release-sha $sha --release-channel canary"
  need_ok "install-hub --dry-run" "$DEPLOY/install-hub.sh" --dry-run "${common[@]}"
  contains "$WORK/out" 'DRY-RUN_OK'
  [[ ! -e "$opt" && ! -e "$data" ]] || fail "check-only/dry-run created state"
  ok "install-hub check-only and dry-run write nothing"

  # apply (unprivileged fixture: temp dirs, fake systemctl).
  : >"$WORK/systemctl.log"
  need_ok "install-hub apply" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" "${common[@]}" --allow-unprivileged
  [[ "$(sha256sum "$opt/summrise-device" | awk '{print $1}')" == "$sha" ]] || fail "hub binary not installed with the verified sha"
  [[ "$(stat -c '%a' "$data/role.json")" == "600" ]] || fail "role.json mode is not 0600"
  [[ "$(stat -c '%a' "$data/control")" == "700" ]] || fail "control dir mode is not 0700"
  [[ "$(stat -c '%a' "$data/secrets")" == "700" ]] || fail "secrets dir mode is not 0700"
  contains "$data/role.json" '"min_epoch": 1'
  contains_data="$(cat "$data/role.json")"
  [[ "$contains_data" == *'"store_dir": "control"'* && "$contains_data" == *'"subkey_key_file": "secrets/epoch-1.seed"'* ]] || fail "role.json controls unexpected"
  [[ "$contains_data" == *'"operator_token_file": "secrets/operator.token"'* ]] || fail "role.json does not name the canonical operator token path"
  local unit="$unitdir/summrise-hub.service"
  contains "$unit" "ExecStart=$opt/summrise-device --install $opt --data $data --port 7737"
  contains "$unit" "--release-version 2.1.0 --release-sha $sha --release-channel canary"
  not_contains "$unit" '__RELEASE_'
  contains "$unit" "User=$user"
  contains "$unit" 'Environment=SUMMRISE_MESH_RELAY=100.85.163.159:8444'
  not_contains "$unit" 'grant.seed'
  not_contains "$unit" 'operator.token'
  not_contains "$unit" '--role'
  contains "$WORK/systemctl.log" 'daemon-reload'
  contains "$WORK/systemctl.log" 'enable summrise-hub.service'
  not_contains "$WORK/systemctl.log" 'start'
  compgen -G "$data/evidence/install-*.json" >/dev/null || fail "install evidence not written"
  local ev_install
  ev_install="$(ls "$data/evidence"/install-*.json | head -n 1)"
  contains "$ev_install" '"release_version": "2.1.0"'
  contains "$ev_install" "\"release_sha256\": \"$sha\""
  contains "$ev_install" '"release_channel": "canary"'
  ok "install-hub installs binary/unit/role.json, enables but does not start the service"


  # root anchor: --root-public-key-file validates and installs the public anchor as secrets/root.pub
  # (0600); the root seed is never on the hub and a differing existing anchor is refused.
  local ad="$t/anchor"
  local aopt="$ad/opt" adata="$ad/data" aunit="$ad/systemd"
  local rootpub="$t/root.pub" badroot="$t/bad-root.pub"
  printf 'c%.0s' {1..64} >"$rootpub"; printf '\n' >>"$rootpub"
  printf 'not-a-hex-key\n' >"$badroot"
  local acommon=(--binary "$bin" --sha256 "$sha" --version 2.1.0 --min-epoch 1
    --install-dir "$aopt" --data-dir "$adata" --mirror-root "$ad/mirror" --systemd-dir "$aunit"
    --user "$user" --group "$group")
  expect_rc 1 "install-hub invalid root anchor" "$DEPLOY/install-hub.sh" --check-only "${acommon[@]}" --root-public-key-file "$badroot"
  contains "$WORK/err" 'root anchor'
  expect_rc 1 "install-hub missing root anchor source" "$DEPLOY/install-hub.sh" --check-only "${acommon[@]}" --root-public-key-file "$t/missing.pub"
  contains "$WORK/err" 'does not exist'
  need_ok "install-hub --check-only with root anchor" "$DEPLOY/install-hub.sh" --check-only "${acommon[@]}" --root-public-key-file "$rootpub"
  contains "$WORK/out" 'will install 0600'
  [[ ! -e "$aopt" && ! -e "$adata" ]] || fail "root anchor check-only wrote state"
  need_ok "install-hub apply with root anchor" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" "${acommon[@]}" \
    --root-public-key-file "$rootpub" --allow-unprivileged
  [[ -f "$adata/secrets/root.pub" ]] || fail "root anchor not installed at secrets/root.pub"
  [[ "$(stat -c '%a' "$adata/secrets/root.pub")" == "600" ]] || fail "root anchor mode is not 0600"
  cmp -s "$rootpub" "$adata/secrets/root.pub" || fail "root anchor content differs"
  contains "$adata/role.json" '"root_public_key_file": "secrets/root.pub"'
  contains "$(ls "$adata/evidence"/install-*.json | head -n 1)" '"root_anchor_file": "secrets/root.pub"'
  contains "$(ls "$adata/evidence"/install-*.json | head -n 1)" '"root_anchor_present": true'
  # a different anchor is custody-sensitive: refused unless --force-root-anchor
  printf 'd%.0s' {1..64} >"$t/other-root.pub"; printf '\n' >>"$t/other-root.pub"
  expect_rc 1 "install-hub differing existing root anchor" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" "${acommon[@]}" \
    --root-public-key-file "$t/other-root.pub" --allow-unprivileged
  contains "$WORK/err" 'differs from --root-public-key-file'
  cmp -s "$rootpub" "$adata/secrets/root.pub" || fail "refused anchor overwrite changed secrets/root.pub"
  need_ok "install-hub --force-root-anchor replaces anchor" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" "${acommon[@]}" \
    --root-public-key-file "$t/other-root.pub" --force-root-anchor --allow-unprivileged
  cmp -s "$t/other-root.pub" "$adata/secrets/root.pub" || fail "--force-root-anchor did not replace the anchor"
  ok "install-hub validates/installs the M4a root anchor (secrets/root.pub, 0600), refuses a silent replacement, evidence records it"

  # a differing existing binary is refused (upgrade goes through deploy-hub.sh).
  local bin2="$t/hub-device-211" sha2
  printf '#!/bin/sh\necho hub 2.1.1\n' >"$bin2"; chmod +x "$bin2"
  sha2="$(sha256sum "$bin2" | awk '{print $1}')"
  expect_rc 1 "differing existing binary" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" \
    "${common[@]}" --binary "$bin2" --sha256 "$sha2" --version 2.1.1 --allow-unprivileged
  contains "$WORK/err" 'deploy-hub.sh'
  [[ "$(sha256sum "$opt/summrise-device" | awk '{print $1}')" == "$sha" ]] || fail "refused install changed the binary"

  # a differing existing role.json is refused unless --force-role-json.
  expect_rc 1 "differing existing role.json" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" \
    "${common[@]}" --min-epoch 2 --allow-unprivileged
  contains "$WORK/err" 'refusing to overwrite'
  [[ "$(cat "$data/role.json")" == *'"min_epoch": 1'* ]] || fail "refused role overwrite changed role.json"
  need_ok "install-hub --force-role-json" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-hub.sh" \
    "${common[@]}" --min-epoch 2 --force-role-json --allow-unprivileged
  contains "$data/role.json" '"min_epoch": 2'
  contains "$data/role.json" '"subkey_key_file": "secrets/epoch-2.seed"'
  ok "install-hub refuses silent binary/role overwrites; --force-role-json replaces role.json only"
  unset FAKE_SYSTEMCTL_LOG || true
}

# --- deploy-hub.sh -----------------------------------------------------------
test_deploy_hub() {
  local t="$WORK/deploy-hub"
  local unitdir="$t/unit" unit="$t/unit/summrise-hub.service"
  mkdir -p "$t/install" "$t/data/evidence" "$unitdir"
  make_fake_systemctl
  local old="$t/old.bin" new="$t/new.bin" old_sha new_sha
  printf '#!/bin/sh\necho hub 2.1.0\n' >"$old"; chmod +x "$old"
  printf '#!/bin/sh\necho hub 2.1.1\n' >"$new"; chmod +x "$new"
  old_sha="$(sha256sum "$old" | awk '{print $1}')"
  new_sha="$(sha256sum "$new" | awk '{print $1}')"
  local health_state="$t/health.state"
  export FAKE_SYSTEMCTL_LOG="$t/systemctl.log"
  export FAKE_SYSTEMCTL_INSTALL_DIR="$t/install"
  export FAKE_SYSTEMCTL_VERSION_MAP="$t/version-map"
  export FAKE_SYSTEMCTL_HEALTH_STATE="$health_state"
  local hport health
  hport="$(start_fixture deploy-hub-health --mode health --state-file "$health_state")"
  health="http://127.0.0.1:$hport/health"
  local base=(--install-dir "$t/install" --data-dir "$t/data" --service summrise-hub
    --unit-dir "$unitdir"
    --health-url "$health" --host-header console.saisi.online --systemctl-cmd "$WORK/bin/systemctl"
    --evidence-dir "$t/data/evidence" --state-file "$t/install/.deploy-state.json"
    --poll-seconds 5 --poll-interval 1 --allow-unprivileged)

  reset_deploy() {
    install -m 0755 "$old" "$t/install/summrise-device"
    rm -f "$t/install"/summrise-device.bak-* "$t/install"/summrise-device.rollback-* "$t/install/.deploy-state.json"
    rm -f "$unitdir"/summrise-hub.service.bak-* "$unitdir"/summrise-hub.service.rollback-*
    render_hub_unit "$ROOT/packaging/linux/summrise-hub.service" "$unit" "$t/install" "$t/data" 2.1.0 "$old_sha" canary
    rm -f "$t/data/evidence"/*
    printf '2.1.0|hub|hub|ok\n' >"$health_state"
    printf '%s 2.1.0\n%s 2.1.1\n' "$old_sha" "$new_sha" >"$t/version-map"
    : >"$FAKE_SYSTEMCTL_LOG"
    unset FAKE_FAIL_SHA || true
  }
  reset_deploy

  need_ok "deploy-hub --check-only healthy" "$DEPLOY/deploy-hub.sh" --check-only "${base[@]}"
  contains "$WORK/out" 'CHECK_OK'
  ok "deploy-hub check-only reports a healthy hub"

  # success: backup, swap, restart, health, state, evidence
  need_ok "deploy-hub --deploy" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$new_sha" --version 2.1.1 "${base[@]}"
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$new_sha" ]] || fail "candidate not installed"
  [[ "$(sha256sum "$t/install/summrise-device.bak-2.1.0" | awk '{print $1}')" == "$old_sha" ]] || fail "backup .bak-2.1.0 missing or wrong"
  contains "$unit" "--release-version 2.1.1 --release-sha $new_sha --release-channel canary"
  not_contains "$unit" '__RELEASE_'
  [[ -f "$unitdir/summrise-hub.service.bak-2.1.0" ]] || fail "unit backup .bak-2.1.0 missing"
  contains "$unitdir/summrise-hub.service.bak-2.1.0" "--release-version 2.1.0 --release-sha $old_sha --release-channel canary"
  grep -Fq '2.1.1|hub|hub|ok' "$health_state" || fail "fake health state did not move to 2.1.1"
  python3 - "$t/install/.deploy-state.json" "$new_sha" <<'PY' || fail "deploy state shape"
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
assert d["version"] == "2.1.1" and d["sha256"] == sys.argv[2], d
assert d["previous"]["version"] == "2.1.0" and d["previous"]["path"].endswith(".bak-2.1.0"), d
assert d["previous"]["channel"] == "canary", d
assert d["previous"]["unit_backup"].endswith("summrise-hub.service.bak-2.1.0"), d
PY
  contains "$FAKE_SYSTEMCTL_LOG" 'restart summrise-hub'
  contains "$FAKE_SYSTEMCTL_LOG" 'daemon-reload'
  compgen -G "$t/data/evidence/deploy-*-deploy.json" >/dev/null || fail "deploy evidence missing"
  contains "$(ls "$t/data/evidence"/deploy-*-deploy.json | head -n 1)" '"release_channel": "canary"'
  need_ok "deploy-hub --check-only after deploy" "$DEPLOY/deploy-hub.sh" --check-only "${base[@]}"
  ok "deploy-hub verifies sha, backs up binary+unit, updates unit release facts, swaps, restarts, polls health and records state/evidence"

  # rollback --previous
  need_ok "deploy-hub --rollback --previous" "$DEPLOY/deploy-hub.sh" --rollback --previous --version 2.1.0 "${base[@]}"
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$old_sha" ]] || fail "rollback did not restore the old binary"
  contains "$unit" "--release-version 2.1.0 --release-sha $old_sha --release-channel canary"
  not_contains "$unit" "$new_sha"
  [[ -f "$unitdir/summrise-hub.service.rollback-2.1.1" ]] || fail "rollback did not keep the previous current unit"
  grep -Fq '2.1.0|hub|hub|ok' "$health_state" || fail "health did not return to 2.1.0"
  python3 - "$t/install/.deploy-state.json" <<'PY' || fail "rollback state"
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
assert d["version"] == "2.1.0", d
PY
  compgen -G "$t/install/summrise-device.rollback-2.1.1" >/dev/null || fail "rollback did not keep the previous current binary"
  need_ok "deploy-hub --check-only after rollback" "$DEPLOY/deploy-hub.sh" --check-only "${base[@]}"
  ok "deploy-hub --rollback --previous restores .bak and the prior unit, and health"

  # manual rollback --to with no unit backup: derive the target unit release facts from the installed unit
  reset_deploy
  need_ok "deploy-hub --deploy for manual rollback" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$new_sha" --version 2.1.1 "${base[@]}"
  rm -f "$unitdir/summrise-hub.service.bak-2.1.0"
  need_ok "deploy-hub --rollback --to derives unit" "$DEPLOY/deploy-hub.sh" --rollback --to "$t/install/summrise-device.bak-2.1.0" --version 2.1.0 "${base[@]}"
  contains "$unit" "--release-version 2.1.0 --release-sha $old_sha --release-channel canary"
  need_ok "deploy-hub --check-only after manual rollback" "$DEPLOY/deploy-hub.sh" --check-only "${base[@]}"
  ok "deploy-hub --rollback --to derives the target unit release facts when no unit backup exists"

  # wrong sha: refused before any change
  reset_deploy
  expect_rc 1 "deploy-hub wrong sha" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$(printf 'f%.0s' {1..64})" --version 2.1.1 "${base[@]}"
  contains "$WORK/err" 'sha256 mismatch'
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$old_sha" ]] || fail "wrong-sha deploy changed the binary"
  [[ ! -s "$FAKE_SYSTEMCTL_LOG" ]] || fail "wrong-sha deploy called systemctl"
  ok "deploy-hub refuses a wrong sha before touching the service"

  # failed health -> auto-rollback: map candidate sha to a version != 2.1.1 so health never matches.
  reset_deploy
  printf '%s 2.1.0\n%s 2.1.0\n' "$old_sha" "$new_sha" >"$t/version-map"
  expect_rc 1 "deploy-hub health mismatch auto-rollback" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$new_sha" --version 2.1.1 "${base[@]}"
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$old_sha" ]] || fail "auto-rollback did not restore the old binary"
  contains "$unit" "--release-version 2.1.0 --release-sha $old_sha --release-channel canary"
  not_contains "$unit" "$new_sha"
  grep -Fq '2.1.0|hub|hub|ok' "$health_state" || fail "auto-rollback did not restore healthy 2.1.0"
  grep -Fq 'ROLLED_BACK' "$WORK/err" || fail "auto-rollback did not report ROLLED_BACK"
  compgen -G "$t/data/evidence/deploy-*-deploy-failed-rolled-back.json" >/dev/null || fail "rolled-back evidence missing"
  ok "deploy-hub auto-rolls back on a failed health poll and records it"

  # restart failure -> auto-rollback (fake systemctl fails while the candidate sha is installed)
  reset_deploy
  export FAKE_FAIL_SHA="$new_sha"
  expect_rc 1 "deploy-hub restart failure auto-rollback" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$new_sha" --version 2.1.1 "${base[@]}"
  unset FAKE_FAIL_SHA
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$old_sha" ]] || fail "restart-failure rollback did not restore the old binary"
  contains "$unit" "--release-version 2.1.0 --release-sha $old_sha --release-channel canary"
  ok "deploy-hub rolls back when systemctl restart fails"

  # --no-auto-rollback leaves the candidate in place
  reset_deploy
  printf '%s 2.1.0\n%s 2.1.0\n' "$old_sha" "$new_sha" >"$t/version-map"
  expect_rc 1 "deploy-hub --no-auto-rollback" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$new_sha" --version 2.1.1 "${base[@]}" --no-auto-rollback
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$new_sha" ]] || fail "--no-auto-rollback did not leave the candidate installed"
  contains "$unit" "--release-version 2.1.1 --release-sha $new_sha --release-channel canary"
  contains "$WORK/err" '--no-auto-rollback'
  contains "$WORK/err" 'install_atomic'
  ok "deploy-hub --no-auto-rollback leaves the candidate installed and prints recovery"

  # missing installed unit: refused before any change; check-only reports it too.
  reset_deploy
  rm -f "$unit"
  expect_rc 1 "deploy-hub missing unit" "$DEPLOY/deploy-hub.sh" --deploy --binary "$new" --sha256 "$new_sha" --version 2.1.1 "${base[@]}"
  contains "$WORK/err" 'no installed unit'
  [[ "$(sha256sum "$t/install/summrise-device" | awk '{print $1}')" == "$old_sha" ]] || fail "missing-unit deploy changed the binary"
  [[ ! -s "$FAKE_SYSTEMCTL_LOG" ]] || fail "missing-unit deploy called systemctl"
  expect_rc 1 "deploy-hub --check-only missing unit" "$DEPLOY/deploy-hub.sh" --check-only "${base[@]}"
  contains "$WORK/out" 'CHECK_FAIL no installed unit'
  ok "deploy-hub requires the installed unit before deploy and for check-only"

  # check-only unhealthy
  reset_deploy
  printf '2.1.0|hub|hub|bad\n' >"$health_state"
  expect_rc 1 "deploy-hub --check-only unhealthy" "$DEPLOY/deploy-hub.sh" --check-only "${base[@]}"
  contains "$WORK/out" 'CHECK_FAIL'
  ok "deploy-hub check-only fails on an unhealthy hub"

  # rollback refusals
  reset_deploy
  expect_rc 1 "rollback --previous without state" "$DEPLOY/deploy-hub.sh" --rollback --previous --version 2.1.0 "${base[@]}"
  expect_rc 1 "rollback to missing file" "$DEPLOY/deploy-hub.sh" --rollback --to "$t/nope.bak" --version 2.1.0 "${base[@]}"
  ok "deploy-hub rollback refuses missing targets/state"
  unset FAKE_SYSTEMCTL_LOG FAKE_SYSTEMCTL_INSTALL_DIR FAKE_SYSTEMCTL_VERSION_MAP FAKE_SYSTEMCTL_HEALTH_STATE || true
}

# --- install-mesh-infra.sh ---------------------------------------------------
test_mesh_infra() {
  local t="$WORK/mesh"
  mkdir -p "$t"
  make_fake_systemctl
  export FAKE_SYSTEMCTL_LOG="$t/systemctl.log"
  local pin
  pin="$(printf 'c%.0s' {1..64})"
  export FAKE_BROKER_LOG="$t/broker.log"
  export FAKE_BROKER_PIN="$pin"
  cat >"$WORK/bin/fake-broker" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${FAKE_BROKER_LOG:?}"
pin="${FAKE_BROKER_PIN:?}"
case "${1:-}" in
  --init-identity)
    path="$2"
    if [[ -e "$path" ]]; then echo "identity exists" >&2; exit 1; fi
    printf 'FAKE-IDENTITY-SECRET-DO-NOT-PRINT\n' >"$path"
    echo "pin $pin"
    ;;
  --print-pin)
    [[ -f "${3:-}" ]] || { echo "missing identity" >&2; exit 1; }
    echo "pin $pin"
    ;;
  *) echo "unexpected args: $*" >&2; exit 2 ;;
esac
SH
  cat >"$WORK/bin/fake-relay" <<'SH'
#!/bin/sh
exit 0
SH
  chmod +x "$WORK/bin/fake-broker" "$WORK/bin/fake-relay"
  local bsha rsha
  bsha="$(sha256sum "$WORK/bin/fake-broker" | awk '{print $1}')"
  rsha="$(sha256sum "$WORK/bin/fake-relay" | awk '{print $1}')"
  local opt="$t/opt" data="$t/data" unitdir="$t/systemd" ident="$t/data/mesh/broker.key" pinout="$t/data/evidence/mesh-broker-pin.txt"
  local user group
  user="$(id -un)"; group="$(id -gn)"
  local common=(--broker-binary "$WORK/bin/fake-broker" --broker-sha256 "$bsha"
    --relay-binary "$WORK/bin/fake-relay" --relay-sha256 "$rsha" --version 2.1.0
    --install-dir "$opt" --data-dir "$data" --broker-bind 100.85.163.159:8443 --relay-bind 100.85.163.159:8444
    --user "$user" --group "$group" --unit-dir "$unitdir" --systemctl-cmd "$WORK/bin/systemctl"
    --expect-pin "$pin" --pin-out "$pinout" --allow-unprivileged)

  : >"$FAKE_SYSTEMCTL_LOG"
  expect_rc 1 "mesh wildcard broker bind" "$DEPLOY/install-mesh-infra.sh" --check-only "${common[@]}" --broker-bind 0.0.0.0:8443
  contains "$WORK/err" 'wildcard'
  expect_rc 1 "mesh loopback relay bind" "$DEPLOY/install-mesh-infra.sh" --check-only "${common[@]}" --relay-bind 127.0.0.1:8444
  contains "$WORK/err" 'loopback'
  expect_rc 1 "mesh wrong broker sha" "$DEPLOY/install-mesh-infra.sh" --check-only "${common[@]}" --broker-sha256 "$(printf 'd%.0s' {1..64})"
  contains "$WORK/err" 'broker binary sha mismatch'
  ok "install-mesh-infra refuses wildcard/loopback binds and wrong hashes"

  need_ok "mesh --check-only" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-mesh-infra.sh" --check-only "${common[@]}"
  contains "$WORK/out" 'CHECK_OK'
  [[ ! -e "$opt" ]] || fail "mesh check-only created state"
  need_ok "mesh --dry-run" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-mesh-infra.sh" --dry-run "${common[@]}"
  contains "$WORK/out" 'DRY-RUN_OK'
  [[ ! -e "$opt" && ! -e "$data" ]] || fail "mesh dry-run created state"
  ok "install-mesh-infra check-only and dry-run write nothing"

  : >"$FAKE_SYSTEMCTL_LOG"
  need_ok "mesh apply" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-mesh-infra.sh" "${common[@]}"
  [[ -f "$ident" && "$(stat -c '%a' "$ident")" == "600" ]] || fail "broker identity missing or mode != 0600"
  [[ "$(cat "$pinout" 2>/dev/null)" == "$pin" ]] || fail "pin file missing/wrong at $pinout"
  not_contains "$WORK/out" 'FAKE-IDENTITY-SECRET'
  not_contains "$WORK/err" 'FAKE-IDENTITY-SECRET'
  local bunit="$unitdir/summrise-broker.service" runit="$unitdir/summrise-relay.service"
  contains "$bunit" "ExecStart=$opt/summrise-broker --bind 100.85.163.159:8443 --tls-identity $ident"
  contains "$runit" "ExecStart=$opt/summrise-relay --bind 100.85.163.159:8444"
  not_contains_active "$bunit" '--allow-public-bind'
  contains "$FAKE_SYSTEMCTL_LOG" 'enable --now summrise-broker.service summrise-relay.service'
  [[ "$(grep -c -- '--init-identity' "$FAKE_BROKER_LOG")" == "1" ]] || fail "identity init did not run exactly once"
  ok "install-mesh-infra installs units, mints identity once, records the public pin and never prints identity bytes"

  # a second run must not mint again; it reads the pin.
  : >"$FAKE_SYSTEMCTL_LOG"
  need_ok "mesh re-run" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-mesh-infra.sh" "${common[@]}"
  [[ "$(grep -c -- '--init-identity' "$FAKE_BROKER_LOG")" == "1" ]] || fail "identity was re-minted"
  [[ "$(grep -c -- '--print-pin' "$FAKE_BROKER_LOG")" == "1" ]] || fail "existing identity pin was not read"
  ok "install-mesh-infra never overwrites an existing broker identity"

  # pin mismatch refuses before touching units/start
  local before
  before="$(wc -l <"$FAKE_SYSTEMCTL_LOG")"
  expect_rc 1 "mesh pin mismatch" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-mesh-infra.sh" "${common[@]}" --expect-pin "$(printf 'e%.0s' {1..64})"
  contains "$WORK/err" 'pin mismatch'
  [[ "$(wc -l <"$FAKE_SYSTEMCTL_LOG")" == "$before" ]] || fail "pin-mismatch run still called systemctl"
  ok "install-mesh-infra refuses a pin mismatch before enabling units"

  # a differing existing binary is refused unless --force.
  cp "$WORK/bin/fake-relay" "$WORK/bin/fake-broker-alt"
  local alt_sha
  alt_sha="$(sha256sum "$WORK/bin/fake-broker-alt" | awk '{print $1}')"
  expect_rc 1 "mesh differing existing binary" env SYSTEMCTL_CMD="$WORK/bin/systemctl" "$DEPLOY/install-mesh-infra.sh" "${common[@]}" --broker-binary "$WORK/bin/fake-broker-alt" --broker-sha256 "$alt_sha"
  contains "$WORK/err" 'different broker binary already exists'
  ok "install-mesh-infra refuses to silently replace a differing binary"
  unset FAKE_BROKER_LOG FAKE_BROKER_PIN || true
}

# --- hub-nginx-switch.sh -----------------------------------------------------
test_nginx_switch() {
  local t="$WORK/nginx"
  mkdir -p "$t/backups" "$t/evidence"
  local orig="$t/original.conf"
  sed 's#proxy_pass http://127.0.0.1:7736;#proxy_pass http://100.74.250.98:7736;#' \
    "$ROOT/deploy/nginx/console-saisi.conf.template" >"$orig"
  local cfg="$t/console-saisi.conf"
  cp "$orig" "$cfg"
  export FAKE_NGINX_LOG="$t/nginx.log"
  export FAKE_RELOAD_LOG="$t/reload.log"
  export FAKE_NGINX_CONFIG="$cfg"
  cat >"$WORK/bin/nginx" <<'SH'
#!/usr/bin/env bash
printf 'nginx %s\n' "$*" >>"${FAKE_NGINX_LOG:?}"
exit "${FAKE_NGINX_T_RC:-0}"
SH
  cat >"$WORK/bin/reload" <<'SH'
#!/usr/bin/env bash
printf 'reload\n' >>"${FAKE_RELOAD_LOG:?}"
if [[ -n "${FAKE_RELOAD_ALWAYS_FAIL:-}" ]]; then exit 1; fi
if [[ -n "${FAKE_RELOAD_FAIL_ON_HUB:-}" ]] && grep -q 'proxy_pass http://127.0.0.1:7736;' "${FAKE_NGINX_CONFIG:?}" 2>/dev/null; then exit 1; fi
exit 0
SH
  chmod +x "$WORK/bin/nginx" "$WORK/bin/reload"
  local base=(--config "$cfg" --backup-dir "$t/backups" --nginx-cmd "$WORK/bin/nginx" --reload-cmd "$WORK/bin/reload" --evidence-dir "$t/evidence")
  : >"$FAKE_NGINX_LOG"; : >"$FAKE_RELOAD_LOG"
  unset FAKE_NGINX_T_RC FAKE_RELOAD_ALWAYS_FAIL FAKE_RELOAD_FAIL_ON_HUB || true

  # --check: plan only
  need_ok "nginx --check --to hub" "$DEPLOY/hub-nginx-switch.sh" --to hub --check "${base[@]}"
  contains "$WORK/out" 'CHECK_OK would change proxy_pass'
  cmp -s "$cfg" "$orig" || fail "nginx --check changed the config"
  ok "hub-nginx-switch --check plans the one-line upstream change without writing"

  # switch to hub + probe
  local hport
  hport="$(start_fixture nginx-origin --mode hub --allowed-hosts 'console.saisi.online,127.0.0.1' --version 2.1.0)"
  need_ok "nginx switch to hub" "$DEPLOY/hub-nginx-switch.sh" --to hub --probe-origin "http://127.0.0.1:$hport" \
    --expect-version 2.1.0 --expect-role hub --expect-scope hub "${base[@]}"
  grep -v '^[[:space:]]*#' "$cfg" | grep -Fq 'proxy_pass http://127.0.0.1:7736;' || fail "active proxy_pass not switched to hub"
  if grep -v '^[[:space:]]*#' "$cfg" | grep -Fq 'proxy_pass http://100.74.250.98:7736;'; then fail "old console upstream still active"; fi
  local backup
  backup="$(ls "$t/backups"/console-saisi.conf.*.bak | head -n 1)"
  cmp -s "$backup" "$orig" || fail "backup is not the exact original bytes"
  local diffcount
  diffcount="$(diff "$orig" "$cfg" | grep -c '^[<>]' || true)"
  [[ "$diffcount" == "2" ]] || fail "switch changed more than one line (diff lines: $diffcount)"
  contains "$FAKE_NGINX_LOG" 'nginx -t'
  [[ "$(grep -c '^reload$' "$FAKE_RELOAD_LOG")" == "1" ]] || fail "reload not called exactly once"
  contains "$WORK/out" 'origin probe OK'
  ok "hub-nginx-switch switches only the upstream line, backs up exact bytes, tests, reloads and probes"

  # idempotent re-run: already at target, no new backup.
  local backups_before
  backups_before="$(ls "$t/backups" | wc -l)"
  need_ok "nginx switch idempotent" "$DEPLOY/hub-nginx-switch.sh" --to hub "${base[@]}"
  contains "$WORK/out" 'already points at'
  [[ "$(ls "$t/backups" | wc -l)" == "$backups_before" ]] || fail "idempotent switch created another backup"
  ok "hub-nginx-switch is idempotent when already at the target"

  # switch back to console
  need_ok "nginx switch to console" "$DEPLOY/hub-nginx-switch.sh" --to console "${base[@]}"
  grep -v '^[[:space:]]*#' "$cfg" | grep -Fq 'proxy_pass http://100.74.250.98:7736;' || fail "did not switch back to console upstream"
  ok "hub-nginx-switch switches back to the console upstream (rollback path)"

  # restore from an exact backup (the newest backup holds the hub config; restoring it returns to hub)
  local backup_hub=""
  local f
  for f in "$t/backups"/console-saisi.conf.*.bak*; do
    [[ -f "$f" ]] || continue
    if grep -v '^[[:space:]]*#' "$f" | grep -Fq 'proxy_pass http://127.0.0.1:7736;'; then backup_hub="$f"; fi
  done
  [[ -n "$backup_hub" ]] || fail "no hub-upstream backup found to restore"
  need_ok "nginx restore backup" "$DEPLOY/hub-nginx-switch.sh" --restore "$backup_hub" "${base[@]}"
  grep -v '^[[:space:]]*#' "$cfg" | grep -Fq 'proxy_pass http://127.0.0.1:7736;' || fail "restore did not restore the hub upstream backup"
  ok "hub-nginx-switch --restore replays an exact saved config"

  # ambiguous config: two proxy_pass lines
  cp "$orig" "$cfg"; printf '        proxy_pass http://127.0.0.1:7736;\n' >>"$cfg"
  local ambiguous="$t/ambiguous.conf"; cp "$cfg" "$ambiguous"
  expect_rc 1 "nginx ambiguous proxy_pass" "$DEPLOY/hub-nginx-switch.sh" --to hub "${base[@]}"
  cmp -s "$cfg" "$ambiguous" || fail "ambiguous-config refusal changed the config"
  ok "hub-nginx-switch refuses a config with more than one proxy_pass"

  # unknown current upstream
  sed 's#proxy_pass http://100.74.250.98:7736;#proxy_pass http://192.0.2.10:9999;#' "$orig" >"$cfg"
  local unknown; unknown="$(cat "$cfg")"
  expect_rc 1 "nginx unknown upstream" "$DEPLOY/hub-nginx-switch.sh" --to hub "${base[@]}"
  contains "$WORK/err" 'neither the known hub'
  [[ "$(cat "$cfg")" == "$unknown" ]] || fail "unknown-upstream refusal changed the config"
  ok "hub-nginx-switch refuses an unknown current upstream"

  # nginx -t failure restores original bytes and does not reload
  cp "$orig" "$cfg"; : >"$FAKE_RELOAD_LOG"
  expect_rc 1 "nginx -t failure" env FAKE_NGINX_T_RC=1 "$DEPLOY/hub-nginx-switch.sh" --to hub "${base[@]}"
  cmp -s "$cfg" "$orig" || fail "nginx -t failure did not restore the original bytes"
  [[ ! -s "$FAKE_RELOAD_LOG" ]] || fail "nginx -t failure still reloaded nginx"
  contains "$WORK/err" 'nginx -t failed'
  ok "hub-nginx-switch restores the original bytes and skips reload on nginx -t failure"

  # reload failure: new config fails, original is restored and reloaded -> exit 1
  cp "$orig" "$cfg"; : >"$FAKE_RELOAD_LOG"
  expect_rc 1 "nginx reload failure with restore" env FAKE_RELOAD_FAIL_ON_HUB=1 "$DEPLOY/hub-nginx-switch.sh" --to hub "${base[@]}"
  cmp -s "$cfg" "$orig" || fail "reload failure did not restore the original bytes"
  [[ "$(grep -c '^reload$' "$FAKE_RELOAD_LOG")" == "2" ]] || fail "reload failure did not attempt reloading the restored config"
  ok "hub-nginx-switch restores and reloads the original on a failed reload"

  # both reloads fail -> exit 2 with the limitation named
  cp "$orig" "$cfg"
  expect_rc 2 "nginx reload fails for both" env FAKE_RELOAD_ALWAYS_FAIL=1 "$DEPLOY/hub-nginx-switch.sh" --to hub "${base[@]}"
  cmp -s "$cfg" "$orig" || fail "double reload failure did not restore the original bytes"
  contains "$WORK/err" 'RESTORE_AND_RELOAD_FAILED'
  ok "hub-nginx-switch exits 2 when neither the new nor the restored config can be reloaded"

  # probe mismatch: exits 1 and does NOT auto-revert
  cp "$orig" "$cfg"
  expect_rc 1 "nginx probe mismatch" "$DEPLOY/hub-nginx-switch.sh" --to hub --probe-origin "http://127.0.0.1:$hport" \
    --expect-version 9.9.9 --probe-seconds 1 "${base[@]}"
  grep -v '^[[:space:]]*#' "$cfg" | grep -Fq 'proxy_pass http://127.0.0.1:7736;' || fail "probe mismatch auto-reverted the config"
  contains "$WORK/err" 'NOT reverting automatically'
  ok "hub-nginx-switch leaves the switch in place and names the revert on a probe mismatch"
  unset FAKE_NGINX_LOG FAKE_RELOAD_LOG FAKE_NGINX_CONFIG FAKE_NGINX_T_RC FAKE_RELOAD_ALWAYS_FAIL FAKE_RELOAD_FAIL_ON_HUB || true
}

# Shared fixture pieces for the exposure audit / acceptance tests (also used by test-python-tools.py).
DEVICE_ID="$(printf 'a%.0s' {1..64})"
BROKER_PIN="$(printf 'd%.0s' {1..64})"
HUB_TOKEN_VALUE="hub-token-SECRET-value"
HUB_RELEASE_VERSION="2.1.0"
HUB_RELEASE_SHA="$(printf 'b%.0s' {1..64})"
HUB_RELEASE_CHANNEL="canary"

render_hub_unit() { # <template> <out> <install-dir> <data-dir> <version> <sha> <channel> [user] [group]
  local tpl="$1" out="$2" install_dir="$3" data_dir="$4" version="$5" sha="$6" channel="$7"
  local user="${8:-$(id -un)}" group="${9:-$(id -gn)}"
  sed -e "s#/opt/summrise-hub#$install_dir#g" \
      -e "s#/var/lib/summrise-hub#$data_dir#g" \
      -e "s#^User=summrise#User=$user#" \
      -e "s#^Group=summrise#Group=$group#" \
      -e "s#__RELEASE_VERSION__#$version#g" \
      -e "s#__RELEASE_SHA__#$sha#g" \
      -e "s#__RELEASE_CHANNEL__#$channel#g" \
      "$tpl" >"$out"
}

make_console_fixture() { # <dir>: source store, migrate reports, hub data, units/ss/journal/token
  local d="$1"
  mkdir -p "$d"
  python3 - "$ROOT" "$d" <<'PY'
import importlib.util, sys
from pathlib import Path
root, d = sys.argv[1], Path(sys.argv[2])
spec = importlib.util.spec_from_file_location("tpt", str(Path(root) / "scripts/deploy/test-python-tools.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
m.write_console_store(d / "source")
PY
  python3 "$DEPLOY/migrate-control-state.py" inventory --source "$d/source" --report "$d/inventory.json" --now-ms 1700000000000 >/dev/null
  python3 "$DEPLOY/migrate-control-state.py" import --source "$d/source" --hub-data "$d/hub" --report "$d/migration.json" --now-ms 1700000000000 >/dev/null 2>&1
  mkdir -p "$d/hub/secrets" "$d/hub/mesh" "$d/systemd" "$d/mirror"
  chmod 700 "$d/hub/secrets" "$d/hub/mesh"
  python3 - "$d/hub" "$HUB_TOKEN_VALUE" <<'PY'
import json, os, sys, time
from pathlib import Path
hub = Path(sys.argv[1])
(hub / "secrets" / "epoch-1.seed").write_text("epoch-seed-material\n")
os.chmod(hub / "secrets" / "epoch-1.seed", 0o600)
cert = {"epoch": 1, "public_key": "e" * 64, "issued_at_ms": int(time.time() * 1000) - 3600_000,
        "signature": "f" * 128}
(hub / "secrets" / "epoch-1.cert.json").write_text(json.dumps(cert) + "\n")
os.chmod(hub / "secrets" / "epoch-1.cert.json", 0o600)
(hub / "secrets" / "root.pub").write_text("c" * 64 + "\n")
os.chmod(hub / "secrets" / "root.pub", 0o600)
(hub / "secrets" / "operator.token").write_text(sys.argv[2] + "\n")
os.chmod(hub / "secrets" / "operator.token", 0o600)
(hub / "mesh" / "broker.key").write_text("broker-key-material\n")
os.chmod(hub / "mesh" / "broker.key", 0o600)
(hub / "identity.key").write_text("d" * 64 + "\n")
os.chmod(hub / "identity.key", 0o600)
role = {"role": "hub",
        "entry": {"bind": "127.0.0.1:7736", "allowed_hosts": ["console.saisi.online"], "trusted_proxy": "127.0.0.1"},
        "control": {"store_dir": "control", "subkey_key_file": "secrets/epoch-1.seed",
                    "subkey_certificate_file": "secrets/epoch-1.cert.json",
                    "root_public_key_file": "secrets/root.pub", "min_epoch": 1}}
(hub / "role.json").write_text(json.dumps(role, indent=2) + "\n")
os.chmod(hub / "role.json", 0o600)
PY
  [[ "$(stat -c '%a' "$d/hub/role.json")" == "600" ]] || fail "fixture role.json mode"
  cp "$ROOT/packaging/linux/summrise-broker.service" "$ROOT/packaging/linux/summrise-relay.service" "$d/systemd/"
  render_hub_unit "$ROOT/packaging/linux/summrise-hub.service" "$d/systemd/summrise-hub.service" \
    "$d/opt" "$d/hub" "$HUB_RELEASE_VERSION" "$HUB_RELEASE_SHA" "$HUB_RELEASE_CHANNEL"
  printf 'summrise-hub active enabled\nsummrise-broker active enabled\nsummrise-relay active enabled\n' >"$d/units"
  cat >"$d/ss" <<'SS'
State Recv-Q Send-Q Local Address:Port Peer Address:Port Process
LISTEN 0 4096 127.0.0.1:7736 0.0.0.0:* users:(("summrise-device",pid=101,fd=3))
LISTEN 0 4096 127.0.0.1:7737 0.0.0.0:* users:(("summrise-device",pid=102,fd=3))
LISTEN 0 4096 100.85.163.159:8443 0.0.0.0:* users:(("summrise-broker",pid=201,fd=3))
LISTEN 0 4096 100.85.163.159:8444 0.0.0.0:* users:(("summrise-relay",pid=202,fd=3))
LISTEN 0 4096 100.85.163.159:443 0.0.0.0:* users:(("nginx",pid=301,fd=6))
SS
  printf 'summrise-hub[123]: started\nsummrise-hub[123]: listening on 127.0.0.1:7736 and 127.0.0.1:7737\nevent loop running\n' >"$d/journal"
  printf '%s\n' "$HUB_TOKEN_VALUE" >"$d/token"; chmod 600 "$d/token"
}

make_acceptance_env() { # <dir> <fixture-prefix>: hub/local/broker loopback fixtures; sets A_DIR + ports
  local d="$1" prefix="$2"
  make_console_fixture "$d"
  A_DIR="$d"
  A_HUB_PORT="$(start_fixture "${prefix}-hub" --mode hub --allowed-hosts 'console.saisi.online,127.0.0.1' --mcp-auth-token-file "$d/token")"
  A_LOCAL_PORT="$(start_fixture "${prefix}-local" --mode local --device-id "$DEVICE_ID")"
  printf '2.1.0|broker|mesh|ok\n' >"$d/broker.state"
  A_BROKER_PORT="$(start_fixture "${prefix}-broker" --mode health --state-file "$d/broker.state")"
}

acceptance_args() { # fills ACC_ARGS for the current A_DIR/A_* ports
  ACC_ARGS=(--fixture --origin "http://127.0.0.1:$A_HUB_PORT" --loopback-entry "http://127.0.0.1:$A_HUB_PORT"
    --local-entry "http://127.0.0.1:$A_LOCAL_PORT" --device-id "$DEVICE_ID" --token-file "$A_DIR/token"
    --control-dir "$A_DIR/hub/control" --hub-data "$A_DIR/hub"
    --inventory-report "$A_DIR/inventory.json" --migration-report "$A_DIR/migration.json"
    --role-json "$A_DIR/hub/role.json" --systemd-dir "$A_DIR/systemd" --units-file "$A_DIR/units"
    --ss-file "$A_DIR/ss" --journal-file "$A_DIR/journal" --mirror-root "$A_DIR/mirror"
    --expected-owner "$(id -un)" --broker-print-pin-cmd "printf 'pin %s\\n' $BROKER_PIN"
    --broker-health-url "http://127.0.0.1:$A_BROKER_PORT/health"
    --expected-release-sha "$HUB_RELEASE_SHA" --expected-release-channel "$HUB_RELEASE_CHANNEL")
}

test_exposure_audit() {
  local t="$WORK/exposure"; make_console_fixture "$t"
  local hport
  hport="$(start_fixture exp-hub --mode hub --allowed-hosts 'console.saisi.online,127.0.0.1' --mcp-auth-token-file "$t/token")"
  printf 'USER PID COMMAND\nroot 1 /sbin/init\nzss 500 /opt/summrise-hub/summrise-device --role hub --data /var/lib/summrise-hub\n' >"$t/ps"
  printf 'summrise-hub.service loaded active running Summrise hub\nsummrise-broker.service loaded active running broker\n' >"$t/units"
  local base=(--fixture --ss-file "$t/ss" --ps-file "$t/ps" --units-file "$t/units"
    --nginx-config "$ROOT/deploy/nginx/console-saisi.conf.template"
    --nginx-snippet "$ROOT/deploy/nginx/summrise-static-artifacts.conf.template"
    --origin "http://127.0.0.1:$hport" --loopback-entry "http://127.0.0.1:$hport" --device-id "$DEVICE_ID")

  need_ok "exposure audit positive fixture" "$DEPLOY/exposure-audit.sh" "${base[@]}" --evidence-dir "$t/ev"
  contains "$WORK/out" 'exposure-audit: FIXTURE_OK'
  [[ "$(grep -c '^PASS ' "$WORK/out")" == "12" ]] || fail "expected 12 PASS rows in exposure fixture run"
  [[ "$(grep -c '^SKIP ' "$WORK/out")" == "2" ]] || fail "expected 2 SKIP rows (direct probe, cert) in exposure fixture run"
  contains "$t/ev"/exposure-*.json '"mode": "fixture"'
  contains "$t/ev"/exposure-*.json '"A6-listener-entry"'
  ok "exposure-audit passes the rendered host fixture and marks the evidence mode=fixture"

  if command -v openssl >/dev/null 2>&1; then
    openssl req -x509 -newkey rsa:2048 -nodes -keyout "$t/cert.key" -out "$t/cert-90.pem" -days 90 -subj '/CN=console.saisi.online' >/dev/null 2>&1
    need_ok "exposure audit with valid cert" "$DEPLOY/exposure-audit.sh" "${base[@]}" --cert-file "$t/cert-90.pem"
    contains "$WORK/out" 'PASS A9-cert:'
    [[ "$(grep -c '^SKIP ' "$WORK/out")" == "1" ]] || fail "expected only the direct-probe SKIP with a cert supplied"
    ok "exposure-audit checks certificate expiry (> 30 days passes)"

    openssl req -x509 -newkey rsa:2048 -nodes -keyout "$t/cert-short.key" -out "$t/cert-short.pem" -days 1 -subj '/CN=console.saisi.online' >/dev/null 2>&1
    expect_rc 1 "exposure audit with short cert" "$DEPLOY/exposure-audit.sh" "${base[@]}" --cert-file "$t/cert-short.pem"
    contains "$WORK/out" 'FAIL A9-cert:'
    ok "exposure-audit fails a certificate with < 30 days remaining"
  fi

  # negative host fixture: wildcard listener, loopback mesh bind, console process, old upstream,
  # snippet missing the union/immutable, host gate ignored, forged header accepted, unauth mcp 200
  local bad="$WORK/exposure-bad"; mkdir -p "$bad"
  sed -e 's/127.0.0.1:7736/0.0.0.0:7736/' -e 's/100.85.163.159:8443/127.0.0.1:8443/' "$t/ss" >"$bad/ss"
  printf 'USER PID COMMAND\nroot 1 /sbin/init\nzss 900 /opt/summrise-console/summrise-console.exe --bind 0.0.0.0\n' >"$bad/ps"
  printf 'summrise-hub.service loaded active running Summrise hub\nsummrise-console-staging.service loaded failed failed old console\n' >"$bad/units"
  sed 's#proxy_pass http://127.0.0.1:7736;#proxy_pass http://100.74.250.98:7736;#' "$ROOT/deploy/nginx/console-saisi.conf.template" >"$bad/vhost.conf"
  grep -v 'immutable' "$ROOT/deploy/nginx/summrise-static-artifacts.conf.template" >"$bad/snippet.conf"
  grep -v 'return 404' "$bad/snippet.conf" >"$bad/snippet2.conf" && mv "$bad/snippet2.conf" "$bad/snippet.conf"
  local bport
  bport="$(start_fixture exp-bad --mode hub --allowed-hosts 'console.saisi.online,127.0.0.1' --ignore-host --forged-header-ok --mcp-unauth-status 200)"
  local badargs=(--fixture --ss-file "$bad/ss" --ps-file "$bad/ps" --units-file "$bad/units"
    --nginx-config "$bad/vhost.conf" --nginx-snippet "$bad/snippet.conf"
    --origin "http://127.0.0.1:$bport" --loopback-entry "http://127.0.0.1:$bport" --device-id "$DEVICE_ID")
  if command -v openssl >/dev/null 2>&1 && [[ -f "$t/cert-short.pem" ]]; then badargs+=(--cert-file "$t/cert-short.pem"); fi
  expect_rc 1 "exposure audit negative fixture" "$DEPLOY/exposure-audit.sh" "${badargs[@]}"
  contains "$WORK/out" 'FAIL A6-listener-entry:'
  contains "$WORK/out" 'FAIL A6-listener-broker:'
  contains "$WORK/out" 'FAIL A6-no-console:'
  contains "$WORK/out" 'FAIL A6-nginx-upstream:'
  contains "$WORK/out" 'FAIL B2-nginx-snippet:'
  contains "$WORK/out" 'FAIL A7-host-gate:'
  contains "$WORK/out" 'FAIL A7-forged-header:'
  contains "$WORK/out" 'FAIL A8-unauth-mcp:'
  contains "$WORK/err" 'EXPOSURE_FAIL'
  ok "exposure-audit fails closed on wildcard binds, console residue, old upstream, snippet drift, host-gate/forged-header/unauth-MCP regressions"

  # a snippet regex that still accepts old appended sidecars fails B2
  local olds="$WORK/exposure-olds"; mkdir -p "$olds"
  python3 - "$ROOT/deploy/nginx/summrise-static-artifacts.conf.template" "$olds/snippet.conf" <<'PY'
import sys
text = open(sys.argv[1], encoding="utf-8").read()
old = "summrise-(?:launch|device|console|shell|helper)-[0-9]+\\.[0-9]+\\.[0-9]+-(?:canary|stable)(?:\\.exe|\\.sidecar\\.json)"
new = "summrise-(?:launch|device|console|shell|helper)-[0-9]+\\.[0-9]+\\.[0-9]+-(?:canary|stable)(?:\\.exe(?:\\.sidecar\\.json)?|\\.sidecar\\.json)"
assert old in text, "canonical regex fragment changed; update this negative fixture"
open(sys.argv[2], "w", encoding="utf-8").write(text.replace(old, new, 1))
PY
  expect_rc 1 "exposure old appended sidecar regex" "$DEPLOY/exposure-audit.sh" --fixture \
    --ss-file "$t/ss" --ps-file "$t/ps" --units-file "$t/units" \
    --nginx-config "$ROOT/deploy/nginx/console-saisi.conf.template" --nginx-snippet "$olds/snippet.conf" \
    --origin "http://127.0.0.1:$hport" --loopback-entry "http://127.0.0.1:$hport" --device-id "$DEVICE_ID"
  contains "$WORK/out" 'FAIL B2-nginx-snippet:'
  contains "$WORK/out" 'accepts non-canonical sidecar'
  ok "exposure-audit rejects a snippet regex that still accepts old appended sidecars"

  # fixture files are refused in deployment mode, and --fixture requires its inputs
  expect_rc 2 "exposure deployment refuses fixture files" "$DEPLOY/exposure-audit.sh" --ss-file "$t/ss" --device-id "$DEVICE_ID"
  expect_rc 2 "exposure fixture requires inputs" "$DEPLOY/exposure-audit.sh" --fixture --device-id "$DEVICE_ID"
  ok "exposure-audit refuses fixture-only inputs outside --fixture and requires them inside it"
}

test_hub_acceptance() {
  local t="$WORK/acceptance"
  make_acceptance_env "$t" acc
  acceptance_args
  # C5c-1/C5c-2 signed-in hub state: hash-only control/refresh.json (0600, after the first
  # exchange) and the transient control/login.code are accepted by B2 as non-migrated state.
  python3 - "$t/hub/control" <<'PY'
import hashlib, json, os, sys
from pathlib import Path
root = Path(sys.argv[1])
doc = {"schema": "control.refresh.v1", "rows": [{
    "refresh_hash": hashlib.sha256(b"browser-refresh-credential").hexdigest(),
    "principal_id": "0" * 32, "workspace": "1" * 32, "role": "admin",
    "created_at_ms": 1700000000000, "expires_at_ms": 1700000000000 + 30 * 24 * 3600 * 1000}]}
(root / "refresh.json").write_text(json.dumps(doc) + "\n")
os.chmod(root / "refresh.json", 0o600)
(root / "login.code").write_text("login-code-SECRET-value\n")
os.chmod(root / "login.code", 0o600)
# The control store's atomic writer leaves the previous complete JSON as `<name>.bak`; a real
# designate already produces devices.json.bak. B2 accepts allowlisted companions beside the
# import manifest and still refuses unknown names.
(root / "devices.json.bak").write_text('[{"id":"previous"}]\n')
os.chmod(root / "devices.json.bak", 0o600)
PY
  local ev="$t/ev-positive"
  need_ok "hub acceptance positive fixture" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --evidence-dir "$ev"
  contains "$WORK/out" 'hub-acceptance: FIXTURE_OK'
  [[ "$(grep -c '^PASS ' "$WORK/out")" == "37" ]] || fail "expected 37 PASS rows in acceptance fixture run (got $(grep -c '^PASS ' "$WORK/out"))"
  if grep -q '^FAIL ' "$WORK/out"; then fail "acceptance positive run had FAIL rows"; fi
  contains "$ev"/acceptance-*.json '"mode": "fixture"'
  contains "$ev"/acceptance-*.json '"B1-inventory-equals-import"'
  [[ -f "$ev/token-proof.json" && -f "$ev/local-page.html" && -f "$ev/origin-page.html" && -f "$ev/routes.txt" ]] || fail "acceptance evidence files missing"
  ls "$ev"/control-files-*.txt >/dev/null 2>&1 || fail "acceptance control-files evidence missing"
  if grep -Rq -- "$HUB_TOKEN_VALUE" "$ev" "$WORK/out" "$WORK/err"; then fail "acceptance output/evidence leaked the token value"; fi
  local rhash; rhash="$(python3 -c 'import hashlib; print(hashlib.sha256(b"browser-refresh-credential").hexdigest())')"
  if grep -Rq -e "$rhash" -e 'login-code-SECRET-value' "$ev" "$WORK/out" "$WORK/err"; then fail "acceptance output/evidence leaked refresh store material"; fi
  contains "$WORK/out" 'control/refresh.json present after sign-in (1 hash-only rows, schema control.refresh.v1, mode 0600)'
  contains "$WORK/out" 'transient skipped: login.code (not migrated state)'
  contains "$WORK/out" 'atomic-write backups: devices.json.bak'
  contains "$ev/routes.txt" '/fleet 401'
  ok "hub-acceptance passes all 37 fixture rows across A1-A4/A10-A11/B1-B3/B6/B8/C1-C2/C5 without leaking tokens"

  # An unknown *.bak name is still an unexpected control-store file, not silently skipped.
  printf '{}\n' >"$t/hub/control/mystery.json.bak"; chmod 600 "$t/hub/control/mystery.json.bak"
  expect_rc 1 "acceptance unknown bak name" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  contains "$WORK/out" 'unexpected mystery.json.bak'
  rm -f "$t/hub/control/mystery.json.bak"
  ok "hub-acceptance B2 refuses a *.bak whose base name is not managed control state"

  # missing fixture input -> usage error, never a silent skip
  local nojournal=() skip=0 a
  for a in "${ACC_ARGS[@]}"; do if [[ "$skip" -eq 1 ]]; then skip=0; continue; fi; if [[ "$a" == "--journal-file" ]]; then skip=1; continue; fi; nojournal+=("$a"); done
  expect_rc 2 "acceptance fixture missing journal" "$DEPLOY/hub-acceptance.sh" --fixture "${nojournal[@]}"
  local nosha=() skip=0 a
  for a in "${ACC_ARGS[@]}"; do if [[ "$skip" -eq 1 ]]; then skip=0; continue; fi; if [[ "$a" == "--expected-release-sha" ]]; then skip=1; continue; fi; nosha+=("$a"); done
  expect_rc 2 "acceptance fixture missing release sha" "$DEPLOY/hub-acceptance.sh" --fixture "${nosha[@]}"
  contains "$WORK/err" '--expected-release-sha'
  ok "hub-acceptance requires its fixture inputs (no silent skips)"

  # tampered control store: B2 hash mismatch
  cp -p "$t/hub/control/tokens.json" "$t/tokens.bak"
  printf ' ' >>"$t/hub/control/tokens.json"
  expect_rc 1 "acceptance control tamper" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  cp -p "$t/tokens.bak" "$t/hub/control/tokens.json"
  ok "hub-acceptance detects a control-store file that diverges from the import report"

  # F2: control/refresh.json is accepted only as hash-only C5c-1 rows (0600, schema-exact); a
  # plaintext row, wrong schema, loose mode, import-manifest listing or non-regular transient
  # login.code fails B2. Values never appear in output.
  cp -p "$t/hub/control/refresh.json" "$t/refresh.bak"
  python3 - "$t/hub/control/refresh.json" <<'PY'
import json, sys
p = sys.argv[1]
doc = json.load(open(p))
doc["rows"][0]["refresh"] = "refresh-SECRET-plaintext"
open(p, "w").write(json.dumps(doc) + "\n")
PY
  chmod 600 "$t/hub/control/refresh.json"
  expect_rc 1 "acceptance refresh plaintext row" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  contains "$WORK/out" 'control/refresh.json invalid: row 0 keys must be exactly'
  if grep -q 'refresh-SECRET-plaintext' "$WORK/out" "$WORK/err"; then fail "refresh plaintext leaked into acceptance output"; fi
  cp -p "$t/refresh.bak" "$t/hub/control/refresh.json"; chmod 640 "$t/hub/control/refresh.json"
  expect_rc 1 "acceptance refresh loose mode" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  contains "$WORK/out" 'control/refresh.json invalid: mode 0640 != 0600'
  contains "$WORK/out" 'FAIL B2-control-perms:'
  contains "$WORK/out" 'refresh.json mode 0640 != 0600'
  cp -p "$t/refresh.bak" "$t/hub/control/refresh.json"; chmod 600 "$t/hub/control/refresh.json"
  python3 - "$t/hub/control/refresh.json" <<'PY'
import json, sys
p = sys.argv[1]
doc = json.load(open(p)); doc["schema"] = "control.refresh.v2"
open(p, "w").write(json.dumps(doc) + "\n")
PY
  expect_rc 1 "acceptance refresh wrong schema" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  contains "$WORK/out" "schema 'control.refresh.v2'"
  cp -p "$t/refresh.bak" "$t/hub/control/refresh.json"; chmod 600 "$t/hub/control/refresh.json"
  python3 - "$t/migration.json" "$t/migration-list-refresh.json" "$t/hub/control/refresh.json" <<'PY'
import hashlib, json, sys
src, dst, refresh = sys.argv[1:]
doc = json.load(open(src))
data = open(refresh, "rb").read()
doc["after"]["files"]["manifest"].append({"path": "refresh.json", "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)})
open(dst, "w").write(json.dumps(doc) + "\n")
PY
  expect_rc 1 "acceptance refresh listed in import manifest" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --migration-report "$t/migration-list-refresh.json"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  contains "$WORK/out" 'never migrated'
  mv "$t/hub/control/login.code" "$t/login.code.real"
  ln -s "$t/login.code.real" "$t/hub/control/login.code"
  expect_rc 1 "acceptance transient login.code symlink" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  contains "$WORK/out" 'control/login.code must be a regular file'
  rm -f "$t/hub/control/login.code"; mv "$t/login.code.real" "$t/hub/control/login.code"; chmod 600 "$t/hub/control/login.code"
  need_ok "acceptance refresh store + transient login.code accepted" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  ok "hub-acceptance B2 accepts hash-only control/refresh.json + transient login.code and fails plaintext/schema/loose-mode/manifest/non-regular entries"

  # unexpected root seed + sessions store
  printf 'ROOT-SEED-SHOULD-NEVER-BE-HERE\n' >"$t/hub/grant.key"
  expect_rc 1 "acceptance root seed" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B6-no-root-seed:'
  if grep -q 'ROOT-SEED-SHOULD-NEVER-BE-HERE' "$WORK/out" "$WORK/err"; then fail "root seed content leaked into acceptance output"; fi
  rm -f "$t/hub/grant.key"
  printf '[]\n' >"$t/hub/sessions.json"
  expect_rc 1 "acceptance sessions store" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B8-no-sessions:'
  rm -f "$t/hub/sessions.json"
  ok "hub-acceptance fails a root seed or console sessions store under hub data without printing contents"

  # M4a custody checks: a missing/malformed root anchor, a stale/expired certificate or a wrong
  # certificate epoch fail B2-role-custody; identity.key is an allowed hub key (not a foreign seed).
  cp -p "$t/hub/secrets/root.pub" "$t/root.pub.bak"
  printf 'not-hex\n' >"$t/hub/secrets/root.pub"
  expect_rc 1 "acceptance malformed root anchor" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-role-custody:'
  contains "$WORK/out" 'root_public_key_file'
  rm -f "$t/hub/secrets/root.pub"
  expect_rc 1 "acceptance missing root anchor" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-role-custody:'
  cp -p "$t/root.pub.bak" "$t/hub/secrets/root.pub"
  chmod 600 "$t/hub/secrets/root.pub"
  cp -p "$t/hub/secrets/epoch-1.cert.json" "$t/cert.bak"
  python3 - "$t/hub/secrets/epoch-1.cert.json" <<'PY'
import json, sys, time
p = sys.argv[1]
c = json.load(open(p))
c["issued_at_ms"] = int(time.time() * 1000) - 8 * 24 * 3600 * 1000
open(p, "w").write(json.dumps(c) + "\n")
PY
  chmod 600 "$t/hub/secrets/epoch-1.cert.json"
  expect_rc 1 "acceptance stale subkey cert" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-role-custody:'
  contains "$WORK/out" 'MAX_SUBKEY_CERT_AGE_MS'
  python3 - "$t/hub/secrets/epoch-1.cert.json" <<'PY'
import json, sys, time
p = sys.argv[1]
c = json.load(open(p))
c["issued_at_ms"] = int(time.time() * 1000) - 3600_000
c["epoch"] = 2
open(p, "w").write(json.dumps(c) + "\n")
PY
  chmod 600 "$t/hub/secrets/epoch-1.cert.json"
  expect_rc 1 "acceptance wrong cert epoch" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-role-custody:'
  contains "$WORK/out" 'certificate epoch 2 != workspace grant_epoch 1'
  cp -p "$t/cert.bak" "$t/hub/secrets/epoch-1.cert.json"; chmod 600 "$t/hub/secrets/epoch-1.cert.json"
  need_ok "acceptance identity.key allowed" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'B6-no-root-seed'
  ok "hub-acceptance enforces the M4a root anchor and 7-day epoch certificate lifetime, and allows identity.key"

  # wrong owner, wrong token, wrong expected pin, journal red flags
  expect_rc 1 "acceptance wrong owner" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --expected-owner nobody
  contains "$WORK/out" 'FAIL B2-control-perms:'
  printf 'wrong-token\n' >"$t/wrong.token"
  expect_rc 1 "acceptance wrong token" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --token-file "$t/wrong.token"
  contains "$WORK/out" 'FAIL B3-token-call:'
  expect_rc 1 "acceptance wrong pin" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --expected-pin "$(printf 'e%.0s' {1..64})"
  contains "$WORK/out" 'FAIL C1-workspace-mesh:'
  printf 'opening grant.seed root-journal-marker\npanicked at boot root-journal-marker\n' >"$t/bad-journal"
  expect_rc 1 "acceptance bad journal" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --journal-file "$t/bad-journal"
  contains "$WORK/out" 'FAIL A11-journal:'
  contains "$WORK/out" 'root-seed-patterns=1'
  contains "$WORK/out" 'panic/fatal=1'
  if grep -q 'root-journal-marker' "$WORK/out" "$WORK/err"; then fail "raw journal line leaked into acceptance output"; fi
  ok "hub-acceptance fails wrong owner/token/pin and journal root-seed/panic patterns (redacted counts only)"

  # release-fact drift: wrong expected sha; unit wrong version; unit missing --release-sha
  expect_rc 1 "acceptance wrong release sha" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --expected-release-sha "$(printf 'e%.0s' {1..64})"
  contains "$WORK/out" 'FAIL A11-unit-scan:'
  contains "$WORK/out" "!= expected '$(printf 'e%.0s' {1..64})'"
  cp -p "$t/systemd/summrise-hub.service" "$t/hub-unit.bak"
  sed -i 's/--release-version 2.1.0/--release-version 2.1.9/' "$t/systemd/summrise-hub.service"
  expect_rc 1 "acceptance unit wrong release version" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL A11-unit-scan:'
  contains "$WORK/out" '--release-version'
  cp -p "$t/hub-unit.bak" "$t/systemd/summrise-hub.service"
  sed -i 's/--release-sha [0-9a-f]*//' "$t/systemd/summrise-hub.service"
  expect_rc 1 "acceptance unit missing release sha" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL A11-unit-scan:'
  contains "$WORK/out" 'lacks --release-sha'
  cp -p "$t/hub-unit.bak" "$t/systemd/summrise-hub.service"
  ok "hub-acceptance fails a wrong release sha, a wrong unit release version and a unit missing --release-sha"

  # wrong scope on the hub fixture, wrong local device id, /next 200 page, ignored local Host
  local badscope
  badscope="$(start_fixture acc-badscope --mode hub --allowed-hosts 'console.saisi.online,127.0.0.1' --mcp-auth-token-file "$t/token" --scope local)"
  expect_rc 1 "acceptance wrong hub scope" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" \
    --origin "http://127.0.0.1:$badscope" --loopback-entry "http://127.0.0.1:$badscope"
  contains "$WORK/out" 'FAIL A2-health-loopback:'
  contains "$WORK/out" 'FAIL A10-origin-session:'
  local baddev
  baddev="$(start_fixture acc-baddev --mode local --device-id "$(printf 'b%.0s' {1..64})")"
  expect_rc 1 "acceptance wrong local device" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --local-entry "http://127.0.0.1:$baddev"
  contains "$WORK/out" 'FAIL A3-local-session:'
  local badnext
  badnext="$(start_fixture acc-badnext --mode hub --allowed-hosts 'console.saisi.online,127.0.0.1' --mcp-auth-token-file "$t/token" --next-status 200)"
  expect_rc 1 "acceptance /next 200" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" \
    --origin "http://127.0.0.1:$badnext" --loopback-entry "http://127.0.0.1:$badnext"
  contains "$WORK/out" 'FAIL A10-next:'
  local badlocal
  badlocal="$(start_fixture acc-badlocal --mode local --device-id "$DEVICE_ID" --ignore-host)"
  expect_rc 1 "acceptance ignored local host" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --local-entry "http://127.0.0.1:$badlocal"
  contains "$WORK/out" 'FAIL A3-local-host-gate:'
  ok "hub-acceptance fails wrong hub scope, wrong local device id, a 200 /next and a local entry that ignores the Host gate"
}

# --- hub-acceptance B2/C1 after the post-import mesh record (B-7) -------------
test_hub_acceptance_mesh_delta() {
  local t="$WORK/acceptance-mesh"
  make_acceptance_env "$t" accmesh
  # The real 9VH shape: a source workspace with no mesh record, in the compact JSON the Rust
  # console/designate persists. Regenerate the reports and the migrated store from it.
  python3 - "$t/source/workspace.json" <<'PY'
import json, sys
p = sys.argv[1]
doc = json.load(open(p, encoding="utf-8"))
doc.pop("mesh", None)
open(p, "w", encoding="utf-8").write(json.dumps(doc, separators=(",", ":")))
PY
  rm -rf "$t/hub/control"
  python3 "$DEPLOY/migrate-control-state.py" inventory --source "$t/source" --report "$t/inventory.json" --now-ms 1700000000000 >/dev/null
  python3 "$DEPLOY/migrate-control-state.py" import --source "$t/source" --hub-data "$t/hub" --report "$t/migration.json" --now-ms 1700000000000 >/dev/null 2>&1
  acceptance_args

  # Without the mesh record: B2 still matches the import manifest, C1 fails with the supported
  # offline remediation (hub-ceremony.sh --set-mesh ...).
  expect_rc 1 "acceptance mesh absent after import" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'PASS B2-control-hashes:'
  contains "$WORK/out" 'FAIL C1-workspace-mesh:'
  contains "$WORK/out" 'hub-ceremony.sh --set-mesh --broker <broker-url> --pin <pin>'

  # Simulate the verified offline write: the same compact JSON shape the device persists with
  # the mesh record added, matching the fixture broker pin and origin.
  # Rust's `StoredWorkspace` writes `mesh` just before `hub` (or near the end in this fixture),
  # not necessarily last: insert it before the last existing member to exercise the raw splice.
  python3 - "$t/hub/control/workspace.json" "$BROKER_PIN" <<'PY'
import json, sys
p, pin = sys.argv[1], sys.argv[2]
doc = json.load(open(p, encoding="utf-8"))
items = list(doc.items())
out = {}
for key, value in items[:-1]:
    out[key] = value
out["mesh"] = {"broker": "https://100.85.163.159:8443", "pins": [pin]}
if items:
    out[items[-1][0]] = items[-1][1]
open(p, "w", encoding="utf-8").write(json.dumps(out, separators=(",", ":")))
PY
  need_ok "acceptance with post-import mesh record" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}" --evidence-dir "$t/ev-mesh"
  contains "$WORK/out" 'hub-acceptance: FIXTURE_OK'
  contains "$WORK/out" 'PASS B2-control-hashes:'
  contains "$WORK/out" 'verified post-import mesh record'
  contains "$WORK/out" 'PASS C1-workspace-mesh:'
  [[ "$(grep -c '^PASS ' "$WORK/out")" == "37" ]] || fail "expected 37 PASS rows with the mesh delta (got $(grep -c '^PASS ' "$WORK/out"))"
  if grep -q '^FAIL ' "$WORK/out"; then fail "acceptance mesh-delta run had FAIL rows"; fi

  # Any other change to workspace.json fails B2: the pre-mesh bytes must still hash to the
  # import manifest (the C1 mesh record is the only accepted post-import delta).
  cp -p "$t/hub/control/workspace.json" "$t/workspace.mesh.bak"
  python3 - "$t/hub/control/workspace.json" <<'PY'
import json, sys
p = sys.argv[1]
doc = json.load(open(p, encoding="utf-8"))
doc["name"] = "tampered-after-import"
open(p, "w", encoding="utf-8").write(json.dumps(doc, separators=(",", ":")))
PY
  expect_rc 1 "acceptance mesh delta tamper" "$DEPLOY/hub-acceptance.sh" "${ACC_ARGS[@]}"
  contains "$WORK/out" 'FAIL B2-control-hashes:'
  cp -p "$t/workspace.mesh.bak" "$t/hub/control/workspace.json"
  ok "hub-acceptance accepts only the verified post-import mesh-record delta in B2 and still fails any other workspace.json change"
}

# --- hub-ceremony.sh ---------------------------------------------------------
test_hub_ceremony() {
  local t="$WORK/ceremony" user
  user="$(id -un)"
  mkdir -p "$t/hub/secrets" "$t/hub/control" "$t/bin"
  chmod 700 "$t/hub" "$t/hub/secrets" "$t/hub/control"
  local dev="$t/bin/summrise-device"
  cat >"$dev" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
  --help)
    cat <<'H'
usage:
  summrise-device --subkey-init --epoch <N> --key-out <file> [--pub-out <file>]
  summrise-device --sign-subkey --root-key-file <seed> --epoch <N> --subkey-public-key <64hex> [--issued-at-ms <ms>] --out <cert.json>
  summrise-device --control-bump-epoch --data <data> --expect-epoch <N>
  summrise-device --set-workspace-mesh --data <data> --broker <URL> --pin <hex> [--pin <hex>]
  summrise-device --set-workspace-mesh --data <data> --clear
  summrise-device --designate-hub --data <data>
  --broker <URL>
  --root-public-key-file <file>
H
    exit 0 ;;
  --subkey-init)
    epoch=""; keyout=""; pubout=""
    while [ $# -gt 0 ]; do case "$1" in --epoch) epoch="$2"; shift;; --key-out) keyout="$2"; shift;; --pub-out) pubout="$2"; shift;; esac; shift; done
    if [ -e "$keyout" ]; then echo "subkey-init: key_exists: refusing to overwrite $keyout" >&2; exit 2; fi
    pubkey="$(printf '1%.0s' {1..64})"
    printf 'seed-material-%s\n' "$epoch" >"$keyout"; chmod 600 "$keyout"
    if [ -n "$pubout" ]; then printf '%s\n' "$pubkey" >"$pubout"; fi
    printf 'subkey-init: epoch=%s public_key=%s key_out=%s pub_out=%s\n' "$epoch" "$pubkey" "$keyout" "$pubout"
    ;;
  --sign-subkey)
    epoch=""; root=""; pub=""; out=""; issued=""
    while [ $# -gt 0 ]; do case "$1" in --root-key-file) root="$2"; shift;; --epoch) epoch="$2"; shift;; --subkey-public-key) pub="$2"; shift;; --out) out="$2"; shift;; --issued-at-ms) issued="$2"; shift;; esac; shift; done
    if [ ! -f "$root" ]; then echo "sign-subkey: root_key_unreadable: $root" >&2; exit 2; fi
    if [ -z "$issued" ]; then issued="$(python3 -c 'import time; print(int(time.time()*1000))')"; fi
    python3 - "$out" "$epoch" "$pub" "$issued" <<'PY2'
import json, sys
out, epoch, pub, issued = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4])
with open(out, "w", encoding="utf-8") as fh:
    json.dump({"epoch": epoch, "public_key": pub, "issued_at_ms": issued, "signature": "2" * 128}, fh)
    fh.write("\n")
PY2
    chmod 600 "$out"
    printf 'sign-subkey: epoch=%s public_key=%s issued_at_ms=%s out=%s\n' "$epoch" "$pub" "$issued" "$out"
    ;;
  --control-bump-epoch)
    data=""; expect=""
    while [ $# -gt 0 ]; do case "$1" in --data) data="$2"; shift;; --expect-epoch) expect="$2"; shift;; esac; shift; done
    if [ -n "${FAKE_BUMP_FAIL:-}" ]; then echo "control-bump-epoch: hub_store_locked: fake refusal" >&2; exit 2; fi
    python3 - "$data" "$expect" <<'PY2'
import json, sys
from pathlib import Path
p = Path(sys.argv[1]) / "control" / "workspace.json"
expect = int(sys.argv[2])
ws = json.loads(p.read_text())
if ws.get("grant_epoch") != expect:
    sys.exit(f"control-bump-epoch: expect_epoch_mismatch: store is {ws.get('grant_epoch')} expected {expect}")
ws["grant_epoch"] = expect + 1
p.write_text(json.dumps(ws, indent=2) + "\n")
print(f"control bump-epoch: workspace={ws.get('id', '')} hub={ws.get('hub', '')} epoch {expect} -> {expect + 1}")
PY2
    ;;
  --set-workspace-mesh)
    shift
    data=""; broker=""; clear=0; pins=()
    while [ $# -gt 0 ]; do
      case "$1" in
        --data) data="$2"; shift ;;
        --broker) broker="$2"; shift ;;
        --pin) pins+=("$2"); shift ;;
        --clear) clear=1 ;;
        *) echo "unexpected fake mesh args: $*" >&2; exit 2 ;;
      esac
      shift
    done
    if [ -n "${FAKE_MESH_FAIL:-}" ]; then echo "set-workspace-mesh: hub_store_locked: fake refusal" >&2; exit 2; fi
    python3 - "$data" "$broker" "$clear" ${pins[@]+"${pins[@]}"} <<'PY2'
import json, os, sys
from pathlib import Path
data, broker, clear = Path(sys.argv[1]), sys.argv[2], sys.argv[3] == "1"
pins = sys.argv[4:]
p = data / "control" / "workspace.json"
try:
    ws = json.loads(p.read_text())
except Exception as exc:
    sys.exit(f"set-workspace-mesh: hub_store_invalid: {exc}")
if clear:
    prev = ws.pop("mesh", None)
    p.write_text(json.dumps(ws, separators=(",", ":")))
    if prev is None:
        print(f"workspace mesh clear: workspace={ws.get('id', '')} hub={ws.get('hub', '')} cleared=false")
    else:
        print(f"workspace mesh clear: workspace={ws.get('id', '')} hub={ws.get('hub', '')} cleared=true "
              f"broker={prev.get('broker', '')} pins={','.join(prev.get('pins', []))}")
else:
    want_broker = broker.rstrip("/")
    if os.environ.get("FAKE_MESH_MANGLE"):
        pins_out = ["0" * 64]
    else:
        pins_out = pins
    ws["mesh"] = {"broker": want_broker, "pins": pins_out}
    p.write_text(json.dumps(ws, separators=(",", ":")))
    print(f"workspace mesh set: workspace={ws.get('id', '')} hub={ws.get('hub', '')} "
          f"broker={want_broker} pins={','.join(pins_out)}")
PY2
    ;;
  *) echo "unexpected fake device args: $*" >&2; exit 2 ;;
esac
SH
  chmod +x "$dev"
  python3 - "$t/hub" <<'PY2'
import json, os, sys, time
from pathlib import Path
hub = Path(sys.argv[1])
(hub / "secrets" / "epoch-1.seed").write_text("seed-material-1\n"); os.chmod(hub / "secrets" / "epoch-1.seed", 0o600)
(hub / "secrets" / "epoch-1.cert.json").write_text(json.dumps({
    "epoch": 1, "public_key": "1" * 64, "issued_at_ms": int(time.time() * 1000) - 3600_000,
    "signature": "2" * 128}) + "\n"); os.chmod(hub / "secrets" / "epoch-1.cert.json", 0o600)
(hub / "secrets" / "root.pub").write_text("3" * 64 + "\n"); os.chmod(hub / "secrets" / "root.pub", 0o600)
(hub / "identity.key").write_text("4" * 64 + "\n"); os.chmod(hub / "identity.key", 0o600)
(hub / "control" / "workspace.json").write_text(json.dumps({
    "id": "ws-1", "name": "ceremony", "grant_epoch": 1, "hub": "4" * 64}) + "\n")
os.chmod(hub / "control" / "workspace.json", 0o600)
role = {"role": "hub",
        "entry": {"bind": "127.0.0.1:7736", "allowed_hosts": ["console.saisi.online"], "trusted_proxy": "127.0.0.1"},
        "control": {"store_dir": "control", "subkey_key_file": "secrets/epoch-1.seed",
                    "subkey_certificate_file": "secrets/epoch-1.cert.json",
                    "root_public_key_file": "secrets/root.pub", "min_epoch": 1}}
(hub / "role.json").write_text(json.dumps(role, indent=2) + "\n"); os.chmod(hub / "role.json", 0o600)
PY2
  printf '%s\n' "$(printf '9%.0s' {1..64})" >"$t/holder-root.seed"; chmod 600 "$t/holder-root.seed"
  local C=("$DEPLOY/hub-ceremony.sh" --hub-data "$t/hub" --role-json "$t/hub/role.json" --device-binary "$dev" --user "$user")

  # check: M4a flags present, role/anchor/custody/cert lifetime valid
  need_ok "hub-ceremony --check" "${C[@]}" --check
  contains "$WORK/out" 'CHECK_OK'
  contains "$WORK/out" 'workspace grant_epoch=1'
  contains "$WORK/out" 'custody role='

  # a binary predating M4a is refused before any ceremony step
  expect_rc 1 "hub-ceremony --check old binary" "$DEPLOY/hub-ceremony.sh" --hub-data "$t/hub" \
    --role-json "$t/hub/role.json" --device-binary /bin/true --user "$user" --check
  contains "$WORK/err" 'predates the M4a custody CLI'

  # init epoch 2: new seed (0600), public key only in the pub file; refuses overwrite
  need_ok "hub-ceremony --init epoch 2" "${C[@]}" --init --epoch 2 --pub-out "$t/epoch-2.pub"
  contains "$WORK/out" 'INIT_OK'
  contains "$WORK/out" 'subkey-init: epoch=2 public_key='
  [[ -f "$t/hub/secrets/epoch-2.seed" && "$(stat -c '%a' "$t/hub/secrets/epoch-2.seed")" == "600" ]] || fail "hub-ceremony init seed mode"
  [[ "$(cat "$t/epoch-2.pub")" == "$(printf '1%.0s' {1..64})" ]] || fail "hub-ceremony init pub-out content"
  local seed_before; seed_before="$(sha256sum "$t/hub/secrets/epoch-2.seed" | awk '{print $1}')"
  expect_rc 1 "hub-ceremony --init refuses existing seed" "${C[@]}" --init --epoch 2 --pub-out "$t/epoch-2-again.pub"
  contains "$WORK/err" 'already exists'
  [[ "$(sha256sum "$t/hub/secrets/epoch-2.seed" | awk '{print $1}')" == "$seed_before" ]] || fail "refused init changed the seed"
  ok "hub-ceremony --init generates an owner-only epoch seed, writes the public key and refuses to overwrite a seed"

  # holder signing: epoch 2 cert + same-epoch renewal from an existing cert
  need_ok "hub-ceremony --sign epoch 2 (public key)" "${C[@]}" --sign --epoch 2 \
    --subkey-public-key "$(cat "$t/epoch-2.pub")" --root-key-file "$t/holder-root.seed" --out "$t/epoch-2.cert.json"
  contains "$WORK/out" 'SIGN_OK'
  [[ "$(stat -c '%a' "$t/epoch-2.cert.json")" == "600" ]] || fail "signed cert mode"
  python3 - "$t/epoch-2.cert.json" "$(cat "$t/epoch-2.pub")" <<'PY2'
import json, sys
c = json.load(open(sys.argv[1]))
assert c["epoch"] == 2 and c["public_key"] == sys.argv[2] and c["issued_at_ms"] > 0 and len(c["signature"]) == 128, c
PY2
  [[ "$(cat "$t/epoch-2.cert.json")" != *"$(cat "$t/holder-root.seed")"* ]] || fail "cert contains root seed material"
  if grep -Rq "$(cat "$t/holder-root.seed")" "$t/hub/secrets" "$t/epoch-2.cert.json" 2>/dev/null; then fail "root seed leaked into hub secrets"; fi
  need_ok "hub-ceremony --sign same-epoch renewal (--from-cert)" "${C[@]}" --sign --epoch 1 \
    --from-cert "$t/hub/secrets/epoch-1.cert.json" --root-key-file "$t/holder-root.seed" --out "$t/renew-1.cert.json"
  contains "$WORK/out" 'sign-subkey: epoch=1 public_key='
  expect_rc 1 "hub-ceremony --sign refuses --out == root key" "${C[@]}" --sign --epoch 2 \
    --subkey-public-key "$(cat "$t/epoch-2.pub")" --root-key-file "$t/holder-root.seed" --out "$t/holder-root.seed"
  contains "$WORK/err" 'root key file'
  ok "hub-ceremony --sign signs the certificate offline (never prints the root seed) and supports --from-cert renewal"

  # install-cert: same-epoch renewal replaces the role path with a backup; epoch 2 installs the convention path
  need_ok "hub-ceremony --install-cert renewal epoch 1" "${C[@]}" --install-cert --epoch 1 --cert "$t/renew-1.cert.json"
  contains "$WORK/out" 'INSTALL_CERT_OK'
  compgen -G "$t/hub/secrets/epoch-1.cert.json.bak-*" >/dev/null || fail "renewal did not back up the previous certificate"
  cmp -s "$t/renew-1.cert.json" "$t/hub/secrets/epoch-1.cert.json" || fail "renewal did not install the new certificate"
  need_ok "hub-ceremony --install-cert epoch 2" "${C[@]}" --install-cert --epoch 2 --cert "$t/epoch-2.cert.json"
  [[ -f "$t/hub/secrets/epoch-2.cert.json" && "$(stat -c '%a' "$t/hub/secrets/epoch-2.cert.json")" == "600" ]] || fail "epoch-2 cert not installed"
  ok "hub-ceremony --install-cert installs a validated certificate (0600), backs up a renewal and keeps role.json untouched"

  # bump: dry-run changes nothing; a failed bump restores role.json; --apply bumps store + role in order
  need_ok "hub-ceremony --bump dry-run" "${C[@]}" --bump --expect-epoch 1
  contains "$WORK/out" 'BUMP_DRY_RUN'
  contains "$t/hub/role.json" '"min_epoch": 1'
  contains "$t/hub/control/workspace.json" '"grant_epoch": 1'
  expect_rc 1 "hub-ceremony --bump failed device restores role" env FAKE_BUMP_FAIL=1 "${C[@]}" --bump --expect-epoch 1 --apply
  contains "$t/hub/role.json" '"min_epoch": 1'
  contains "$t/hub/role.json" '"subkey_key_file": "secrets/epoch-1.seed"'
  contains "$t/hub/control/workspace.json" '"grant_epoch": 1'
  compgen -G "$t/hub/role.json.bak-epoch-1-*" >/dev/null || fail "failed bump did not keep the role backup"
  expect_rc 1 "hub-ceremony --bump wrong expect-epoch" "${C[@]}" --bump --expect-epoch 5
  contains "$WORK/err" '!= --expect-epoch 5'
  need_ok "hub-ceremony --bump --apply" "${C[@]}" --bump --expect-epoch 1 --apply
  contains "$WORK/out" 'BUMP_OK epoch 1 -> 2'
  contains "$t/hub/role.json" '"min_epoch": 2'
  contains "$t/hub/role.json" '"subkey_key_file": "secrets/epoch-2.seed"'
  contains "$t/hub/role.json" '"subkey_certificate_file": "secrets/epoch-2.cert.json"'
  contains "$t/hub/control/workspace.json" '"grant_epoch": 2'
  need_ok "hub-ceremony --check after bump" "${C[@]}" --check
  contains "$WORK/out" 'workspace grant_epoch=2'
  ok "hub-ceremony --bump dry-runs, restores role.json on a refused offline bump, and applies N->N+1 under control.lock"

  # --set-mesh: wrapper validates args, calls the one-shot, reads the record back and reports
  # public broker/pins; --clear-mesh is idempotent; a bad device result fails closed.
  local mesh_pin_a="$(printf 'a%.0s' {1..64})" mesh_pin_b="$(printf 'b%.0s' {1..64})"
  local mesh_broker="https://100.85.163.159:8443"
  need_ok "hub-ceremony --set-mesh one pin" "${C[@]}" --set-mesh --broker "$mesh_broker" --pin "$mesh_pin_a"
  contains "$WORK/out" 'workspace mesh set:'
  contains "$WORK/out" 'MESH_OK'
  contains "$WORK/out" "broker=$mesh_broker"
  contains "$WORK/out" "pins=$mesh_pin_a"
  contains "$t/hub/control/workspace.json" "\"broker\":\"$mesh_broker\""
  contains "$t/hub/control/workspace.json" "\"pins\":[\"$mesh_pin_a\"]"
  need_ok "hub-ceremony --set-mesh two pins" "${C[@]}" --set-mesh --broker "$mesh_broker" --pin "$mesh_pin_a" --pin "$mesh_pin_b"
  contains "$WORK/out" "pins=$mesh_pin_a,$mesh_pin_b"
  contains "$t/hub/control/workspace.json" "\"pins\":[\"$mesh_pin_a\",\"$mesh_pin_b\"]"
  expect_rc 1 "hub-ceremony --set-mesh device refusal" env FAKE_MESH_FAIL=1 "${C[@]}" --set-mesh --broker "$mesh_broker" --pin "$mesh_pin_a"
  contains "$WORK/err" 'hub_store_locked'
  contains "$t/hub/control/workspace.json" "\"pins\":[\"$mesh_pin_a\",\"$mesh_pin_b\"]"
  expect_rc 1 "hub-ceremony --set-mesh failed verification" env FAKE_MESH_MANGLE=1 "${C[@]}" --set-mesh --broker "$mesh_broker" --pin "$mesh_pin_a"
  contains "$WORK/err" 'did not verify'
  # restore the verified record after the mangled fake write
  need_ok "hub-ceremony --set-mesh restore" "${C[@]}" --set-mesh --broker "$mesh_broker" --pin "$mesh_pin_a"
  ok "hub-ceremony --set-mesh validates the record through the one-shot, verifies workspace.json and prints public broker/pins"

  # wrapper argument validation and the clear path
  expect_rc 2 "hub-ceremony --set-mesh missing broker" "${C[@]}" --set-mesh --pin "$mesh_pin_a"
  contains "$WORK/err" 'requires --broker'
  expect_rc 2 "hub-ceremony --set-mesh no pins" "${C[@]}" --set-mesh --broker "$mesh_broker"
  contains "$WORK/err" 'at least one --pin'
  expect_rc 2 "hub-ceremony --set-mesh three pins" "${C[@]}" --set-mesh --broker "$mesh_broker" --pin "$mesh_pin_a" --pin "$mesh_pin_b" --pin "$(printf 'c%.0s' {1..64})"
  contains "$WORK/err" 'at most two --pin'
  expect_rc 2 "hub-ceremony --set-mesh bad pin" "${C[@]}" --set-mesh --broker "$mesh_broker" --pin 'zz'
  contains "$WORK/err" '--pin must be 64 lowercase hex'
  expect_rc 2 "hub-ceremony --set-mesh bad broker" "${C[@]}" --set-mesh --broker 'not-a-url' --pin "$mesh_pin_a"
  contains "$WORK/err" '--broker must be an http(s) origin URL'
  expect_rc 2 "hub-ceremony --clear-mesh with pins" "${C[@]}" --clear-mesh --pin "$mesh_pin_a"
  contains "$WORK/err" '--clear-mesh takes no --broker or --pin'
  contains "$t/hub/control/workspace.json" "\"pins\":[\"$mesh_pin_a\"]"
  need_ok "hub-ceremony --clear-mesh" "${C[@]}" --clear-mesh
  contains "$WORK/out" 'MESH_CLEARED'
  contains "$WORK/out" 'cleared=true'
  not_contains "$t/hub/control/workspace.json" '"mesh"'
  need_ok "hub-ceremony --clear-mesh idempotent" "${C[@]}" --clear-mesh
  contains "$WORK/out" 'MESH_ALREADY_CLEAR'
  not_contains "$t/hub/control/workspace.json" '"mesh"'
  ok "hub-ceremony --clear-mesh clears through the one-shot and is idempotent"

  # negative checks: stale cert, missing anchor
  python3 - "$t/hub/secrets/epoch-2.cert.json" <<'PY2'
import json, sys, time
p = sys.argv[1]
c = json.load(open(p))
c["issued_at_ms"] = int(time.time() * 1000) - 8 * 24 * 3600 * 1000
open(p, "w").write(json.dumps(c) + "\n")
PY2
  chmod 600 "$t/hub/secrets/epoch-2.cert.json"
  expect_rc 1 "hub-ceremony --check stale cert" "${C[@]}" --check
  contains "$WORK/err" 'MAX_SUBKEY_CERT_AGE_MS'
  python3 - "$t/hub/secrets/epoch-2.cert.json" <<'PY2'
import json, sys, time
p = sys.argv[1]
c = json.load(open(p))
c["issued_at_ms"] = int(time.time() * 1000) - 3600_000
open(p, "w").write(json.dumps(c) + "\n")
PY2
  chmod 600 "$t/hub/secrets/epoch-2.cert.json"
  mv "$t/hub/secrets/root.pub" "$t/root.pub.hold"
  expect_rc 1 "hub-ceremony --check missing root anchor" "${C[@]}" --check
  contains "$WORK/err" 'root anchor file does not exist'
  mv "$t/root.pub.hold" "$t/hub/secrets/root.pub"; chmod 600 "$t/hub/secrets/root.pub"
  ok "hub-ceremony --check fails a certificate past its 7-day lifetime and a missing root anchor"
}

test_windows_scripts() {
  # Static guards only: this host has no PowerShell, so the .ps1 files are NOT executed here.
  # Their -DryRun/-VerifyOnly runs are Phase 1 on DESKTOP-9VH92BJ (acceptance D0/F3); never claim them as run.
  local ps="$DEPLOY"
  local backup="$ps/backup-console-host.ps1" restore="$ps/restore-console-host.ps1" retire="$ps/console-retire.ps1"
  local f
  for f in "$backup" "$restore" "$retire"; do
    [[ -s "$f" ]] || fail "missing PowerShell script: $f"
    contains "$f" '#requires -Version 5.1'
    contains "$f" '[CmdletBinding()]'
    contains "$f" 'param('
    contains "$f" 'Set-StrictMode -Version Latest'
    contains "$f" "ErrorActionPreference = 'Stop'"
    contains "$f" 'bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303'
    contains "$f" 'seed-free'
    if grep -Eqi 'Write-(Host|Output|Verbose|Debug|Information).*\$(opToken|sessionToken|authBody|sess|op|token|seedContent)\b' "$f"; then
      fail "PowerShell script $f prints a secret variable"
    fi
    if grep -Eqi 'Write-(Host|Output|Verbose|Debug|Information).*\$\((opToken|sessionToken|authBody|seedContent)' "$f"; then
      fail "PowerShell script $f prints a secret subexpression"
    fi
  done

  # backup: seed-free kit, audit export in memory only, no-BOM JSON/manifest, receipt schema matching verify-rollback-kit.py
  for pat in '-DryRun' '-VerifyOnly' '-SkipAuditExport' '-ExportAuditOnly' '-AuditExportFile' 'ExpectedConsoleSha256' \
             'Get-ConsoleRunningReason' 'Assert-ConsoleStopped' 'grant.seed' 'grant.key' 'subkey.seed' \
             "ExcludedDirNames = @('page')" 'console.sha256' 'backup.json' 'audit-export.jsonl' 'Get-FileHash' \
             'UTF8Encoding($false)' 'Remove-Variable -Name opToken, sessionToken, authBody, auth' \
             'live_console_sha256' 'excluded_seed_files' 'SEED FILE(S) IN KIT' 'Invoke-AuditExport' 'console-console.log' \
             '-StateOnly' '-DataDir' 'Resolve-DataRoot' 'snapshot.sha256' 'snapshot_manifest_sha256' \
             'state_files_present' 'Get-StateSnapshotPlan' 'Copy-StateSnapshot' 'Write-ManifestFile' \
             'C:\SummriseConsole'; do
    contains "$backup" "$pat"
  done
  if grep -Fq "Join-Path \$consoleFull 'data'" "$backup"; then
    fail "backup still hardcodes <console>\\data; real 9VH store root is C:\\SummriseConsole itself (parse --data / -DataDir)"
  fi
  if ! grep -Eq 'ReadAllText\(\$tokenPath\)' "$backup"; then fail "backup should read operator.token in memory via \$tokenPath for the audit auth"; fi
  if grep -Eq 'Get-Content.*(\$tokenPath|operator\.token)' "$backup"; then fail "backup should not read operator.token through pipeline output"; fi
  # round 4: cmd set-var expansion, bounded audit route/meta, owner-only kit ACL
  for pat in 'Expand-CmdText' '@?set\s+' '%([A-Za-z_]' 'AuditFromMs' 'AuditToMs' 'AuditExportRoute' \
             'audit-export.meta.json' 'invalid_range' 'range_too_large' 'icacls.exe' '/inheritance:r' \
             '/grant:r' 'SYSTEM:(OI)(CI)F' 'BUILTIN\Administrators:(OI)(CI)F' 'acl_secured' 'Get-Acl' \
             'Get-KitAclState' 'Set-KitAcl' 'Write-DryRunAclPlan' 'x-audit-range' 'x-audit-since'; do
    contains "$backup" "$pat"
  done
  contains "$backup" "AuditExportRoute = '/audit/export?from=0&to=4102444800000'"
  if grep -Eq "AuditExportRoute = '/audit/export'[^?]" "$backup"; then
    fail "backup default audit route must include from/to bounds (bare /audit/export returns HTTP 400 invalid_range)"
  fi

  # restore: verifies via backup -VerifyOnly, injects holder seed from outside the kit, archives target, no seed content read
  for pat in '-KitDir' '-SeedSource' '-DryRun' '-VerifyOnly' '-Start' '-Force' 'backup-console-host.ps1' '-VerifyOnly -KitDir' \
             'seed source must not be inside the kit' 'icacls.exe' 'schtasks.exe /run /tn SummriseConsole' \
             'pre-restore-' 'restored console exe sha' 'C:\ProgramData\Summrise' 'SummriseLaunch' \
             'state-only snapshot kit is not restorable' 'the console dir itself, as on 9VH' \
             'Expand-CmdText' '@?set\s+' '%([A-Za-z_]' 'unexpanded %VAR%'; do
    contains "$restore" "$pat"
  done
  if grep -Eqi 'Get-Content.*(\$SeedSource|\$seedSrcFull|\$seedFile)' "$restore"; then fail "restore reads the seed file contents (must copy it only)"; fi
  if grep -Eqi 'Write-(Host|Output|Verbose|Debug|Information).*\$(seedContent|seedText|seedData)' "$restore"; then fail "restore prints seed content"; fi

  # backup and restore must share an identical %VAR% expansion function (real run-console.cmd sets
  # DIR=C:\SummriseConsole and passes --data %DIR%); they are standalone scripts (no shared dot-source).
  extract_fn() { awk -v fn="$2" 'index($0, "function " fn "(") == 1 {on=1} on {print} on && $0 == "}" {exit}' "$1"; }
  if ! diff -u <(extract_fn "$backup" Expand-CmdText) <(extract_fn "$restore" Expand-CmdText) >/dev/null; then
    fail "backup and restore Expand-CmdText functions differ; keep the %VAR% parser identical in both scripts"
  fi
  ok "PowerShell backup/restore Expand-CmdText parsers are identical"
  local realcmd="$DEPLOY/tests/fixtures/run-console-real.cmd"
  for pat in 'set DIR=C:\SummriseConsole' 'set EXE=%DIR%\summrise-console.exe' '--data %DIR%' \
             '--grant-key-file %DIR%\grant.seed' '--operator-token-file %DIR%\operator.token'; do
    contains "$realcmd" "$pat"
  done
  ok "run-console-real.cmd fixture carries the real set DIR / %DIR% shape"

  # tailnet-only snapshot receiver (9VH has no SSH/Python): executable, token header, allowlist, caps
  local recv="$ps/snapshot-receiver.py"
  [[ -x "$recv" ]] || fail "snapshot-receiver.py missing or not executable: $recv"
  for pat in 'X-Upload-Token' 'compare_digest' 'refusing wildcard' 'owner-only' 'max-file-bytes' \
             'max-total-bytes' 'audit.db' 'snapshot.sha256' 'backup.json' 'POST' 'done'; do
    contains "$recv" "$pat"
  done
  ok "snapshot-receiver.py present (tailnet-only upload receiver; behavioural tests in test-python-tools.py)"

  # retire: origin hub gate, kit verify, explicit confirmation, task delete, archive outside the live path, preserve device/Electron
  for pat in '-ConfirmRetire' '-DryRun' '-VerifyOnly' '-ArchiveDir' 'ExpectedVersion' "role -ne 'hub'" "scope -ne 'hub'" \
             'backup-console-host.ps1' '-VerifyOnly -KitDir' 'schtasks.exe /query /tn SummriseConsole' \
             'schtasks.exe /delete /tn SummriseConsole /f' 'retire.json' 'SummriseLaunch' 'C:\ProgramData\Summrise' \
             'untouched_note' 'live_path_absent' 'state-only snapshot kit is not restorable'; do
    contains "$retire" "$pat"
  done
  if grep -Eqi 'Remove-Item.*(SummriseLaunch|ProgramData\\\\?Summrise|SummriseConsole)' "$retire"; then fail "retire deletes preserved device/Electron paths"; fi
  if grep -Eqi 'Stop-Process|taskkill' "$retire"; then fail "retire kills processes (must wait for quiescence)"; fi
  if grep -Eqi 'Remove-Item.*(SummriseLaunch|ProgramData\\\\?Summrise|SummriseConsole)' "$restore"; then fail "restore deletes device/Electron or console paths"; fi

  # optional real parser check if PowerShell happens to exist
  if command -v pwsh >/dev/null 2>&1; then
    for f in "$backup" "$restore" "$retire"; do
      PS_FILE="$f" pwsh -NoProfile -NonInteractive -Command '$e=$null; [System.Management.Automation.Language.Parser]::ParseFile($env:PS_FILE,[ref]$null,[ref]$e)|Out-Null; if($e.Count -gt 0){$e|ForEach-Object{$_.Message}; exit 1}' >/dev/null 2>&1 \
        || fail "pwsh parser rejected $f"
    done
    ok "PowerShell scripts parse cleanly with pwsh (execution of -DryRun/-VerifyOnly still belongs to 9VH)"
  else
    ok "PowerShell scripts: static guards only (pwsh/powershell unavailable on this host; -DryRun/-VerifyOnly are Phase 1 on DESKTOP-9VH92BJ and are NOT claimed executed here)"
  fi
}

test_units
test_templates
test_install_hub
test_deploy_hub
test_mesh_infra
test_nginx_switch
test_exposure_audit
test_m5_drill() {
  local t="$WORK/m5-drill" script="$DEPLOY/c5b-m4m5-drill.sh"
  local fixture_seed="3131313131313131313131313131313131313131313131313131313131313131"
  [[ -x "$script" ]] || fail "c5b-m4m5-drill.sh is not executable"
  for pat in '127.0.0.1' 'DRILL OK' 'trap cleanup EXIT' 'hub_store_locked' 'stale_epoch' \
             'pin: pin_io' 'custody-t0-readiness.json' 'summrise-custody-t0-v1' \
             'SUMMRISE_CONSOLE_GRANT_KEY' '--subkey-init' '--sign-subkey' '--designate-hub' \
             '--control-bump-epoch' '--expect-epoch' 'root_anchor_mismatch' \
             'subkey_chain_invalid' 'expect_epoch_mismatch' '--enroll'; do
    contains "$script" "$pat"
  done
  not_contains_active "$script" '--allow-public-bind'
  not_contains_active "$script" '0.0.0.0'
  contains_active "$script" 'DRILL OK'
  ok "c5b-m4m5-drill.sh: loopback-only, real ceremony/bump/enroll/P7 paths, fixture-derived T0 record"

  # --help is usage only: no processes, no evidence, no fixture files.
  need_ok "m5 drill --help" "$script" --help
  contains "$WORK/out" 'c5b-m4m5-drill.sh'
  contains "$WORK/out" '--evidence-dir'
  ok "m5 drill --help prints usage and exits 0"

  # An explicitly given non-empty evidence directory must be refused rather than mixed.
  mkdir -p "$t/nonempty" "$t/bin"
  printf 'existing\n' >"$t/nonempty/keep.txt"
  expect_rc 2 "m5 drill refuses a non-empty evidence dir" "$script" --no-build --bin-dir "$t/bin" \
    --ports-auto --evidence-dir "$t/nonempty"
  [[ -f "$t/nonempty/keep.txt" ]] || fail "non-empty evidence guard removed existing content"
  ok "m5 drill refuses a non-empty evidence directory"

  # A binary without the fixture build pin is refused before any process starts.
  printf '#!/bin/sh\nexit 0\n' >"$t/bin/summrise-device"
  printf '#!/bin/sh\nexit 0\n' >"$t/bin/summrise-broker"
  printf '#!/bin/sh\nexit 0\n' >"$t/bin/summrise-relay"
  chmod +x "$t/bin/summrise-device" "$t/bin/summrise-broker" "$t/bin/summrise-relay"
  expect_rc 1 "m5 drill refuses a non-fixture binary" "$script" --no-build --bin-dir "$t/bin" \
    --ports-auto --evidence-dir "$t/ev"
  contains "$WORK/err" 'not built with the fixture root pin'
  [[ -f "$t/ev/drill-summary.json" ]] || fail "refused run did not record a failure summary"
  contains "$t/ev/drill-summary.json" '"verdict": "fail"'
  if grep -Rq -- "$fixture_seed" "$t/ev" "$WORK/out" "$WORK/err"; then
    fail "fixture root seed leaked into output/evidence"
  fi
  ok "m5 drill refuses a production/non-fixture binary and records a fail verdict without leaking the fixture root seed"

  expect_rc 2 "m5 drill unknown argument" "$script" --definitely-not-a-flag
  contains "$WORK/err" 'unknown argument'
  ok "m5 drill rejects unknown arguments with exit 2"
}

test_hub_acceptance
test_hub_acceptance_mesh_delta
test_hub_ceremony
test_windows_scripts
test_m5_drill

printf 'SHELL_TOOLS_OK\n'
