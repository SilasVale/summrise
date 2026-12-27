#!/usr/bin/env bash
# Run the local gates that would have caught the round-36 false green before a push.
#
#   bash scripts/pre-push-gates.sh [--fast] [--changed [FILE ...]] [--console] [--list] [--help]
#
# WHY THIS EXISTS. The panel chain reached main and went red twice: the local check ran
# cargo test/fmt/clippy but skipped CI's step 8 (the JS behavior tests) and the
# unmigrated `http::tests` IA assertions. Every gate below is the CI command itself,
# with `--manifest-path device/Cargo.toml` and `--offline` so a pasted line and a
# local line cannot drift apart. The old round-36 note was removed with the scratch tree on
# 2026-12-17; this script and `.github/workflows/ci.yml` are the source of truth.
# The landing gates mirror the CI landing job (check + its negative suite + phone layout) and add a
# fingerprint idempotence guard: a landing-only change must never PASS with zero gates.
# The Electron shell's optional `electron-npm` gate mirrors ci.yml's `desktop-electron` job;
# it is dropped with a named SKIP when the tree's node_modules are not installed.
# The static no-console and brand-asset gates mirror ci.yml's `device` job steps, each with its
# node:test regressions: no-console follows runtime/page/desktop/landing/workflow/packaging
# changes, brand-assets follows landing, installer, desktop and page-asset changes.
#
# Exit status is 0 only when every gate that actually ran passed. A gate that was
# skipped by --fast/--changed/optionality is reported as SKIP, never as a pass.

set -uo pipefail
cd "$(dirname "$0")/.." || exit 1

# The tools CI installs are not on every developer's PATH. Match CI's versions.
export PATH="$HOME/.cargo/bin:$PATH"
CHROME="${CHROME:-$(node scripts/chrome-path.mjs 2>/dev/null || true)}"
HTTP_TESTS_FILTER="${HTTP_TESTS_FILTER:-http::tests}"
BASE="${BASE:-origin/main}"
LOG_DIR="${PRE_PUSH_LOG_DIR:-/tmp/pre-push-gates-$(date +%Y%m%d-%H%M%S)-$$}"

JS_TESTS=(
  scripts/device-ui-a11y.test.mjs
)
# Exactly the 17 crates this gate clippy-tests: ci.yml's 19-crate clippy line minus
# summrise-shell-policy and summrise-url-policy.
CRATES=(
  summrise-core summrise-protocol summrise-record summrise-bus summrise-plugin-host
  summrise-console-page summrise-device summrise-control summrise-launch summrise-mesh summrise-release
  summrise-ui summrise-winsec summrise-winsys summrise-helper summrise-xtask summrise-ops
)
GATE_IDS=(js-syntax js-behavior no-console brand-assets fmt clippy http-tests console-npm electron-npm landing-check landing-layout landing-fingerprint)

FAST=0
CHANGED=0
CONSOLE=0
LIST=0
FAILED=0
EXPLICIT_CHANGED=()
SELECTED=()
declare -a STATUS=() DETAIL=() ROWS=()

