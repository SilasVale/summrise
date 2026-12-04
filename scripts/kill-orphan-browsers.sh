#!/usr/bin/env bash
# kill-orphan-browsers.sh — reap stale orphaned headless browsers only.
#
# Targets processes that are ALL of:
#   * ppid == 1 (reparented to init, so no live gate owns them)
#   * the executable basename is in the allowlist below (NOT a cmdline substring)
#   * when a --user-data-dir is present, it lies under a known temp prefix
#   * etime > 10 minutes
# Live gate browsers (ppid != 1) and fresh children are never signalled. A
# real run additionally requires --force; --dry-run never sends a signal.
set -uo pipefail

PROG=${0##*/}
DRY_RUN=0
FORCE=0
MAX_AGE_S=600
TERM_GRACE_S=5
# Only these executable names are eligible. A substring such as "chrome148"
# in some other program's cmdline must never be treated as a browser.
BROWSER_NAMES=(chrome chromium chrome-headless-shell chrome.exe)
# Extra profile prefixes can be added as a colon-separated list in
# SUMMRISE_ORPHAN_PROFILE_PREFIXES (e.g. for task-specific profile dirs).
PROFILE_PREFIXES=(summrise ms-playwright gate)
declare -A AGE=()
declare -A CMDS=()
ROOTS=()
SURVIVORS=()

warn() { printf '%s: %s\n' "$PROG" "$*" >&2; }
die() { warn "$*"; exit 2; }

usage() {
  cat >&2 <<EOF
Usage: $PROG --dry-run | $PROG --force [--dry-run]

Reap orphaned browser roots older than 10 minutes. A root must have ppid==1,
an executable basename in {${BROWSER_NAMES[*]}}, and (when a --user-data-dir is
present) a profile path under a {${PROFILE_PREFIXES[*]}} temp prefix. TERM is sent
first, KILL follows after ${TERM_GRACE_S}s for survivors. A second bounded pass
catches roots newly reparented to init by that cleanup.

  --dry-run, -n   List matches and counts without sending any signal.
  --force, -f     Required for a real run; confirms the --dry-run review.
  -h, --help      Show this help.
EOF
}

while (( $# )); do
  case $1 in
    --dry-run|-n) DRY_RUN=1; shift ;;
    --force|-f)   FORCE=1; shift ;;
    -h|--help)    usage; exit 0 ;;
    *)            die "unknown option '$1'" ;;
  esac
done

command -v ps >/dev/null 2>&1 || die 'ps not found; cannot enumerate processes'

etime_to_seconds() {
  local e=$1 days=0 hh=0 mm=0 ss=0
  local -a parts=()
  if [[ $e == *-* ]]; then days=${e%%-*}; e=${e#*-}; fi
  IFS=: read -ra parts <<< "$e"
  case ${#parts[@]} in
    3) hh=${parts[0]}; mm=${parts[1]}; ss=${parts[2]} ;;
    2) mm=${parts[0]}; ss=${parts[1]} ;;
    1) ss=${parts[0]} ;;
    *) printf '0\n'; return 0 ;;
  esac
  [[ $days =~ ^[0-9]+$ ]] || days=0
  [[ $hh =~ ^[0-9]+$ ]] || hh=0
  [[ $mm =~ ^[0-9]+$ ]] || mm=0
  [[ $ss =~ ^[0-9]+$ ]] || ss=0
  printf '%s\n' "$(( 10#$days * 86400 + 10#$hh * 3600 + 10#$mm * 60 + 10#$ss ))"
}

