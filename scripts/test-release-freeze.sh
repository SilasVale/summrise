#!/usr/bin/env bash
# Regression tests for release-freeze.sh.
#
# Self-contained: every lock lives under a mktemp directory, so the real freeze lock in the main
# worktree is never touched. The five behaviors the release retrospective asked for are covered:
# begin refuses over a finalize lock, status reports sha and age, a merge attempt is refused while
# frozen, end clears, and a stale freeze is inspectable but never auto-cleared.
#
# Run: bash scripts/test-release-freeze.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="$ROOT/scripts/release-freeze.sh"
WORK="$(mktemp -d)"
export RELEASE_FREEZE_LOCK="$WORK/sdd/release-freeze.json"
export RELEASE_FINALIZE_LOCK="$WORK/finalize-publish.lock"
export RELEASE_FREEZE_STALE_AFTER=21600
SHA=0123456789abcdef0123456789abcdef01234567
SHA2=89abcdef0123456789abcdef0123456789abcdef

cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT

fail() { printf 'test-release-freeze: FAIL %s\n' "$*" >&2; exit 1; }
ok() { printf 'ok: %s\n' "$*"; }

# expect_rc <expected> <description> <command...>; leaves stdout/stderr in $WORK/out, $WORK/err.
expect_rc() {
  local expected=$1 desc=$2 rc=0
  shift 2
  set +e
  "$@" >"$WORK/out" 2>"$WORK/err"
  rc=$?
  set -e
  if [[ $rc != "$expected" ]]; then
    printf 'test-release-freeze: FAIL %s (rc=%s expected=%s)\n--- stdout ---\n' "$desc" "$rc" "$expected" >&2
    cat "$WORK/out" >&2
    printf '%s\n' '--- stderr ---' >&2
    cat "$WORK/err" >&2
    exit 1
  fi
}

contains() { # file needle
  grep -Fq -- "$2" "$1" || fail "expected '$2' in $1: $(cat "$1")"
}

# --- syntax ------------------------------------------------------------------
bash -n "$TARGET" || fail 'bash -n release-freeze.sh'
bash -n "$ROOT/scripts/test-release-freeze.sh" || fail 'bash -n test-release-freeze.sh'
ok 'bash -n both scripts'

# --- not frozen: status and guard allow work --------------------------------
expect_rc 0 'status when not frozen' "$TARGET" status
contains "$WORK/out" 'not frozen'
expect_rc 0 'guard when not frozen' "$TARGET" guard
contains "$WORK/out" 'merge allowed'
expect_rc 0 'guard --quiet when not frozen' "$TARGET" guard --quiet
[[ ! -s $WORK/out ]] || fail "guard --quiet printed to stdout: $(cat "$WORK/out")"
ok 'not frozen: status reports it, guard exits 0'

# --- begin validates its inputs --------------------------------------------
expect_rc 1 'begin with a short sha' "$TARGET" begin deadbeef 2.0.50
contains "$WORK/err" '40-hex'
expect_rc 1 'begin with a bad version' "$TARGET" begin "$SHA" not-a-version
[[ ! -e $RELEASE_FREEZE_LOCK ]] || fail 'a refused begin wrote the lock'
ok 'begin refuses an invalid sha or version and writes nothing'

# --- begin refuses while a finalize lock exists ----------------------------
printf '{"owner":"finalizer"}\n' >"$RELEASE_FINALIZE_LOCK"
expect_rc 1 'begin over a finalize lock' "$TARGET" begin "$SHA" 2.0.50
contains "$WORK/err" 'publication lock'
[[ ! -e $RELEASE_FREEZE_LOCK ]] || fail 'begin froze over a finalize lock'
rm -f "$RELEASE_FINALIZE_LOCK"
ok 'begin refuses while a finalize-publish lock exists'

# --- begin, and the lock is machine-readable ------------------------------
expect_rc 0 'begin' "$TARGET" begin "$SHA" 2.0.50 --reason 'test freeze'
[[ -f $RELEASE_FREEZE_LOCK ]] || fail 'begin did not create the lock'
EXPECT_SHA=$SHA EXPECT_VERSION=2.0.50 python3 - "$RELEASE_FREEZE_LOCK" <<'PY' || fail 'lock is not the expected JSON'
import json, os, sys
d = json.load(open(sys.argv[1]))
assert d['schema'] == 1, d
assert d['state'] == 'frozen', d
assert d['sha'] == os.environ['EXPECT_SHA'], d
assert d['version'] == os.environ['EXPECT_VERSION'], d
assert isinstance(d['started_epoch'], int), d
PY
ok 'begin writes a machine-readable lock (sha, version, started_epoch)'

