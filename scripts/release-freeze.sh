#!/usr/bin/env bash
# Enforce the release merge freeze: one checked lock that merge lanes and merge scripts honor.
#
# WHY THIS EXISTS. The 2.0.48/2.0.49 retrospective (round18/release-retrospective.md, causes C1/C2)
# found the freeze was only a notice: eight merges moved main during the 2.0.49 freeze wait, and for
# 2.0.48 a merge 19 minutes after the tag made main != tag(peeled), which the finalizer refuses. This
# script turns the notice into a lock with a guard:
#
#   scripts/release-freeze.sh begin <sha> <version> [--reason TEXT]
#   scripts/release-freeze.sh status [--json]
#   scripts/release-freeze.sh guard [--quiet]
#   scripts/release-freeze.sh end [--sha SHA] [--force]
#
# guard exits 75 (EX_TEMPFAIL) while frozen and 0 otherwise; it fails closed on an unreadable or
# foreign lock. The lock lives in the main worktree's .superpowers/sdd/ (gitignored, shared by every
# worktree of the checkout), so every lane sees the same freeze:
#
#   RELEASE_FREEZE_ROOT        override the .superpowers/sdd directory
#   RELEASE_FREEZE_LOCK        override the lock path
#   RELEASE_FINALIZE_LOCK      the publication lock begin/end refuse to cross
#                              (default: any <sdd>/*/finalize-publish.lock)
#   RELEASE_FREEZE_STALE_AFTER seconds before status reports a freeze as stale (default 21600 = 6 h)
#   RELEASE_FREEZE_OWNER       owner recorded in the lock (default: $USER)
#
# A stale freeze is reported, never auto-cleared: only an explicit `end` lifts the freeze.
#
# Run: bash scripts/test-release-freeze.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

refuse() { printf 'release-freeze: %s\n' "$*" >&2; exit 1; }

usage() {
  cat <<'EOF'
Usage: release-freeze.sh <command> [options]

  begin <sha> <version> [--reason TEXT]  declare the merge freeze (sha: full 40-hex commit)
  status [--json]                       report frozen sha, version, age, staleness
  guard [--quiet]                       exit 75 while frozen; 0 when a merge is allowed
  end [--sha SHA] [--force]              lift the freeze (Lead action, after the pointer CAS)

Environment: RELEASE_FREEZE_ROOT, RELEASE_FREEZE_LOCK, RELEASE_FINALIZE_LOCK,
RELEASE_FREEZE_STALE_AFTER, RELEASE_FREEZE_OWNER (see the header of this script).
EOF
}