# Strip optional quotes around argv[0] and compare its basename, lowercased,
# against the exact allowlist. This is what stops a "chrome148" path or a
# "bash -c ...chrome..." cmdline from being treated as a browser.
browser_argv0_ok() {
  local argv0=$1 name n
  argv0=${argv0%\"}; argv0=${argv0#\"}
  argv0=${argv0%\'}; argv0=${argv0#\'}
  name=${argv0##*/}
  name=${name,,}
  for n in "${BROWSER_NAMES[@]}"; do
    [[ $name == "$n" ]] && return 0
  done
  return 1
}

# If the cmdline carries --user-data-dir, require a known temp prefix. If it
# does not, the ppid/basename/age signals decide (Playwright normally sets one).
profile_dir_ok() {
  local cmd=$1 dir
  if [[ $cmd == *--user-data-dir=* ]]; then
    dir=${cmd##*--user-data-dir=}
    dir=${dir%%[[:space:]]*}
  elif [[ $cmd == *--user-data-dir[[:space:]]* ]]; then
    dir=${cmd#*--user-data-dir[[:space:]]}
    dir=${dir%%[[:space:]]*}
  else
    return 0
  fi
  dir=${dir%\"}; dir=${dir#\"}
  dir=${dir%\'}; dir=${dir#\'}
  [[ -n $dir ]] || return 1
  local tmp=${TMPDIR:-/tmp} extra p rel=$dir
  local -a extra_parts=()
  tmp=${tmp%/}
  if [[ $rel == "$tmp/"* ]]; then
    rel=${rel#"$tmp"/}
  elif [[ $rel == /tmp/* ]]; then
    rel=${rel#/tmp/}
  else
    return 1
  fi
  for p in "${PROFILE_PREFIXES[@]}"; do
    [[ $rel == "$p"* ]] && return 0
  done
  extra=${SUMMRISE_ORPHAN_PROFILE_PREFIXES:-}
  [[ -n $extra ]] || return 1
  IFS=: read -ra extra_parts <<< "$extra"
  for p in "${extra_parts[@]}"; do
    [[ -n $p && $rel == "$p"* ]] && return 0
  done
  return 1
}

collect_roots() {
  local pid ppid state etime cmd secs argv0
  ROOTS=()
  AGE=()
  CMDS=()
  while read -r pid ppid state etime cmd; do
    [[ $pid =~ ^[0-9]+$ && $ppid == 1 ]] || continue
    [[ $state != *Z* ]] || continue
    [[ $pid == "$$" ]] && continue
    argv0=${cmd%%[[:space:]]*}
    browser_argv0_ok "$argv0" || continue
    profile_dir_ok "$cmd" || continue
    secs=$(etime_to_seconds "$etime")
    (( secs > MAX_AGE_S )) || continue
    ROOTS+=("$pid")
    AGE[$pid]=$secs
    CMDS[$pid]=$cmd
  done < <(ps -eo pid=,ppid=,stat=,etime=,args= 2>/dev/null)
}

term_roots() {
  local pid n=0
  for pid in "$@"; do
    if kill -TERM "$pid" 2>/dev/null; then (( n++ )); fi
  done
  printf '%s\n' "$n"
}

survivors_of() {
  local pid
  SURVIVORS=()
  for pid in "$@"; do
    kill -0 "$pid" 2>/dev/null && SURVIVORS+=("$pid")
  done
}

kill_survivors() {
  local pid n=0
  for pid in "$@"; do
    if kill -KILL "$pid" 2>/dev/null; then (( n++ )); fi
  done
  printf '%s\n' "$n"
}

wait_for_survivors_or_deadline() {
  local deadline=$(( SECONDS + TERM_GRACE_S ))
  while (( SECONDS < deadline )); do
    survivors_of "$@"
    (( ${#SURVIVORS[@]} == 0 )) && return 0
    sleep 0.5 2>/dev/null || :
  done
}

collect_roots
matched=${#ROOTS[@]}
printf 'orphan browser roots older than 10m: %d\n' "$matched"

if (( matched == 0 )); then
  printf 'summary: matched=0 term=0 kill=0 remaining=0\n'
  exit 0
fi

if (( DRY_RUN )); then
  printf 'dry-run: no signals sent\n'
  for pid in "${ROOTS[@]}"; do
    printf '  would TERM then KILL pid=%s age=%ss cmd=%s\n' \
      "$pid" "${AGE[$pid]}" "${CMDS[$pid]:0:120}"
  done
  printf 'summary: matched=%d term=0 kill=0 remaining=%d (dry-run)\n' "$matched" "$matched"
  exit 0
fi

if (( ! FORCE )); then
  die "refusing to signal ${matched} root(s) without --force; review --dry-run first"
fi

term_count=$(term_roots "${ROOTS[@]}")
printf 'TERM sent to %d root(s)\n' "$term_count"

wait_for_survivors_or_deadline "${ROOTS[@]}"
kill_count=$(kill_survivors "${SURVIVORS[@]}")
printf 'KILL sent to %d survivor(s)\n' "$kill_count"

# Killing a chrome root can reparent its own long-lived children to init; those
# children now satisfy the same ppid==1 / allowlist / profile / >10m rule. One
# bounded pass.
collect_roots
followup=${#ROOTS[@]}
if (( followup > 0 )); then
  printf 'follow-up pass: %d newly orphaned root(s)\n' "$followup"
  term_count=$(( term_count + $(term_roots "${ROOTS[@]}") ))
  wait_for_survivors_or_deadline "${ROOTS[@]}"
  kill_count=$(( kill_count + $(kill_survivors "${SURVIVORS[@]}") ))
fi

sleep 0.5 2>/dev/null || :
collect_roots
printf 'summary: matched=%d term=%d kill=%d remaining=%d\n' \
  "$(( matched + followup ))" "$term_count" "$kill_count" "${#ROOTS[@]}"
