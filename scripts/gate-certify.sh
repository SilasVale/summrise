#!/usr/bin/env bash
# gate-certify.sh — certify a heavy console gate on a quiet host, one at a time.
#
# Usage:
#   scripts/gate-certify.sh [options] -- <command...>
#
# The wrapper:
#   1. reads load1 and the core count, and refuses to start (exit 3, named SKIP line) when
#      --load-max / CONSOLE_GATE_LOAD_MAX is set and load1 is above it;
#   2. runs the command through scripts/gate-resource-guard.sh under the named lock, so only one
#      browser/motion/destructive gate or screenshot runs on the host at a time;
#   3. retries the whole gate up to --attempts times (default 1) with a fresh artifact directory per
#      attempt (CONSOLE_GATE_ROOT / DESTRUCTIVE_OUT / CONSOLE_SHOT_ROOT point under the attempt);
#   4. records an evidence header (root, HEAD, dist/index.html sha256, load, cores, MemAvailable,
#      start/end times, attempt table) in the attempt log and in --summary FILE, and prints a
#      one-line PASS/FAIL/SKIP verdict to stderr.
#
# It never writes into the tested worktree: artifacts live under --artifacts or the tmp directory,
# and a --summary / --artifacts path inside the tested root is refused.
#
# CI is unchanged: nothing in CI calls this wrapper; with no load limit and the default --attempts 1
# it runs the command once under the guard and returns its exit code.
#
# Environment:
#   CONSOLE_GATE_LOAD_MAX        default for --load-max (the CLI wins); unset = no load guard
#   GATE_CERTIFY_ARTIFACT_ROOT   default for --artifacts; default ${TMPDIR:-/tmp}/gate-certify
#   GATE_CERTIFY_GUARD           override the guard script path (tests)
#   GATE_CERTIFY_LOAD1           test/ops override for the load1 reading (default: /proc/loadavg)
#   GATE_CERTIFY_CORES           test/ops override for the core count (default: nproc)
#
# Options:
#   --root DIR        worktree under test: evidence is read from it and the command runs in it
#                     (default: the current directory)
#   --label NAME      label for the artifact directory and the summary (default: root basename)
#   --attempts N      whole-gate attempts, N >= 1 (default: 1)
#   --load-max X      refuse to start when load1 > X (non-negative number); CLI beats the env var
#   --lock NAME       serialisation slot passed to gate-resource-guard.sh (default: gate)
#   --min-mib N       minimum MemAvailable MiB passed to gate-resource-guard.sh (default: 1536)
#   --timeout S       seconds gate-resource-guard.sh waits for memory (default: 600)
#   --artifacts DIR   root for per-attempt artifact directories (default: tmp)
#   --summary FILE    write the evidence summary to FILE
#   -h, --help        show this help
#
# Exit codes: the command's exit code — the successful attempt's, or the last failed attempt's when
# every attempt fails; 3 = SKIP (load guard, or the command exited 3 and was not retried);
# 2 = usage/configuration error.
#
# Exported to the command and the guard:
#   CONSOLE_GATE_ROOT     fresh (not yet created) per-attempt artifact dir — browser-gate and
#                         motion-gate call mkdir(OUT) without recursive, so it must not exist first
#   DESTRUCTIVE_OUT       fresh per-attempt dir for destructive-journey.mjs
#   CONSOLE_SHOT_ROOT     fresh per-attempt root for screenshot.mjs (gallery lands at <root>/<tag>)
#   GATE_CERTIFY_RUN_DIR, GATE_CERTIFY_ATTEMPT   the run directory and the 1-based attempt number
#
# Exit code 3 is the SKIP contract shared with the gates: neither the load guard nor an attempt
# that exits 3 is retried.
set -uo pipefail

PROG=gate-certify
SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)

warn() { printf '%s: %s\n' "$PROG" "$*" >&2; }
die() { warn "$*"; exit 2; }