json_escape() {
  local s=$1
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  s=${s//$'\n'/\\n}
  s=${s//$'\r'/\\r}
  s=${s//$'\t'/\\t}
  printf '%s' "$s"
}

control_strip() { tr -d '[:cntrl:]' <<<"$1"; }

# The freeze is shared by every worktree: default to the main worktree's .superpowers/sdd, not the
# calling worktree's (a linked worktree usually has no .superpowers at all).
resolve_sdd() {
  local common main_root
  if common=$(git -C "$REPO_ROOT" rev-parse --git-common-dir 2>/dev/null) && [[ -n $common ]]; then
    [[ $common = /* ]] || common="$REPO_ROOT/$common"
    main_root="$(cd "$common/.." && pwd)"
    printf '%s' "$main_root/.superpowers/sdd"
  else
    printf '%s' "$REPO_ROOT/.superpowers/sdd"
  fi
}

SDD="${RELEASE_FREEZE_ROOT:-$(resolve_sdd)}"
LOCK="${RELEASE_FREEZE_LOCK:-$SDD/release-freeze.json}"
STALE_AFTER="${RELEASE_FREEZE_STALE_AFTER:-21600}"
[[ $STALE_AFTER =~ ^[0-9]+$ ]] || refuse "RELEASE_FREEZE_STALE_AFTER must be a non-negative integer"

# Every publication lock that could be live. begin must not freeze over one; end must not lift the
# freeze under one (that is exactly the window where a merge would invalidate the authority tuple).
finalize_locks() {
  local c
  local -a candidates=()
  if [[ -n ${RELEASE_FINALIZE_LOCK:-} ]]; then
    candidates=("$RELEASE_FINALIZE_LOCK")
  else
    while IFS= read -r c; do candidates+=("$c"); done < <(compgen -G "$SDD/*/finalize-publish.lock" || true)
    while IFS= read -r c; do candidates+=("$c"); done < <(compgen -G "$SDD/finalize-publish.lock" || true)
  fi
  for c in "${candidates[@]}"; do
    [[ -e $c || -L $c ]] && printf '%s\n' "$c"
  done
}

first_finalize_lock() {
  local c
  while IFS= read -r c; do
    printf '%s' "$c"
    return 0
  done < <(finalize_locks)
  return 1
}

lock_str() { # file key
  sed -n "s/^  \"$2\": \"//p" "$1" | sed 's/\".\{0,1\}$//' | head -n1
}

lock_num() { # file key
  sed -n "s/^  \"$2\": \([0-9]*\),\{0,1\}$/\1/p" "$1" | head -n1
}

lock_valid() { # file
  local f=$1 sha ver epoch
  [[ -f $f && ! -L $f ]] || return 1
  [[ $(lock_str "$f" state) == frozen ]] || return 1
  sha=$(lock_str "$f" sha)
  [[ $sha =~ ^[0-9a-f]{40}$ ]] || return 1
  ver=$(lock_str "$f" version)
  [[ $ver =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]] || return 1
  epoch=$(lock_num "$f" started_epoch)
  [[ $epoch =~ ^[0-9]+$ ]] || return 1
}

human_age() {
  local s=$1 m h d
  if ((s < 60)); then printf '%ds' "$s"; return 0; fi
  m=$((s / 60)); s=$((s % 60))
  if ((m < 60)); then printf '%dm %ds' "$m" "$s"; return 0; fi
  h=$((m / 60)); m=$((m % 60))
  if ((h < 24)); then printf '%dh %dm' "$h" "$m"; return 0; fi
  d=$((h / 24)); h=$((h % 24))
  printf '%dd %dh' "$d" "$h"
}

cmd_begin() {
  local sha='' version='' reason='' positional=0
  while (($#)); do
    case $1 in
      --reason)
        (($# >= 2)) || refuse "begin: --reason needs a value"
        reason=$2; shift 2 ;;
      --reason=*) reason=${1#--reason=}; shift ;;
      -*) refuse "begin: unknown option $1" ;;
      *)
        if ((positional == 0)); then sha=$1
        elif ((positional == 1)); then version=$1
        else refuse "begin: unexpected argument $1"
        fi
        positional=$((positional + 1)); shift ;;
    esac
  done
  [[ -n $sha && -n $version ]] || refuse "usage: release-freeze.sh begin <sha> <version> [--reason TEXT]"

  sha=${sha,,}
  [[ $sha =~ ^[0-9a-f]{40}$ ]] || refuse "begin: sha must be a full 40-hex commit sha (got '$sha')"
  version=${version#v}
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]] ||
    refuse "begin: version must look like 2.0.49 (got '$version')"

  [[ -L $LOCK ]] && refuse "begin: $LOCK is a symlink; refusing to freeze through it"
  if [[ -e $LOCK ]]; then
    refuse "begin: already frozen at $LOCK ($(lock_str "$LOCK" version) $(lock_str "$LOCK" sha)); run 'end' first"
  fi
  local fl
  if fl=$(first_finalize_lock); then
    refuse "begin: publication lock present at $fl; finish or recover the finalize before freezing"
  fi

  local dir started_at started_epoch owner
  dir=$(dirname "$LOCK")
  mkdir -p "$dir"
  [[ -d $dir && ! -L $dir ]] || refuse "begin: lock directory $dir is not a real directory"
  started_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  started_epoch=$(date +%s)
  owner=$(control_strip "${RELEASE_FREEZE_OWNER:-${USER:-unknown}}")
  reason=$(control_strip "$reason")
  (( ${#reason} <= 200 )) || reason=${reason:0:200}

  local json tmp
  json=$(printf '{\n  "schema": 1,\n  "state": "frozen",\n  "sha": "%s",\n  "version": "%s",\n  "started_at": "%s",\n  "started_epoch": %s,\n  "owner": "%s",\n  "reason": "%s"\n}\n' \
    "$sha" "$version" "$started_at" "$started_epoch" "$(json_escape "$owner")" "$(json_escape "$reason")")
  tmp=$(mktemp "$dir/.release-freeze.XXXXXX") || refuse "begin: cannot create a temporary file in $dir"
  printf '%s' "$json" >"$tmp"
  # A hard link is an atomic create-if-absent: two racing `begin`s cannot both win.
  if ! ln "$tmp" "$LOCK" 2>/dev/null; then
    rm -f "$tmp"
    refuse "begin: $LOCK appeared while writing; another freeze won"
  fi
  rm -f "$tmp"
  printf 'release-freeze: FROZEN %s at %s (%s)\n' "$version" "$sha" "$LOCK"
  printf 'release-freeze: merge lanes must run: scripts/release-freeze.sh guard\n'
}

cmd_status() {
  local json=0 arg
  for arg in "$@"; do
    case $arg in
      --json) json=1 ;;
      *) refuse "status: unknown argument $arg" ;;
    esac
  done
  local fl fl_json=false
  fl=$(first_finalize_lock || true)
  [[ -n $fl ]] && fl_json=true

  if [[ ! -e $LOCK && ! -L $LOCK ]]; then
    if ((json)); then
      printf '{"frozen":false,"valid":true,"finalize_lock":%s,"lock":"%s"}\n' "$fl_json" "$(json_escape "$LOCK")"
    else
      printf 'release-freeze: not frozen (%s)\n' "$LOCK"
      [[ -n $fl ]] && printf 'release-freeze: NOTE publication lock present: %s\n' "$fl"
    fi
    return 0
  fi

  if ! lock_valid "$LOCK"; then
    if ((json)); then
      printf '{"frozen":null,"valid":false,"finalize_lock":%s,"lock":"%s"}\n' "$fl_json" "$(json_escape "$LOCK")"
    fi
    printf 'release-freeze: INVALID lock at %s; inspect it manually (guard fails closed)\n' "$LOCK" >&2
    return 1
  fi

  local sha version epoch now age stale stale_json=false owner started_at
  sha=$(lock_str "$LOCK" sha)
  version=$(lock_str "$LOCK" version)
  epoch=$(lock_num "$LOCK" started_epoch)
  started_at=$(lock_str "$LOCK" started_at)
  owner=$(lock_str "$LOCK" owner)
  now=$(date +%s)
  age=$((now - epoch))
  ((age < 0)) && age=0
  ((age >= STALE_AFTER)) && stale=true || stale=false
  ((age >= STALE_AFTER)) && stale_json=true

  if ((json)); then
    printf '{"frozen":true,"valid":true,"sha":"%s","version":"%s","started_at":"%s","age_seconds":%d,"stale":%s,"owner":"%s","finalize_lock":%s,"lock":"%s"}\n' \
      "$sha" "$version" "$started_at" "$age" "$stale_json" "$(json_escape "$owner")" "$fl_json" "$(json_escape "$LOCK")"
    return 0
  fi

  printf 'release-freeze: FROZEN %s at %s\n' "$version" "$sha"
  printf '  started: %s (age %s)\n' "$started_at" "$(human_age "$age")"
  printf '  stale: %s (threshold %ss; stale is reported, never auto-cleared)\n' "$stale" "$STALE_AFTER"
  printf '  owner: %s\n' "$owner"
  printf '  lock: %s\n' "$LOCK"
  [[ -n $fl ]] && printf '  publication lock: %s\n' "$fl"
  return 0
}

cmd_guard() {
  local quiet=0 arg
  for arg in "$@"; do
    case $arg in
      --quiet) quiet=1 ;;
      *) refuse "guard: unknown argument $arg" ;;
    esac
  done

  if [[ ! -e $LOCK && ! -L $LOCK ]]; then
    ((quiet)) || printf 'release-freeze: not frozen; merge allowed\n'
    return 0
  fi
  if ! lock_valid "$LOCK"; then
    printf 'release-freeze: BLOCKED: invalid lock at %s (fail closed; Lead must inspect)\n' "$LOCK" >&2
    exit 75
  fi
  local sha version epoch now age
  sha=$(lock_str "$LOCK" sha)
  version=$(lock_str "$LOCK" version)
  epoch=$(lock_num "$LOCK" started_epoch)
  now=$(date +%s)
  age=$((now - epoch))
  ((age < 0)) && age=0
  printf 'release-freeze: BLOCKED: merge freeze %s at %s (age %s). No merge or push to main until the Lead runs: scripts/release-freeze.sh end\n' \
    "$version" "$sha" "$(human_age "$age")" >&2
  exit 75
}

cmd_end() {
  local expect_sha='' force=0
  while (($#)); do
    case $1 in
      --sha)
        (($# >= 2)) || refuse "end: --sha needs a value"
        expect_sha=${2,,}; shift 2 ;;
      --sha=*) expect_sha=${1#--sha=}; expect_sha=${expect_sha,,}; shift ;;
      --force) force=1; shift ;;
      *) refuse "end: unknown argument $1" ;;
    esac
  done

  if [[ ! -e $LOCK && ! -L $LOCK ]]; then
    printf 'release-freeze: not frozen (%s); nothing to end\n' "$LOCK"
    return 0
  fi
  [[ -L $LOCK ]] && refuse "end: $LOCK is a symlink; refusing to follow it (inspect manually)"
  [[ -f $LOCK ]] || refuse "end: $LOCK is not a regular file; inspect manually"

  local sha='' version=''
  if lock_valid "$LOCK"; then
    sha=$(lock_str "$LOCK" sha)
    version=$(lock_str "$LOCK" version)
  fi
  if [[ -n $expect_sha ]]; then
    [[ -n $sha ]] || refuse "end: lock is unreadable; cannot verify --sha (inspect manually)"
    [[ $expect_sha == "$sha" ]] || refuse "end: --sha $expect_sha does not match the frozen sha $sha"
  fi

  local fl
  if fl=$(first_finalize_lock); then
    if ((force)); then
      printf 'release-freeze: WARNING ending the freeze while a publication lock exists: %s\n' "$fl" >&2
    else
      refuse "end: publication lock present at $fl; the freeze must outlive the finalize (--force only on the Lead's explicit decision)"
    fi
  fi

  rm -f -- "$LOCK"
  printf 'release-freeze: ENDED freeze %s at %s\n' "${version:-unknown-version}" "${sha:-unknown-sha}"
}

main() {
  local cmd=${1:-}
  if (($#)); then shift; fi
  case $cmd in
    begin) cmd_begin "$@" ;;
    status) cmd_status "$@" ;;
    guard) cmd_guard "$@" ;;
    end) cmd_end "$@" ;;
    help | -h | --help | '') usage ;;
    *) refuse "unknown command '$cmd' (try --help)" ;;
  esac
}

main "$@"
