#!/usr/bin/env bash
# gate-resource-guard.sh — serialise memory-hungry gates and contain their process trees.
#
# Usage:
#   gate-resource-guard.sh [--lock NAME] [--min-mib N] [--timeout S] -- <command...>
#
# Defaults: /tmp/summrise-gate.lock, 1536 MiB MemAvailable, 300 s timeout.
set -uo pipefail

PROG=${0##*/}
MIN_MIB=1536
TIMEOUT_S=300
POLL_S=2
TERM_GRACE_S=5
LOCK_FILE=/tmp/summrise-gate.lock
LOCK_FD=
HAVE_PGID=0
PGID=
LAUNCHER=
GOT_SIGNAL=0
TMP_G=

warn() { printf '%s: %s\n' "$PROG" "$*" >&2; }
die() { warn "$*"; exit 2; }

usage() {
  cat >&2 <<EOF
Usage: $PROG [--lock NAME] [--min-mib N] [--timeout S] -- <command...>

Take an flock, wait for MemAvailable >= N MiB, run the command in its own
session via setsid, forward TERM/INT to the whole process group, then sweep
surviving browser descendants by executable basename (TERM, then KILL after
${TERM_GRACE_S}s). A cmdline substring never qualifies a process for sweep.

Options:
  --lock NAME     Lock slot. A leading '/' is used verbatim; otherwise the
                  lock file is /tmp/summrise-gate-NAME.lock
                  (default: /tmp/summrise-gate.lock).
  --min-mib N     Minimum MemAvailable in MiB before starting (default: 1536).
  --timeout S     Seconds to wait for memory before failing (default: 300).
  -h, --help      Show this help.
EOF
}

while (( $# )); do
  case $1 in
    --lock)      (( $# >= 2 )) || die "--lock needs a NAME"; LOCK_FILE=$2; shift 2 ;;
    --lock=*)    LOCK_FILE=${1#*=}; shift ;;
    --min-mib)   (( $# >= 2 )) || die "--min-mib needs a number"; MIN_MIB=$2; shift 2 ;;
    --min-mib=*) MIN_MIB=${1#*=}; shift ;;
    --timeout)   (( $# >= 2 )) || die "--timeout needs a number"; TIMEOUT_S=$2; shift 2 ;;
    --timeout=*) TIMEOUT_S=${1#*=}; shift ;;
    -h|--help)   usage; exit 0 ;;
    --)          shift; break ;;
    *)           die "unknown option '$1'; put '--' before the command" ;;
  esac
done

(( $# > 0 )) || { usage; die "no command given after '--'"; }
[[ $MIN_MIB =~ ^[0-9]+$ ]] || die "--min-mib must be a non-negative integer"
[[ $TIMEOUT_S =~ ^[0-9]+$ ]] || die "--timeout must be a non-negative integer"

case $LOCK_FILE in
  /*) ;;
  *)  LOCK_FILE=/tmp/summrise-gate-${LOCK_FILE}.lock ;;
esac

# --- /proc helpers (bash only, no awk/grep dependency) -----------------------
meminfo_line() {
  local key=$1 line
  [[ -r /proc/meminfo ]] || { printf 'unavailable\n'; return 0; }
  while IFS= read -r line; do
    if [[ $line == "$key":* ]]; then printf '%s\n' "$line"; return 0; fi
  done < /proc/meminfo
  printf 'unavailable\n'
}

mem_available_mib() {
  local line val=0
  local -a f=()
  line=$(meminfo_line MemAvailable)
  [[ $line == unavailable ]] && { printf '0\n'; return 0; }
  read -ra f <<< "$line"
  val=${f[1]:-0}
  [[ $val =~ ^[0-9]+$ ]] || val=0
  printf '%s\n' "$(( val / 1024 ))"
}

print_mem_timeout() {
  local avail=$1 line
  warn "timed out after ${TIMEOUT_S}s: MemAvailable=${avail} MiB < ${MIN_MIB} MiB"
  warn "MemAvailable: $(meminfo_line MemAvailable)"
  warn '/proc/pressure/memory:'
  if [[ -r /proc/pressure/memory ]]; then
    while IFS= read -r line; do warn "  $line"; done < /proc/pressure/memory
  else
    warn '  unavailable'
  fi
}

wait_for_memory() {
  local start=$SECONDS avail
  while :; do
    (( GOT_SIGNAL )) && return "$GOT_SIGNAL"
    avail=$(mem_available_mib)
    if (( avail >= MIN_MIB )); then
      warn "MemAvailable=${avail} MiB >= ${MIN_MIB} MiB; starting command"
      return 0
    fi
    if (( TIMEOUT_S == 0 || SECONDS - start >= TIMEOUT_S )); then
      print_mem_timeout "$avail"
      return 1
    fi
    if command -v sleep >/dev/null 2>&1; then
      sleep "$POLL_S"
    else
      warn 'sleep not found; polling without delay'
    fi
  done
}

acquire_lock() {
  if ! command -v flock >/dev/null 2>&1; then
    warn 'flock not found: continuing without serialisation (best effort)'
    return 0
  fi
  if ! exec {LOCK_FD}>"$LOCK_FILE"; then
    die "cannot open lock file $LOCK_FILE"
  fi
  if ! flock -x "$LOCK_FD"; then
    die "cannot acquire lock $LOCK_FILE"
  fi
}

cleanup() {
  [[ -n $TMP_G && -d $TMP_G ]] && rm -rf -- "$TMP_G"
}
trap cleanup EXIT

forward_signal() {
  local sig=$1
  if [[ -z $LAUNCHER ]]; then return 0; fi
  if (( HAVE_PGID )); then
    kill -s "$sig" -- "-$PGID" 2>/dev/null || true
  else
    kill -s "$sig" "$LAUNCHER" 2>/dev/null || true
  fi
}

on_term() {
  GOT_SIGNAL=143
  warn "TERM received; forwarding to process group ${PGID:-${LAUNCHER:-none}}"
  forward_signal TERM
}
on_int() {
  GOT_SIGNAL=130
  warn "INT received; forwarding to process group ${PGID:-${LAUNCHER:-none}}"
  forward_signal INT
}
trap on_term TERM
trap on_int INT

launch() {
  # The lock fd is inherited by every child. Close it in the wrapper so an
  # orphaned Chrome tree cannot keep the serialisation slot after we exit.
  local wrapper='
      lockfd=$1; pidfile=$2; rcfile=$3
      shift 3
      if [[ $lockfd =~ ^[0-9]+$ ]]; then eval "exec ${lockfd}>&-"; fi
      printf "%s\n" "$$" > "$pidfile"
      "$@"
      rc=$?
      printf "%s\n" "$rc" > "$rcfile"
      exit "$rc"
  '
  if command -v setsid >/dev/null 2>&1; then
    setsid --wait bash -c "$wrapper" _ "$LOCK_FD" "$PIDFILE" "$RCFILE" "$@" &
  else
    warn 'setsid not found: command shares this process group; signals/sweep are best effort'
    bash -c "$wrapper" _ "$LOCK_FD" "$PIDFILE" "$RCFILE" "$@" &
  fi
  LAUNCHER=$!
}

discover_pgid() {
  local i v
  if command -v setsid >/dev/null 2>&1; then
    for (( i = 0; i < 50; i++ )); do
      [[ -s $PIDFILE ]] && break
      kill -0 "$LAUNCHER" 2>/dev/null || break
      sleep 0.1 2>/dev/null || :
    done
    if [[ -s $PIDFILE ]]; then
      v=$(<"$PIDFILE")
      if [[ $v =~ ^[0-9]+$ ]] && (( v > 1 )); then PGID=$v; HAVE_PGID=1; fi
    fi
  fi
  (( HAVE_PGID )) || warn "no dedicated process group: signalling only launcher pid ${LAUNCHER:-none}"
}

# Only exact executable basenames qualify, never a cmdline substring: a
# "chrome148" cargo path or a node script mentioning chrome is not a browser.
browser_argv0_ok() {
  local argv0=$1 name n
  local -a names=(chrome chromium chrome-headless-shell chrome.exe)
  argv0=${argv0%\"}; argv0=${argv0#\"}
  argv0=${argv0%\'}; argv0=${argv0#\'}
  name=${argv0##*/}
  name=${name,,}
  for n in "${names[@]}"; do
    [[ $name == "$n" ]] && return 0
  done
  return 1
}

sweep_chrome() {
  (( HAVE_PGID )) || return 0
  if ! command -v ps >/dev/null 2>&1; then
    warn 'ps not found; skipping chrome descendant sweep'
    return 0
  fi
  local my_pg pid p cmd argv0
  local -a victims=() survivors=()
  my_pg=$(ps -o pgid= -p $$ 2>/dev/null)
  my_pg=${my_pg//[[:space:]]/}
  if [[ $my_pg =~ ^[0-9]+$ && $PGID == "$my_pg" ]]; then
    warn "refusing to sweep own process group $PGID"
    return 0
  fi
  while read -r pid p cmd; do
    [[ $pid =~ ^[0-9]+$ && $p == "$PGID" ]] || continue
    [[ $pid == "$$" ]] && continue
    argv0=${cmd%%[[:space:]]*}
    browser_argv0_ok "$argv0" && victims+=("$pid")
  done < <(ps -eo pid=,pgid=,args= 2>/dev/null)
  (( ${#victims[@]} > 0 )) || return 0

  warn "sweeping ${#victims[@]} surviving chrome process(es) in pgid $PGID"
  kill -TERM "${victims[@]}" 2>/dev/null || true
  local deadline=$(( SECONDS + TERM_GRACE_S ))
  while (( SECONDS < deadline )); do
    survivors=()
    for pid in "${victims[@]}"; do
      kill -0 "$pid" 2>/dev/null && survivors+=("$pid")
    done
    (( ${#survivors[@]} == 0 )) && break
    sleep 0.2 2>/dev/null || :
  done
  if (( ${#survivors[@]} > 0 )); then
    warn "KILLing ${#survivors[@]} chrome process(es) that survived TERM"
    kill -KILL "${survivors[@]}" 2>/dev/null || true
  fi
}

acquire_lock
if ! wait_for_memory; then
  exit 1
fi

TMP_G=$(mktemp -d "${TMPDIR:-/tmp}/gate-resource-guard.XXXXXX") || die 'mktemp failed'
PIDFILE=$TMP_G/pid
RCFILE=$TMP_G/rc

launch "$@"
discover_pgid
(( GOT_SIGNAL )) && forward_signal "$([[ $GOT_SIGNAL == 130 ]] && echo INT || echo TERM)"

rc=0
wait "$LAUNCHER" || rc=$?

if (( GOT_SIGNAL )); then
  wait_deadline=$(( SECONDS + TERM_GRACE_S + 5 ))
  while kill -0 "$LAUNCHER" 2>/dev/null && (( SECONDS < wait_deadline )); do
    sleep 0.2 2>/dev/null || :
  done
  if kill -0 "$LAUNCHER" 2>/dev/null; then
    warn 'command ignored forwarded signal; sending KILL'
    forward_signal KILL
  fi
  wait "$LAUNCHER" 2>/dev/null || true
  if [[ -s $RCFILE ]]; then
    rc=$(<"$RCFILE")
    [[ $rc =~ ^[0-9]+$ ]] || rc=$GOT_SIGNAL
  else
    rc=$GOT_SIGNAL
  fi
elif [[ -s $RCFILE ]]; then
  reported_rc=$(<"$RCFILE")
  [[ $reported_rc =~ ^[0-9]+$ ]] && rc=$reported_rc
fi

sweep_chrome
exit "$rc"