usage() {
  cat >&2 <<EOF
Usage: $(basename -- "$0") [options] -- <command...>

Run one heavy console gate (or screenshot) at a time, with an optional load guard, whole-gate
retries, a fresh artifact directory per attempt, and an evidence summary.

Options:
  --root DIR        worktree under test (evidence root and command cwd; default: \$PWD)
  --label NAME      label for the artifact directory and summary (default: root basename)
  --attempts N      whole-gate attempts, N >= 1 (default: 1)
  --load-max X      refuse to start when load1 > X; CLI beats CONSOLE_GATE_LOAD_MAX; unset = no guard
  --lock NAME       serialisation slot for gate-resource-guard.sh (default: gate)
  --min-mib N       minimum MemAvailable MiB for gate-resource-guard.sh (default: 1536)
  --timeout S       seconds gate-resource-guard.sh waits for memory (default: 600)
  --artifacts DIR   root for per-attempt artifact directories (default: \${TMPDIR:-/tmp}/gate-certify)
  --summary FILE    write the evidence summary to FILE
  -h, --help        show this help

Exit codes: the command's exit code (last successful or last failed attempt), 3 = SKIP
(load guard, or command exit 3, not retried), 2 = usage/configuration error.
EOF
}

# --- options ---------------------------------------------------------------------------------
ROOT_ARG=
LABEL=
ATTEMPTS=1
LOAD_MAX_CLI=
LOAD_MAX_CLI_SET=0
LOCK=gate
MIN_MIB=1536
TIMEOUT_S=600
SUMMARY=
ARTIFACTS=

