#!/usr/bin/env bash
# The local gate: every single-line `run:` step ci.yml's `device` job runs (cargo, node,
# python3, bash and `./scripts/*` alike), read out of that file instead of copied beside it.
# Multi-line `run: |` blocks are not replayed (see the NOT-replayed note below).
#
#   scripts/check.sh              # the portable steps it can replay, from the repository root
#   scripts/check.sh --fast       # skip the cargo test run and the smokes; the other gates still run
#   scripts/check.sh --windows    # also cross-compile the Windows target (needs cargo-xwin)
#
# It is the *portable* half. The Windows lifecycle suite only runs on Windows, in CI's
# `device-windows` job, and `--windows` proves that half compiles rather than that it passes.
# NOT replayed here, so a green local run is not the whole `device` job: that job's multi-line
# `run: |` blocks (the console-logic tests block, the real-sshd forward proof, the entry-pair
# mirror proof) are CI-only, and
# the panel layout block is replayed only as a fixture-producing pre-step below (it is not an
# enumerated step); so are the workflow's other jobs (`console-web`, `landing`, the provisional
# `device-macos`, and `device-windows` beyond the `--windows` compile check). The two
# wasm-freshness gates near the end of this script are the reverse: local-only, and intentionally
# not CI steps (see below).
#
# STEP ENV IS CARRIED when it resolves locally: `github.workspace` becomes this checkout,
# `runner.temp` a fresh temp dir (created per run, its path printed below), and a
# `<root>/device/target/...` path is relocated to cargo's target directory when this host's
# cargo config sends build artifacts elsewhere. A step whose env still does not resolve
# (secrets or other `github.*` expressions, or the release-bundle signer that will not build)
# is SKIPPED LOUDLY (skip-if-missing, the verify-linux-unit precedent), never run
# half-configured. The signer choice under `--fast` (where the cargo test step that normally
# builds it is skipped) is BUILD, not skip: the release-bundle step runs for real. A variable
# the caller already exported wins over the ci.yml value. A caller-exported
# SUMMRISE_A11Y_PANEL_DIR is still honoured for the rendered a11y step; when the caller did
# not export one, this script produces the panel directory itself right before that step
# (the producing block's render + layout-gate commands, into the replay temp dir the step's
# own env already names) instead of depending on a hand-pre-rendered directory.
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
# workspace by `--manifest-path`, which is what lets them run here unchanged. Every single-line
# `run:` value in that job is replayed, in CI's own order, together with the `env:` block that
# precedes it in the same step; a multi-line `run: |` block is filtered out (the header's
# NOT-replayed note names those blocks). Each enumerated line is `<command>\t<env pairs joined
# by \037>`; env values here are simple scalars (paths, numbers), which the awk below assumes.
job="$(awk '/^  device:/{inside=1; next} /^  [a-z][a-z0-9-]*:/{inside=0} inside' "$workflow")"
mapfile -t step_lines < <(
    printf '%s\n' "$job" | awk '
        /^      - / { n = 0; inenv = 0; delete envs }
        /^        env:/ { inenv = 1; next }
        inenv && /^          [A-Za-z_][A-Za-z0-9_]*:/ {
            line = $0; sub(/^ +/, "", line)
            key = line; sub(/:.*/, "", key)
            val = line; sub(/^[^:]*:[ ]*/, "", val)
            sub(/^"/, "", val); sub(/"$/, "", val)
            envs[++n] = key "=" val
            next
        }
        /^        run:/ {
            inenv = 0
            cmd = $0; sub(/^        run: */, "", cmd)
            if (cmd != "|") {
                out = cmd
                for (i = 1; i <= n; i++) out = out (i > 1 ? "\037" : "\t") envs[i]
                print out
            }
        }'
)

