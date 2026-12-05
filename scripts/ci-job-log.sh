#!/usr/bin/env bash
# Fetch a GitHub Actions job/run log for this repo and optionally print its failure lines.
#
#   bash scripts/ci-job-log.sh [--failures] [--job ID] 145639355591
#   bash scripts/ci-job-log.sh [--failures] --run 47508890351
#
# The token is read from the github.com line of ~/.git-credentials (or GH_CREDENTIALS)
# and is NEVER printed: no set -x, no verbose curl, no echo of the Authorization header.
# curl is forced to IPv4 and uses bounded retries/timeouts. Logs are saved under /tmp
# by default; --out redirects the saved combined log in BOTH job and run modes, and a
# failed write is a non-zero exit rather than a "saved: … ( bytes)" line.

set -uo pipefail

usage() {
  cat <<'EOF'
Usage: bash scripts/ci-job-log.sh [options] <job_id>
   or: bash scripts/ci-job-log.sh [options] --run <run_id>

Options:
  --failures        grep the meaningful failure lines from the downloaded log
  --job ID          explicit job id (also the default for a positional id)
  --run ID          fetch all logs of a workflow run (a zip, extracted under /tmp)
  --repo OWNER/REPO override repository (default: SilasVale/summrise, or $GH_REPO)
  --out PATH        override the saved combined-log path
  --help            print this help

Environment:
  GH_CREDENTIALS    alternate credentials file (default: ~/.git-credentials)
  GH_REPO           alternate repository (default: SilasVale/summrise)
  MAX_FAILURE_LINES cap printed failure lines (default: 120)
EOF
}

die() { printf 'error: %s\n' "$*" >&2; exit 2; }

KIND=job
ID=''
FAILURES=0
REPO="${GH_REPO:-SilasVale/summrise}"
CRED="${GH_CREDENTIALS:-$HOME/.git-credentials}"
OUT=''

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    -f|--failures) FAILURES=1 ;;
    --job) [ "$#" -ge 2 ] || die '--job needs an id'; KIND=job; ID="$2"; shift ;;
    --run) [ "$#" -ge 2 ] || die '--run needs an id'; KIND=run; ID="$2"; shift ;;
    --repo) [ "$#" -ge 2 ] || die '--repo needs OWNER/REPO'; REPO="$2"; shift ;;
    --out) [ "$#" -ge 2 ] || die '--out needs a path'; OUT="$2"; shift ;;
    --*) die "unknown option: $1" ;;
    *)
      [ -z "$ID" ] || die "unexpected second id: $1 (use --run for a run id)"
      ID="$1" KIND=job
      ;;
  esac
  shift
done