while (( $# )); do
  case $1 in
    --root)      (( $# >= 2 )) || die "--root needs a DIR"; ROOT_ARG=$2; shift 2 ;;
    --root=*)    ROOT_ARG=${1#*=}; shift ;;
    --label)     (( $# >= 2 )) || die "--label needs a NAME"; LABEL=$2; shift 2 ;;
    --label=*)   LABEL=${1#*=}; shift ;;
    --attempts)  (( $# >= 2 )) || die "--attempts needs a count"; ATTEMPTS=$2; shift 2 ;;
    --attempts=*) ATTEMPTS=${1#*=}; shift ;;
    --load-max)  (( $# >= 2 )) || die "--load-max needs a number"; LOAD_MAX_CLI=$2; LOAD_MAX_CLI_SET=1; shift 2 ;;
    --load-max=*) LOAD_MAX_CLI=${1#*=}; LOAD_MAX_CLI_SET=1; shift ;;
    --lock)      (( $# >= 2 )) || die "--lock needs a NAME"; LOCK=$2; shift 2 ;;
    --lock=*)    LOCK=${1#*=}; shift ;;
    --min-mib)   (( $# >= 2 )) || die "--min-mib needs a number"; MIN_MIB=$2; shift 2 ;;
    --min-mib=*) MIN_MIB=${1#*=}; shift ;;
    --timeout)   (( $# >= 2 )) || die "--timeout needs seconds"; TIMEOUT_S=$2; shift 2 ;;
    --timeout=*) TIMEOUT_S=${1#*=}; shift ;;
    --summary)   (( $# >= 2 )) || die "--summary needs a FILE"; SUMMARY=$2; shift 2 ;;
    --summary=*) SUMMARY=${1#*=}; shift ;;
    --artifacts) (( $# >= 2 )) || die "--artifacts needs a DIR"; ARTIFACTS=$2; shift 2 ;;
    --artifacts=*) ARTIFACTS=${1#*=}; shift ;;
    -h|--help)   usage; exit 0 ;;
    --)          shift; break ;;
    *)           die "unknown option '$1'; put '--' before the command" ;;
  esac
done
(( $# > 0 )) || { usage; die "no command given after '--'"; }

[[ $ATTEMPTS =~ ^[0-9]+$ ]] && (( ATTEMPTS >= 1 )) || die "--attempts must be a positive integer"
[[ $MIN_MIB =~ ^[0-9]+$ ]] || die "--min-mib must be a non-negative integer"
[[ $TIMEOUT_S =~ ^[0-9]+$ ]] || die "--timeout must be a non-negative integer"
[[ -n $LOCK ]] || die "--lock must not be empty"

# --- paths -----------------------------------------------------------------------------------
ROOT=${ROOT_ARG:-$PWD}
[[ -d $ROOT ]] || die "root is not a directory: $ROOT"
ROOT=$(cd -- "$ROOT" && pwd -P) || die "cannot resolve root: $ROOT"

case $ARTIFACTS in
  "") ARTIFACTS=${GATE_CERTIFY_ARTIFACT_ROOT:-${TMPDIR:-/tmp}/gate-certify} ;;
esac
case $ARTIFACTS in
  /*) ;;
  *)  ARTIFACTS="$PWD/$ARTIFACTS" ;;
esac

if [[ -n $SUMMARY ]]; then
  case $SUMMARY in
    /*) ;;
    *)  SUMMARY="$PWD/$SUMMARY" ;;
  esac
fi

canonical_path() {
  local p=$1
  if command -v realpath >/dev/null 2>&1; then
    realpath -m -- "$p" 2>/dev/null || printf '%s\n' "$p"
  else
    printf '%s\n' "$p"
  fi
}

path_inside_root() {
  local p=$1
  [[ $p == "$ROOT" || $p == "$ROOT"/* ]]
}

ARTIFACTS_CANON=$(canonical_path "$ARTIFACTS")
if path_inside_root "$ARTIFACTS_CANON"; then
  die "refusing to write artifacts inside the tested root: $ARTIFACTS"
fi
if [[ -n $SUMMARY ]]; then
  SUMMARY_CANON=$(canonical_path "$SUMMARY")
  if path_inside_root "$SUMMARY_CANON"; then
    die "refusing to write --summary inside the tested root: $SUMMARY"
  fi
  [[ -d $SUMMARY ]] && die "--summary is a directory: $SUMMARY"
  mkdir -p -- "$(dirname -- "$SUMMARY")" 2>/dev/null || die "cannot create summary directory: $(dirname -- "$SUMMARY")"
fi

GUARD=${GATE_CERTIFY_GUARD:-$SCRIPT_DIR/gate-resource-guard.sh}
case $GUARD in
  /*) ;;
  *)  GUARD="$PWD/$GUARD" ;;
esac
[[ -x $GUARD ]] || die "guard script is missing or not executable: $GUARD"

if [[ -z $LABEL ]]; then
  LABEL=$(basename -- "$ROOT")
  [[ -n $LABEL && $LABEL != / ]] || LABEL=root
fi
LABEL_SAFE=$(printf '%s' "$LABEL" | tr -c 'A-Za-z0-9._-' '_')
[[ -n $LABEL_SAFE ]] || LABEL_SAFE=gate

# --- load limit (CLI beats CONSOLE_GATE_LOAD_MAX; unset means no guard) ----------------------
if (( LOAD_MAX_CLI_SET )); then
  LOAD_MAX=$LOAD_MAX_CLI
  LOAD_MAX_SOURCE=cli
elif [[ -n ${CONSOLE_GATE_LOAD_MAX:-} ]]; then
  LOAD_MAX=$CONSOLE_GATE_LOAD_MAX
  LOAD_MAX_SOURCE=env
else
  LOAD_MAX=
  LOAD_MAX_SOURCE=unset
fi
[[ -z $LOAD_MAX || $LOAD_MAX =~ ^[0-9]+([.][0-9]+)?$ ]] || die "load max must be a non-negative number: $LOAD_MAX"

# --- OS / evidence helpers -------------------------------------------------------------------
# Decimal comparison without awk/bc: both values are scaled to micro-units as integers.
normalize_micro() {
  local v=$1 int frac
  if [[ $v == *.* ]]; then int=${v%%.*}; frac=${v#*.}; else int=$v; frac=; fi
  frac="${frac}000000"
  frac=${frac:0:6}
  printf '%s\n' "$(( 10#$int * 1000000 + 10#$frac ))"
}

read_load() {
  local line
  LOAD1=unknown
  LOAD1_SOURCE=unknown
  if [[ -n ${GATE_CERTIFY_LOAD1:-} ]]; then
    if [[ $GATE_CERTIFY_LOAD1 =~ ^[0-9]+([.][0-9]+)?$ ]]; then
      LOAD1=$GATE_CERTIFY_LOAD1
      LOAD1_SOURCE=env
    fi
    return 0
  fi
  if [[ -r /proc/loadavg ]]; then
    read -r line _ < /proc/loadavg || true
    if [[ ${line:-} =~ ^[0-9]+([.][0-9]+)?$ ]]; then
      LOAD1=$line
      LOAD1_SOURCE=proc
      return 0
    fi
  fi
  if command -v uptime >/dev/null 2>&1; then
    line=$(uptime 2>/dev/null || true)
    if [[ $line =~ load\ average[s]?:\ *([0-9]+[.,][0-9]+) ]]; then
      line=${BASH_REMATCH[1]/,/.}
      if [[ $line =~ ^[0-9]+([.][0-9]+)?$ ]]; then
        LOAD1=$line
        LOAD1_SOURCE=uptime
      fi
    fi
  fi
  return 0
}

read_cores() {
  local v
  CORES=unknown
  CORES_SOURCE=unknown
  if [[ -n ${GATE_CERTIFY_CORES:-} ]]; then
    v=$GATE_CERTIFY_CORES
    if [[ $v =~ ^[0-9]+$ ]] && (( v > 0 )); then CORES=$v; CORES_SOURCE=env; fi
    return 0
  fi
  if command -v nproc >/dev/null 2>&1; then
    v=$(nproc 2>/dev/null || true)
    if [[ $v =~ ^[0-9]+$ ]] && (( v > 0 )); then CORES=$v; CORES_SOURCE=nproc; return 0; fi
  fi
  if command -v getconf >/dev/null 2>&1; then
    v=$(getconf _NPROCESSORS_ONLN 2>/dev/null || true)
    if [[ $v =~ ^[0-9]+$ ]] && (( v > 0 )); then CORES=$v; CORES_SOURCE=getconf; return 0; fi
  fi
  if command -v sysctl >/dev/null 2>&1; then
    v=$(sysctl -n hw.ncpu 2>/dev/null || true)
    if [[ $v =~ ^[0-9]+$ ]] && (( v > 0 )); then CORES=$v; CORES_SOURCE=sysctl; return 0; fi
  fi
  return 0
}

mem_available_mib() {
  local line f1
  if [[ -r /proc/meminfo ]]; then
    while IFS= read -r line; do
      if [[ $line == MemAvailable:* ]]; then
        local -a f=()
        read -ra f <<< "$line"
        f1=${f[1]:-}
        if [[ $f1 =~ ^[0-9]+$ ]]; then printf '%s\n' "$(( f1 / 1024 ))"
        else printf 'unavailable\n'; fi
        return 0
      fi
    done < /proc/meminfo
  fi
  printf 'unavailable\n'
}

read_head() {
  local h
  h=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null) || h=
  if [[ -n $h ]]; then HEAD=$h; else HEAD=unavailable; fi
}

read_html_sha() {
  local file=$ROOT/device/console-page/web/dist/index.html raw=
  HTML_SHA=unavailable
  [[ -f $file ]] || return 0
  if command -v sha256sum >/dev/null 2>&1; then
    raw=$(sha256sum -- "$file" 2>/dev/null) || raw=
  elif command -v shasum >/dev/null 2>&1; then
    raw=$(shasum -a 256 -- "$file" 2>/dev/null) || raw=
  fi
  raw=${raw%% *}
  if [[ $raw =~ ^[0-9a-fA-F]{64}$ ]]; then HTML_SHA=${raw,,}; fi
  return 0
}

# --- evidence / summary ----------------------------------------------------------------------
RUN_DIR=
ATTEMPTS_RUN=0
ATTEMPT_RECORDS=()
RESULT=
SUMMARY_REASON=
FINAL_EXIT=0
LAST_ATTEMPT_LOG=
SUMMARY_PATH=
GOT_SIGNAL=0

print_evidence_header() {
  printf '%s: label=%s\n' "$PROG" "$LABEL"
  printf '%s: root=%s\n' "$PROG" "$ROOT"
  printf '%s: head=%s\n' "$PROG" "$HEAD"
  printf '%s: html-sha256=%s\n' "$PROG" "$HTML_SHA"
  printf '%s: load1=%s\n' "$PROG" "$LOAD1"
  printf '%s: load1-source=%s\n' "$PROG" "$LOAD1_SOURCE"
  printf '%s: cores=%s\n' "$PROG" "$CORES"
  printf '%s: cores-source=%s\n' "$PROG" "$CORES_SOURCE"
  printf '%s: mem-available-mib=%s\n' "$PROG" "$MEM_START"
  printf '%s: load-max=%s\n' "$PROG" "${LOAD_MAX:-unset}"
  printf '%s: load-max-source=%s\n' "$PROG" "$LOAD_MAX_SOURCE"
  printf '%s: attempts=%s\n' "$PROG" "$ATTEMPTS"
  printf '%s: lock=%s\n' "$PROG" "$LOCK"
  printf '%s: min-mib=%s\n' "$PROG" "$MIN_MIB"
  printf '%s: guard-timeout=%ss\n' "$PROG" "$TIMEOUT_S"
  printf '%s: guard=%s\n' "$PROG" "$GUARD"
  printf '%s: started=%s\n' "$PROG" "$STARTED_AT"
  printf '%s: artifacts=%s\n' "$PROG" "${RUN_DIR:-not-created}"
}

write_summary_file() {
  local dest=$1 rec
  {
    print_evidence_header
    printf '%s: ended=%s\n' "$PROG" "$ENDED_AT"
    printf '%s: duration=%ss\n' "$PROG" "$TOTAL_S"
    printf '%s: attempts-run=%s\n' "$PROG" "$ATTEMPTS_RUN"
    if (( ${#ATTEMPT_RECORDS[@]} > 0 )); then
      for rec in "${ATTEMPT_RECORDS[@]}"; do printf '%s\n' "$rec"; done
    fi
    if [[ -n $SUMMARY_REASON ]]; then printf '%s: reason=%s\n' "$PROG" "$SUMMARY_REASON"; fi
    printf '%s: result=%s\n' "$PROG" "$RESULT"
    printf '%s: exit=%s\n' "$PROG" "$FINAL_EXIT"
  } > "$dest"
}

write_summaries() {
  if [[ -n $RUN_DIR ]]; then
    if write_summary_file "$RUN_DIR/summary.txt"; then
      SUMMARY_PATH="$RUN_DIR/summary.txt"
    else
      warn "WARN — could not write $RUN_DIR/summary.txt"
    fi
  fi
  if [[ -n $SUMMARY ]]; then
    if write_summary_file "$SUMMARY"; then
      SUMMARY_PATH=$SUMMARY
    else
      warn "WARN — could not write summary $SUMMARY"
    fi
  fi
}

# --- evidence header at start ----------------------------------------------------------------
START_EPOCH=$(date +%s)
STARTED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
read_load
read_cores
read_head
read_html_sha
MEM_START=$(mem_available_mib)

# --- load guard ------------------------------------------------------------------------------
SKIP_BY_LOAD=0
if [[ -n $LOAD_MAX ]]; then
  if [[ $LOAD1 != unknown ]]; then
    if (( $(normalize_micro "$LOAD1") > $(normalize_micro "$LOAD_MAX") )); then
      SKIP_BY_LOAD=1
    fi
  else
    warn "WARN — cannot read load1; load guard skipped (load-max=$LOAD_MAX)"
  fi
fi

if (( SKIP_BY_LOAD )); then
  print_evidence_header >&2
  END_EPOCH=$(date +%s)
  ENDED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  TOTAL_S=$(( END_EPOCH - START_EPOCH ))
  (( TOTAL_S < 0 )) && TOTAL_S=0
  RESULT=SKIP
  SUMMARY_REASON=load-guard
  FINAL_EXIT=3
  ATTEMPTS_RUN=0
  write_summaries
  printf '%s: SKIP — host load %s on %s cores exceeds %s\n' "$PROG" "$LOAD1" "$CORES" "$LOAD_MAX" >&2
  exit 3
fi

# --- run -------------------------------------------------------------------------------------
mkdir -p -- "$ARTIFACTS" 2>/dev/null || die "cannot create artifacts directory: $ARTIFACTS"
RUN_STAMP=$(date -u +%Y%m%dT%H%M%SZ)
RUN_DIR="$ARTIFACTS/${LABEL_SAFE}-${RUN_STAMP}-$$"
mkdir -- "$RUN_DIR" 2>/dev/null || die "cannot create run directory: $RUN_DIR"

trap 'GOT_SIGNAL=130' INT
trap 'GOT_SIGNAL=143' TERM

print_evidence_header >&2

for (( attempt = 1; attempt <= ATTEMPTS; attempt++ )); do
  ATTEMPT_START_EPOCH=$(date +%s)
  ATTEMPT_STARTED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  read_load
  read_cores
  ATTEMPT_MEM=$(mem_available_mib)

  attempt_dir="$RUN_DIR/attempt-$attempt"
  mkdir -- "$attempt_dir" 2>/dev/null || die "cannot create attempt directory: $attempt_dir"
  attempt_log="$attempt_dir/attempt.log"
  gate_root="$attempt_dir/artifacts"
  destructive_out="$gate_root/destructive"
  shot_root="$gate_root/shots"
  start_file="$attempt_dir/started"
  LAST_ATTEMPT_LOG=$attempt_log

  {
    print_evidence_header
    printf '%s: attempt=%s/%s\n' "$PROG" "$attempt" "$ATTEMPTS"
    printf '%s: attempt-started=%s\n' "$PROG" "$ATTEMPT_STARTED_AT"
    printf '%s: console-gate-root=%s\n' "$PROG" "$gate_root"
    printf '%s: destructive-out=%s\n' "$PROG" "$destructive_out"
    printf '%s: console-shot-root=%s\n' "$PROG" "$shot_root"
  } >> "$attempt_log"

  printf '%s: attempt %s/%s starting — label=%s load1=%s cores=%s mem-available-mib=%s lock=%s console-gate-root=%s\n' \
    "$PROG" "$attempt" "$ATTEMPTS" "$LABEL" "$LOAD1" "$CORES" "$ATTEMPT_MEM" "$LOCK" "$gate_root" >&2

  # The guard owns the lock, the memory wait and the process group. The shim records when the
  # command actually starts (after the lock and memory wait) so wait vs run time is attributable;
  # it then execs the caller's command with its argv unchanged.
  (
    cd -- "$ROOT" || exit 2
    export CONSOLE_GATE_ROOT="$gate_root"
    export DESTRUCTIVE_OUT="$destructive_out"
    export CONSOLE_SHOT_ROOT="$shot_root"
    export GATE_CERTIFY_RUN_DIR="$RUN_DIR"
    export GATE_CERTIFY_ATTEMPT="$attempt"
    export GATE_CERTIFY_START_FILE="$start_file"
    export GATE_CERTIFY_START_LOAD_FALLBACK="$LOAD1"
    exec "$GUARD" --lock "$LOCK" --min-mib "$MIN_MIB" --timeout "$TIMEOUT_S" -- \
      bash -c 'if [[ -n ${GATE_CERTIFY_START_FILE:-} ]]; then { date +%s; l=${GATE_CERTIFY_LOAD1:-}; if [[ -z $l && -r /proc/loadavg ]]; then read -r l _ < /proc/loadavg; fi; printf "%s\n" "${l:-${GATE_CERTIFY_START_LOAD_FALLBACK:-unknown}}"; } > "$GATE_CERTIFY_START_FILE" 2>/dev/null || :; fi; exec "$@"' _ "$@"
  ) 2>&1 | tee -a "$attempt_log"
  rc=${PIPESTATUS[0]}
  if (( GOT_SIGNAL != 0 )); then rc=$GOT_SIGNAL; fi

  attempt_end=$(date +%s)
  attempt_ended_at=$(date -u -d "@$attempt_end" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u +%Y-%m-%dT%H:%M:%SZ)
  started_epoch=
  started_load=
  if [[ -s $start_file ]]; then
    { IFS= read -r started_epoch; IFS= read -r started_load || true; } < "$start_file"
  fi
  if [[ ! ${started_epoch:-} =~ ^[0-9]+$ ]]; then started_epoch=; fi
  if [[ -n $started_epoch ]]; then
    wait_s=$(( started_epoch - ATTEMPT_START_EPOCH ))
    (( wait_s < 0 )) && wait_s=0
    run_s=$(( attempt_end - started_epoch ))
    (( run_s < 0 )) && run_s=0
    run_field="${run_s}s"
  else
    wait_s=$(( attempt_end - ATTEMPT_START_EPOCH ))
    (( wait_s < 0 )) && wait_s=0
    run_field=na
  fi
  duration_s=$(( attempt_end - ATTEMPT_START_EPOCH ))
  (( duration_s < 0 )) && duration_s=0
  [[ ${started_load:-} =~ ^[0-9]+([.][0-9]+)?$ ]] || started_load=$LOAD1

  ATTEMPTS_RUN=$attempt
  rec=$(printf '%s: attempt %s exit=%s wait=%ss run=%s duration=%ss load1-at-start=%s ended=%s console-gate-root=%s log=%s' \
    "$PROG" "$attempt" "$rc" "$wait_s" "$run_field" "$duration_s" "$started_load" "$attempt_ended_at" "$gate_root" "$attempt_log")
  ATTEMPT_RECORDS+=("$rec")
  printf '%s\n' "$rec" >&2
  printf '%s\n' "$rec" >> "$attempt_log"

  if (( GOT_SIGNAL != 0 )); then
    RESULT=FAIL
    SUMMARY_REASON=signal
    FINAL_EXIT=$rc
    break
  elif (( rc == 0 )); then
    RESULT=PASS
    SUMMARY_REASON=ok
    FINAL_EXIT=0
    break
  elif (( rc == 3 )); then
    RESULT=SKIP
    SUMMARY_REASON=command-exit-3
    FINAL_EXIT=3
    break
  elif (( attempt < ATTEMPTS )); then
    printf '%s: attempt %s/%s failed with exit=%s; retrying with a fresh artifact directory\n' \
      "$PROG" "$attempt" "$ATTEMPTS" "$rc" >&2
    continue
  else
    RESULT=FAIL
    SUMMARY_REASON=attempts-exhausted
    FINAL_EXIT=$rc
    break
  fi
done

if [[ -z $RESULT ]]; then
  RESULT=FAIL
  SUMMARY_REASON=attempts-exhausted
  FINAL_EXIT=${rc:-1}
fi

END_EPOCH=$(date +%s)
ENDED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
TOTAL_S=$(( END_EPOCH - START_EPOCH ))
(( TOTAL_S < 0 )) && TOTAL_S=0
write_summaries

case $RESULT in
  PASS)
    printf '%s: PASS — label=%s root=%s exit=0 attempts=%s/%s duration=%ss load1=%s cores=%s log=%s\n' \
      "$PROG" "$LABEL" "$ROOT" "$ATTEMPTS_RUN" "$ATTEMPTS" "$TOTAL_S" "$LOAD1" "$CORES" "$LAST_ATTEMPT_LOG" >&2
    ;;
  SKIP)
    printf '%s: SKIP — command exited 3 on attempt %s/%s; not retried (label=%s root=%s; log=%s)\n' \
      "$PROG" "$ATTEMPTS_RUN" "$ATTEMPTS" "$LABEL" "$ROOT" "$LAST_ATTEMPT_LOG" >&2
    ;;
  FAIL)
    printf '%s: FAIL — label=%s root=%s exit=%s attempts=%s/%s duration=%ss load1=%s cores=%s reason=%s log=%s\n' \
      "$PROG" "$LABEL" "$ROOT" "$FINAL_EXIT" "$ATTEMPTS_RUN" "$ATTEMPTS" "$TOTAL_S" "$LOAD1" "$CORES" "$SUMMARY_REASON" "$LAST_ATTEMPT_LOG" >&2
    ;;
esac

exit "$FINAL_EXIT"