usage() {
  cat <<'EOF'
Usage: bash scripts/pre-push-gates.sh [options]

Options:
  --fast      Skip the cargo-heavy gates (clippy, http::tests).
  --changed [FILE ...]
              Select gates from files changed vs BASE (default: origin/main, then HEAD),
              or from FILE arguments listed after --changed (no git state needed).
              landing/** selects the CI landing gates (check + its negative suite, phone layout) plus a
              fingerprint idempotence guard; scripts/**, device/device/**, the device
              crate dirs and Cargo files select their matching CI gates; Rust changes
              select fmt/clippy/both cargo filters; device/console-page/web also selects the
              optional npm test gate, and device/desktop-electron/** its typecheck + suite
              gate. The no-console gate follows runtime, page, desktop, landing, packaging,
              workflow and gate-script changes; the brand-asset gate follows landing,
              installer, desktop, page-asset and gate-script changes. A changed path in a
              gated area with no selected gate is a FAIL, never a silent PASS. docs/** has
              no CI gate and is noted.
  --console   Include the optional console suite: npm test -- --maxWorkers=1.
  --list      Print the gates and their exact commands; run nothing.
  --help      Print this help.
Environment:
  HTTP_TESTS_FILTER   cargo test filter (default: http::tests)
  BASE                base ref for --changed (default: origin/main, fallback HEAD)
  CHROME              Chromium for the step 8 tests (default: resolved by scripts/chrome-path.mjs)
  PRE_PUSH_LOG_DIR    where per-gate output is kept (default: /tmp/pre-push-gates-<ts>-<pid>)

A cargo filter that matches zero tests is a FAIL, not a green: rename the filter
with the environment variables above when the suite is renamed or migrated.
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --fast) FAST=1 ;;
    --changed) CHANGED=1 ;;
    --console) CONSOLE=1 ;;
    --list) LIST=1 ;;
    -h|--help) usage; exit 0 ;;
    --*) printf 'error: unknown option: %s\n\n' "$1" >&2; usage >&2; exit 2 ;;
    *) EXPLICIT_CHANGED+=("$1") ;;
  esac
  shift
done

export CHROME

# The a11y test resolves its browser by the name `google-chrome` on PATH (it does not
# read CHROME). On this host that name is a broken stub, while the pinned ms-playwright
# Chromium works; shim the name to the same binary the other gates use. This changes
# the environment, never the CI command, and is announced so it cannot be mistaken.
if ! google-chrome --version 2>/dev/null | grep -Eq 'Chrome|Chromium' && [ -x "$CHROME" ]; then
  CHROME_SHIM="$(mktemp -d /tmp/pre-push-chrome.XXXXXX)" || exit 1
  ln -sf "$CHROME" "$CHROME_SHIM/google-chrome"
  export PATH="$CHROME_SHIM:$PATH"
  printf 'note: google-chrome on PATH is unusable; shimming it to %s\n' "$CHROME"
fi

cmd_for() {
  case "$1" in
    js-syntax)
      printf 'for f in %s; do node --check "$f" || exit 1; done && ! grep -rnE "chromium-[0-9]+" scripts landing --include="*.mjs" --include="*.sh"' "${JS_TESTS[*]}"
      ;;
    js-behavior)
      printf 'CHROME=%q node --test %s' "$CHROME" "${JS_TESTS[*]}"
      ;;
    no-console)
      printf 'node scripts/check-no-console.mjs && node --test scripts/check-no-console.test.mjs'
      ;;
    brand-assets)
      printf 'node scripts/check-brand-assets.mjs && node --test scripts/check-brand-assets.test.mjs'
      ;;
    fmt)
      printf 'cargo fmt --manifest-path device/Cargo.toml --all -- --check'
      ;;
    clippy)
      # One -p per crate, exactly as ci.yml names them.
      local out='cargo clippy --offline --manifest-path device/Cargo.toml'
      local crate
      for crate in "${CRATES[@]}"; do out="$out -p $crate"; done
      printf '%s --all-targets -- -D warnings' "$out"
      ;;
    http-tests)
      printf 'cargo test --offline --manifest-path device/Cargo.toml -p summrise-device %q' "$HTTP_TESTS_FILTER"
      ;;
    console-npm)
      printf 'cd device/console-page/web && npm test -- --maxWorkers=1'
      ;;
    electron-npm)
      printf 'cd device/desktop-electron && npm run typecheck && npm test'
      ;;
    landing-check)
      printf 'node landing/check.mjs && node --test landing/check.test.mjs'
      ;;
    landing-layout)
      printf 'node scripts/layout-gate.mjs landing/public 390 768 1280'
      ;;
    landing-fingerprint)
      # Two consecutive runs must print the same line and rename 0 files; a gate that
      # mutates the tree (or renames on the second run) is a failure, not a green.
      printf '%s' 'f1="$(node landing/fingerprint.mjs)"; printf "%s\n" "$f1"; f2="$(node landing/fingerprint.mjs)"; printf "%s\n" "$f2"; [ "$f1" = "$f2" ] && printf "%s\n" "$f2" | grep -q ", 0 renamed"'
      ;;
  esac
}

desc_for() {
  case "$1" in
    js-syntax) printf 'node --check on the CI gate scripts + chromium-rev literal guard' ;;
    js-behavior) printf 'CI: the extended device UI a11y gate' ;;
    no-console) printf 'CI device job: no retired console/sign-in signals + regressions' ;;
    brand-assets) printf 'CI device job: one light brand mark, asset hashes/references + regressions' ;;
    fmt) printf 'CI step: device workspace formats' ;;
    clippy) printf 'CI step: 15-crate clippy -D warnings (offline)' ;;
    http-tests) printf 'cargo test filter: %s' "$HTTP_TESTS_FILTER" ;;
    console-npm) printf 'optional console suite (npm test, single worker)' ;;
    electron-npm) printf 'CI desktop-electron job: shell typecheck + suite' ;;
    landing-check) printf 'CI landing job: page, i18n, contrast, social card + negative suite' ;;
    landing-layout) printf 'CI landing job: no sideways scroll at 390/768/1280' ;;
    landing-fingerprint) printf 'local guard: fingerprint idempotent, 0 renamed twice' ;;
  esac
}

is_selected() {
  local want="$1" id
  for id in "${SELECTED[@]}"; do [ "$id" = "$want" ] && return 0; done
  return 1
}

add() { SELECTED+=("$1"); }
drop() {
  local want="$1" keep=() id
  for id in "${SELECTED[@]}"; do [ "$id" = "$want" ] || keep+=("$id"); done
  SELECTED=("${keep[@]}")
}

if [ "$CHANGED" -eq 1 ]; then
  if [ "${#EXPLICIT_CHANGED[@]}" -gt 0 ]; then
    changed="$(printf '%s\n' "${EXPLICIT_CHANGED[@]}" | sort -u)"
    printf 'changed files (explicit): %s\n' "$(printf '%s\n' "$changed" | grep -c . || true)"
  else
    base="$BASE"
    if ! git rev-parse --verify --quiet "$base^{commit}" >/dev/null; then
      base=HEAD
      printf 'note: %s is absent; falling back to HEAD\n' "$BASE"
    fi
    changed="$(
      {
        git diff --name-only "$base"...HEAD 2>/dev/null
        git diff --name-only HEAD 2>/dev/null
        git diff --cached --name-only 2>/dev/null
        git ls-files --others --exclude-standard 2>/dev/null
      } | sort -u
    )"
    printf 'changed files vs %s: %s\n' "$base" "$(printf '%s\n' "$changed" | grep -c . || true)"
  fi
  if [ -n "$changed" ]; then
    printf '%s\n' "$changed" | sed -n '1,40s/^/  /'

    # Changed path -> gates. Every gated area below selects at least one gate.
    # scripts/ and device panel/page sources run node --check + CI step 8.
    printf '%s\n' "$changed" | grep -qE '^scripts/|^device/device/src/' && { add js-syntax; add js-behavior; }
    # landing/** runs the CI landing job (check + phone layout) and the local
    # fingerprint idempotence guard; this was the false-green gap (review finding 1).
    printf '%s\n' "$changed" | grep -qE '^landing/' && { add landing-check; add landing-layout; add landing-fingerprint; }
    # The static no-console gate covers every surface it scans (runtime, page, desktop,
    # landing, workflows, packaging, the cargo workspace manifest) and its own script/tests.
    if printf '%s\n' "$changed" | grep -qE '^device/(device|control|launch)/src/|^device/console-page/|^device/desktop-electron/|^landing/|^packaging/|^\.github/workflows/|^device/Cargo\.toml$|^scripts/check-no-console'; then
      add no-console
    fi
    # The brand-asset gate covers the shipped icon/favicon/OG trees and the fingerprint flow.
    if printf '%s\n' "$changed" | grep -qE '^landing/|^device/desktop-electron/|^device/installer/|^device/console-page/assets/|^device/console-page/web/src/logo\.svg$|^scripts/check-brand-assets'; then
      add brand-assets
    fi
    # Rust sources, device/workspace manifests and the toolchain file.
    printf '%s\n' "$changed" | grep -qE '^device/.*\.rs$|^device/Cargo\.(toml|lock)$|^Cargo\.(toml|lock)$|^rust-toolchain\.toml$' && {
      add fmt; add clippy; add http-tests
    }
    # The release-CI device crates: their JS/TS surfaces get the JS gates, their
    # Rust/Cargo files are covered by the rule above.
    printf '%s\n' "$changed" | grep -qE '^device/(bus|record|launch|helper|installer)/.*\.(js|jsx|ts|tsx|mjs)$' && { add js-syntax; add js-behavior; }
    if printf '%s\n' "$changed" | grep -qE '^device/console-page/web/'; then
      add console-npm   # optional: dropped below when vitest is absent
    fi
    # The Electron shell's tree maps to its CI job: typecheck + suite (`npm test`'s
    # pretest builds the JS twins). Optional like console-npm: dropped below when its
    # node_modules are absent, so a clean checkout reports a named SKIP, not a red.
    if printf '%s\n' "$changed" | grep -qE '^device/desktop-electron/'; then
      add electron-npm
    fi

    # FAIL CLOSED: a changed path in a gated area with NO selected gate is the
    # landing-only false green this script exists to prevent. This runs before
    # --fast/optionality drops, so a declared SKIP is never mistaken for a gap.
    ungated=()
    while IFS= read -r f; do
      [ -n "$f" ] || continue
      case "$f" in
        landing/*)
          is_selected landing-check || is_selected landing-layout || is_selected landing-fingerprint || ungated+=("$f") ;;
        scripts/*|device/device/src/*)
          is_selected js-syntax || is_selected js-behavior || is_selected console-npm || is_selected no-console || is_selected brand-assets || ungated+=("$f") ;;
        device/bus/*|device/record/*|device/launch/*|device/helper/*|device/installer/*)
          is_selected fmt || is_selected clippy || is_selected http-tests || is_selected js-syntax || is_selected js-behavior || is_selected brand-assets || ungated+=("$f") ;;
        device/desktop-electron/*)
          is_selected electron-npm || is_selected brand-assets || is_selected no-console || ungated+=("$f") ;;
        Cargo.toml|Cargo.lock|rust-toolchain.toml)
          is_selected fmt || is_selected clippy || is_selected http-tests || ungated+=("$f") ;;
        docs/*)
          printf '  note: %s (docs: no CI gate exists, not a false green)\n' "$f" ;;
      esac
    done <<<"$changed"
    if [ "${#ungated[@]}" -gt 0 ]; then
      printf 'error: changed path(s) in a gated area with no selected gate:\n' >&2
      printf '  %s\n' "${ungated[@]}" >&2
      printf 'RESULT: FAIL — add a gate mapping for the area above before pushing.\n' >&2
      exit 1
    fi
  fi
else
  SELECTED=("${GATE_IDS[@]}")
  drop console-npm
  drop electron-npm
fi

if [ "$FAST" -eq 1 ]; then
  drop clippy
  drop http-tests
fi
if [ "$CONSOLE" -eq 1 ]; then
  is_selected console-npm || add console-npm
fi
if [ ! -x device/console-page/web/node_modules/.bin/vitest ]; then drop console-npm; fi
if [ ! -x device/desktop-electron/node_modules/.bin/tsc ]; then drop electron-npm; fi

if [ "$LIST" -eq 1 ]; then
  printf '%-14s %-22s %s\n' 'GATE' 'MODE' 'COMMAND'
  printf '%-14s %-22s %s\n' '----' '----' '-------'
  for id in "${GATE_IDS[@]}"; do
    if is_selected "$id"; then mode=selected; else mode=not-selected; fi
    case "$id" in console-npm|electron-npm) mode="${mode},optional" ;; esac
    printf '%-14s %-22s %s\n' "$id" "$mode" "$(cmd_for "$id")"
    printf '%-14s %-22s %s\n' '' '' "  # $(desc_for "$id")"
  done
  printf '\nFilters: HTTP_TESTS_FILTER=%s BASE=%s CHROME=%s\n' \
    "$HTTP_TESTS_FILTER" "$BASE" "$CHROME"
  exit 0
fi

mkdir -p "$LOG_DIR" || exit 1

run_gate() {
  local id="$1" cmd log start end passed st detail
  cmd="$(cmd_for "$id")"
  detail=''

  if ! is_selected "$id"; then
    if [ "$id" = console-npm ] && [ ! -x device/console-page/web/node_modules/.bin/vitest ]; then
      detail='skipped (no vitest; npm install in device/console-page/web)'
    elif [ "$id" = electron-npm ] && [ ! -x device/desktop-electron/node_modules/.bin/tsc ]; then
      detail='skipped (no node_modules; npm ci in device/desktop-electron)'
    elif [ "$FAST" -eq 1 ] && { [ "$id" = clippy ] || [ "$id" = http-tests ]; }; then
      detail='skipped (--fast)'
    elif [ "$id" = console-npm ]; then
      detail='optional (use --console, or change device/console-page/web with --changed)'
    elif [ "$id" = electron-npm ]; then
      detail='optional (use --changed device/desktop-electron/..., or npm ci in device/desktop-electron)'
    else
      detail='not selected (--changed)'
    fi
    ROWS+=("$id|SKIP|$detail")
    printf '  SKIP  %-13s %s\n' "$id" "$detail"
    return 0
  fi

  start=$(date +%s)
  printf '\n>>> %s: %s\n    %s\n' "$id" "$(desc_for "$id")" "$cmd"
  log="$LOG_DIR/$id.log"
  if bash -c "$cmd" >"$log" 2>&1; then
    st=PASS
  else
    st=FAIL
    FAILED=1
  fi
  end=$(date +%s)

  if [ "$st" = PASS ] && [ "$id" = http-tests ]; then
    passed="$(grep -oE 'test result: ok\. [0-9]+ passed' "$log" | awk '{s += $4} END {print s + 0}')"
    if [ "${passed:-0}" -eq 0 ]; then
      st=FAIL
      FAILED=1
      detail='filter matched 0 tests (set HTTP_TESTS_FILTER)'
    fi
  fi

  if [ "$st" = FAIL ]; then
    printf '    FAIL (%ss); last lines of %s:\n' "$((end - start))" "$log"
    tail -30 "$log" | sed 's/^/      /'
    [ -n "$detail" ] && printf '      %s\n' "$detail"
  else
    printf '    PASS (%ss)\n' "$((end - start))"
  fi
  ROWS+=("$id|$st|${detail:-$((end - start))s, $log}")
}

printf 'pre-push gates: %s\n' "$(git rev-parse --show-toplevel)"
[ "$FAST" -eq 1 ] && printf 'mode: --fast (cargo-heavy gates skipped)\n'
[ "$CHANGED" -eq 1 ] && printf 'mode: --changed\n'
for id in "${GATE_IDS[@]}"; do run_gate "$id"; done

printf '\n==================== GATE RESULTS ====================\n'
printf '%-14s %-6s %s\n' 'GATE' 'STATUS' 'DETAIL'
printf '%-14s %-6s %s\n' '----' '------' '------'
for row in "${ROWS[@]}"; do
  IFS='|' read -r id st detail <<<"$row"
  printf '%-14s %-6s %s\n' "$id" "$st" "$detail"
done
printf '\nlogs: %s\n' "$LOG_DIR"
if [ "$FAILED" -ne 0 ]; then
  printf 'RESULT: FAIL — do not push until the red gates above are fixed.\n'
  exit 1
fi
printf 'RESULT: PASS — all selected gates green.\n'