[ -n "$ID" ] || { usage >&2; die 'a job id or --run <run_id> is required'; }
case "$ID" in ''|*[!0-9]*) die "id must be digits, got: $ID" ;; esac
case "$REPO" in */*) ;; *) die "--repo must be OWNER/REPO" ;; esac
command -v curl >/dev/null 2>&1 || die 'curl is required'

# Extract the github.com password/PAT without ever printing it. Common percent-escapes
# in a credential URL are decoded after extraction.
token=''
if [ -r "$CRED" ]; then
  token="$(
    awk '
      /^[[:space:]]*#/ { next }
      {
        line = $0
        if (line !~ /^https?:\/\//) next
        sub(/^https?:\/\//, "", line)
        if (line !~ /@github\.com([/[:space:]]|$)/) next
        sub(/@github\.com.*$/, "", line)
        sub(/^[^:]*:/, "", line)
        print line
        exit
      }
    ' "$CRED" | sed -e 's/%40/@/g' -e 's/%3A/:/g' -e 's/%3a/:/g' \
                     -e 's/%2F/\//g' -e 's/%2f/\//g' -e 's/%25/%/g'
  )"
fi
if [ -z "$token" ]; then
  die "no github.com token in $CRED. Add a credential (git credential helper / 'gh auth login'), or set GH_CREDENTIALS to a file containing https://USER:TOKEN@github.com. The token is never printed."
fi

api="https://api.github.com/repos/$REPO/actions"
if [ "$KIND" = job ]; then
  url="$api/jobs/$ID/logs"
  dest="/tmp/summrise-ci-job-$ID.log"
else
  url="$api/runs/$ID/logs"
  dest="/tmp/summrise-ci-run-$ID.zip"
fi
[ -n "$OUT" ] || OUT="$dest"

# -4: IPv4 only. Retries are bounded (3 attempts, 90 s ceiling); timeouts are bounded too.
code="$(
  curl -4 -sS -L --retry 3 --retry-delay 2 --retry-max-time 90 \
    --connect-timeout 10 --max-time 240 \
    -H "Authorization: Bearer $token" \
    -H 'Accept: application/vnd.github+json' \
    -H 'X-GitHub-Api-Version: 2022-11-28' \
    -o "$dest" -w '%{http_code}' "$url"
)" || die 'curl failed while downloading the log (network or API unreachable)'

case "$code" in
  200) ;;
  401) die "GitHub rejected the token (HTTP 401). Refresh the credential in $CRED." ;;
  403) die "GitHub refused the request (HTTP 403): rate limit or token scope. Check with: curl -4 -sS -o /dev/null -w '%{http_code}' https://api.github.com/rate_limit -H 'Authorization: Bearer <token>'" ;;
  404) die "$KIND $ID not found (HTTP 404); check the id and repo, or whether the log expired." ;;
  *) die "unexpected HTTP $code fetching $KIND $ID" ;;
esac
[ -s "$dest" ] || die "downloaded log is empty: $dest (was the job still running?)"

# --out was previously ignored in job mode: curl wrote $dest, nothing created $OUT,
# yet the script reported its byte count and exited 0. Copy it now; --run already
# assembles $OUT from the extracted logs below.
if [ "$KIND" = job ] && [ "$OUT" != "$dest" ]; then
  cp -f "$dest" "$OUT" || die "cannot write output file: $OUT"
fi

if [ "$KIND" = run ]; then
  command -v unzip >/dev/null 2>&1 || die 'unzip is required for --run logs'
  dir="/tmp/summrise-ci-run-$ID"
  rm -rf "$dir" && mkdir -p "$dir" || die "cannot create $dir"
  unzip -o -q "$dest" -d "$dir" || die "cannot extract $dest"
  : >"$OUT"
  found=0
  for f in "$dir"/*.txt; do
    [ -f "$f" ] || continue
    found=1
    printf '\n===== %s =====\n' "$(basename "$f")" >>"$OUT"
    cat "$f" >>"$OUT"
  done
  [ "$found" -eq 1 ] || die "no .txt logs found in $dir"
  printf 'run zip: %s\nextracted: %s\n' "$dest" "$dir"
fi

# Prove the file exists and is readable before reporting success. wc's failure
# used to be swallowed (set -uo pipefail without -e), yielding a false green.
bytes="$(wc -c <"$OUT" 2>/dev/null | tr -d ' ')" || die "cannot read output file: $OUT"
[ -n "$bytes" ] && [ "$bytes" -gt 0 ] || die "output file is empty or unreadable: $OUT"
printf 'saved: %s (%s bytes)\n' "$OUT" "$bytes"

if [ "$FAILURES" -eq 1 ]; then
  # Deliberately specific: a bare FAILED would match every CSS rule and HTML dump
  # that a Rust snapshot assertion prints, burying the actual red lines.
  pattern='(##\[error\]|test [^ ]+ \.\.\. FAILED|test result: FAILED|^[0-9TZ:.-]+ (Error:|error:|failures:)|error\[E[0-9]+\]|error: test failed|panicked at|assertion failed|AssertionError|✗|not ok [0-9]|npm error|ERR![^ ]*|command not found|No such file or directory|Process completed with exit code [1-9]|The operation was canceled)'
  hits="$(grep -nEi "$pattern" "$OUT" | head -"${MAX_FAILURE_LINES:-120}" \
    | sed -E $'s/\x1B\[[0-9;]*[mK]//g' | cut -c1-240)"
  if [ -n "$hits" ]; then
    printf '%s\n' "$hits"
  else
    printf 'no obvious failure lines matched (the job can still be red for another reason)\n'
  fi
fi
