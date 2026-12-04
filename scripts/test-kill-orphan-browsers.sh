#!/usr/bin/env bash
# Self-contained regression tests for kill-orphan-browsers.sh.
#
# No real browser is signalled: the matching assertions use a deterministic fake
# `ps` plus a fake `kill` that only logs. A second section launches real detached
# (ppid==1) fake processes via `setsid` and checks the --dry-run classification;
# those fakes are killed by exact pid in cleanup.
#
# Run: bash scripts/test-kill-orphan-browsers.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="$ROOT/scripts/kill-orphan-browsers.sh"
GUARD="$ROOT/scripts/gate-resource-guard.sh"
WORK="$(mktemp -d)"
BIN="$WORK/bin"
ROWS="$WORK/ps-rows"
KILL_LOG="$WORK/kill.log"
FAKE_OK_PID=
FAKE_FP_PID=
mkdir -p "$BIN"

cleanup() {
  [[ -n $FAKE_OK_PID ]] && /bin/kill -TERM "$FAKE_OK_PID" 2>/dev/null || true
  [[ -n $FAKE_FP_PID ]] && /bin/kill -TERM "$FAKE_FP_PID" 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT

fail() { printf 'test-kill-orphan-browsers: FAIL %s\n' "$*" >&2; exit 1; }
ok() { printf 'ok: %s\n' "$*"; }

bash -n "$TARGET" || fail 'bash -n kill-orphan-browsers.sh'
bash -n "$GUARD" || fail 'bash -n gate-resource-guard.sh'
ok 'bash -n both scripts'

# --- deterministic process table ---------------------------------------------
cat >"$BIN/ps" <<'SH'
#!/usr/bin/env bash
if [[ $* == '-eo pid=,ppid=,stat=,etime=,args=' ]]; then
  cat "$MG_ROWS"
else
  exec /usr/bin/ps "$@"
fi
SH
cat >"$BIN/kill" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$MG_KILL_LOG"
case ${1:-} in -0) exit 1 ;; esac # signalled targets are treated as gone
exit 0
SH
chmod +x "$BIN/ps" "$BIN/kill"
# `kill` is a bash builtin, so the PATH shim needs the builtin disabled in the
# child shell that runs the script under test.
printf 'enable -n kill\n' >"$WORK/no-builtin-kill"
export PATH="$BIN:$PATH" MG_ROWS="$ROWS" MG_KILL_LOG="$KILL_LOG"

cat >"$ROWS" <<'EOF'
900001 1 Sl 15:00 /usr/bin/chrome --headless --user-data-dir=/tmp/summrise-gate-abc
900002 1 Sl 15:00 /tmp/chrome148-cargo-target/debug/summrise-device --install x
900003 1 Sl 15:00 bash -c echo chrome from a script
900004 4242 Sl 15:00 /usr/bin/chrome --user-data-dir=/tmp/summrise-gate-live
900005 1 Sl 00:30 /usr/bin/chrome --user-data-dir=/tmp/summrise-gate-fresh
900006 1 Sl 15:00 /opt/google/chrome/chrome --headless
900007 1 Sl 15:00 /usr/bin/chromium --user-data-dir=/tmp/ms-playwright-profile-1
900008 1 Sl 15:00 /usr/bin/chrome-headless-shell --user-data-dir=/tmp/gate-profile-1
900009 1 Sl 15:00 /usr/bin/chrome.exe --user-data-dir=/tmp/summrise-profile-1
900010 1 Sl 15:00 /usr/bin/chrome --user-data-dir=/tmp/unrelated-profile
900011 1 Z 15:00 /usr/bin/chrome --user-data-dir=/tmp/summrise-gate-zombie
900012 1 Sl 15:00 /usr/bin/mychrome --user-data-dir=/tmp/summrise-gate-badname
EOF

# dry-run must list only the five allowlisted, old, orphaned browsers
out=$("$TARGET" --dry-run)
for p in 900001 900006 900007 900008 900009; do
  [[ $out == *"pid=$p "* ]] || fail "dry-run missed allowed pid=$p: $out"
done
for p in 900002 900003 900004 900005 900010 900011 900012; do
  [[ $out != *"pid=$p "* ]] || fail "dry-run matched disallowed pid=$p: $out"
