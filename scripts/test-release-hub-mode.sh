#!/usr/bin/env bash
# Fixture tests for the 2.1.0 hub mode of canary-watch.sh and release-canary.sh.
# No network, no pointer writes, no host actions: curl is a PATH stub and verify/publish are stubs.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

fail() { printf 'test-release-hub-mode: FAIL %s\n' "$*" >&2; exit 1; }
ok() { printf 'ok: %s\n' "$*"; }

FLEET="$WORK/fleet.json"
printf '[{"name":"DESKTOP-9VH92BJ","version":"2.1.0","online":true}]\n' > "$FLEET"
printf '[]\n' > "$WORK/fleet-empty.json"
printf 'cookie-jar\n' > "$WORK/cookies.txt"

mkdir -p "$WORK/bin"
cat > "$WORK/bin/curl" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$CURL_LOG"
if [[ "$*" == *"/fleet"* ]]; then
    if [[ "$*" == *"-b "* ]]; then
        cat "$FLEET_FILE"
        printf '\n200'
    else
        printf '{"error":"unauthorized"}\n401'
    fi
    exit 0
fi
exit 1
EOF
chmod +x "$WORK/bin/curl"

# 1. Withdrawal is retired in hub mode (pointer is forward-only; never hand-edit).
rc=0
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 DESKTOP-9VH92BJ --hub https://hub.example.test \
    --withdraw 2.0.50 --yes --mirror-dir "$WORK/mirror" >"$WORK/out" 2>"$WORK/err" || rc=$?
[ "$rc" -eq 2 ] || fail "hub withdrawal rc=$rc (want 2)"
grep -q 'withdrawal is retired in hub mode' "$WORK/err" || fail "hub withdrawal refusal message"
[ ! -e "$WORK/mirror" ] || fail "hub withdrawal created the mirror directory"
ok "withdrawal retired in hub mode"

# 2. Flag hygiene.
rc=0
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 DEV --hub https://hub.example.test --console https://c.example.test \
    >"$WORK/out" 2>"$WORK/err" || rc=$?
[ "$rc" -eq 2 ] && grep -q 'mutually exclusive' "$WORK/err" || fail "hub+console not refused"
rc=0
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 DEV --fleet-json "$FLEET" >"$WORK/out" 2>"$WORK/err" || rc=$?
[ "$rc" -eq 2 ] && grep -q 'requires --hub' "$WORK/err" || fail "--fleet-json without --hub not refused"
ok "hub flag hygiene"

# 3. Hub mode reads a saved /fleet snapshot (no curl): match -> 0, mismatch -> 2, no pointer write.
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 DESKTOP-9VH92BJ --hub https://hub.example.test \
    --fleet-json "$FLEET" --timeout 1 --mirror-dir "$WORK/mirror" >"$WORK/out" 2>"$WORK/err" \
    || fail "hub snapshot match should exit 0"
grep -q 'is on 2.1.0' "$WORK/out" || fail "hub snapshot match output"
rc=0
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 OTHER-DEVICE --hub https://hub.example.test \
    --fleet-json "$FLEET" --timeout 1 --mirror-dir "$WORK/mirror" >"$WORK/out" 2>"$WORK/err" || rc=$?
[ "$rc" -eq 2 ] || fail "hub snapshot mismatch rc=$rc (want 2)"
grep -q 'pointer is forward-only' "$WORK/err" || fail "hub timeout message"
grep -q 'never hand-edit' "$WORK/err" || fail "hub timeout hand-edit warning"
[ ! -e "$WORK/mirror" ] || fail "hub watch created the mirror directory"
ok "hub snapshot watch (match/mismatch, read-only)"

# 4. Hub mode with a cookie jar sends the cookie to /fleet and rejects the unauthenticated path.
export PATH="$WORK/bin:$PATH" CURL_LOG="$WORK/curl.log" FLEET_FILE="$FLEET"
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 DESKTOP-9VH92BJ --hub https://hub.example.test \
    --cookie-jar "$WORK/cookies.txt" --timeout 1 >"$WORK/out" 2>"$WORK/err" \
    || fail "hub cookie watch should exit 0"