# --- status reports the frozen sha and age ---------------------------------
expect_rc 0 'status while frozen' "$TARGET" status
contains "$WORK/out" "$SHA"
contains "$WORK/out" 'age'
contains "$WORK/out" 'stale: false'
expect_rc 0 'status --json while frozen' "$TARGET" status --json
EXPECT_SHA=$SHA python3 - "$WORK/out" <<'PY' || fail 'status --json is not the expected JSON'
import json, os, sys
d = json.load(open(sys.argv[1]))
assert d['frozen'] is True and d['valid'] is True, d
assert d['sha'] == os.environ['EXPECT_SHA'], d
assert isinstance(d['age_seconds'], int) and d['age_seconds'] >= 0, d
assert d['stale'] is False, d
PY
ok 'status reports the frozen sha, version and age (text and --json)'

# --- a merge attempt while frozen is refused -------------------------------
expect_rc 75 'guard while frozen' "$TARGET" guard
contains "$WORK/err" 'BLOCKED'
contains "$WORK/err" "$SHA"
expect_rc 75 'guard --quiet while frozen' "$TARGET" guard --quiet
ok 'guard refuses a merge while frozen (exit 75)'

# --- begin twice is refused, the existing lock is untouched ----------------
before=$(sha256sum "$RELEASE_FREEZE_LOCK" | cut -d' ' -f1)
expect_rc 1 'begin twice' "$TARGET" begin "$SHA2" 2.0.51
contains "$WORK/err" 'already frozen'
after=$(sha256sum "$RELEASE_FREEZE_LOCK" | cut -d' ' -f1)
[[ $before == "$after" ]] || fail 'the second begin changed the lock'
ok 'begin refuses a second freeze and leaves the first lock byte-identical'

# --- a stale freeze is inspected, never auto-cleared -----------------------
expect_rc 0 'stale status' env RELEASE_FREEZE_STALE_AFTER=0 "$TARGET" status
contains "$WORK/out" 'stale: true'
[[ -e $RELEASE_FREEZE_LOCK ]] || fail 'status auto-cleared a stale freeze'
expect_rc 75 'guard while stale' "$TARGET" guard
[[ -e $RELEASE_FREEZE_LOCK ]] || fail 'guard auto-cleared a stale freeze'
ok 'a stale freeze is reported (stale: true) and stays in place'

# --- end verifies the sha, refuses under a finalize lock, then clears ------
expect_rc 1 'end with a mismatched --sha' "$TARGET" end --sha "$SHA2"
contains "$WORK/err" 'does not match'
[[ -e $RELEASE_FREEZE_LOCK ]] || fail 'a refused end removed the lock'
printf '{"owner":"finalizer"}\n' >"$RELEASE_FINALIZE_LOCK"
expect_rc 1 'end while a finalize lock exists' "$TARGET" end
contains "$WORK/err" 'publication lock'
[[ -e $RELEASE_FREEZE_LOCK ]] || fail 'end lifted the freeze under a finalize lock'
rm -f "$RELEASE_FINALIZE_LOCK"
expect_rc 0 'end' "$TARGET" end
contains "$WORK/out" 'ENDED'
[[ ! -e $RELEASE_FREEZE_LOCK ]] || fail 'end did not remove the lock'
expect_rc 0 'status after end' "$TARGET" status
contains "$WORK/out" 'not frozen'
expect_rc 0 'guard after end' "$TARGET" guard
ok 'end clears the freeze; guard allows merges again'

# --- end is idempotent when nothing is frozen ------------------------------
expect_rc 0 'end when not frozen' "$TARGET" end
contains "$WORK/out" 'nothing to end'
ok 'end is a no-op when not frozen'

# --- an unreadable lock fails closed, and end can still retire it ----------
printf 'garbage\n' >"$RELEASE_FREEZE_LOCK"
expect_rc 1 'status on an invalid lock' "$TARGET" status
expect_rc 75 'guard on an invalid lock' "$TARGET" guard
contains "$WORK/err" 'invalid lock'
[[ -e $RELEASE_FREEZE_LOCK ]] || fail 'an invalid lock was auto-removed'
expect_rc 0 'end retires an invalid lock' "$TARGET" end
[[ ! -e $RELEASE_FREEZE_LOCK ]] || fail 'end did not retire the invalid lock'
ok 'an unreadable lock blocks merges (fail closed) and is only removed by an explicit end'

# --- a symlink lock is never followed -------------------------------------
printf 'do-not-touch\n' >"$WORK/target.json"
ln -s "$WORK/target.json" "$RELEASE_FREEZE_LOCK"
expect_rc 1 'status on a symlink lock' "$TARGET" status
expect_rc 75 'guard on a symlink lock' "$TARGET" guard
expect_rc 1 'begin over a symlink lock' "$TARGET" begin "$SHA" 2.0.50
expect_rc 1 'end on a symlink lock' "$TARGET" end
[[ -L $RELEASE_FREEZE_LOCK ]] || fail 'the symlink lock was replaced or removed'
[[ $(cat "$WORK/target.json") == do-not-touch ]] || fail 'the symlink target was written'
rm -f "$RELEASE_FREEZE_LOCK"
ok 'a symlink lock fails closed and is never followed'

printf 'test-release-freeze: PASS\n'
