#!/usr/bin/env bash
# The local gate: the single-line cargo steps and the `./scripts/*` shell steps (plus
# `node scripts/check-architecture.mjs`) ci.yml's `device` job runs, read out of that file instead of
# copied beside it. Multi-line `run: |` blocks are not replayed.
#
#   scripts/check.sh              # the portable steps it can replay, from the repository root
#   scripts/check.sh --fast       # skip the cargo test run and the smokes; the other gates still run
#   scripts/check.sh --windows    # also cross-compile the Windows target (needs cargo-xwin)
#
# It is the *portable* half. The Windows lifecycle suite only runs on Windows, in CI's
# `device-windows` job, and `--windows` proves that half compiles rather than that it passes.
# NOT replayed here, so a green local run is not the whole `device` job: that job's single-line
# `node` / `python3` / `bash` gates (the activity-contract checks, the device-UI node suites,
# the signed-bundle regressions and the browser-acceptance script) and its multi-line `run: |`
# blocks (console-logic fmt+test, the real-sshd forward proof, the panel layout gate) are CI-only;
# so are the workflow's other jobs (`console-web`, `landing`, the provisional `device-macos`, and
# `device-windows` beyond the `--windows` compile check). The two wasm-freshness gates near the
# end of this script are the reverse: local-only, and intentionally not CI steps (see below).
set -euo pipefail

cd "$(dirname "$0")/.."

fast=0
windows=0
for argument in "$@"; do
    case "$argument" in
        --fast) fast=1 ;;
        --windows) windows=1 ;;
        -h | --help) sed -n '2,/^[^#]/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *)
            echo "check: unknown argument $argument" >&2
            exit 2
            ;;
    esac
done

if ! command -v cargo >/dev/null; then
    echo "check: cargo is not on PATH" >&2
    exit 2
fi

workflow=.github/workflows/ci.yml
if [[ ! -f "$workflow" ]]; then
    echo "check: $workflow is missing; run from a checkout of the repository" >&2
    exit 2
fi

# The `device` job only: from its `  device:` header to the next job header. Its steps name their
# workspace by `--manifest-path`, which is what lets them run here unchanged.
job="$(awk '/^  device:/{inside=1; next} /^  [a-z][a-z0-9-]*:/{inside=0} inside' "$workflow")"
mapfile -t commands < <(
    printf '%s\n' "$job" |
        sed -n 's/^        run: //p' |
        grep -E '^cargo (test|fmt|clippy|run)( |$)'
)

if [[ ${#commands[@]} -eq 0 ]]; then
    echo "check: no cargo commands found in $workflow's device job" >&2
    exit 2
fi

for command in "${commands[@]}"; do
    if ((fast)) && [[ "$command" == cargo\ test* ]]; then
        echo "== skipped (--fast): $command"
        continue
    fi
    echo "== $command"
    # The line is CI's own `run:` value, unquoted by the workflow parser; word splitting is exactly
    # how GitHub's runner would hand it to the shell.
    eval "$command"
done

# THE REST OF THE DEVICE JOB'S PORTABLE STEPS: the layering gate and the shell scripts. They are read
# from the same workflow for the same reason as the cargo lines, but only the single-line `run:`
# values: a multi-line `run: |` block is not a command this script can replay safely.
mapfile -t script_steps < <(
    printf '%s\n' "$job" |
        sed -n 's/^        run: //p' |
        grep -E '^(\./scripts/|node scripts/check-architecture\.mjs$)'
)
for step in "${script_steps[@]}"; do
    if ((fast)) && [[ "$step" == ./scripts/verify-linux-unit.sh ]]; then
        echo "== $step (skip-if-missing under --fast)"
        VERIFY_LINUX_UNIT_SKIP_IF_MISSING=1 $step
        continue
    fi
    if ((fast)) && [[ "$step" == ./scripts/*smoke* || "$step" == ./scripts/device-unix-smoke.sh ]]; then
        echo "== skipped (--fast): $step"
        continue
    fi
    echo "== $step"
    $step
done

# THE POLICY WASM FRESHNESS GATES, DELIBERATELY LOCAL-ONLY. The two Electron policy crates ship
# committed wasm artifacts, and nothing else in this repository can see a stale one: the shell's
# Node suite loads the committed bytes (so it passes on a stale artifact), and `cargo test` tests
# the source. They are NOT ci.yml steps because the runner has no wasm-pack and no wasm32 target,
# so CI could only ever print n/a; this script runs on the Linux host that has them. Exit 2 is the
# gates' "cannot judge on this host" (the convention the gates' headers record) and is reported,
# not failed; a real drift is exit 1 and stops the script.
for gate in ./scripts/test/shell-policy-wasm-freshness.bash ./scripts/test/url-policy-wasm-freshness.bash; do
    echo "== $gate"
    rc=0
    "$gate" || rc=$?
    if ((rc == 2)); then
        echo "   n/a (exit 2): this host cannot rebuild the wasm policy"
    elif ((rc != 0)); then
        exit "$rc"
    fi
done

if ((windows)); then
    echo "== cargo xwin check --workspace --target x86_64-pc-windows-msvc"
    # `--manifest-path`, like the portable half: the workspace root is `device/`, not this directory.
    cargo xwin check --workspace --manifest-path device/Cargo.toml --target x86_64-pc-windows-msvc
fi

echo "check: every command passed"