done
[[ $out == *'matched=5'* ]] || fail "expected matched=5, got: $out"
[[ $out == *'dry-run: no signals sent'* ]] || fail 'dry-run banner missing'
[[ ! -s $KILL_LOG ]] || fail 'dry-run sent a signal'
ok 'dry-run allowlist: 5 allowed, 7 skipped (chrome148, bash, live ppid, fresh, foreign profile, zombie, mychrome)'

# a real run must refuse without an explicit --force
set +e
out=$("$TARGET" 2>&1)
rc=$?
set -e
(( rc != 0 )) || fail 'non-dry run without --force unexpectedly succeeded'
[[ $out == *--force* ]] || fail "refusal did not mention --force: $out"
[[ ! -s $KILL_LOG ]] || fail 'refused run sent a signal'
ok 'non-dry run refuses without --force and sends no signal'

# --force signals only the allowlisted roots
BASH_ENV="$WORK/no-builtin-kill" "$TARGET" --force >/dev/null
for p in 900001 900006 900007 900008 900009; do
  grep -qE -- "^-TERM $p\$" "$KILL_LOG" || fail "--force missed TERM for $p"
done
for p in 900002 900003 900004 900005 900010 900011 900012; do
  if grep -qE -- "^-TERM $p\$" "$KILL_LOG"; then fail "--force signalled disallowed pid=$p"; fi
done
ok '--force sends TERM only to allowlisted roots'

: >"$KILL_LOG"
"$TARGET" --dry-run --force >/dev/null
[[ ! -s $KILL_LOG ]] || fail 'dry-run + --force sent a signal'
ok 'dry-run wins over --force (no signals)'

# --- real detached ppid==1 fake processes ------------------------------------
# etime is rewritten to 15:00 so the age filter is exercised without waiting.
mkdir -p "$WORK/bin-real"
cat >"$WORK/bin-real/ps" <<'SH'
#!/usr/bin/env bash
if [[ $* == '-eo pid=,ppid=,stat=,etime=,args=' ]]; then
  /usr/bin/ps -eo pid=,ppid=,stat=,etime=,args= 2>/dev/null |
    while read -r pid ppid stat etime cmd; do
      case $pid in
        "$MG_FAKE_OK"|"$MG_FAKE_FP") etime=15:00 ;;
      esac
      printf '%s %s %s %s %s\n' "$pid" "$ppid" "$stat" "$etime" "$cmd"
    done
else
  exec /usr/bin/ps "$@"
fi
SH
chmod +x "$WORK/bin-real/ps"

spawn_detached() {
  local name=$1 pidfile=$2
  ( setsid bash -c 'printf "%s\n" "$$" > "$1"; exec -a "$2" sleep 180' \
      _ "$pidfile" "$name" >/dev/null 2>&1 & )
  local i
  for (( i = 0; i < 50; i++ )); do
    [[ -s $pidfile ]] && break
    sleep 0.1
  done
  [[ -s $pidfile ]] || fail "detached fake $name did not start"
  cat "$pidfile"
}

FAKE_OK_PID=$(spawn_detached /usr/bin/chrome "$WORK/ok.pid")
FAKE_FP_PID=$(spawn_detached /tmp/chrome148-cargo-target/debug/summrise-device "$WORK/fp.pid")
export MG_FAKE_OK="$FAKE_OK_PID" MG_FAKE_FP="$FAKE_FP_PID"
ok "launched detached fakes: chrome=$FAKE_OK_PID chrome148=$FAKE_FP_PID"

for p in "$FAKE_OK_PID" "$FAKE_FP_PID"; do
  ppid=$(/usr/bin/ps -o ppid= -p "$p" 2>/dev/null)
  ppid=${ppid//[[:space:]]/}
  [[ $ppid == 1 ]] || fail "fake $p was not reparented to ppid 1 (ppid=$ppid)"
done
ok 'both fakes confirmed ppid==1'

out=$(PATH="$WORK/bin-real:$PATH" "$TARGET" --dry-run)
[[ $out == *"pid=$FAKE_OK_PID "* ]] || fail "detached chrome fake not matched: $out"
[[ $out != *"pid=$FAKE_FP_PID "* ]] || fail "detached chrome148 fake was matched: $out"
ok 'detached ppid==1 chrome matched; detached chrome148 skipped'

printf 'all kill-orphan-browsers checks passed\n'