if [[ ${#step_lines[@]} -eq 0 ]]; then
    echo "check: no single-line run steps found in $workflow's device job" >&2
    exit 2
fi

repo_root="$PWD"
check_tmp="$(mktemp -d)"
echo "check: replay temp dir $check_tmp (runner.temp stand-in; env paths under it are created)"
cargo_target_dir=""
cargo_target_resolved=0
signer_build_tried=0
panel_produced=0

# Resolve one env value for local replay. Echoes the resolved value on stdout; returns 1 (and
# sets `unresolved`) when the value carries an expression this host cannot resolve.
resolve_env() {
    local value="$1"
    value="$(printf '%s' "$value" | sed \
        -e "s|\${{[[:space:]]*github\.workspace[[:space:]]*}}|$repo_root|g" \
        -e "s|\${{[[:space:]]*runner\.temp[[:space:]]*}}|$check_tmp|g" \
        -e "s|\\\$GITHUB_WORKSPACE|$repo_root|g" \
        -e "s|\\\${GITHUB_WORKSPACE}|$repo_root|g" \
        -e "s|\\\$RUNNER_TEMP|$check_tmp|g" \
        -e "s|\\\${RUNNER_TEMP}|$check_tmp|g")"
    case "$value" in
        *'${{'*) unresolved="$value"; return 1 ;;
    esac
    # A `<root>/device/target/...` path only exists locally when this host's cargo writes there;
    # relocate it to cargo's target directory (where the artifact actually is) when it does.
    if [[ "$value" == "$repo_root/device/target/"* ]]; then
        if (( ! cargo_target_resolved )); then
            cargo_target_resolved=1
            cargo_target_dir="$(cargo metadata --manifest-path device/Cargo.toml --no-deps --format-version 1 2>/dev/null |
                sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
        fi
        if [[ -n "$cargo_target_dir" && "$cargo_target_dir" != "$repo_root/device/target" ]]; then
            local cand="$cargo_target_dir/${value#"$repo_root/device/target"/}"
            [[ -e "$cand" ]] && value="$cand"
        fi
    fi
    printf '%s' "$value"
}

for step_line in "${step_lines[@]}"; do
    command="${step_line%%$'\t'*}"
    envspec=""
    [[ "$step_line" == *$'\t'* ]] && envspec="${step_line#*$'\t'}"

    if ((fast)) && [[ "$command" == cargo\ test* ]]; then
        echo "== skipped (--fast): $command"
        continue
    fi
    if ((fast)) && [[ "$command" == ./scripts/*smoke* || "$command" == ./scripts/device-unix-smoke.sh ]]; then
        echo "== skipped (--fast): $command"
        continue
    fi

    step_env=()
    step_announced=""
    if ((fast)) && [[ "$command" == ./scripts/verify-linux-unit.sh ]]; then
        echo "== $command (skip-if-missing under --fast)"
        step_announced=1
        step_env+=(VERIFY_LINUX_UNIT_SKIP_IF_MISSING=1)
    fi

    # THE RENDERED A11Y FIXTURE, PRODUCED HERE. The rendered step reads the panel pages
    # render_panel_for_review paints; in ci.yml the multi-line panel block above it produces
    # them into $RUNNER_TEMP/panel-pages, and this script's env resolution names that same
    # <runner.temp>/panel-pages for SUMMRISE_A11Y_PANEL_DIR. Replay that block's two commands
    # as a pre-step (not an enumerated step — the enumeration above is unchanged) unless the
    # caller already exported the directory. Runs under --fast too: it produces a fixture the
    # step consumes, it is not the skipped cargo-test enumeration step.
    if [[ "$command" == *"device-ui-a11y-rendered.test.mjs"* && -z "${SUMMRISE_A11Y_PANEL_DIR:-}" ]] && (( ! panel_produced )); then
        panel_produced=1
        panel_dir="$check_tmp/panel-pages"
        echo "== producing rendered a11y panel pages in $panel_dir (render + layout gate)"
        rm -rf "$panel_dir"
        mkdir -p "$panel_dir"
        SUMMRISE_PANEL_DIR="$panel_dir" cargo test --quiet --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored render_panel_for_review
        # Both layout-gate and the rendered test resolve Chromium from CHROME env (then PATH
        # names / nothing); on hosts whose Chrome is the Playwright cache — the unit a11y
        # step's precedent, ci.yml's chrome-path line — resolve it here and export it, so the
        # step-env caller-wins rule below keeps the real Chromium for the rendered step
        # instead of the dropped /usr/bin/google-chrome ci.yml value.
        if [[ -z "${CHROME:-}" ]]; then
            CHROME="$(node scripts/chrome-path.mjs 2>/dev/null || true)"
            [[ -n "$CHROME" ]] && export CHROME
        fi
        node scripts/layout-gate.mjs "$panel_dir" 390 1280
    fi

    unresolved=""
    if [[ -n "$envspec" ]]; then
        IFS=$'\037' read -ra pairs <<< "$envspec"
        for kv in "${pairs[@]}"; do
            key="${kv%%=*}"
            value=""
            # Caller-exported variables win over the ci.yml value (see the header note).
            if [[ -n "${!key:-}" ]]; then
                echo "check: note: env $key already set by caller (${!key}); keeping it over the ci.yml value (${kv#*=})" >&2
                step_env+=("$key=${!key}")
                continue
            fi
            resolved="$(resolve_env "${kv#*=}")" || { unresolved="$key (from ${kv#*=})"; break; }
            # The release-bundle step's signer is normally built by the cargo test step; under
            # --fast that step is skipped, so build the signer here instead of skipping (the
            # header records this BUILD choice). One build per run, then re-resolve.
            if [[ "$key" == SUMMRISE_RELEASE_TEST_SIGNER && ! -e "$resolved" ]]; then
                if (( ! signer_build_tried )); then
                    signer_build_tried=1
                    echo "check: signer $resolved missing; building it so the release-bundle step can run:" >&2
                    cargo build --manifest-path device/Cargo.toml -p summrise-release
                fi
                resolved="$(resolve_env "${kv#*=}")" || { unresolved="$key (from ${kv#*=})"; break; }
                if [[ ! -e "$resolved" ]]; then
                    unresolved="$key=$resolved (still missing after build)"
                    break
                fi
            fi
            # Output dirs under the replay temp dir (runner.temp substitutes) are created now.
            [[ "$resolved" == "$check_tmp"* ]] && mkdir -p "$resolved"
            # A single absolute path that does not exist on this host (CHROME=/usr/bin/google-chrome
            # on a host whose Chrome lives elsewhere) is dropped loudly: the step resolves its own.
            if [[ "$resolved" == /* && ! -e "$resolved" ]]; then
                echo "check: note: dropping env $key=$resolved (no such path on this host)" >&2
                continue
            fi
            step_env+=("$key=$resolved")
        done
    fi

    if [[ -n "$unresolved" ]]; then
        echo "check: SKIP (env does not resolve locally: $unresolved): $command" >&2
        echo "== skipped (unresolvable env): $command"
        continue
    fi

    [[ -z "$step_announced" ]] && echo "== $command"
    # The line is CI's own `run:` value, unquoted by the workflow parser; word splitting is exactly
    # how GitHub's runner would hand it to the shell. It runs in a subshell with only this step's
    # env exported, so one step's env never leaks into the next.
    ( export "${step_env[@]}"; eval "$command" )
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