grep -q -- "-b $WORK/cookies.txt https://hub.example.test/fleet" "$CURL_LOG" \
    || fail "cookie jar was not sent to /fleet: $(cat "$CURL_LOG")"
rm -f "$CURL_LOG"
rc=0
bash "$ROOT/scripts/canary-watch.sh" 2.1.0 DESKTOP-9VH92BJ --hub https://hub.example.test \
    --timeout 1 --mirror-dir "$WORK/mirror" >"$WORK/out" 2>"$WORK/err" || rc=$?
[ "$rc" -eq 2 ] || fail "unauthenticated hub /fleet should fail probe (rc=$rc)"
grep -q 'pointer is forward-only' "$WORK/err" || fail "unauthenticated hub probe message"
ok "hub cookie jar sent; 401 is a probe failure, never a pointer write"

# 5. release-canary.sh: hub mode passes --hub to the verifier; legacy console mode still works.
mkdir -p "$WORK/rel/scripts"
cp "$ROOT/scripts/release-canary.sh" "$WORK/rel/scripts/release-canary.sh"
cat > "$WORK/rel/scripts/publish-canary.bash" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$PUBLISH_ARGS"
EOF
cat > "$WORK/rel/scripts/verify-release.sh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$VERIFY_ARGS"
EOF
chmod +x "$WORK/rel/scripts/publish-canary.bash" "$WORK/rel/scripts/verify-release.sh"
run_release_canary() {
    env -i PATH="/usr/local/bin:/usr/bin:/bin" HOME="$WORK/home" \
        SUMMRISE_MIRROR="http://mirror.example.test" SUMMRISE_MIRROR_DIR="$WORK/mirror" \
        SUMMRISE_KEYS_DIR="$WORK/keys" PUBLISH_ARGS="$WORK/publish.args" \
        VERIFY_ARGS="$WORK/verify.args" "$@" \
        bash "$WORK/rel/scripts/release-canary.sh" 2.1.0
}
run_release_canary SUMMRISE_HUB="https://hub.example.test" >/dev/null
grep -qx -- '--hub' "$WORK/verify.args" && grep -qx 'https://hub.example.test' "$WORK/verify.args" \
    || fail "release-canary hub mode did not pass --hub: $(tr '\n' ' ' < "$WORK/verify.args")"
! grep -qx -- '--console' "$WORK/verify.args" || fail "release-canary hub mode passed --console"
grep -qx -- '--version' "$WORK/publish.args" || fail "release-canary did not invoke publish-canary"
ok "release-canary hub mode passes --hub to verify-release.sh"

rm -f "$WORK/verify.args"
run_release_canary SUMMRISE_CONSOLE="https://console.example.test" SUMMRISE_CONSOLE_VERSION="2.0.50" >/dev/null
grep -qx -- '--console' "$WORK/verify.args" && grep -qx 'https://console.example.test' "$WORK/verify.args" \
    || fail "release-canary legacy console mode did not pass --console"
grep -qx -- '--console-version' "$WORK/verify.args" || fail "release-canary legacy mode lost --console-version"
ok "release-canary legacy console mode unchanged"

rm -f "$WORK/publish.args"
rc=0
run_release_canary SUMMRISE_HUB="https://hub.example.test" SUMMRISE_CONSOLE="https://console.example.test" \
    >"$WORK/out" 2>"$WORK/err" || rc=$?
[ "$rc" -eq 2 ] && grep -q 'not both' "$WORK/err" || fail "release-canary hub+console not refused"
[ ! -e "$WORK/publish.args" ] || fail "release-canary published before refusing hub+console"
ok "release-canary refuses SUMMRISE_HUB + SUMMRISE_CONSOLE"

echo "HUB_MODE_OK"
